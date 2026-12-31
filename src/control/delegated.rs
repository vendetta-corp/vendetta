//! What the owner lets agents do in their place (docs/protocol.md, "Who may
//! call"): `[owner] agents_may` names owner-only methods agents may call,
//! each applying once the owner confirmed it, so an agent that writes the
//! config grants itself nothing. Approvals are never among them. The same
//! confirm takes the coordinator's changed launch settings
//! (`worker::shared_confirmed`).

use anyhow::{Result, ensure};
use std::path::PathBuf;

use crate::worker::{shared_confirmed, shared_settings};
use vendetta_base::settings::owner::DELEGABLE;
use vendetta_protocol::rpc::owner::OwnerAgentsState;
use vendetta_protocol::secrets::{ConfigChange, changes_hash};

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
    "chat_log_row",
    // What their owner says in a group, and who is in it.
    "group_add",
    "group_add_person",
    "group_ask_again",
    "group_attach",
    "group_cancel_ask",
    "group_create",
    "group_delete",
    "group_interrupt",
    "group_list",
    "group_mute",
    "group_remove",
    "group_rename",
    "group_send",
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
        shared: None,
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
/// confirmed shared settings that wait.
pub(crate) fn current() -> Result<OwnerAgentsState> {
    let configured = configured()?;
    let confirmed = confirmed_of(&configured);
    Ok(OwnerAgentsState {
        shared: shared_settings::confirmed_waiting(),
        ..state(configured, confirmed)
    })
}

/// `owner_agents_confirm`: the owner confirms the list they were shown,
/// which must be the config's now, and the confirmed shared settings `shared`
/// names, which must be those that wait.
pub(crate) fn confirm(shown: &[String], shared: Option<&str>) -> Result<OwnerAgentsState> {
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
    if let Some(hash) = shared {
        shared_settings::confirm_shared(hash)?;
    }
    vendetta_protocol_rt::write_private(
        &confirmed_path(),
        &serde_json::to_vec_pretty(&configured)?,
    )?;
    Ok(OwnerAgentsState {
        shared: shared_settings::confirmed_waiting(),
        ..state(configured.clone(), configured)
    })
}

/// A name's line on the card.
fn line(name: &str, new: bool) -> ConfigChange {
    ConfigChange {
        title: format!("{name}{}", if new { NEW } else { "" }),
        detail: does(name).to_owned(),
    }
}

const NEW: &str = " (new)";

/// What the card says stays the owner's.
fn never() -> ConfigChange {
    ConfigChange {
        title: "Never".to_owned(),
        detail: format!("agents never {NEVER}"),
    }
}

/// What the confirmation card shows of `state`: a line per name (marked new
/// when it waits) and what stays the owner's, then the shared launch settings
/// that wait; none when nothing does.
fn waiting(state: &OwnerAgentsState) -> Vec<ConfigChange> {
    let mut lines = Vec::new();
    if !state.pending.is_empty() {
        let names = state.configured.iter();
        lines.extend(names.map(|name| line(name, state.pending.contains(name))));
        lines.push(never());
    }
    let shared = state.shared.iter();
    lines.extend(shared.flat_map(|shared| shared.changes.clone()));
    lines
}

/// What the card names after "asks you to confirm", for `lines`.
pub(crate) fn title(lines: &[ConfigChange]) -> &'static str {
    let has_agents = lines.iter().any(|shown| {
        shown.title == "Never"
            || DELEGABLE.contains(&shown.title.strip_suffix(NEW).unwrap_or(&shown.title))
    });
    let has_shared = lines.iter().any(shared_confirmed::worded);
    match (has_agents, has_shared) {
        (false, true) => "settings from the coordinator",
        (true, true) => "what agents may do and settings from the coordinator",
        _ => vendetta_protocol::secrets::ConfirmSubject::OwnerAgents.title(),
    }
}

/// Whether `lines` are ones a worker writes on this card: the fixed words of a
/// name, or a confirmed shared setting's key and its formatted value.
pub(crate) fn worded(lines: &[ConfigChange]) -> bool {
    !lines.is_empty()
        && lines.iter().all(|shown| {
            if shown.title == "Never" {
                return *shown == never();
            }
            let name = shown.title.strip_suffix(NEW).unwrap_or(&shown.title);
            if DELEGABLE.contains(&name) {
                return shown.detail == does(name);
            }
            shared_confirmed::worded(shown)
        })
}

/// What the owner denied last on the card, by its hash.
fn denied_path() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("owner-denied.json")
}

/// `[owner] agents_may` and the shared launch settings for their confirmation
/// card (`secret_confirm`'s subject `owner_agents`), which the worker raises
/// itself: the owner's decision there reaches them only through the secrets
/// crate's owner check.
pub(crate) struct Card;

impl vendetta_secrets::OwnerAgents for Card {
    fn waiting(&self) -> Result<Vec<ConfigChange>> {
        Ok(waiting(&current()?))
    }

    fn confirm(&self, hash: &str) -> Result<()> {
        let state = current()?;
        ensure!(
            changes_hash(&waiting(&state)) == hash,
            "What agents may do changed since it was shown: look again and confirm that"
        );
        let shared = state.shared.as_ref().map(|shared| shared.hash.as_str());
        confirm(&state.configured, shared).map(drop)
    }

    fn denied(&self) -> Option<String> {
        let bytes = std::fs::read(denied_path()).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn deny(&self, hash: Option<&str>) {
        let path = denied_path();
        let kept = match hash {
            Some(hash) => serde_json::to_vec(hash)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| vendetta_protocol_rt::write_private(&path, &bytes)),
            None => std::fs::remove_file(&path).map_err(anyhow::Error::from),
        };
        if let Err(error) = kept {
            eprintln!("vendetta: owner-denied.json: {error:#}");
        }
    }

    fn in_an_app(&self) -> bool {
        crate::worker::coordinator::in_an_app()
    }

    fn coordinator_told(&self) -> bool {
        crate::worker::coordinator::linked_for(vendetta_secrets::TOLD_LATE)
    }

    fn worker(&self) -> String {
        crate::worker::coordinator::own_name().unwrap_or_else(|| "This computer".into())
    }

    fn title(&self, changes: &[ConfigChange]) -> &'static str {
        title(changes)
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
        assert!(waiting(&none).is_empty());
        let lines = waiting(&state(
            names(&["workflow_install", "trust_project"]),
            names(&["workflow_install"]),
        ));
        assert_eq!(lines[0].title, "workflow_install");
        assert_eq!(lines[1].title, "trust_project (new)");
        assert!(lines[1].detail.contains("vendetta.toml"));
        assert_eq!(lines[2].title, "Never");
        assert!(worded(&lines));
        // Confirmed shared settings alone: their own lines.
        let lines = waiting(&OwnerAgentsState {
            shared: Some(vendetta_protocol::rpc::owner::SharedSettings {
                hash: "one".into(),
                changes: vec![vendetta_protocol::secrets::ConfigChange {
                    title: "vms.dir (new)".into(),
                    detail: "\"/srv/vms\"".into(),
                }],
            }),
            ..none
        });
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].title, "vms.dir (new)");
        assert!(worded(&lines));
    }

    /// Another worker's lines read as this one's would, or not at all.
    #[test]
    fn only_a_workers_own_words_are_worded() {
        let one = |title: &str, detail: &str| {
            worded(&[ConfigChange {
                title: title.into(),
                detail: detail.into(),
            }])
        };
        let long = format!("\"{}\"", "x".repeat(150));
        for (title, detail) in [
            ("vms.dir (new)", "\"/srv/vms\""),
            ("harnesses.claude.args (now)", "\"[\\\"--one\\\"]\""),
            ("harnesses.claude.args (new, continued)", long.as_str()),
            ("harnesses.claude.env.A (removed)", "\"1\""),
            ("plugins.app.public_url (new)", "\"wss://mac.example/v1\""),
            ("trust_project (new)", does("trust_project")),
        ] {
            assert!(one(title, detail), "{title}: {detail}");
        }
        let longer = format!("\"{}\"", "x".repeat(151));
        for (title, detail) in [
            ("Nothing changes", "none"),
            ("Nothing changes (new)", "press Confirm"),
            ("vms.dir (new)", longer.as_str()),
            ("All is well: vms.dir (new)", "\"/srv/vms\""),
            ("trust_project (new)", "agents can do nothing new"),
            ("secret_decide (new)", does("secret_decide")),
            ("Never", "nothing changes"),
            ("", ""),
        ] {
            assert!(!one(title, detail), "{title}: {detail}");
        }
        assert!(!worded(&[]));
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
