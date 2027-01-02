//! The coordinator's shared layer on a joined worker: `shared_settings` from
//! its link, resolved for this worker (its name there, OS, and own tags),
//! written whole to `shared.toml` beside its config, which the config
//! reload then applies. Kept while the coordinator is down and across
//! restarts; `coordinator leave` removes it. config.toml is never written.
//! A setting this worker can't take (a plugin or harness not installed here)
//! is left out and logged; the rest applies; every load of the config checks
//! it again (`vendetta_base::config::layered`). Every confirmed key waits for
//! the owner, the last confirmed values in their place (`shared_confirmed`). A
//! layer whose write failed is retried until it is written or the next arrives.

use super::shared_confirmed::{self, Held, ReadState};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use vendetta_base::settings::{placement::Rule, shared::Entry};
use vendetta_protocol::rpc::owner::SharedSettings;

/// What the coordinator last told, while it is not applied, and when it was
/// last tried.
type Told = (String, Vec<Entry>, Vec<Rule>);

vendetta_instance::instance_local! {
    static PENDING: Mutex<Option<(Told, Instant)>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    /// Held while the layer and the launch settings that wait change together.
    static WRITING: Mutex<()> = Mutex::new(());
}

/// The first lines of `shared.toml`.
pub(crate) const HEADER: &str = "# Generated from the coordinator's [[shared]] and [[placement]]; edits are overwritten.\n\
# Set a value in config.toml to override it on this worker.\n\n";

/// The coordinator's `shared_settings`, applied to this worker.
pub(crate) fn told(name: &str, entries: &[Entry], placement: &[Rule]) {
    let told = (name.to_owned(), entries.to_vec(), placement.to_vec());
    let failed = !apply(&told);
    *PENDING.lock().unwrap() = failed.then(|| (told, Instant::now()));
    // A rule may move a plugin: the coordinator is asked now.
    super::leases::soon();
    // Its card shows at once what waits now.
    vendetta_people::secrets::worker().check_owner_agents();
}

/// Retries a layer that failed to apply, at most every `SHARED_RETRY`; called
/// from the link's loop.
pub(crate) fn retry() {
    let every = vendetta_protocol::timer("SHARED_RETRY", Duration::from_secs(30));
    let mut pending = PENDING.lock().unwrap();
    let Some((told, tried)) = pending.as_mut() else {
        return;
    };
    if tried.elapsed() < every {
        return;
    }
    if apply(told) {
        *pending = None;
    } else {
        *tried = Instant::now();
    }
}

fn config() -> PathBuf {
    vendetta_base::config::running()
        .map(Path::to_owned)
        .unwrap_or_else(vendetta_base::config::default_path)
}

/// Writes `told`; whether it is done with: written, or refused as it will
/// be on every try. Only a failed write is tried again.
fn apply((name, entries, placement): &Told) -> bool {
    let _writing = WRITING.lock().unwrap();
    let config = config();
    let (mut held, state) = Held::read_with_state();
    let registry = vendetta_protocol_rt::shared_keys::worker_registry();
    let pruned = shared_confirmed::retain_confirmed(&mut held.confirmed, &registry);
    let os = std::env::consts::OS;
    let (text, confirmed_told) = match text(&config, name, os, entries, placement, &held.confirmed)
    {
        Ok(text) => text,
        Err(error) => {
            eprintln!("Coordinator: shared settings not applied: {error:#}");
            return true;
        }
    };
    // Lost only when the record could not be read, or is missing while
    // confirmed settings were already in force beside the config.
    let lost = held.lost
        || match state {
            ReadState::Unreadable => true,
            ReadState::Missing => in_force(&config),
            ReadState::Ok => false,
        };
    match put(&config, &text) {
        Ok(true) => {
            eprintln!("Coordinator: shared settings updated");
            crate::worker::config_reload::written();
        }
        Ok(false) => {}
        Err(error) => {
            eprintln!("Coordinator: shared settings not written, tried again: {error:#}");
            return false;
        }
    }
    let lost = lost && !confirmed_told.is_empty();
    if !pruned && held.told == confirmed_told && held.lost == lost {
        return true;
    }
    (held.told, held.lost) = (confirmed_told, lost);
    if let Err(error) = held.write() {
        eprintln!("Coordinator: confirmed shared settings not kept, tried again: {error:#}");
        return false;
    }
    if held.waiting().is_some() {
        eprintln!(
            "Coordinator: changed confirmed shared settings wait for the owner: {}",
            held.names()
        );
    }
    true
}

/// Whether the layer beside `config` holds confirmed shared settings.
fn in_force(config: &Path) -> bool {
    let registry = vendetta_protocol_rt::shared_keys::worker_registry();
    std::fs::read_to_string(vendetta_protocol::config::shared_path(config))
        .ok()
        .and_then(|text| text.parse().ok())
        .is_some_and(|mut layer| !shared_confirmed::split(&mut layer, &registry).is_empty())
}

/// The confirmed shared settings that wait for the owner; `None` when none do.
pub(crate) fn confirmed_waiting() -> Option<SharedSettings> {
    Held::read().waiting()
}

/// The owner confirms the shared settings `hash` names, which must be those
/// that wait now: they join the layer.
pub(crate) fn confirm_shared(hash: &str) -> Result<()> {
    let _writing = WRITING.lock().unwrap();
    let mut held = Held::read();
    anyhow::ensure!(
        held.waiting().is_some_and(|waiting| waiting.hash == hash),
        "The confirmed shared settings changed since they were shown: look again and confirm those"
    );
    held.confirmed = held.told.clone();
    held.lost = false;
    let config = config();
    let path = vendetta_protocol::config::shared_path(&config);
    let mut layer: toml::Table = match std::fs::read_to_string(&path) {
        Ok(text) => text
            .parse()
            .with_context(|| format!("Read {}", path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
    };
    let placement = layer.remove("placement");
    let registry = vendetta_protocol_rt::shared_keys::worker_registry();
    shared_confirmed::split(&mut layer, &registry);
    // The layer first: confirmed and not written would apply to nothing.
    put(
        &config,
        &compose(&measure(&config), layer, &held.confirmed, placement)?,
    )?;
    held.write()?;
    crate::worker::config_reload::written();
    Ok(())
}

/// This worker's own config as a table; empty while it has none, or one that
/// doesn't read.
fn own(config: &Path) -> toml::Table {
    std::fs::read_to_string(config)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .unwrap_or_default()
}

/// Its own config as it loads alone: one that doesn't is no measure.
fn measure(config: &Path) -> toml::Table {
    let own = own(config);
    match vendetta_base::config::loads(&own, &toml::Table::new()) {
        Ok(_) => own,
        Err(_) => toml::Table::new(),
    }
}

/// `layer` as far as the config `own` loads with it, every other setting left
/// out and logged.
fn fit(own: &toml::Table, layer: toml::Table) -> toml::Table {
    let (kept, ignored) = vendetta_base::config::fitting(own, layer);
    for reason in ignored {
        eprintln!("Coordinator: a shared setting ignored: {reason}");
    }
    kept
}

/// The `shared.toml` text of `layer`, which names no unconfirmed settings,
/// with the `confirmed` ones and the coordinator's `placement`.
fn compose(
    own: &toml::Table,
    mut layer: toml::Table,
    confirmed: &toml::Table,
    placement: Option<toml::Value>,
) -> Result<String> {
    if !confirmed.is_empty() {
        shared_confirmed::join(&mut layer, confirmed);
        layer = fit(own, layer);
    }
    if let Some(placement) = placement {
        layer.insert("placement".into(), placement);
    }
    Ok(format!("{HEADER}{}", toml::to_string(&layer)?))
}

/// The `shared.toml` text `entries` and `placement` give the worker whose
/// config is at `config`, and the confirmed settings they tell it: each
/// setting its config loads with, every other left out and logged, so one it
/// can't take never stops the rest; of confirmed settings, the `confirmed`.
/// Refused only for rules of the wrong shape.
pub(crate) fn text(
    config: &Path,
    name: &str,
    os: &str,
    entries: &[Entry],
    placement: &[Rule],
    confirmed: &toml::Table,
) -> Result<(String, toml::Table)> {
    let tags: Vec<String> = own(config)
        .get("worker")
        .and_then(|worker| worker.get("tags"))
        .and_then(|tags| tags.clone().try_into().ok())
        .unwrap_or_default();
    let own = measure(config);
    let layer = vendetta_base::settings::shared::resolve(entries, name, os, &tags);
    let registry = vendetta_protocol_rt::shared_keys::worker_registry();
    let (mut kept, ignored) = registry.keep_shareable(&layer);
    for reason in ignored {
        eprintln!("Coordinator: a shared setting ignored: {reason}");
    }
    let confirmed_told = shared_confirmed::split(&mut kept, &registry);
    let kept = fit(&own, kept);
    let confirmed_told = fit(&own, confirmed_told);
    // The rules by shape alone: a harness unknown here never matches.
    vendetta_base::settings::placement::shape(placement)?;
    let placement = (!placement.is_empty())
        .then(|| toml::Value::try_from(placement))
        .transpose()?;
    Ok((compose(&own, kept, confirmed, placement)?, confirmed_told))
}

/// Writes the shared layer beside `config` when it changed; whether it did.
#[cfg(test)]
pub(crate) fn write(
    config: &Path,
    name: &str,
    entries: &[Entry],
    placement: &[Rule],
) -> Result<bool> {
    let os = std::env::consts::OS;
    let (text, _) = text(config, name, os, entries, placement, &toml::Table::new())?;
    put(config, &text)
}

/// `text` as the shared layer beside `config`, when it differs; whether it did.
fn put(config: &Path, text: &str) -> Result<bool> {
    let path = vendetta_protocol::config::shared_path(config);
    if std::fs::read_to_string(&path).is_ok_and(|now| now == text) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staged = path.with_file_name(format!(".shared.toml.{}", std::process::id()));
    let written = stage(&staged, text).and_then(|()| {
        std::fs::rename(&staged, &path).with_context(|| format!("Write {}", path.display()))
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    written.map(|()| true)
}

/// `text` in `staged`, the owner's alone and on disk before it replaces the
/// layer.
fn stage(staged: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let private = std::fs::Permissions::from_mode(0o600);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(staged)
        .and_then(|file| file.set_permissions(private).map(|()| file))
        .with_context(|| format!("Write {}", staged.display()))?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .with_context(|| format!("Write {}", staged.display()))
}

/// Copies every shared setting currently in force (`shared.toml`, excluding
/// `[[placement]]` and any unconfirmed settings which are never in `shared.toml`)
/// into `raw` (`config.toml`), preserving comments and leaving every value `raw`
/// already sets untouched.
pub(crate) fn copy_into_config(raw: &str, config: &Path) -> Result<String> {
    let path = vendetta_protocol::config::shared_path(config);
    let shared_text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(raw.to_owned()),
        Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
    };
    let mut shared: toml::Table = shared_text
        .parse()
        .with_context(|| format!("Parse {}", path.display()))?;
    for key in vendetta_protocol::config::ENFORCED {
        shared.remove(*key);
    }
    let mut shared = vendetta_protocol_rt::config::shareable(shared);
    let own: toml::Table =
        vendetta_base::config::table(raw).with_context(|| format!("Parse {}", config.display()))?;
    // A plugin table only the shared layer gave without `enabled` stayed off
    // while joined: keep it off once copied into config.toml.
    if let Some(plugins) = shared
        .get_mut("plugins")
        .and_then(toml::Value::as_table_mut)
    {
        let own_plugins = own.get("plugins").and_then(toml::Value::as_table);
        for (name, table) in plugins.iter_mut() {
            if name.starts_with("harness-") || own_plugins.is_some_and(|own| own.contains_key(name))
            {
                continue;
            }
            if let Some(table) = table.as_table_mut() {
                table
                    .entry("enabled")
                    .or_insert(toml::Value::Boolean(false));
            }
        }
    }
    let mut found = Vec::new();
    vendetta_protocol::shared_keys::leaves(&shared, &mut Vec::new(), &mut found);
    found.sort_by(|(a, _), (b, _)| a.cmp(b));
    let mut out = raw.to_owned();
    for (parts, value) in found {
        if own_sets(&own, &parts) {
            continue;
        }
        out = crate::worker::config_edit::set_text(&out, &parts, value)?;
    }
    Ok(out)
}

/// Whether `own` already sets `path` (or a non-table value at any of its ancestors).
fn own_sets(own: &toml::Table, path: &[String]) -> bool {
    let Some((last, parents)) = path.split_last() else {
        return false;
    };
    let mut at = own;
    for part in parents {
        match at.get(part) {
            Some(toml::Value::Table(inner)) => at = inner,
            Some(_) => return true,
            None => return false,
        }
    }
    at.contains_key(last)
}

/// Leaving the coordinator: its layer goes, and what was confirmed of it.
pub(crate) fn forget(config: &Path) -> Result<()> {
    shared_confirmed::forget()?;
    let path = vendetta_protocol::config::shared_path(config);
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("Remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(text: &str) -> Vec<Entry> {
        text.parse::<toml::Table>().unwrap()["shared"]
            .clone()
            .try_into()
            .unwrap()
    }

    #[test]
    fn the_layer_is_written_whole_for_this_worker_and_read_under_its_config() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'https://c.example'\n[worker]\ntags = ['gpu']\n\
             [auto_delete]\nafter = '1d'\n[[placement]]\ndeny = '*'\n",
        )
        .unwrap();
        let shared = entries(
            "[[shared]]\nsettings.auto_delete.after = '3d'\nsettings.auto_delete.enabled = true\n\
             [[shared]]\non = { tag = 'gpu' }\nsettings.icons = 'nerd'\n\
             [[shared]]\non = { worker = 'other' }\nsettings.icons = 'text'\n\
             [[shared]]\nsettings.launch.window = ['ignored']\n",
        );
        assert!(write(&config, "box", &shared, &[]).unwrap());
        assert!(!write(&config, "box", &shared, &[]).unwrap());
        let path = vendetta_protocol::config::shared_path(&config);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.starts_with(HEADER));
        assert!(!written.contains("ignored"));
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        // Its own wins; the shared layer fills the rest; its own rules go.
        assert_eq!(loaded.auto_delete.after, "1d");
        assert!(loaded.auto_delete.enabled);
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        assert!(loaded.placement.is_empty());
        // A removed key leaves the file; rules come with it.
        let rules: Vec<Rule> = toml::from_str::<toml::Table>("[[r]]\ndeny = '*'\n").unwrap()["r"]
            .clone()
            .try_into()
            .unwrap();
        assert!(write(&config, "box", &shared[1..2], &rules).unwrap());
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        assert!(!loaded.auto_delete.enabled);
        assert_eq!(loaded.placement.len(), 1);
        forget(&config).unwrap();
        assert!(!path.exists());
        forget(&config).unwrap();
    }

    /// A harness's launch settings under this worker's own: its `args` replace
    /// the shared list whole, its `env` wins by variable, `on` selects, and
    /// its `command` is never shared.
    #[test]
    fn launch_settings_lie_under_the_workers_own() {
        let temp = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("launch-layer");
        instance.set_var("XDG_STATE_HOME", temp.path().join("state"));
        instance.run(|| launch_layer(temp.path()));
    }

    fn launch_layer(folder: &Path) {
        let config = folder.join("config.toml");
        let joined = "[coordinator]\nurl = 'https://c.example'\n[worker]\ntags = ['gpu']\n";
        std::fs::write(&config, joined).unwrap();
        let shared = entries(
            "[[shared]]\nsettings.harnesses.claude.args = ['--dangerously-skip-permissions']\n\
             settings.harnesses.claude.env = { A = 'shared', B = 'shared' }\n\
             settings.harnesses.claude.command = ['elsewhere']\n\
             [[shared]]\non = { tag = 'gpu' }\nsettings.harnesses.codex.args = ['--gpu']\n\
             [[shared]]\non = { worker = 'other' }\nsettings.harnesses.claude.args = ['--other']\n",
        );
        vendetta_base::config::set_running(Some(config.clone()));
        told("box", &shared, &[]);
        confirm_shared(&confirmed_waiting().unwrap().hash).unwrap();
        assert!(confirmed_waiting().is_none());
        let show = |key: &str| crate::worker::config_show::lines(&config, Some(key)).unwrap();
        let harness = |name: &str| {
            let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
            loaded.harnesses.harnesses.get(name).cloned().unwrap()
        };
        assert_eq!(harness("claude").args, ["--dangerously-skip-permissions"]);
        assert_eq!(harness("claude").environment, ["A=shared", "B=shared"]);
        assert_eq!(harness("claude").command, Some(vec!["elsewhere".into()]));
        assert_eq!(harness("codex").args, ["--gpu"]);
        assert_eq!(
            show("harnesses.claude.args"),
            ["harnesses.claude.args = [\"--dangerously-skip-permissions\"]  # coordinator"]
        );
        std::fs::write(
            &config,
            format!(
                "{joined}[harnesses.claude]\nargs = ['--own']\nenv = {{ B = 'own', C = 'own' }}\n"
            ),
        )
        .unwrap();
        assert_eq!(harness("claude").args, ["--own"]);
        assert_eq!(
            harness("claude").environment,
            ["A=shared", "B=own", "C=own"]
        );
        assert_eq!(
            show("harnesses.claude.env"),
            [
                "harnesses.claude.env.A = \"shared\"  # coordinator",
                "harnesses.claude.env.B = \"own\"  # this worker",
                "harnesses.claude.env.C = \"own\"  # this worker",
            ]
        );
        // Its own empty list drops the shared arguments.
        std::fs::write(&config, format!("{joined}[harnesses.claude]\nargs = []\n")).unwrap();
        assert!(harness("claude").args.is_empty());
        // A sandbox's worker and a person's have joined none: the layer beside
        // their config gives them nothing (their launches: `world::shared_confirmed`).
        std::fs::write(&config, "[harnesses.claude]\nmodels = ['opus']\n").unwrap();
        assert!(harness("claude").args.is_empty());
        assert!(harness("claude").environment.is_empty());
        vendetta_base::config::set_running(None);
    }

    /// Changed launch settings wait for the owner, the last confirmed ones in
    /// force meanwhile, a removal's too; the rest of the layer applies at once.
    #[test]
    fn changed_launch_settings_wait_for_the_owner() {
        let temp = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("launch-waits");
        instance.set_var("XDG_STATE_HOME", temp.path().join("state"));
        instance.run(|| launch_waits(temp.path()));
    }

    fn launch_waits(folder: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let config = folder.join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        vendetta_base::config::set_running(Some(config.clone()));
        let tell = |icons: &str, launch: &str| {
            let text = format!("[[shared]]\nsettings.icons = '{icons}'\n{launch}\n");
            told(
                "box",
                &entries(&text),
                &rules("[[placement]]\ndeny = 'omp'\n"),
            );
        };
        let taken = || {
            let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
            assert_eq!(loaded.placement.len(), 1);
            let claude = loaded.harnesses.harnesses.get("claude").cloned();
            (
                loaded.icons,
                claude.map(|claude| (claude.args, claude.environment)),
            )
        };
        let rows = || -> Vec<String> {
            let changes = confirmed_waiting().unwrap().changes.into_iter();
            changes
                .map(|c| format!("{}: {}", c.title, c.detail))
                .collect()
        };
        use vendetta_protocol::Icons;
        let one = "settings.harnesses.claude = { args = ['--one'], env = { A = '1', B = '2' } }";
        tell("nerd", one);
        assert_eq!(taken(), (Icons::Nerd, None));
        assert_eq!(
            rows(),
            [
                "harnesses.claude.args (new): \"[\\\"--one\\\"]\"",
                "harnesses.claude.env.A (new): \"1\"",
                "harnesses.claude.env.B (new): \"2\"",
            ]
        );
        let first = confirmed_waiting().unwrap().hash;
        assert!(confirm_shared("another").is_err());
        confirm_shared(&first).unwrap();
        let confirmed = Some((vec!["--one".into()], vec!["A=1".into(), "B=2".into()]));
        assert_eq!(taken(), (Icons::Nerd, confirmed.clone()));
        // Told the same again, as at every start: nothing waits.
        tell("nerd", one);
        assert!(confirmed_waiting().is_none());
        // Another value waits with the old one in force; what was shown
        // before confirms nothing now.
        let two = "settings.harnesses.claude = { args = ['--one', '--two'], env = { A = '3' } }";
        tell("text", two);
        assert_eq!(taken(), (Icons::Text, confirmed.clone()));
        assert_eq!(
            rows(),
            [
                "harnesses.claude.args (now): \"[\\\"--one\\\"]\"",
                "harnesses.claude.args (new): \"[\\\"--one\\\", \\\"--two\\\"]\"",
                "harnesses.claude.env.A (now): \"1\"",
                "harnesses.claude.env.A (new): \"3\"",
                "harnesses.claude.env.B (removed): \"2\"",
            ]
        );
        assert!(confirm_shared(&first).is_err());
        // Taken back before the owner looked: nothing waits any more.
        tell("text", one);
        assert!(confirmed_waiting().is_none());
        // Removed: it waits too, here for the card.
        tell("text", "");
        assert_eq!(taken(), (Icons::Text, confirmed));
        use vendetta_secrets::OwnerAgents;
        let card = crate::control::delegated::Card;
        let lines = card.waiting().unwrap();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(crate::control::delegated::worded(&lines));
        assert!(card.confirm("another").is_err());
        card.confirm(&vendetta_protocol::secrets::changes_hash(&lines))
            .unwrap();
        assert!(card.waiting().unwrap().is_empty());
        assert_eq!(taken(), (Icons::Text, None));
        // The owner's files alone; left, what was confirmed is forgotten.
        tell("text", one);
        confirm_shared(&confirmed_waiting().unwrap().hash).unwrap();
        let layer = vendetta_protocol::config::shared_path(&config);
        let state = vendetta_protocol_rt::state_directory().join("shared-confirmed.json");
        for path in [&layer, &state] {
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", path.display());
        }
        // What was confirmed can't be read: none in force, and the card says why.
        for broken in [Some("{"), None] {
            match broken {
                Some(text) => std::fs::write(&state, text).unwrap(),
                None => std::fs::remove_file(&state).unwrap(),
            }
            tell("text", one);
            assert_eq!(taken(), (Icons::Text, None));
            assert!(rows()[0].contains("can no longer be read"), "{:?}", rows());
            tell("text", one);
            assert!(rows()[0].contains("can no longer be read"), "{:?}", rows());
            assert!(crate::control::delegated::worded(&card.waiting().unwrap()));
            confirm_shared(&confirmed_waiting().unwrap().hash).unwrap();
            assert!(confirmed_waiting().is_none());
        }
        forget(&config).unwrap();
        assert!(!layer.exists() && !state.exists());
        tell("text", one);
        assert!(confirmed_waiting().is_some());
        vendetta_base::config::set_running(None);
    }

    fn rules(text: &str) -> Vec<Rule> {
        text.parse::<toml::Table>().unwrap()["placement"]
            .clone()
            .try_into()
            .unwrap()
    }

    /// A rule naming a harness unknown here still applies, with the rest of
    /// the layer; it never matches here.
    #[test]
    fn a_harness_unknown_here_never_blocks_the_layer() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        let shared = entries("[[shared]]\nsettings.icons = 'nerd'\n");
        let placement =
            rules("[[placement]]\ndeny = 'not-installed-here'\n[[placement]]\ndeny = 'omp'\n");
        assert!(write(&config, "box", &shared, &placement).unwrap());
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        assert_eq!(loaded.placement.len(), 2);
        // A malformed rule still refuses the layer, once: it is never retried.
        let malformed = rules("[[placement]]\nreason = 'x'\n");
        assert!(
            text(
                &config,
                "box",
                "linux",
                &shared,
                &malformed,
                &toml::Table::new()
            )
            .is_err()
        );
        vendetta_base::config::set_running(Some(config));
        told("box", &shared, &malformed);
        assert!(PENDING.lock().unwrap().is_none());
        vendetta_base::config::set_running(None);
    }

    /// A setting this worker can't take is left out alone: a plugin not
    /// installed here, a default harness it doesn't run. The rest applies,
    /// and one installed here is taken.
    #[test]
    fn a_setting_unknown_here_is_left_out_alone_and_a_plugin_waits_to_install() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        let shared = entries(
            "[[shared]]\nsettings.icons = 'nerd'\n\
             settings.plugins.not-installed-here.enabled = true\n\
             settings.harnesses.default = 'not-installed-here'\n",
        );
        assert!(write(&config, "box", &shared, &[]).unwrap());
        let written =
            std::fs::read_to_string(vendetta_protocol::config::shared_path(&config)).unwrap();
        // A plugin turned on and not installed here waits to be installed; a
        // default harness this worker lacks is left out.
        assert!(
            written.contains("[plugins.not-installed-here]\nenabled = true"),
            "{written}"
        );
        assert!(!written.contains("default"), "{written}");
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        // The worker's own table makes the plugin one it can take.
        let installed = temp.path().join("plugin");
        std::fs::write(&installed, "").unwrap();
        std::fs::write(
            &config,
            format!(
                "[coordinator]\nurl = 'https://c.example'\n\
                 [plugins.not-installed-here]\ncommand = [{:?}]\nenabled = false\n",
                installed.display().to_string()
            ),
        )
        .unwrap();
        write(&config, "box", &shared, &[]).unwrap();
        let written =
            std::fs::read_to_string(vendetta_protocol::config::shared_path(&config)).unwrap();
        assert!(
            written.contains("[plugins.not-installed-here]"),
            "{written}"
        );
        assert!(!written.contains("default"), "{written}");
    }

    /// The layer was checked against the config as it was when written: an
    /// edit of the config afterwards that a shared setting no longer loads
    /// with leaves that setting out on every read, and the rest still applies.
    #[test]
    fn a_shared_setting_the_config_no_longer_takes_is_left_out_when_read() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        let installed = temp.path().join("plugin");
        std::fs::write(&installed, "").unwrap();
        std::fs::write(
            &config,
            format!(
                "[coordinator]\nurl = 'https://c.example'\n\
                 [plugins.harness-mine]\ncommand = [{:?}]\nharness = true\n",
                installed.display().to_string()
            ),
        )
        .unwrap();
        let shared =
            entries("[[shared]]\nsettings.icons = 'nerd'\nsettings.harnesses.default = 'mine'\n");
        assert!(write(&config, "box", &shared, &[]).unwrap());
        let written =
            std::fs::read_to_string(vendetta_protocol::config::shared_path(&config)).unwrap();
        assert!(written.contains("default = \"mine\""), "{written}");
        // The owner removes the harness; the layer stays as written.
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        let loaded = vendetta_base::config::Config::load(Some(config.clone())).unwrap();
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        assert!(loaded.harnesses.default.is_none());
        let reloaded = crate::worker::config_reload::Loaded::read(&config).unwrap();
        assert_eq!(reloaded.config.icons, vendetta_protocol::Icons::Nerd);
        // A config broken on its own is no measure of the layer: its own
        // error comes back, and no shared setting is tried or blamed.
        std::fs::write(
            &config,
            "[coordinator]\nurl = 'https://c.example'\nicons = 5\n",
        )
        .unwrap();
        let Err(error) = vendetta_base::config::Config::load(Some(config.clone())) else {
            panic!("a broken config loaded");
        };
        let error = format!("{error:#}");
        assert!(error.contains("config.toml"), "{error}");
        // Its line, as the owner's file reads: the third.
        assert!(error.contains("line 3"), "{error}");
        assert!(!error.contains("shared"), "{error}");
    }

    /// A plugin's own keys reach this worker as it declares them: a shipped
    /// plugin's marked ones, an installed one's manifest `shared`; the rest of
    /// its table, and the never-list, stay each worker's.
    #[test]
    fn a_plugins_declared_keys_are_kept() {
        let temp = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("plugin-keys");
        instance.set_var("XDG_DATA_HOME", temp.path().join("data"));
        instance.run(|| {
            let folder = vendetta_protocol_rt::data_directory().join("plugins/notes");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("install.json"),
                r#"{"name": "notes", "shared": ["theme"]}"#,
            )
            .unwrap();
            let program = temp.path().join("notes");
            std::fs::write(&program, "").unwrap();
            let config = temp.path().join("config.toml");
            std::fs::write(
                &config,
                format!(
                    "[coordinator]\nurl = 'https://c.example'\n\
                     [plugins.notes]\ncommand = [{:?}]\nenabled = false\n",
                    program.display().to_string()
                ),
            )
            .unwrap();
            let shared = entries(
                "[[shared]]\nsettings.plugins.notes.theme = 'dark'\n\
                 settings.plugins.notes.width = 3\n\
                 settings.plugins.notes.enabled = true\n\
                 settings.plugins.terminal-tmux.tab_labels = true\n\
                 settings.plugins.terminal-tmux.socket = '/tmp/s'\n",
            );
            assert!(write(&config, "box", &shared, &[]).unwrap());
            let written =
                std::fs::read_to_string(vendetta_protocol::config::shared_path(&config)).unwrap();
            let layer: toml::Table = written.parse().unwrap();
            assert_eq!(layer["plugins"]["notes"]["theme"].as_str(), Some("dark"));
            assert_eq!(layer["plugins"]["notes"]["enabled"].as_bool(), Some(true));
            assert!(
                layer["plugins"]["notes"].get("width").is_none(),
                "{written}"
            );
            assert_eq!(
                layer["plugins"]["terminal-tmux"]["tab_labels"].as_bool(),
                Some(true)
            );
            assert!(!written.contains("socket"), "{written}");
            // Its own command and switch win; the declared key applies.
            let layers = vendetta_base::settings::shared::Layers::read(&config).unwrap();
            let effective = layers.effective();
            assert_eq!(
                effective["plugins"]["notes"]["theme"].as_str(),
                Some("dark")
            );
            assert_eq!(
                effective["plugins"]["notes"]["enabled"].as_bool(),
                Some(false)
            );
            assert_eq!(
                layers.source(&["plugins", "notes", "theme"]),
                vendetta_base::settings::shared::Source::Coordinator
            );
            let shown = crate::worker::config_show::lines(&config, Some("plugins.notes")).unwrap();
            assert!(
                shown.contains(&"plugins.notes.theme = \"dark\"  # coordinator".to_owned()),
                "{shown:?}"
            );
            // Uninstalled, a stale AtOnce key is still Confirmed (not dropped
            // from shared.toml once written, though unconfirmed ones wait).
            std::fs::remove_file(folder.join("install.json")).unwrap();
            assert_eq!(
                vendetta_protocol_rt::shared_keys::sharing(&["plugins", "notes", "theme"]),
                vendetta_protocol::shared_keys::Sharing::Confirmed
            );
        });
    }

    /// A layer that fails to apply is kept and applied by a later retry; the
    /// staged file never stays behind.
    #[test]
    fn a_failed_layer_is_retried() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("conf");
        std::fs::create_dir_all(&folder).unwrap();
        let config = folder.join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        vendetta_base::config::set_running(Some(config.clone()));
        // shared.toml can't be replaced while a folder holds its name.
        let path = vendetta_protocol::config::shared_path(&config);
        std::fs::create_dir_all(path.join("blocked")).unwrap();
        told(
            "box",
            &entries("[[shared]]\nsettings.icons = 'nerd'\n"),
            &[],
        );
        assert!(PENDING.lock().unwrap().is_some());
        let names = || {
            std::fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect::<Vec<_>>()
        };
        assert!(
            names().iter().all(|name| !name.starts_with(".shared")),
            "{:?}",
            names()
        );
        std::fs::remove_dir_all(&path).unwrap();
        PENDING.lock().unwrap().as_mut().unwrap().1 = Instant::now() - Duration::from_secs(3600);
        retry();
        assert!(PENDING.lock().unwrap().is_none());
        let loaded = vendetta_base::config::Config::load(Some(config)).unwrap();
        assert_eq!(loaded.icons, vendetta_protocol::Icons::Nerd);
        vendetta_base::config::set_running(None);
    }

    /// `split` runs before `fit`: an unconfirmed `workflows.*.path` never
    /// drops a valid `AtOnce` `workflows.*.source` from the same workflow.
    #[test]
    fn unconfirmed_workflow_path_does_not_drop_at_once_source() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("config.toml");
        std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
        let shared = entries(
            "[[shared]]\nsettings.workflows.team.source = 'https://example.com/wf'\n\
             [[shared]]\nsettings.workflows.team.path = '/srv/wf'\n",
        );
        let (written, confirmed_told) = text(
            &config,
            "box",
            std::env::consts::OS,
            &shared,
            &[],
            &toml::Table::new(),
        )
        .unwrap();
        let layer: toml::Table = written.parse().unwrap();
        assert_eq!(
            layer["workflows"]["team"]["source"].as_str(),
            Some("https://example.com/wf")
        );
        assert!(layer["workflows"]["team"].get("path").is_none());
        assert_eq!(
            confirmed_told["workflows"]["team"]["path"].as_str(),
            Some("/srv/wf")
        );
    }

    /// Moving a plugin key between Confirmed and AtOnce (installing or
    /// uninstalling a plugin) neither overwrites new AtOnce values with stale
    /// confirmed ones nor raises a false `lost` warning.
    #[test]
    fn plugin_install_and_uninstall_transition_cleanly() {
        let temp = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("plugin-transition");
        instance.set_var("XDG_DATA_HOME", temp.path().join("data"));
        instance.set_var("XDG_STATE_HOME", temp.path().join("state"));
        instance.run(|| {
            let config = temp.path().join("config.toml");
            std::fs::write(&config, "[coordinator]\nurl = 'https://c.example'\n").unwrap();
            vendetta_base::config::set_running(Some(config.clone()));

            // 1. Plugin not installed yet: theme is Confirmed.
            told(
                "box",
                &entries("[[shared]]\nsettings.plugins.notes.theme = 'dark'\n"),
                &[],
            );
            let waiting = confirmed_waiting().unwrap();
            confirm_shared(&waiting.hash).unwrap();
            assert!(confirmed_waiting().is_none());

            // 2. Plugin installed declaring theme AtOnce, coordinator updates to 'light'.
            let folder = vendetta_protocol_rt::data_directory().join("plugins/notes");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("install.json"),
                r#"{"name": "notes", "shared": ["theme"]}"#,
            )
            .unwrap();
            told(
                "box",
                &entries("[[shared]]\nsettings.plugins.notes.theme = 'light'\n"),
                &[],
            );
            assert!(
                confirmed_waiting().is_none(),
                "installing plugin should not raise a removal card"
            );
            let written: toml::Table =
                std::fs::read_to_string(vendetta_protocol::config::shared_path(&config))
                    .unwrap()
                    .parse()
                    .unwrap();
            assert_eq!(written["plugins"]["notes"]["theme"].as_str(), Some("light"));

            // 3. Plugin uninstalled: theme becomes Confirmed again, without false `lost`.
            std::fs::remove_file(folder.join("install.json")).unwrap();
            told(
                "box",
                &entries("[[shared]]\nsettings.plugins.notes.theme = 'light'\n"),
                &[],
            );
            let waiting = confirmed_waiting().unwrap();
            assert!(
                !waiting
                    .changes
                    .iter()
                    .any(|row| row.title == "Confirmed before"),
                "valid empty Held must not trigger lost: {:?}",
                waiting.changes
            );
            vendetta_base::config::set_running(None);
        });
    }
}
