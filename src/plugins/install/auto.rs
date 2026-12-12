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

/// What the config turns on, as this worker stands with it.
#[derive(Default)]
struct Wanted {
    /// Those it lacks.
    wants: Vec<Want>,
    /// Those it has.
    installed: Vec<InstalledPlugin>,
    /// Those it has from another source than the config names, which it keeps.
    keeps: Vec<WantedPlugin>,
}

/// The plugins `effective` (the config, its layers merged) turns on that
/// this worker lacks, those it has, and those it keeps from elsewhere.
fn wanted(effective: &toml::Table) -> Wanted {
    let (mut wants, mut installed, mut keeps) = (Vec::new(), Vec::new(), Vec::new());
    let records = super::list();
    for record in &records {
        installed.push(InstalledPlugin {
            name: record.name.clone(),
            source: record.source.text.clone(),
            commit: record.commit.clone(),
        });
    }
    let Some(plugins) = effective.get("plugins").and_then(toml::Value::as_table) else {
        return Wanted {
            wants,
            installed,
            keeps,
        };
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
        // A program of the owner's own, not an install's, even where one
        // was installed before: never installed over.
        if super::owners_command(name, table) {
            continue;
        }
        match records.iter().find(|record| record.name == *name) {
            Some(record) if has(record, &want) => {}
            // Installed from elsewhere: it keeps its own copy.
            Some(record) if !same_source(record, &want) => keeps.push(WantedPlugin {
                name: want.name,
                source: want.source,
                commit: String::new(),
                asks: Vec::new(),
                state: InstallState::Keeps {
                    source: record.source.text.clone(),
                },
            }),
            Some(_) => wants.push(want),
            None => wants.push(want),
        }
    }
    Wanted {
        wants,
        installed,
        keeps,
    }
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
        // Each by its own binary, as the supervisor starts it: a group's
        // others may still be arriving.
        .filter(|(name, _)| {
            first_party::group_of(name).is_some()
                && vendetta_plugins::sibling(&format!("vendetta-{name}"))
                    .is_ok_and(|binary| binary.exists())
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
    commit && same_source(record, want)
}

/// Whether `record` came from the source `want` names.
fn same_source(record: &super::Record, want: &Want) -> bool {
    want.source == INDEX
        || Source::parse(&want.source, None).is_ok_and(|source| {
            source.url == record.source.url && source.subdir == record.source.subdir
        })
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
        let (groups, _added, checkout) = first_party::plan(std::slice::from_ref(&want.name))?;
        let commit = core_commit()?;
        // The same on every worker, whatever its version and groups: one
        // confirmation per plugin.
        let asks = vec!["Built from Vendetta's own checkout".to_owned()];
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
                // Vendetta's own: by plugin alone, built at this core's commit.
                && (entry.source == SHIPPED
                    || (entry.commit == tracked.commit && entry.asks == tracked.asks))
        })
    })
}

vendetta_instance::instance_local! {
    /// What [`tick`] last looked at: none before its first pass.
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
}

/// What a pass of [`reconcile`] reads, by modification time and listing:
/// the config files, Vendetta's folder (its plugins' binaries), and the
/// installs' folder.
#[derive(PartialEq)]
struct Seen {
    modified: Vec<Option<std::time::SystemTime>>,
    listed: Vec<Vec<std::ffi::OsString>>,
}

fn seen() -> Seen {
    let config = config_path();
    let modified = [
        config.clone(),
        vendetta_protocol::config::shared_path(&config),
    ]
    .iter()
    .map(|path| {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
    })
    .collect();
    let bin = vendetta_plugins::sibling("vendetta")
        .ok()
        .and_then(|vendetta| vendetta.parent().map(std::path::Path::to_path_buf));
    let listed = [bin, Some(vendetta_base::install::root())]
        .into_iter()
        .map(|dir| {
            let mut names: Vec<std::ffi::OsString> = dir
                .and_then(|dir| std::fs::read_dir(dir).ok())
                .into_iter()
                .flatten()
                .filter_map(|entry| Some(entry.ok()?.file_name()))
                .collect();
            names.sort();
            names
        })
        .collect();
    Seen { modified, listed }
}

/// The worker's periodic pass: [`reconcile`], unless nothing it reads
/// changed since the last (what else changes it calls `reconcile` itself).
pub fn tick() {
    let now = seen();
    let mut last = SEEN.lock().unwrap();
    if last.as_ref() == Some(&now) {
        return;
    }
    *last = Some(now);
    drop(last);
    reconcile();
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
    let Wanted {
        wants,
        installed,
        keeps,
    } = wanted(&effective);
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
        publish(&tracked, installed, keeps);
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
                    Ok(()) => {
                        TRACKED
                            .lock()
                            .unwrap()
                            .retain(|tracked| tracked.want != want);
                        // Its table written: the worker starts it now.
                        crate::worker::config_reload::written();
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

/// What this worker reports, from `tracked`; its version rises when it changed.
fn publish(tracked: &[Tracked], installed: Vec<InstalledPlugin>, keeps: Vec<WantedPlugin>) {
    let mut wanted: Vec<WantedPlugin> = tracked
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
    wanted.extend(keeps);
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
    reconcile_soon();
}

/// [`reconcile`], in a thread of its own: for a caller that must not wait on
/// the config's reading.
pub fn reconcile_soon() {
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
                .filter(|entry| entry.workers.iter().any(|worker| !worker.state.settled()))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// Leaving the coordinator: its copy goes, file and all.
pub fn forget() {
    let _ = std::fs::remove_file(fleet_path());
    *FLEET.lock().unwrap() = Some(None);
    reconcile();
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
        let Wanted { wants, .. } = wanted(&table(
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
        let Wanted { wants, .. } = wanted(&table("[plugins.harness-claude]\nenabled = true\n"));
        assert!(wants.is_empty(), "{wants:?}");
    }

    fn record(source: &str) -> super::super::Record {
        super::super::Record {
            name: "notes".into(),
            version: "1".into(),
            description: String::new(),
            source: Source::parse(source, None).unwrap(),
            commit: "a".repeat(40),
            installed_ms: 0,
            asks: Vec::new(),
            checkout: vendetta_base::install::root().join("notes/aaaaaaaaaaaa"),
            shared: Vec::new(),
        }
    }

    /// With `notes` installed from `source` here, `check` run.
    fn with_record(source: &str, check: impl FnOnce()) {
        let temp = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("auto-install");
        instance.set_var("XDG_DATA_HOME", temp.path());
        instance.run(|| {
            let record = record(source);
            let folder = vendetta_base::install::root().join("notes");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("install.json"),
                serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
            check();
        });
    }

    /// An owner's own program is never installed over, even where the
    /// plugin was installed before; one the install wrote updates.
    #[test]
    fn an_owners_own_command_is_never_installed_over() {
        with_record("me/notes", || {
            let pinned = format!(
                "[plugins.notes]\nenabled = true\nsource = 'me/notes'\ncommit = '{}'\n",
                "b".repeat(40)
            );
            let own = format!("{pinned}command = ['/home/me/dev/notes']\n");
            assert!(wanted(&table(&own)).wants.is_empty());
            let interpreted = format!("{pinned}command = ['python3', '/home/me/dev/notes.py']\n");
            assert!(wanted(&table(&interpreted)).wants.is_empty());
            let installed = format!(
                "{pinned}command = ['python3', '{}']\n",
                record("me/notes").checkout.join("notes.py").display()
            );
            assert_eq!(wanted(&table(&installed)).wants.len(), 1);
            assert_eq!(wanted(&table(&pinned)).wants.len(), 1);
            let root = vendetta_base::install::root();
            assert!(super::super::owners_command(
                "notes",
                &table(&format!("command = ['{}']", root.join("other/x").display()))
            ));
            assert!(!super::super::owners_command(
                "notes",
                &table("enabled = true")
            ));
        });
    }

    /// A worker that has the plugin from another source keeps its copy and
    /// says so, rather than failing to install over it.
    #[test]
    fn a_plugin_from_another_source_is_kept() {
        with_record("you/notes", || {
            let Wanted {
                wants,
                installed,
                keeps,
            } = wanted(&table(&format!(
                "[plugins.notes]\nenabled = true\nsource = 'me/notes'\ncommit = '{}'\n",
                "b".repeat(40)
            )));
            assert!(wants.is_empty(), "{wants:?}");
            assert_eq!(installed.len(), 1);
            assert_eq!(
                keeps,
                vec![WantedPlugin {
                    name: "notes".into(),
                    source: "me/notes".into(),
                    commit: String::new(),
                    asks: Vec::new(),
                    state: InstallState::Keeps {
                        source: record("you/notes").source.text,
                    },
                }]
            );
        });
    }

    #[test]
    fn a_record_counts_when_its_source_and_pinned_commit_match() {
        let record = record("me/notes");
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
        // Vendetta's own: one confirmation per plugin, whatever the worker's
        // core commit.
        let shipped = Tracked {
            want: Want {
                name: "telegram".into(),
                source: SHIPPED.into(),
                pinned: None,
            },
            commit: "c9".into(),
            ..tracked
        };
        let mut confirmed = entry(true, "c1", &asks);
        confirmed.plugin = "telegram".into();
        confirmed.source = SHIPPED.into();
        assert!(covered(Some(&fleet(confirmed.clone())), &shipped));
        confirmed.confirmed = false;
        assert!(!covered(Some(&fleet(confirmed)), &shipped));
    }
}
