//! Plugins installed where they are enabled, for every worker (docs/coordinator.md,
//! "Fleet installs"): each worker reports the plugins it has and those its
//! config turns on and it lacks (`plugins_state`), and `installs.json` keeps,
//! per `(plugin, source, commit)`, what it asks for, whether the owner confirmed
//! it, and each target worker's state. A confirmation covers every worker, now
//! and later; changed asks get a new entry, which needs one again. Every link
//! hears the store whole at its welcome and whenever its version rises.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Mutex};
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
        let saved = vendetta_protocol::load_json::<Saved>(&path, super::MAX_STATE)?;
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
            .and_then(|bytes| vendetta_protocol::write_private(&self.path, &bytes));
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

    /// The owner pressed Install on entry `id` in the coordinator's own app,
    /// and the relay worker approved it with `answer`
    /// (`{install_confirm: {id, plugin, source, commit}}`): recorded only when
    /// the answer names this entry as the coordinator holds it. Gives what
    /// the shared layer pins: `(plugin, source, commit)`.
    pub fn confirm(&self, id: u64, answer: &Value) -> Result<(String, String, String)> {
        let given = &answer[vendetta_base::settings::edit::INSTALL_CONFIRM];
        let mut saved = self.saved.lock().unwrap();
        let entry = saved
            .entries
            .iter_mut()
            .find(|entry| entry.id == id)
            .context("install_refused: it changed since you saw it: look again")?;
        ensure!(
            given["id"].as_u64() == Some(id)
                && given["plugin"] == entry.plugin.as_str()
                && given["source"] == entry.source.as_str()
                && given["commit"] == entry.commit.as_str(),
            "install_refused: the worker answered for another install than {}",
            entry.plugin
        );
        ensure!(
            !entry.commit.is_empty(),
            "install_refused: no worker could read {}",
            entry.plugin
        );
        let pinned = (
            entry.plugin.clone(),
            entry.source.clone(),
            entry.commit.clone(),
        );
        if !entry.confirmed {
            entry.confirmed = true;
            self.save(&mut saved);
        }
        Ok(pinned)
    }
}

/// A plugin built with Vendetta, at each worker's own core commit.
const SHIPPED: &str = "shipped";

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

/// What a confirmation pins for every worker in `coordinator.toml`'s
/// untargeted `[[shared]]`: the plugin's `source` and `commit`, so each
/// worker, and any that joins later, installs exactly it. Vendetta's own are
/// built at each core's commit and pin nothing.
pub fn pin(path: &std::path::Path, plugin: &str, source: &str, commit: &str) -> Result<Value> {
    if source != SHIPPED {
        let set = |key: &str, value: &str| {
            vendetta_base::settings::edit::write_shared(
                path,
                &format!("plugins.{plugin}.{key}"),
                Some(&toml::Value::String(value.to_owned())),
            )
        };
        set("source", source)?;
        set("commit", commit)?;
    }
    Ok(json!({"notice": format!("Installing {plugin} on every worker that turns it on")}))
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

    #[test]
    fn a_confirmation_names_the_entry_as_the_coordinator_holds_it() {
        let directory = tempfile::tempdir().unwrap();
        let installs = Installs::open(directory.path().join("installs.json")).unwrap();
        let asks = ["Runs `./notes` as you"];
        installs.report(
            "a",
            "arch",
            &PluginsState {
                installed: vec![],
                wanted: vec![wanted("c1", &asks, InstallState::NeedsConfirm)],
            },
        );
        let answer = |commit: &str| json!({"install_confirm": {"id": 0, "plugin": "notes", "source": "me/notes", "commit": commit}});
        assert!(installs.confirm(0, &answer("c2")).is_err());
        assert!(installs.confirm(7, &answer("c1")).is_err());
        assert!(!installs.whole().entries[0].confirmed);
        let pinned = installs.confirm(0, &answer("c1")).unwrap();
        assert_eq!(pinned, ("notes".into(), "me/notes".into(), "c1".into()));
        let again = Installs::open(directory.path().join("installs.json")).unwrap();
        assert!(again.whole().entries[0].confirmed);
        assert_eq!(again.version(), installs.version());
    }
}
