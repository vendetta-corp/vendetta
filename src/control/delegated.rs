//! What the owner lets agents do in their place (docs/protocol.md, "Who may
//! call"): `[owner] agents_may` names owner-only methods agents may call,
//! each applying once the owner confirmed it, so an agent that writes the
//! config grants itself nothing. Approvals are never among them.

use anyhow::{Result, ensure};
use serde::Deserialize;
use std::path::PathBuf;
use vendetta_protocol::rpc::owner::OwnerAgentsState;

/// Every method `agents_may` may name. Approvals (permission prompts, secret
/// requests and grants, the secrets policy and its confirm, vault settings)
/// and `owner_agents_confirm` are never here.
pub(crate) const DELEGABLE: &[&str] = &[
    "workflow_install",
    "workflow_update",
    "workflow_remove",
    "workflow_set",
    "trust_project",
    "approve_project_item",
];

/// What `name` lets agents do in the owner's place, in one plain line.
pub(crate) fn does(name: &str) -> &'static str {
    match name {
        "workflow_install" => {
            "agents can install a workflow, whose instructions then reach your agents and teams"
        }
        "workflow_update" => {
            "agents can move an installed workflow to a newer commit of its source"
        }
        "workflow_remove" => "agents can remove an installed workflow",
        "workflow_set" => {
            "agents can change a workflow's settings: where it applies, its added text, team and parameters"
        }
        "trust_project" => {
            "agents can trust a project's vendetta.toml, which lets it start agents and schedules"
        }
        "approve_project_item" => {
            "agents can approve an agent, schedule, or workflow a trusted vendetta.toml added or changed"
        }
        _ => "not a name agents_may takes",
    }
}

/// What agents never do in the owner's place, whatever `agents_may` says.
pub(crate) const NEVER: &str = "approve permission prompts, secret requests and grants, change \
     the secrets policy or vault settings, or confirm this list";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Owner-only methods agents may call in the owner's place, once the
    /// owner confirms them (`vendetta owner confirm`).
    pub agents_may: Vec<String>,
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    for (index, name) in settings.agents_may.iter().enumerate() {
        ensure!(
            DELEGABLE.contains(&name.as_str()),
            "owner.agents_may: {name} is not one agents may be let call; it takes {}",
            DELEGABLE.join(", ")
        );
        ensure!(
            !settings.agents_may[..index].contains(name),
            "owner.agents_may names {name} twice"
        );
    }
    Ok(())
}

/// Where the owner's confirmed list is kept.
fn confirmed_path() -> PathBuf {
    vendetta_protocol::state_directory().join("owner-agents.json")
}

fn confirmed() -> Vec<String> {
    std::fs::read(confirmed_path())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn state(configured: Vec<String>, confirmed: Vec<String>) -> OwnerAgentsState {
    let effective = configured
        .iter()
        .filter(|name| confirmed.contains(name))
        .cloned()
        .collect();
    let pending = configured
        .iter()
        .filter(|name| !confirmed.contains(name))
        .cloned()
        .collect();
    OwnerAgentsState {
        configured,
        confirmed,
        effective,
        pending,
        delegable: DELEGABLE.iter().map(|name| (*name).to_owned()).collect(),
    }
}

fn configured() -> Result<Vec<String>> {
    Ok(crate::config::load_current()?.owner.agents_may)
}

/// `owner_agents`: as configured, as confirmed, and what applies.
pub(crate) fn current() -> Result<OwnerAgentsState> {
    Ok(state(configured()?, confirmed()))
}

/// `owner_agents_confirm`: the owner confirms the list they were shown,
/// which must be the config's now.
pub(crate) fn confirm(shown: &[String]) -> Result<OwnerAgentsState> {
    let configured = configured()?;
    ensure!(
        shown == configured.as_slice(),
        "owner.agents_may changed since it was shown: it names {}; look again and confirm that",
        if configured.is_empty() {
            "nothing".to_owned()
        } else {
            configured.join(", ")
        }
    );
    vendetta_protocol::write_private(&confirmed_path(), &serde_json::to_vec_pretty(&configured)?)?;
    Ok(state(configured.clone(), configured))
}

/// What the confirmation card shows of `state`: its hash, a line per name
/// (marked new when it waits), and what stays the owner's; `None` when
/// nothing waits.
fn waiting(state: &OwnerAgentsState) -> Option<(String, Vec<(String, String)>)> {
    if state.pending.is_empty() {
        return None;
    }
    let mut lines: Vec<(String, String)> = state
        .configured
        .iter()
        .map(|name| {
            let title = if state.pending.contains(name) {
                format!("{name} (new)")
            } else {
                name.clone()
            };
            (title, does(name).to_owned())
        })
        .collect();
    lines.push(("Never".to_owned(), format!("agents never {NEVER}")));
    Some((state.configured.join(","), lines))
}

/// `[owner] agents_may` for the confirmation card in an agent's chat
/// (`secret_confirm` with subject `owner_agents`): the owner's decision there
/// reaches it only through the secrets crate's owner check.
pub(crate) struct Card;

impl vendetta_secrets::OwnerAgents for Card {
    fn waiting(&self) -> Result<Option<(String, Vec<(String, String)>)>> {
        Ok(waiting(&current()?))
    }

    fn confirm(&self, hash: &str) -> Result<()> {
        let shown: Vec<String> = hash
            .split(',')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        confirm(&shown).map(drop)
    }
}

/// Whether agents may call `name` now: configured and confirmed both.
pub(crate) fn allows(name: &str) -> bool {
    DELEGABLE.contains(&name)
        && configured().is_ok_and(|configured| configured.iter().any(|n| n == name))
        && confirmed().iter().any(|n| n == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_delegable_names_once_each() {
        let settings = |names: &[&str]| Settings {
            agents_may: names.iter().map(|n| (*n).to_owned()).collect(),
        };
        validate(&settings(&[])).unwrap();
        validate(&settings(&["workflow_install", "trust_project"])).unwrap();
        for bad in [
            &["secret_policy_confirm"][..],
            &["owner_agents_confirm"],
            &["secret_decide"],
            &["workflow_install", "workflow_install"],
        ] {
            assert!(validate(&settings(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_card_says_what_each_name_lets_agents_do_and_what_is_new() {
        let names = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        for name in DELEGABLE {
            assert!(does(name).starts_with("agents can "), "{name}");
        }
        let none = state(names(&["trust_project"]), names(&["trust_project"]));
        assert!(waiting(&none).is_none());
        let (hash, lines) = waiting(&state(
            names(&["workflow_install", "trust_project"]),
            names(&["workflow_install"]),
        ))
        .unwrap();
        assert_eq!(hash, "workflow_install,trust_project");
        assert_eq!(lines[0].0, "workflow_install");
        assert_eq!(lines[1].0, "trust_project (new)");
        assert!(lines[1].1.contains("vendetta.toml"));
        assert_eq!(lines[2].0, "Never");
    }

    #[test]
    fn a_name_applies_only_once_confirmed_and_goes_at_once() {
        let names = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let pending = state(
            names(&["workflow_install", "trust_project"]),
            names(&["trust_project"]),
        );
        assert_eq!(pending.effective, names(&["trust_project"]));
        assert_eq!(pending.pending, names(&["workflow_install"]));
        let removed = state(names(&[]), names(&["trust_project"]));
        assert!(removed.effective.is_empty() && removed.pending.is_empty());
    }
}
