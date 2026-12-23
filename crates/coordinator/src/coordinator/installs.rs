//! Plugins installed where they are enabled, for every worker (docs/coordinator.md,
//! "Fleet installs"): each worker reports the plugins it has and those its
//! config turns on and it lacks (`plugins_state`), and `installs.json` keeps,
//! per `(plugin, source, commit)`, what it asks for, whether the owner confirmed
//! it, and each target worker's state. The owner confirms one with `vendetta
//! plugin fleet confirm` (`plugin_install_confirm`, through their worker's
//! link); a confirmation covers every worker, now and later, and changed asks
//! get a new entry, which needs one again. A retry sets the entry's `retry`
//! to the store's new version, which has each worker that failed it read it
//! again. Every link hears the store whole at its welcome and whenever its
//! version rises.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use std::{path::PathBuf, sync::Mutex};
use vendetta_base::project_identity::split_login;
use vendetta_protocol::rpc::coordinator::{
    FleetInstall, FleetInstallWorker, FleetInstalls, InstallState, PluginsState,
};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u64,
    /// The next entry's id.
    next: u64,
    entries: Vec<FleetInstall>,
}

pub struct Installs {
    path: PathBuf,
    saved: Mutex<Saved>,
}

impl Installs {
    pub fn open(path: PathBuf) -> Result<Self> {
        let mut saved = vendetta_protocol_rt::load_json::<Saved>(&path, super::MAX_STATE)?;
        // Workers name a source without its login; an entry may be older.
        (saved.entries.iter_mut()).for_each(|entry| entry.source = split_login(&entry.source).0);
        Ok(Self {
            path,
            saved: Mutex::new(saved),
        })
    }

    pub fn version(&self) -> u64 {
        self.saved.lock().unwrap().version
    }

    /// The store as links hear it.
    pub fn whole(&self) -> FleetInstalls {
        let saved = self.saved.lock().unwrap();
        FleetInstalls {
            version: saved.version,
            entries: saved.entries.clone(),
        }
    }

    fn save(&self, saved: &mut Saved) {
        saved.version += 1;
        let written = serde_json::to_vec_pretty(&*saved)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| vendetta_protocol_rt::write_private(&self.path, &bytes));
        if let Err(error) = written {
            eprintln!("Coordinator: installs.json: {error:#}");
        }
    }

    /// Worker `id` (named `name`) reported `state`.
    pub fn report(&self, id: &str, name: &str, state: &PluginsState) {
        let mut saved = self.saved.lock().unwrap();
        let before = saved.entries.clone();
        apply(&mut saved, id, name, state);
        if saved.entries != before {
            self.save(&mut saved);
        }
    }

    /// The owner confirmed entry `id` for every worker: recorded once `pin`
    /// pinned what it installs ([`pin`]). Gives the entry as confirmed.
    pub fn confirm(
        &self,
        id: u64,
        pin: impl FnOnce(&FleetInstall) -> Result<()>,
    ) -> Result<FleetInstall> {
        let mut saved = self.saved.lock().unwrap();
        let entry = entry(&mut saved, id)?;
        ensure!(
            !entry.commit.is_empty(),
            "install_refused: no worker could read {}",
            entry.plugin
        );
        pin(entry)?;
        let confirmed = !entry.confirmed;
        entry.confirmed = true;
        let entry = entry.clone();
        if confirmed {
            self.save(&mut saved);
        }
        Ok(entry)
    }

    /// The owner asked each worker that failed entry `id` to read it again.
    pub fn retry(&self, id: u64) -> Result<FleetInstall> {
        let mut saved = self.saved.lock().unwrap();
        let version = saved.version;
        let entry = entry(&mut saved, id)?;
        ensure!(
            entry
                .workers
                .iter()
                .any(|worker| matches!(worker.state, InstallState::Failed { .. })),
            "install_refused: no worker failed {}",
            entry.plugin
        );
        // The version this save gives the store: higher than any retry
        // before, of this entry or one a worker failed before it.
        entry.retry = version + 1;
        let entry = entry.clone();
        self.save(&mut saved);
        Ok(entry)
    }

    /// Worker `id` was removed: it is no target any more.
    pub fn drop_worker(&self, id: &str) {
        let mut saved = self.saved.lock().unwrap();
        let before = saved.entries.clone();
        for entry in &mut saved.entries {
            entry.workers.retain(|worker| worker.id != id);
        }
        prune(&mut saved.entries);
        if saved.entries != before {
            self.save(&mut saved);
        }
    }
}

/// A plugin built with Vendetta, at each worker's own core commit.
const SHIPPED: &str = "shipped";

fn entry(saved: &mut Saved, id: u64) -> Result<&mut FleetInstall> {
    saved
        .entries
        .iter_mut()
        .find(|entry| entry.id == id)
        .with_context(|| {
            format!(
                "install_unknown: no fleet install {id}: `vendetta plugin fleet list` shows them"
            )
        })
}

/// What a confirmation of `entry` pins for every worker in the untargeted
/// `[[shared]]` of `coordinator.toml` at `path`: the plugin's `source` and
/// `commit`, so each worker, and any that joins later, installs exactly it.
/// Vendetta's own are built at each core's commit and pin nothing.
pub fn pin(path: &std::path::Path, entry: &FleetInstall) -> Result<()> {
    if entry.source == SHIPPED {
        return Ok(());
    }
    vendetta_base::install::config::edit(path, |text| {
        let after = pinned(text, &entry.plugin, &entry.source, &entry.commit)?;
        vendetta_base::settings::coordinator_file::Config::parse(&after)?;
        Ok(after)
    })
}

/// `text`, a `coordinator.toml`, with `settings.plugins.PLUGIN.source` and
/// `.commit` set in its untargeted `[[shared]]` (added when there is none),
/// every other line kept.
fn pinned(text: &str, plugin: &str, source: &str, commit: &str) -> Result<String> {
    use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};
    let mut doc: DocumentMut = text.parse().context("coordinator.toml does not parse")?;
    let shared = doc
        .entry("shared")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .context("shared is not a list of [[shared]] entries")?;
    let found = shared.iter().position(|entry| !entry.contains_key("on"));
    let at = match found {
        Some(at) => at,
        None => {
            shared.push(Table::new());
            shared.len() - 1
        }
    };
    let mut table: &mut dyn toml_edit::TableLike =
        shared.get_mut(at).context("No [[shared]] entry")?;
    for part in ["settings", "plugins", plugin] {
        if table.get(part).is_none() {
            let mut dotted = Table::new();
            dotted.set_dotted(true);
            table.insert(part, Item::Table(dotted));
        }
        table = table
            .get_mut(part)
            .and_then(Item::as_table_like_mut)
            .with_context(|| format!("{part} is not a table in the untargeted [[shared]]"))?;
    }
    table.insert("source", value(source));
    table.insert("commit", value(commit));
    Ok(doc.to_string())
}

/// `state` from worker `id` applied to `saved`'s entries.
fn apply(saved: &mut Saved, id: &str, name: &str, state: &PluginsState) {
    let has = |plugin: &str| state.installed.iter().any(|have| have.name == plugin);
    // Where it stood in each entry before.
    for entry in &mut saved.entries {
        let wanted = state.wanted.iter().find(|wanted| {
            wanted.name == entry.plugin
                && wanted.source == entry.source
                // Vendetta's own, built at each worker's core commit: one
                // entry per plugin.
                && (entry.source == SHIPPED
                    // One that could not read a commit stands in each of its plugin's.
                    || wanted.commit.is_empty()
                    || (wanted.commit == entry.commit && wanted.asks == entry.asks))
        });
        let was = entry.workers.iter().position(|worker| worker.id == id);
        let now = match (wanted, was) {
            (Some(wanted), _) => Some(wanted.state.clone()),
            (None, Some(_)) if has(&entry.plugin) => Some(InstallState::Installed),
            (None, _) => None,
        };
        match (now, was) {
            (Some(state), Some(at)) => {
                entry.workers[at].state = state;
                entry.workers[at].name = name.to_owned();
            }
            (Some(state), None) => entry.workers.push(FleetInstallWorker {
                id: id.to_owned(),
                name: name.to_owned(),
                state,
            }),
            (None, Some(at)) => {
                entry.workers.remove(at);
            }
            (None, None) => {}
        }
    }
    // What no entry holds yet.
    for wanted in &state.wanted {
        if wanted.state.settled() {
            continue;
        }
        let held = saved.entries.iter().any(|entry| {
            entry.plugin == wanted.name
                && entry.source == wanted.source
                && entry.workers.iter().any(|worker| worker.id == id)
        });
        if held {
            continue;
        }
        let id_now = saved.next;
        saved.next += 1;
        saved.entries.push(FleetInstall {
            id: id_now,
            plugin: wanted.name.clone(),
            source: wanted.source.clone(),
            commit: wanted.commit.clone(),
            asks: wanted.asks.clone(),
            confirmed: false,
            retry: 0,
            workers: vec![FleetInstallWorker {
                id: id.to_owned(),
                name: name.to_owned(),
                state: wanted.state.clone(),
            }],
        });
    }
    prune(&mut saved.entries);
}

/// Drops what needs no one: an unconfirmed entry every target has (or none
/// wants), and a confirmed one a newer confirmed one of its plugin replaced
/// once none of its targets waits on it.
fn prune(entries: &mut Vec<FleetInstall>) {
    let settled = |entry: &FleetInstall| entry.workers.iter().all(|worker| worker.state.settled());
    let newest: Vec<(String, u64)> =
        entries
            .iter()
            .filter(|entry| entry.confirmed)
            .fold(Vec::new(), |mut newest, entry| {
                match newest
                    .iter_mut()
                    .find(|(plugin, _)| *plugin == entry.plugin)
                {
                    Some((_, id)) => *id = (*id).max(entry.id),
                    None => newest.push((entry.plugin.clone(), entry.id)),
                }
                newest
            });
    entries.retain(|entry| {
        if !entry.confirmed {
            return !settled(entry);
        }
        let replaced = newest
            .iter()
            .any(|(plugin, id)| *plugin == entry.plugin && *id != entry.id);
        !(replaced && settled(entry))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::rpc::coordinator::{InstalledPlugin, WantedPlugin};

    fn wanted(commit: &str, asks: &[&str], state: InstallState) -> WantedPlugin {
        WantedPlugin {
            name: "notes".into(),
            source: "me/notes".into(),
            commit: commit.into(),
            asks: asks.iter().map(|ask| (*ask).to_owned()).collect(),
            state,
        }
    }

    fn report(saved: &mut Saved, id: &str, wanted: Vec<WantedPlugin>, installed: &[&str]) {
        let state = PluginsState {
            installed: installed
                .iter()
                .map(|name| InstalledPlugin {
                    name: (*name).into(),
                    source: "me/notes".into(),
                    commit: "c1".into(),
                })
                .collect(),
            wanted,
        };
        apply(saved, id, id, &state);
    }

    type States = Vec<(u64, bool, Vec<(String, InstallState)>)>;

    fn states(saved: &Saved) -> States {
        saved
            .entries
            .iter()
            .map(|entry| {
                (
                    entry.id,
                    entry.confirmed,
                    entry
                        .workers
                        .iter()
                        .map(|worker| (worker.id.clone(), worker.state.clone()))
                        .collect(),
                )
            })
            .collect()
    }

    #[test]
    fn one_entry_holds_every_target_and_goes_once_all_have_it_unconfirmed() {
        let mut saved = Saved::default();
        let asks = ["Runs `./notes` as you"];
        report(
            &mut saved,
            "a",
            vec![wanted("c1", &asks, InstallState::NeedsConfirm)],
            &[],
        );
        report(
            &mut saved,
            "b",
            vec![wanted("c1", &asks, InstallState::NeedsConfirm)],
            &[],
        );
        let reason = InstallState::Failed {
            reason: "no macOS build".into(),
        };
        report(
            &mut saved,
            "mac",
            vec![wanted("", &[], reason.clone())],
            &[],
        );
        assert_eq!(
            states(&saved),
            vec![(
                0,
                false,
                vec![
                    ("a".into(), InstallState::NeedsConfirm),
                    ("b".into(), InstallState::NeedsConfirm),
                    ("mac".into(), reason),
                ]
            )]
        );
        // Installed by hand on each: nothing waits.
        report(&mut saved, "a", vec![], &["notes"]);
        report(&mut saved, "b", vec![], &["notes"]);
        report(&mut saved, "mac", vec![], &[]);
        assert!(saved.entries.is_empty(), "{:?}", states(&saved));
    }

    #[test]
    fn a_confirmed_entry_stays_for_later_workers_and_new_asks_get_a_new_one() {
        let mut saved = Saved::default();
        let asks = ["Runs `./notes` as you"];
        report(
            &mut saved,
            "a",
            vec![wanted("c1", &asks, InstallState::NeedsConfirm)],
            &[],
        );
        saved.entries[0].confirmed = true;
        report(&mut saved, "a", vec![], &["notes"]);
        assert_eq!(
            states(&saved),
            vec![(0, true, vec![("a".into(), InstallState::Installed)])]
        );
        // A later worker joins the confirmed entry.
        report(
            &mut saved,
            "c",
            vec![wanted("c1", &asks, InstallState::Installing)],
            &[],
        );
        assert_eq!(saved.entries.len(), 1);
        assert_eq!(saved.entries[0].workers.len(), 2);
        // New asks at another commit: a new entry, unconfirmed.
        let more = ["Runs `./notes` as you", "Serves: notes"];
        report(
            &mut saved,
            "d",
            vec![wanted("c2", &more, InstallState::NeedsConfirm)],
            &[],
        );
        assert_eq!(saved.entries.len(), 2);
        assert!(!saved.entries[1].confirmed);
        assert_eq!(saved.entries[1].id, 1);
    }

    fn opened(directory: &tempfile::TempDir, wanted: Vec<WantedPlugin>) -> Installs {
        let installs = Installs::open(directory.path().join("installs.json")).unwrap();
        installs.report(
            "a",
            "arch",
            &PluginsState {
                installed: vec![],
                wanted,
            },
        );
        installs
    }

    #[test]
    fn a_confirmation_is_kept_once_pinned_and_covers_the_entry_alone() {
        let directory = tempfile::tempdir().unwrap();
        let asks = ["Runs `./notes` as you"];
        let installs = opened(
            &directory,
            vec![wanted("c1", &asks, InstallState::NeedsConfirm)],
        );
        let unknown = installs.confirm(7, |_| Ok(())).unwrap_err();
        assert!(
            format!("{unknown:#}").starts_with("install_unknown:"),
            "{unknown:#}"
        );
        // A pin that fails records nothing.
        let failed = installs
            .confirm(0, |_| anyhow::bail!("read-only"))
            .unwrap_err();
        assert_eq!(format!("{failed:#}"), "read-only");
        assert!(!installs.whole().entries[0].confirmed);
        let version = installs.version();
        let mut pinned = None;
        let entry = installs
            .confirm(0, |entry| {
                pinned = Some((entry.plugin.clone(), entry.commit.clone()));
                Ok(())
            })
            .unwrap();
        assert!(entry.confirmed);
        assert_eq!(pinned, Some(("notes".into(), "c1".into())));
        assert_eq!(installs.version(), version + 1);
        // Again: nothing changes, and links hear nothing new.
        installs.confirm(0, |_| Ok(())).unwrap();
        assert_eq!(installs.version(), version + 1);
        let again = Installs::open(directory.path().join("installs.json")).unwrap();
        assert!(again.whole().entries[0].confirmed);
    }

    #[test]
    fn an_entry_no_worker_could_read_is_not_confirmed() {
        let directory = tempfile::tempdir().unwrap();
        let failed = InstallState::Failed {
            reason: "no macOS build".into(),
        };
        let installs = opened(&directory, vec![wanted("", &[], failed)]);
        let error = installs.confirm(0, |_| Ok(())).unwrap_err();
        assert!(
            format!("{error:#}").starts_with("install_refused:"),
            "{error:#}"
        );
        assert!(!installs.whole().entries[0].confirmed);
    }

    #[test]
    fn a_retry_raises_the_count_only_while_a_worker_failed() {
        let directory = tempfile::tempdir().unwrap();
        let asks = ["Runs `./notes` as you"];
        let installs = opened(
            &directory,
            vec![wanted("c1", &asks, InstallState::NeedsConfirm)],
        );
        let error = installs.retry(0).unwrap_err();
        assert!(
            format!("{error:#}").starts_with("install_refused:"),
            "{error:#}"
        );
        assert_eq!(installs.whole().entries[0].retry, 0);
        let failed = InstallState::Failed {
            reason: "no commit 000".into(),
        };
        installs.report(
            "b",
            "box",
            &PluginsState {
                installed: vec![],
                wanted: vec![wanted("", &[], failed)],
            },
        );
        let version = installs.version();
        assert_eq!(installs.retry(0).unwrap().retry, version + 1);
        assert_eq!(installs.retry(0).unwrap().retry, version + 2);
        assert_eq!(installs.version(), version + 2);
        let again = Installs::open(directory.path().join("installs.json")).unwrap();
        assert_eq!(again.whole().entries[0].retry, version + 2);
    }

    #[test]
    fn a_pin_sets_source_and_commit_in_the_untargeted_shared_alone() {
        let text = "# mine\n[coordinator]\nlisten = \"127.0.0.1:1\"\n\n\
                    [[shared]]\non = { worker = \"a\" }\nsettings.icons = \"text\"\n\n\
                    [[shared]]\nsettings.plugins.notes.enabled = true\n\
                    settings.plugins.notes.source = \"me/old\"\n";
        let after = pinned(text, "notes", "me/notes", "c1").unwrap();
        assert!(after.starts_with("# mine\n[coordinator]\n"), "{after}");
        let table: toml::Table = toml::from_str(&after).unwrap();
        let shared = table["shared"].as_array().unwrap();
        assert_eq!(shared[0]["settings"]["icons"].as_str(), Some("text"));
        assert!(shared[0]["settings"].get("plugins").is_none(), "{after}");
        let notes = &shared[1]["settings"]["plugins"]["notes"];
        assert_eq!(notes["enabled"].as_bool(), Some(true));
        assert_eq!(notes["source"].as_str(), Some("me/notes"));
        assert_eq!(notes["commit"].as_str(), Some("c1"));
        // None untargeted: one is added.
        let fresh = pinned(
            "[[shared]]\non = { os = \"macos\" }\n",
            "notes",
            "me/notes",
            "c1",
        )
        .unwrap();
        let table: toml::Table = toml::from_str(&fresh).unwrap();
        let shared = table["shared"].as_array().unwrap();
        assert_eq!(shared.len(), 2, "{fresh}");
        assert_eq!(
            shared[1]["settings"]["plugins"]["notes"]["commit"].as_str(),
            Some("c1")
        );
    }

    #[test]
    fn a_shared_source_has_no_user_info_so_a_pin_drops_none() {
        for user_info in ["me:pw", "me:p/w", "token"] {
            for on in ["", "on = { os = \"macos\" }\n"] {
                let text = format!(
                    "[[shared]]\n{on}settings.plugins.notes.source = \"https://{user_info}@h.dev/o/notes\"\n"
                );
                let refused = vendetta_base::settings::coordinator_file::Config::parse(&text);
                let refused = format!("{:#}", refused.unwrap_err());
                assert!(refused.contains("a URL with user info"), "{refused}");
            }
        }
    }

    #[test]
    fn an_older_entrys_source_loads_without_user_info() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("installs.json");
        let entry = serde_json::json!({
            "id": 0, "plugin": "notes", "source": "https://me:pw@h.dev/o/notes", "commit": "c1",
            "asks": [], "confirmed": true, "workers": [],
        });
        let saved = serde_json::json!({"version": 1, "next": 1, "entries": [entry]});
        vendetta_protocol_rt::write_private(&path, saved.to_string().as_bytes()).unwrap();
        let whole = Installs::open(path).unwrap().whole();
        assert_eq!(whole.entries[0].source, "https://h.dev/o/notes");
    }

    #[test]
    fn a_pin_of_vendettas_own_writes_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("coordinator.toml");
        let entry = FleetInstall {
            id: 0,
            plugin: "telegram".into(),
            source: SHIPPED.into(),
            commit: "c1".into(),
            asks: vec![],
            confirmed: false,
            retry: 0,
            workers: vec![],
        };
        pin(&path, &entry).unwrap();
        assert!(!path.exists());
    }
}
