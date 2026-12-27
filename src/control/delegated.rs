//! What the owner lets agents do in their place (docs/protocol.md, "Who may
//! call"): `[owner] agents_may` names owner-only methods agents may call,
//! each applying once the owner confirmed it, so an agent that writes the
//! config grants itself nothing. Approvals are never among them. The same
//! confirm takes the coordinator's changed launch settings
//! (`worker::shared_launch`).

use anyhow::{Result, ensure};
use std::path::PathBuf;

use crate::worker::shared_settings;
use vendetta_base::settings::owner::DELEGABLE;
use vendetta_protocol::rpc::owner::OwnerAgentsState;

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

/// Methods an agent's ask (`secret_run`) never puts on a card, beside every
/// method with a `NEVER_ASKED_PREFIXES` prefix: what answers an agent's
/// prompt, and what confirms the owner's own lists. These stay the owner's, at
/// the prompt or its card.
pub(crate) const NEVER_ASKED: &[&str] = &[
    // Every chat kept, whosever agent asks.
    "chat_log",
    "chat_log_changes",
    "chat_log_chats",
    "chat_log_file",
    "chat_log_page",
    "answer_agent_dialog",
    "answer_agent_approval",
    "answer_agent_question",
    "owner_agents_confirm",
    "skill_install",
    "skill_update",
    "skill_remove",
    "mcp_add",
    "mcp_remove",
    "mcp_login_begin",
    "mcp_login_finish",
    "skill_import",
    "mcp_import",
    "skip_set",
    // Its `remove` deletes from a harness: only `skill_import` and
    // `mcp_import` call it, after the library holds the entry.
    "tools_harness_import",
];

/// Secrets, credentials, and what is shared with people (logins, passwords,
/// vault items, MCP, Git, and Voice): never asked for.
pub(crate) const NEVER_ASKED_PREFIXES: &[&str] = &["secret_", "credential_", "sharing_"];

/// Whether `method` is one an agent's ask never runs.
pub(crate) fn never_asked(method: &str) -> bool {
    NEVER_ASKED.contains(&method)
        || NEVER_ASKED_PREFIXES
            .iter()
            .any(|prefix| method.starts_with(prefix))
}

/// Where the owner's confirmed list is kept.
fn confirmed_path() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("owner-agents.json")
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
        launch: None,
    }
}

fn configured() -> Result<Vec<String>> {
    Ok(vendetta_base::config::load_current()?.owner.agents_may)
}

/// The confirmed names still configured, dropping the rest from the owner's
/// confirmed list: a name taken out of `agents_may` and put back waits for
/// the owner again.
fn confirmed_of(configured: &[String]) -> Vec<String> {
    let confirmed = confirmed();
    let kept: Vec<String> = confirmed
        .iter()
        .filter(|name| configured.contains(name))
        .cloned()
        .collect();
    if kept.len() != confirmed.len()
        && let Err(error) = serde_json::to_vec_pretty(&kept)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| vendetta_protocol_rt::write_private(&confirmed_path(), &bytes))
    {
        eprintln!("vendetta: owner-agents.json: {error:#}");
    }
    kept
}

/// Drops names `agents_may` no longer holds from the confirmed list, as the
/// worker reads a changed config.
pub(crate) fn forget_removed(configured: &[String]) {
    confirmed_of(configured);
}

/// `owner_agents`: as configured, as confirmed, and what applies; and the
/// shared launch settings that wait.
pub(crate) fn current() -> Result<OwnerAgentsState> {
    let configured = configured()?;
    let confirmed = confirmed_of(&configured);
    Ok(OwnerAgentsState {
        launch: shared_settings::launch_waiting(),
        ..state(configured, confirmed)
    })
}

/// `owner_agents_confirm`: the owner confirms the list they were shown,
/// which must be the config's now, and the shared launch settings `launch`
/// names, which must be those that wait.
pub(crate) fn confirm(shown: &[String], launch: Option<&str>) -> Result<OwnerAgentsState> {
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
    if let Some(hash) = launch {
        shared_settings::confirm_launch(hash)?;
    }
    vendetta_protocol_rt::write_private(
        &confirmed_path(),
        &serde_json::to_vec_pretty(&configured)?,
    )?;
    Ok(OwnerAgentsState {
        launch: shared_settings::launch_waiting(),
        ..state(configured.clone(), configured)
    })
}

/// What the confirmation card shows of `state`: its hash, a line per name
/// (marked new when it waits) and what stays the owner's, then the shared
/// launch settings that wait; `None` when nothing does.
fn waiting(state: &OwnerAgentsState) -> Option<vendetta_secrets::Waiting> {
    if state.pending.is_empty() && state.launch.is_none() {
        return None;
    }
    let mut lines: Vec<(String, String)> = Vec::new();
    if !state.pending.is_empty() {
        lines.extend(state.configured.iter().map(|name| {
            let title = if state.pending.contains(name) {
                format!("{name} (new)")
            } else {
                name.clone()
            };
            (title, does(name).to_owned())
        }));
        lines.push(("Never".to_owned(), format!("agents never {NEVER}")));
    }
    let mut hash = state.configured.join(",");
    if let Some(launch) = &state.launch {
        hash = format!("{hash};{}", launch.hash);
        lines.extend(
            launch
                .changes
                .iter()
                .map(|change| (change.title.clone(), change.detail.clone())),
        );
    }
    Some((hash, lines))
}

/// `[owner] agents_may` and the shared launch settings for the confirmation
/// card in an agent's chat (`secret_confirm` with subject `owner_agents`): the
/// owner's decision there reaches them only through the secrets crate's owner
/// check.
pub(crate) struct Card;

impl vendetta_secrets::OwnerAgents for Card {
    fn waiting(&self) -> Result<Option<vendetta_secrets::Waiting>> {
        Ok(waiting(&current()?))
    }

    fn confirm(&self, hash: &str) -> Result<()> {
        let (names, launch) = match hash.split_once(';') {
            Some((names, launch)) => (names, Some(launch)),
            None => (hash, None),
        };
        let shown: Vec<String> = names
            .split(',')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        confirm(&shown, launch).map(drop)
    }
}

/// Whether agents may call `name` now: configured and confirmed both.
pub(crate) fn allows(name: &str) -> bool {
    DELEGABLE.contains(&name)
        && configured().is_ok_and(|configured| {
            let confirmed = confirmed_of(&configured);
            configured.iter().any(|n| n == name) && confirmed.iter().any(|n| n == name)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::settings::owner::{Settings, validate};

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
        // Launch settings alone: their own lines, and a hash that names both.
        let (hash, lines) = waiting(&OwnerAgentsState {
            launch: Some(vendetta_protocol::rpc::owner::SharedLaunch {
                hash: "one".into(),
                changes: vec![vendetta_protocol::secrets::ConfigChange {
                    title: "fixture args now".into(),
                    detail: "none".into(),
                }],
            }),
            ..none
        })
        .unwrap();
        assert_eq!(hash, "trust_project;one");
        assert_eq!(lines, [("fixture args now".into(), "none".into())]);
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
