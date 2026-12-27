//! A sandbox project's `vendetta.toml` as the host worker runs it: the host
//! reads the file from the project's repository here (`crates/projects/src/projects/branch.rs`),
//! never the sandbox's clone, and keeps trust, approval, and every start its
//! own (`crates/projects/src/projects/`); this is what it asks of the sandbox: its agents and
//! teams, a declared agent's name, and which agents are declared. Inside a
//! sandbox, nothing of project files runs.

use super::link::{Link, Links};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};
use vendetta_protocol::{
    SandboxState,
    rpc::control::{DeclaredPaused, PauseDeclared},
};

/// How long the sandbox has to answer a call.
const READ: Duration = Duration::from_secs(10);

/// The sandbox whose clone `folder` (canonical) is, among the linked ones.
pub fn sandbox_of(folder: &str) -> Option<Arc<Link>> {
    let links = super::link::links()?;
    sandbox_in(&links, folder)
}

pub(crate) fn sandbox_in(links: &Links, folder: &str) -> Option<Arc<Link>> {
    links.all().into_iter().find(|link| {
        let clone = &link.sandbox.clone;
        Path::new(folder) == clone
            || std::fs::canonicalize(clone).is_ok_and(|resolved| Path::new(folder) == resolved)
    })
}

/// A sandbox's clone as agents' folders name it: canonical here, or as it
/// is for a host's, whose clone is there only.
fn root(sandbox: &super::Sandbox) -> Option<std::path::PathBuf> {
    if !sandbox.mounts() {
        return Some(sandbox.clone.clone());
    }
    std::fs::canonicalize(&sandbox.clone).ok()
}

/// Each linked sandbox's clone, as a project root: its canonical path and
/// the sandbox's name, which its agents show under.
pub fn roots() -> Vec<(String, String)> {
    let Some(links) = super::link::links() else {
        return Vec::new();
    };
    links
        .all()
        .into_iter()
        .filter_map(|link| {
            let clone = root(&link.sandbox)?;
            Some((clone.to_str()?.to_owned(), link.sandbox.name.clone()))
        })
        .collect()
}

/// A configured sandbox as a place for project files' agents.
pub struct Place {
    pub name: String,
    /// Its clone, as its agents' folders name it.
    pub clone: String,
    pub os: String,
    pub tags: Vec<String>,
}

/// Every configured sandbox, linked now or not: a stopped sandbox is still
/// a place, whose agents wait for it.
pub fn places() -> Vec<Place> {
    let Some(links) = super::link::links() else {
        return Vec::new();
    };
    let settings = links.settings().ok();
    links
        .all()
        .into_iter()
        // An attached sandbox's project files are its host's to run.
        .filter(|link| !link.sandbox.attached)
        .filter_map(|link| {
            let clone = root(&link.sandbox)?.to_str()?.to_owned();
            Some(Place {
                name: link.sandbox.name.clone(),
                clone,
                // Every sandbox image is Linux, on this host or another.
                os: link
                    .platform()
                    .map_or_else(|| "linux".to_owned(), |platform| platform.os),
                tags: settings
                    .as_ref()
                    .map(|settings| super::route::sandbox_tags(settings, &link.sandbox))
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// Whether the sandbox runs and its link answers: only then is what it says
/// of its agents current.
pub fn running(link: &Link) -> bool {
    link.known().state == Some(SandboxState::Running) && link.ready(Duration::ZERO).is_ok()
}

/// Names a declared agent of a sandbox as its file does, by its wrapped
/// conversation key: the host's link may, where nothing else may.
pub fn rename(key: &str, name: &str) -> Result<()> {
    let (sandbox, inner) =
        vendetta_protocol::sandbox_identity(key).context("Not a sandbox's conversation")?;
    let link = super::link::links()
        .and_then(|links| links.get(sandbox))
        .context("No such sandbox")?;
    link.call(
        "rename_agent",
        json!({"conversation_key": inner, "name": name}),
        READ,
    )?;
    Ok(())
}

/// Tells a sandbox which of its agents and conversations a project file
/// declares, by their own keys, so its worker keeps them from its agents
/// as the host does. Its worker keeps them in memory: sent again often.
pub fn tell_declared(link: &Link, keys: &[String]) -> Result<()> {
    link.call("set_declared", json!({"keys": keys}), READ)?;
    Ok(())
}

/// A sandbox's worker stops one of its declared agents: paused where its file
/// runs first, or that taken back. `None` when `payload` asks something else.
pub(super) fn serve_pause(sandbox: &str, payload: &Value) -> Option<Result<Value>> {
    let asked = payload.get("pause_declared")?;
    let pause = || {
        let asked: PauseDeclared = serde_json::from_value(asked.clone())?;
        let keys = asked.named(|key| vendetta_protocol::sandbox_key(sandbox, key))?;
        let keys = keys.each_ref().map(String::as_str);
        let changed = vendetta_agents::agents::bindings::set_paused(&keys, asked.paused)?;
        Ok(serde_json::to_value(DeclaredPaused { changed })?)
    };
    Some(pause())
}

/// The linked sandboxes as one reconciler pass sees them.
#[derive(Default)]
pub struct View {
    /// Each clone's canonical path: its sandbox's name, and whether it runs.
    clones: HashMap<String, (String, bool)>,
    /// The running sandboxes' agents, keys wrapped as the host lists them.
    pub live: Vec<Value>,
    /// Each running sandbox member's managers, keys wrapped, oldest first.
    managers: HashMap<String, Vec<String>>,
}

impl View {
    /// The sandboxes now; agents and teams only of those whose clone
    /// `wanted` names, as a pass needs no others'.
    pub fn now(wanted: impl Fn(&str) -> bool) -> Self {
        let mut view = Self::default();
        let Some(links) = super::link::links() else {
            return view;
        };
        for link in links.all() {
            let Some(clone) =
                root(&link.sandbox).and_then(|clone| clone.to_str().map(str::to_owned))
            else {
                continue;
            };
            let up = running(&link);
            if up && wanted(&clone) {
                let (agents, teams) = link.agents_and_teams();
                for mut entry in agents {
                    super::route::wrap(&link.sandbox.name, &mut entry);
                    view.live.push(entry);
                }
                let mut teams = json!({"teams": teams});
                super::route::wrap(&link.sandbox.name, &mut teams);
                view.add_teams(&teams["teams"]);
            }
            view.clones.insert(clone, (link.sandbox.name.clone(), up));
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

    /// A running sandbox member's managers, as its sandbox's teams list them.
    pub fn managers_of(&self, member: &str) -> &[String] {
        self.managers.get(member).map_or(&[], Vec::as_slice)
    }

    /// Each sandbox: its clone's folder, its name, and whether it runs.
    pub fn sandboxes(&self) -> impl Iterator<Item = (&str, &str, bool)> {
        self.clones
            .iter()
            .map(|(folder, (name, up))| (folder.as_str(), name.as_str(), *up))
    }

    /// The sandbox whose clone `folder` is, and whether it runs.
    pub fn of(&self, folder: &str) -> Option<(&str, bool)> {
        self.clones
            .get(folder)
            .map(|(name, up)| (name.as_str(), *up))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sandbox_members_managers_come_from_its_teams() {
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
