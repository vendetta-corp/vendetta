//! Plugins installed where they are enabled (docs/plugins.md, "Installing
//! where enabled"): a plugin this worker's config turns on (`enabled = true`,
//! its own or shared) and it lacks is fetched at its `source` and `commit` and
//! read, building nothing. It installs once the owner's confirmation covers
//! it: the coordinator's `installs` (one confirmation for every worker), or
//! Install on this worker's Plugins page. Until then it waits there ("Waiting
//! for you"). One it can't install says why until the config changes or the
//! owner presses Retry. Turning one off never removes it.

use super::{Reviewed, first_party, index, source::Source};
use anyhow::{Context, Result, ensure};
use std::{path::PathBuf, sync::Mutex};
use vendetta_protocol::rpc::coordinator::{
    FleetInstall, FleetInstalls, InstallState, InstalledPlugin, PluginsState, WantedPlugin,
};

/// Built with Vendetta, at the core's commit.
pub const SHIPPED: &str = "shipped";
/// The plugin index's entry of its name.
pub const INDEX: &str = "index";

/// A plugin the config turns on and this worker lacks, as the config names it.
#[derive(Clone, Debug, PartialEq)]
struct Want {
    name: String,
    source: String,
    /// The commit the config pins, or none for the newest.
    pinned: Option<String>,
}

/// How a read plugin installs.
enum Prepared {
    Repository(Box<Reviewed>),
    Shipped {
        groups: Vec<first_party::Group>,
        checkout: PathBuf,
    },
}

enum Phase {
    Reading,
    Ready(Prepared),
    Installing,
    Failed(String),
}

struct Tracked {
    want: Want,
    phase: Phase,
    /// What it would install, once read.
    commit: String,
    asks: Vec<String>,
    /// The owner pressed Install on this worker's page.
    confirmed_here: bool,
}

vendetta_instance::instance_local! {
    static TRACKED: Mutex<Vec<Tracked>> = Mutex::new(Vec::new());
}
vendetta_instance::instance_local! {
    /// The coordinator's `installs`, as last heard on the link, kept in
    /// [`FLEET_FILE`] so confirmed installs go on while it is down; read from
    /// there at first use.
    static FLEET: Mutex<Option<Option<FleetInstalls>>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    /// Vendetta's own plugins the config runs whose binaries are here, as last seen.
    static SHIPPED_HERE: Mutex<Option<std::collections::BTreeSet<String>>> = Mutex::new(None);
}

/// The worker's copy of the coordinator's `installs`, beside its other
/// coordinator files; leaving deletes it.
pub const FLEET_FILE: &str = "installs.json";

fn fleet_path() -> PathBuf {
    vendetta_base::enrollment::directory().join(FLEET_FILE)
}

/// The copy last heard, from memory or, the first time, from its file.
fn fleet_copy() -> Option<FleetInstalls> {
    let mut fleet = FLEET.lock().unwrap();
    fleet
        .get_or_insert_with(|| {
            vendetta_protocol::load_json::<Option<FleetInstalls>>(&fleet_path(), 16 << 20)
                .ok()
                .flatten()
        })
        .clone()
}
vendetta_instance::instance_local! {
    /// What this worker reports, and its version, raised on each change.
    static STATE: Mutex<(u64, PluginsState)> = Mutex::new((0, PluginsState {
        installed: Vec::new(),
        wanted: Vec::new(),
    }));
}

fn config_path() -> PathBuf {
    vendetta_people::secrets::config_path()
}

/// Where plugin `name` comes from when its table names no `source`.
pub fn default_source(name: &str) -> &'static str {
    if first_party::group_of(name).is_some() || first_party::in_core(name) {
        SHIPPED
    } else {
        INDEX
    }
}

/// The plugins `effective` (the config, its layers merged) turns on that
/// this worker lacks, and those it has.
fn wanted(effective: &toml::Table) -> (Vec<Want>, Vec<InstalledPlugin>) {
    let (mut wants, mut installed) = (Vec::new(), Vec::new());
    let records = super::list();
    for record in &records {
        installed.push(InstalledPlugin {
            name: record.name.clone(),
            source: record.source.text.clone(),
            commit: record.commit.clone(),
        });
    }
    let Some(plugins) = effective.get("plugins").and_then(toml::Value::as_table) else {
        return (wants, installed);
    };
    for (name, table) in plugins {
        let Some(table) = table.as_table() else {
            continue;
        };
        if table.get("enabled").and_then(toml::Value::as_bool) != Some(true)
            || !vendetta_plugins::valid_name(name)
        {
            continue;
        }
        let source = table
            .get("source")
            .and_then(toml::Value::as_str)
            .filter(|source| !source.trim().is_empty())
            .map_or_else(|| default_source(name).to_owned(), str::to_owned);
        let pinned = table
            .get("commit")
            .and_then(toml::Value::as_str)
            .filter(|commit| !commit.is_empty())
            .map(str::to_owned);
        let want = Want {
            name: name.clone(),
            source,
            pinned,
        };
        if want.source == SHIPPED {
            if first_party::in_core(name) {
                continue;
            }
            if let Some(group) = first_party::group_of(name)
                && first_party::installed(&group)
            {
                installed.push(InstalledPlugin {
                    name: name.clone(),
                    source: SHIPPED.into(),
                    commit: core_commit().unwrap_or_default(),
                });
                continue;
            }
            wants.push(want);
            continue;
        }
        match records.iter().find(|record| record.name == *name) {
            Some(record) if has(record, &want) => {}
            Some(_) => wants.push(want),
            // A program of the owner's own, not an install's.
            None if table.contains_key("command") => {}
            None => wants.push(want),
        }
    }
    (wants, installed)
}

/// Vendetta's own plugins `effective` runs (a table not turned off) whose
/// binaries are beside `vendetta`.
fn shipped_here(effective: &toml::Table) -> std::collections::BTreeSet<String> {
    let Some(plugins) = effective.get("plugins").and_then(toml::Value::as_table) else {
        return Default::default();
    };
    plugins
        .iter()
        .filter(|(_, table)| table.get("enabled").and_then(toml::Value::as_bool) != Some(false))
        .filter(|(name, _)| {
            first_party::group_of(name).is_some_and(|group| first_party::installed(&group))
        })
        .map(|(name, _)| name.clone())
        .collect()
}

/// Whether `record` is what `want` names.
fn has(record: &super::Record, want: &Want) -> bool {
    let commit = want
        .pinned
        .as_deref()
        .is_none_or(|pinned| record.commit.starts_with(pinned));
    let source = want.source == INDEX
        || Source::parse(&want.source, None).is_ok_and(|source| {
            source.url == record.source.url && source.subdir == record.source.subdir
        });
    commit && source
}

/// The commit Vendetta was built at, or the release it was installed from.
fn core_commit() -> Result<String> {
    use vendetta_base::install::record::{read_record, record_path};
    let record = read_record(&record_path())?;
    record
        .revision
        .or(record.release)
        .context("Vendetta's install names no commit")
}

/// Reads what `want` would install: how, its commit, and what it asks for.
fn read(want: &Want) -> Result<(Prepared, String, Vec<String>)> {
    if want.source == SHIPPED {
        let (groups, added, checkout) = first_party::plan(std::slice::from_ref(&want.name))?;
        let commit = core_commit()?;
        let mut asks = vec![format!(
            "Built from Vendetta's own checkout at {}",
            &commit[..commit.len().min(12)]
        )];
        asks.extend(added.into_iter().map(|added| format!("Adds {added}")));
        let groups = groups
            .into_iter()
            .filter(|group| !first_party::installed(group))
            .collect();
        return Ok((Prepared::Shipped { groups, checkout }, commit, asks));
    }
    let source = if want.source == INDEX {
        let listing = index::load(&index::location())?;
        let entry = listing
            .plugins
            .into_iter()
            .find(|entry| entry.name == want.name)
            .with_context(|| {
                format!(
                    "{0} is not in the plugin index: set plugins.{0}.source",
                    want.name
                )
            })?;
        Source::parse(&entry.source, None)?
    } else {
        Source::parse(&want.source, None)?
    };
    let reviewed = super::review_at(&source, want.pinned.as_deref(), true)?;
    ensure!(
        reviewed.manifest.name == want.name,
        "{} is plugin {}, not {}",
        source.text,
        reviewed.manifest.name,
        want.name
    );
    let commit = reviewed.commit.clone();
    let asks = reviewed.manifest.asks();
    Ok((Prepared::Repository(Box::new(reviewed)), commit, asks))
}

/// Whether the owner's confirmation for every worker covers `tracked`.
fn covered(fleet: Option<&FleetInstalls>, tracked: &Tracked) -> bool {
    fleet.is_some_and(|fleet| {
        fleet.entries.iter().any(|entry| {
            entry.confirmed
                && entry.plugin == tracked.want.name
                && entry.source == tracked.want.source
                && entry.commit == tracked.commit
                && entry.asks == tracked.asks
        })
    })
}

/// Looks at the config again: reads each plugin it turns on that this worker
/// lacks, installs those the owner confirmed, and forgets those turned off or
/// installed. Fetches and installs run in threads of their own.
pub fn reconcile() {
    if vendetta_base::settings::person::is_person() {
        return;
    }
    let Ok(layers) = vendetta_base::settings::shared::Layers::read(&config_path()) else {
        return;
    };
    let effective = layers.effective();
    let (wants, installed) = wanted(&effective);
    // Vendetta's own whose binaries just arrived (installed here, from the
    // page, or by `vendetta plugin install`): the supervisor starts them.
    let here = shipped_here(&effective);
    let arrived = SHIPPED_HERE
        .lock()
        .unwrap()
        .replace(here.clone())
        .is_some_and(|before| !here.is_subset(&before));
    if arrived {
        crate::worker::config_reload::rescan();
    }
    let fleet = fleet_copy();
    let (mut to_read, mut to_install) = (Vec::new(), Vec::new());
    {
        let mut tracked = TRACKED.lock().unwrap();
        tracked.retain(|tracked| {
            matches!(tracked.phase, Phase::Installing) || wants.contains(&tracked.want)
        });
        for want in &wants {
            if !tracked.iter().any(|tracked| tracked.want.name == want.name) {
                tracked.push(Tracked {
                    want: want.clone(),
                    phase: Phase::Reading,
                    commit: String::new(),
                    asks: Vec::new(),
                    confirmed_here: false,
                });
                to_read.push(want.clone());
            }
        }
        for tracked in tracked.iter_mut() {
            if matches!(tracked.phase, Phase::Ready(_))
                && (tracked.confirmed_here || covered(fleet.as_ref(), tracked))
                && let Phase::Ready(prepared) =
                    std::mem::replace(&mut tracked.phase, Phase::Installing)
            {
                to_install.push((tracked.want.clone(), prepared));
            }
        }
        publish(&tracked, installed);
    }
    for want in to_read {
        start_read(want);
    }
    for (want, prepared) in to_install {
        start_install(want, prepared);
    }
}

/// Sets the phase of `want`'s entry, while it still names that.
fn set(want: &Want, phase: Phase, read: Option<(String, Vec<String>)>) {
    let mut tracked = TRACKED.lock().unwrap();
    if let Some(entry) = tracked.iter_mut().find(|entry| entry.want == *want) {
        entry.phase = phase;
        if let Some((commit, asks)) = read {
            entry.commit = commit;
            entry.asks = asks;
        }
    }
}

fn start_read(want: Want) {
    let spawned = vendetta_instance::Builder::new()
        .name("plugin-read".into())
        .spawn({
            let want = want.clone();
            move || {
                match read(&want) {
                    Ok((prepared, commit, asks)) => {
                        set(&want, Phase::Ready(prepared), Some((commit, asks)))
                    }
                    Err(error) => set(&want, Phase::Failed(format!("{error:#}")), None),
                }
                reconcile();
            }
        });
    if let Err(error) = spawned {
        set(&want, Phase::Failed(format!("{error:#}")), None);
    }
}

fn start_install(want: Want, prepared: Prepared) {
    let spawned = vendetta_instance::Builder::new()
        .name("plugin-install".into())
        .spawn({
            let want = want.clone();
            move || {
                let done = match prepared {
                    Prepared::Repository(reviewed) => {
                        super::install(*reviewed, &config_path(), true).map(|_| ())
                    }
                    // Its binaries in place, `reconcile` has the worker start it.
                    Prepared::Shipped { groups, checkout } => {
                        first_party::install(&groups, &checkout, true).map(|_| ())
                    }
                };
                match done {
                    Ok(()) => TRACKED
                        .lock()
                        .unwrap()
                        .retain(|tracked| tracked.want != want),
                    Err(error) => set(&want, Phase::Failed(format!("{error:#}")), None),
                }
                reconcile();
            }
        });
    if let Err(error) = spawned {
        set(&want, Phase::Failed(format!("{error:#}")), None);
    }
}

/// What this worker reports, from `tracked`; its version rises when it changed.
fn publish(tracked: &[Tracked], installed: Vec<InstalledPlugin>) {
    let wanted = tracked
        .iter()
        .filter_map(|tracked| {
            let state = match &tracked.phase {
                Phase::Reading => return None,
                Phase::Ready(_) => InstallState::NeedsConfirm,
                Phase::Installing => InstallState::Installing,
                Phase::Failed(reason) => InstallState::Failed {
                    reason: reason.clone(),
                },
            };
            Some(WantedPlugin {
                name: tracked.want.name.clone(),
                source: tracked.want.source.clone(),
                commit: tracked.commit.clone(),
                asks: tracked.asks.clone(),
                state,
            })
        })
        .collect();
    let now = PluginsState { installed, wanted };
    let mut state = STATE.lock().unwrap();
    if state.1 != now {
        state.0 += 1;
        state.1 = now;
    }
}

/// What this worker reports to its coordinator, and its version.
pub fn state() -> (u64, PluginsState) {
    STATE.lock().unwrap().clone()
}

/// The coordinator's `installs`, heard on the link: kept, then acted on.
pub fn told(installs: FleetInstalls) {
    if fleet_copy().as_ref() != Some(&installs) {
        let written = serde_json::to_vec(&installs)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| vendetta_protocol::write_private(&fleet_path(), &bytes));
        if let Err(error) = written {
            eprintln!("Plugin installs: keeping the coordinator's copy: {error:#}");
        }
    }
    *FLEET.lock().unwrap() = Some(Some(installs));
    let _ = vendetta_instance::Builder::new()
        .name("plugin-installs".into())
        .spawn(reconcile);
}

/// The fleet's installs that the Plugins page shows: those waiting for the
/// owner, or confirmed and not yet everywhere.
pub fn fleet() -> Vec<FleetInstall> {
    fleet_copy()
        .as_ref()
        .map(|fleet| {
            fleet
                .entries
                .iter()
                .filter(|entry| {
                    entry
                        .workers
                        .iter()
                        .any(|worker| worker.state != InstallState::Installed)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// Leaving the coordinator: its copy goes, file and all.
pub fn forget() {
    let _ = std::fs::remove_file(fleet_path());
    *FLEET.lock().unwrap() = Some(None);
}

/// One plugin this worker waits to install, as the Plugins page shows it.
pub struct WantView {
    pub name: String,
    pub source: String,
    pub commit: String,
    pub asks: Vec<String>,
    /// `reading`, `ready`, `installing`, or `failed`.
    pub state: &'static str,
    pub error: Option<String>,
}

pub fn views() -> Vec<WantView> {
    TRACKED
        .lock()
        .unwrap()
        .iter()
        .map(|tracked| {
            let (state, error) = match &tracked.phase {
                Phase::Reading => ("reading", None),
                Phase::Ready(_) => ("ready", None),
                Phase::Installing => ("installing", None),
                Phase::Failed(reason) => ("failed", Some(reason.clone())),
            };
            WantView {
                name: tracked.want.name.clone(),
                source: tracked.want.source.clone(),
                commit: tracked.commit.clone(),
                asks: tracked.asks.clone(),
                state,
                error,
            }
        })
        .collect()
}

/// The owner pressed Install on this worker's page, for `commit` as shown.
pub fn confirm_here(name: &str, commit: &str) -> Result<()> {
    {
        let mut tracked = TRACKED.lock().unwrap();
        let entry = tracked
            .iter_mut()
            .find(|tracked| tracked.want.name == name)
            .with_context(|| format!("{name} no longer waits: look again"))?;
        ensure!(
            matches!(entry.phase, Phase::Ready(_)),
            "{name} is not ready to install"
        );
        ensure!(
            entry.commit == commit,
            "It changed since you saw it: look again"
        );
        entry.confirmed_here = true;
    }
    reconcile();
    Ok(())
}

/// The owner pressed Retry on one that failed: it is read again.
pub fn retry(name: &str) -> Result<()> {
    let want = {
        let mut tracked = TRACKED.lock().unwrap();
        let entry = tracked
            .iter_mut()
            .find(|tracked| tracked.want.name == name)
            .with_context(|| format!("{name} no longer waits: look again"))?;
        ensure!(
            matches!(entry.phase, Phase::Failed(_)),
            "{name} has not failed"
        );
        entry.phase = Phase::Reading;
        entry.want.clone()
    };
    start_read(want);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn a_plugin_turned_on_and_missing_is_wanted_from_its_source() {
        let (wants, _) = wanted(&table(
            "[plugins.notes]\nenabled = true\nsource = 'me/notes'\ncommit = 'abc123'\n\
             [plugins.pager]\nenabled = true\n\
             [plugins.off]\nenabled = false\nsource = 'me/off'\n\
             [plugins.mine]\nenabled = true\ncommand = ['/bin/mine']\n\
             [plugins.quiet]\nsource = 'me/quiet'\n",
        ));
        assert_eq!(
            wants,
            vec![
                Want {
                    name: "notes".into(),
                    source: "me/notes".into(),
                    pinned: Some("abc123".into()),
                },
                Want {
                    name: "pager".into(),
                    source: INDEX.into(),
                    pinned: None,
                },
            ]
        );
    }

    #[test]
    fn vendettas_own_default_to_shipped_and_the_core_is_never_wanted() {
        assert_eq!(default_source("telegram"), SHIPPED);
        assert_eq!(default_source("harness-claude"), SHIPPED);
        assert_eq!(default_source("notes"), INDEX);
        let (wants, _) = wanted(&table("[plugins.harness-claude]\nenabled = true\n"));
        assert!(wants.is_empty(), "{wants:?}");
    }

    #[test]
    fn a_record_counts_when_its_source_and_pinned_commit_match() {
        let record = super::super::Record {
            name: "notes".into(),
            version: "1".into(),
            description: String::new(),
            source: Source::parse("me/notes", None).unwrap(),
            commit: "a".repeat(40),
            installed_ms: 0,
            asks: Vec::new(),
            checkout: "/x".into(),
            shared: Vec::new(),
        };
        let want = |source: &str, pinned: Option<&str>| Want {
            name: "notes".into(),
            source: source.into(),
            pinned: pinned.map(str::to_owned),
        };
        assert!(has(&record, &want("me/notes", None)));
        assert!(has(&record, &want("me/notes", Some("aaaa"))));
        assert!(has(&record, &want(INDEX, Some("aaaa"))));
        assert!(!has(&record, &want("me/notes", Some("bbbb"))));
        assert!(!has(&record, &want("you/notes", None)));
    }

    #[test]
    fn only_a_confirmed_entry_of_the_same_commit_and_asks_covers_one() {
        let tracked = Tracked {
            want: Want {
                name: "notes".into(),
                source: "me/notes".into(),
                pinned: None,
            },
            phase: Phase::Reading,
            commit: "c1".into(),
            asks: vec!["Runs `./notes` as you".into()],
            confirmed_here: false,
        };
        let entry = |confirmed: bool, commit: &str, asks: &[&str]| FleetInstall {
            id: 1,
            plugin: "notes".into(),
            source: "me/notes".into(),
            commit: commit.into(),
            asks: asks.iter().map(|ask| (*ask).to_owned()).collect(),
            confirmed,
            workers: Vec::new(),
        };
        let fleet = |entry: FleetInstall| FleetInstalls {
            version: 1,
            entries: vec![entry],
        };
        let asks = ["Runs `./notes` as you"];
        assert!(covered(Some(&fleet(entry(true, "c1", &asks))), &tracked));
        assert!(!covered(Some(&fleet(entry(false, "c1", &asks))), &tracked));
        assert!(!covered(Some(&fleet(entry(true, "c2", &asks))), &tracked));
        assert!(!covered(
            Some(&fleet(entry(
                true,
                "c1",
                &["Runs `./notes` as you", "Serves: x"]
            ))),
            &tracked
        ));
        assert!(!covered(None, &tracked));
    }
}
