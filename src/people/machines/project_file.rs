//! A container project's `vendetta.toml` as the host worker runs it: the host
//! reads the file from the project's repository here (`src/projects/branch.rs`),
//! never the machine's clone, and keeps trust, approval, and every start its
//! own (`src/projects/`); this is what it asks of the machine: its agents and
//! teams, a declared agent's name, and which agents are declared. Inside a
//! machine, nothing of project files runs.

use super::link::{Link, Links};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};
use vendetta_protocol::MachineState;

/// How long the machine has to answer a call.
const READ: Duration = Duration::from_secs(10);

/// The machine whose clone `folder` (canonical) is, among the linked ones.
pub(crate) fn machine_of(folder: &str) -> Option<Arc<Link>> {
    let links = super::link::links()?;
    machine_in(&links, folder)
}

pub(crate) fn machine_in(links: &Links, folder: &str) -> Option<Arc<Link>> {
    links.all().into_iter().find(|link| {
        let clone = &link.machine.clone;
        Path::new(folder) == clone
            || std::fs::canonicalize(clone).is_ok_and(|resolved| Path::new(folder) == resolved)
    })
}

/// A machine's clone as agents' folders name it: canonical here, or as it
/// is for a box's, whose clone is there only.
fn root(machine: &super::Machine) -> Option<std::path::PathBuf> {
    if machine.remote() {
        return Some(machine.clone.clone());
    }
    std::fs::canonicalize(&machine.clone).ok()
}

/// Each linked machine's clone, as a project root: its canonical path and
/// the machine's name, which its agents show under.
pub(crate) fn roots() -> Vec<(String, String)> {
    let Some(links) = super::link::links() else {
        return Vec::new();
    };
    links
        .all()
        .into_iter()
        .filter_map(|link| {
            let clone = root(&link.machine)?;
            Some((clone.to_str()?.to_owned(), link.machine.name.clone()))
        })
        .collect()
}

/// A configured machine as a place for project files' agents.
pub(crate) struct Place {
    pub(crate) name: String,
    /// Its clone, as its agents' folders name it.
    pub(crate) clone: String,
    pub(crate) os: String,
    pub(crate) tags: Vec<String>,
}

/// Every configured machine, linked now or not: a stopped machine is still
/// a place, whose agents wait for it.
pub(crate) fn places() -> Vec<Place> {
    let Some(links) = super::link::links() else {
        return Vec::new();
    };
    let settings = links.settings().ok();
    links
        .all()
        .into_iter()
        // An attached machine's project files are its box's to run.
        .filter(|link| !link.machine.attached)
        .filter_map(|link| {
            let clone = root(&link.machine)?.to_str()?.to_owned();
            Some(Place {
                name: link.machine.name.clone(),
                clone,
                // Every machine image is Linux, on this box or another.
                os: link
                    .platform()
                    .map_or_else(|| "linux".to_owned(), |platform| platform.os),
                tags: settings
                    .as_ref()
                    .map(|settings| super::route::machine_tags(settings, &link.machine))
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// Whether the machine runs and its link answers: only then is what it says
/// of its agents current.
pub(crate) fn running(link: &Link) -> bool {
    link.known().state == Some(MachineState::Running) && link.ready(Duration::ZERO).is_ok()
}

/// Names a declared agent of a machine as its file does, by its wrapped
/// conversation key: the host's link may, where nothing else may.
pub(crate) fn rename(key: &str, name: &str) -> Result<()> {
    let (machine, inner) =
        vendetta_protocol::machine_identity(key).context("Not a machine's conversation")?;
    let link = super::link::links()
        .and_then(|links| links.get(machine))
        .context("No such machine")?;
    link.call(
        "rename_agent",
        json!({"conversation_key": inner, "name": name}),
        READ,
    )?;
    Ok(())
}

/// Tells a machine which of its agents and conversations a project file
/// declares, by their own keys, so its worker keeps them from its agents
/// as the host does. Its worker keeps them in memory: sent again often.
pub(crate) fn tell_declared(link: &Link, keys: &[String]) -> Result<()> {
    link.call("set_declared", json!({"keys": keys}), READ)?;
    Ok(())
}

/// The linked machines as one reconciler pass sees them.
#[derive(Default)]
pub(crate) struct View {
    /// Each clone's canonical path: its machine's name, and whether it runs.
    clones: HashMap<String, (String, bool)>,
    /// The running machines' agents, keys wrapped as the host lists them.
    pub(crate) live: Vec<Value>,
    /// Each running machine member's managers, keys wrapped, oldest first.
    managers: HashMap<String, Vec<String>>,
}

impl View {
    /// The machines now; agents and teams only of those whose clone
    /// `wanted` names, as a pass needs no others'.
    pub(crate) fn now(wanted: impl Fn(&str) -> bool) -> Self {
        let mut view = Self::default();
        let Some(links) = super::link::links() else {
            return view;
        };
        for link in links.all() {
            let Some(clone) =
                root(&link.machine).and_then(|clone| clone.to_str().map(str::to_owned))
            else {
                continue;
            };
            let up = running(&link);
            if up && wanted(&clone) {
                let (agents, teams) = link.agents_and_teams();
                for mut entry in agents {
                    super::route::wrap(&link.machine.name, &mut entry);
                    view.live.push(entry);
                }
                let mut teams = json!({"teams": teams});
                super::route::wrap(&link.machine.name, &mut teams);
                view.add_teams(&teams["teams"]);
            }
            view.clones.insert(clone, (link.machine.name.clone(), up));
        }
        view
    }

    fn add_teams(&mut self, teams: &Value) {
        for team in teams.as_array().into_iter().flatten() {
            let Some(manager) = team["manager"].as_str() else {
                continue;
            };
            for member in team["members"].as_array().into_iter().flatten() {
                if let Some(member) = member.as_str() {
                    self.managers
                        .entry(member.to_owned())
                        .or_default()
                        .push(manager.to_owned());
                }
            }
        }
    }

    /// A running machine member's managers, as its machine's teams list them.
    pub(crate) fn managers_of(&self, member: &str) -> &[String] {
        self.managers.get(member).map_or(&[], Vec::as_slice)
    }

    /// Each machine: its clone's folder, its name, and whether it runs.
    pub(crate) fn machines(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        self.clones
            .iter()
            .map(|(folder, (name, up))| (folder.as_str(), name.as_str(), *up))
    }

    /// The machine whose clone `folder` is, and whether it runs.
    pub(crate) fn of(&self, folder: &str) -> Option<(&str, bool)> {
        self.clones
            .get(folder)
            .map(|(name, up)| (name.as_str(), *up))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_members_managers_come_from_its_teams() {
        let mut view = View::default();
        view.add_teams(&json!([
            {"manager": "m1", "members": ["a", "b"]},
            {"manager": "m2", "members": ["a"]},
            {"members": ["c"]},
        ]));
        assert_eq!(view.managers_of("a"), ["m1", "m2"]);
        assert_eq!(view.managers_of("b"), ["m1"]);
        assert!(view.managers_of("c").is_empty());
    }
}
