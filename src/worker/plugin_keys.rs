//! Which key of a run-once plugin this worker can't read (docs/dev/coordinator-credentials.md,
//! "A run-once plugin's keys"), found out by name alone and kept: [`missing`] for the worker
//! that asks for the plugin's job, [`said`] for `vendetta plugin list`.

use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    sync::{Condvar, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use vendetta_coordinator::coordinator::plugin_state::{credential, secret as secret_file};
use vendetta_plugins::{Runs, shipped_manifest};
use vendetta_protocol::secrets::{DEFAULT_FIELD, SecretRef};
use vendetta_secrets::Readable;

/// How often it looks again when nothing said something changed.
const EVERY: Duration = Duration::from_secs(60);
/// How long a password manager's word on an item stands unasked: asking keeps one that runs
/// on demand awake.
const ASKED: Duration = Duration::from_secs(600);

fn asked() -> Duration {
    vendetta_protocol::deadline("PLUGIN_KEYS_ASKED", ASKED)
}

/// A key of a plugin that can't be read here. Never holds a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Missing {
    /// The setting in `[plugins.NAME]`, as `token` or `hosts.0.token`.
    pub setting: String,
    /// The reference or the command's program; empty for an environment variable, whose
    /// name may be a value put there by mistake.
    pub reference: String,
    pub why: Why,
    /// The setting is the plugin's own, not one entry's of several it can do without.
    top: bool,
}

impl Missing {
    /// For what leaves this computer: the setting and the reason, without the reference.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the worker says it where it asks for a plugin's job"
        )
    )]
    pub(crate) fn brief(&self) -> String {
        let why = match self.why {
            Why::NotSynced => "not synced to this computer",
            Why::NotConfirmed => "not confirmed yet",
            Why::NoProvider => "no password manager here for it",
            Why::NoItem => "not in the password manager here",
            Why::EnvUnset => "its environment variable isn't set",
            Why::NoProgram => "its command's program isn't here",
        };
        format!("can't read its key `{}`: {why}", self.setting)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// A synced credential with no copy here sealed to this worker.
    NotSynced,
    /// The owner has not confirmed the reference, or its provider.
    NotConfirmed,
    /// No password manager here serves its scheme.
    NoProvider,
    /// The password manager here has no such item.
    NoItem,
    EnvUnset,
    NoProgram,
}

impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            setting,
            reference,
            why,
            ..
        } = self;
        write!(f, "can't read its key `{setting}`: ")?;
        match why {
            Why::NotSynced => {
                let name = SecretRef::parse(reference)
                    .map_or_else(|_| "NAME".to_owned(), |parsed| parsed.item().to_owned());
                write!(
                    f,
                    "synced credential {name} isn't on this computer; run `vendetta secret sync \
                     approve {name} NAME` on one that has it"
                )
            }
            Why::NotConfirmed => write!(
                f,
                "{reference} isn't confirmed yet; run `vendetta secret confirm`"
            ),
            Why::NoProvider => write!(f, "no password manager here reads {reference}"),
            Why::NoItem => write!(f, "the password manager here has no {reference}"),
            Why::EnvUnset => write!(f, "its environment variable isn't set"),
            Why::NoProgram => write!(f, "its command's program {reference} isn't here"),
        }
    }
}

/// Where a setting says a key comes from (`vendetta_credentials::TokenSource`).
enum Source {
    Secret(SecretRef),
    Env(String),
    /// The program alone: arguments may hold anything.
    Command(String),
}

/// Every key source under `value`, at its path.
fn sources(value: &toml::Value, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, Source)>) {
    let entries: Vec<(String, &toml::Value)> = match value {
        toml::Value::Table(table) => {
            if !path.is_empty()
                && table.len() == 1
                && let Some((kind, value)) = table.iter().next()
            {
                let source = match (kind.as_str(), value) {
                    ("secret", toml::Value::String(text)) => {
                        SecretRef::parse(text).ok().map(Source::Secret)
                    }
                    ("env", toml::Value::String(name)) => Some(Source::Env(name.clone())),
                    ("command", toml::Value::Array(argv)) => argv
                        .first()
                        .and_then(toml::Value::as_str)
                        .map(|program| Source::Command(program.to_owned())),
                    _ => None,
                };
                if let Some(source) = source {
                    out.push((path.clone(), source));
                    return;
                }
            }
            table
                .iter()
                .map(|(key, value)| (key.clone(), value))
                .collect()
        }
        toml::Value::Array(values) => values
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value))
            .collect(),
        _ => return,
    };
    for (key, value) in entries {
        path.push(key);
        sources(value, path, out);
        path.pop();
    }
}

/// The run-once plugins the worker's config sets up, each with its table; `None` while the
/// config can't be read.
fn once() -> Option<Vec<(String, toml::Value)>> {
    let path = vendetta_people::secrets::config_path();
    let raw = std::fs::read_to_string(&path).ok()?;
    let (text, problem) =
        vendetta_protocol_rt::config::layered_text_with_problem(&path, &raw).ok()?;
    if problem.is_some() {
        return None;
    }
    let mut config: toml::Table = toml::from_str(&text).ok()?;
    let toml::Value::Table(plugins) = config.remove("plugins")? else {
        return None;
    };
    Some(
        plugins
            .into_iter()
            .filter(|(name, table)| {
                let runs = shipped_manifest(name).map_or_else(
                    || table.get("runs").and_then(toml::Value::as_str) == Some("once"),
                    |manifest| manifest.runs == Runs::Once,
                );
                runs && table.get("enabled").and_then(toml::Value::as_bool) != Some(false)
            })
            .collect(),
    )
}

type Key = (String, Vec<String>, String);

#[derive(Default)]
struct Kept {
    missing: BTreeMap<String, Missing>,
    /// What was last found of each reference, and when.
    found: HashMap<Key, (Readable, Instant)>,
    started: bool,
    changed: bool,
}

vendetta_instance::instance_local! {
    static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static WAKE: Condvar = Condvar::new();
}

fn with<T>(work: impl FnOnce(&mut Kept) -> T) -> T {
    work(KEPT.lock().unwrap().get_or_insert_with(Kept::default))
}

/// What is known of `reference` now. One nothing says of yet keeps what was found before.
fn secret(plugin: &str, path: &[String], reference: &SecretRef, fresh: bool) -> Option<Why> {
    let synced = reference.scheme() == vendetta_secrets::policy::SYNCED_PROVIDER.0;
    if synced {
        if reference.vault() != "synced" || reference.field_or_default() != DEFAULT_FIELD {
            return Some(Why::NoItem);
        }
        if vendetta_people::credentials::mine(reference.item()).is_none() {
            return Some(Why::NotSynced);
        }
    }
    let key = (plugin.to_owned(), path.to_vec(), reference.to_string());
    let before = with(|kept| kept.found.get(&key).copied());
    let stands = before.filter(|(found, at)| {
        !fresh && matches!(found, Readable::Yes | Readable::NoItem) && at.elapsed() < asked()
    });
    let found = match stands {
        Some((found, _)) => found,
        None => {
            let now = vendetta_people::secrets::worker().config_readable(
                plugin,
                path,
                reference,
                &AtomicBool::new(false),
            );
            let (found, at) = match (now, before) {
                // It is past the confirmation, so that no longer holds.
                (Readable::Unknown, Some((Readable::NotConfirmed, _))) => {
                    (Readable::Unknown, Instant::now())
                }
                // A manager that sleeps is woken by the plugin alone, which a lacking
                // key keeps from running: an old `NoItem` does not stand for ever.
                (Readable::Unknown, Some((Readable::NoItem, at))) if at.elapsed() >= asked() => {
                    (Readable::Unknown, Instant::now())
                }
                (Readable::Unknown, Some(before)) => before,
                (now, _) => (now, Instant::now()),
            };
            with(|kept| kept.found.insert(key, (found, at)));
            found
        }
    };
    match found {
        Readable::Yes | Readable::Unknown => None,
        Readable::NotConfirmed => Some(Why::NotConfirmed),
        Readable::NoProvider => Some(Why::NoProvider),
        Readable::NoItem => Some(Why::NoItem),
    }
}

fn why(plugin: &str, path: &[String], source: &Source, fresh: bool) -> Option<(String, Why)> {
    match source {
        Source::Secret(reference) => {
            secret(plugin, path, reference, fresh).map(|why| (reference.to_string(), why))
        }
        // Only whether it is there: its value is not looked at.
        Source::Env(name) => vendetta_instance::var_os(name)
            .is_none_or(|value| value.is_empty())
            .then(|| (String::new(), Why::EnvUnset)),
        Source::Command(program) => vendetta_protocol_rt::programs::on_path(program)
            .is_err()
            .then(|| (program.clone(), Why::NoProgram)),
    }
}

/// Whether the synced credential `job`'s secret file travels as exists and is
/// not sealed to this worker.
pub(crate) fn unheld(job: &str) -> bool {
    let name = credential(job);
    vendetta_base::enrollment::worker_id().is_some()
        && super::credentials::known(&name)
        && vendetta_people::credentials::mine(&name).is_none()
}

/// Looks at every run-once plugin's keys now; `fresh` asks the password managers again.
pub(crate) fn look(fresh: bool) -> BTreeMap<String, Missing> {
    let Some(plugins) = once() else {
        return with(|kept| kept.missing.clone());
    };
    let mut missing = BTreeMap::new();
    for (plugin, table) in plugins {
        if secret_file(&plugin).is_some() && unheld(&plugin) {
            let reference = format!("synced://synced/{}", credential(&plugin));
            let lacks = Missing {
                setting: "account".to_owned(),
                reference,
                why: Why::NotSynced,
                top: true,
            };
            missing.insert(plugin.clone(), lacks);
        }
        let mut found = Vec::new();
        sources(&table, &mut Vec::new(), &mut found);
        for (path, source) in found {
            if let Some((reference, why)) = why(&plugin, &path, &source, fresh) {
                let found = Missing {
                    setting: path.join("."),
                    reference,
                    why,
                    top: path.len() == 1,
                };
                let first = missing
                    .entry(plugin.clone())
                    .or_insert_with(|| found.clone());
                if found.top && !first.top {
                    *first = found;
                }
            }
        }
    }
    with(|kept| kept.missing = missing.clone());
    missing
}

/// Starts the thread that looks, once.
fn start() {
    if with(|kept| std::mem::replace(&mut kept.started, true)) {
        return;
    }
    let spawned = vendetta_instance::Builder::new()
        .name("vendetta-plugin-keys".into())
        .spawn(|| {
            let mut fresh = true;
            loop {
                look(fresh);
                let mut kept = KEPT.lock().unwrap();
                let until = Instant::now() + EVERY;
                while !kept.as_ref().is_some_and(|kept| kept.changed) {
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    kept = WAKE.wait_timeout(kept, left).unwrap().0;
                }
                fresh = kept
                    .as_mut()
                    .is_some_and(|kept| std::mem::take(&mut kept.changed));
            }
        });
    if spawned.is_err() {
        with(|kept| kept.started = false);
    }
}

/// The config, a synced credential, a confirmation or a password manager changed.
pub(crate) fn changed() {
    with(|kept| kept.changed = true);
    WAKE.notify_all();
}

/// The first key of configured run-once plugin `plugin` this worker can't read, as last
/// found: a worker that lacks one says so instead of asking for the plugin's job. Only a
/// key at the top of its table counts: a plugin goes on without one hook's or host's. It never
/// waits, reads a value, raises a card or unlocks a password manager. `None` also until the
/// first look is done, and where nothing says yet.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the worker asks it before it asks for a plugin's job"
    )
)]
pub(crate) fn missing(plugin: &str) -> Option<Missing> {
    start();
    with(|kept| kept.missing.get(plugin).filter(|found| found.top).cloned())
}

/// Every plugin's [`missing`] key, in words.
pub(crate) fn said() -> BTreeMap<String, String> {
    start();
    with(|kept| {
        (kept.missing.iter())
            .map(|(plugin, missing)| (plugin.clone(), missing.to_string()))
            .collect()
    })
}
