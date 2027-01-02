//! An agent asks the owner to run an owner-only method (`secret_run`,
//! docs/protocol.md): a card in its chat shows the method and its exact
//! arguments, the method runs once, as the owner, only when they allow it,
//! and what it answers goes back to the agent. Approvals, secrets, and
//! sharing are never run this way (`delegated::never_asked`).

use super::delegated::never_asked;
use super::methods::{Control, dispatches};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::atomic::AtomicBool;
use vendetta_protocol::rpc::coordinator::{FleetInstall, FleetInstalls, InstallState};
use vendetta_protocol::secrets::{AgentRef, RequestState, SecretRunAnswer, SecretRunArgs};
use vendetta_secrets::{Command, Secrets};

/// A card line's title and detail show whole: longer ones are refused.
const MAX_TITLE: usize = 100;
const MAX_DETAIL: usize = 200;
/// Argument lines a card carries at most.
const MAX_LINES: usize = 24;

/// Methods whose arguments name a handle this connection's `list_agents` or
/// `list_history` gave: a one-shot call has none, so they cannot be asked for.
const HANDLES: &[&str] = &[
    "agent_commands",
    "agent_info",
    "agent_place",
    "agent_plan",
    "bind_session_profile",
    "close_agent",
    "close_idle_agent",
    "confirm_master_start",
    "focus_agent",
    "idle_agent_status",
    "interrupt_agent",
    "kill_agent",
    "plan_history_deletion",
    "prepare_agent_messages",
    "read_agent",
    "read_agent_approval",
    "read_agent_dialog",
    "read_agent_file",
    "read_agent_file_image",
    "read_agent_history",
    "read_agent_live",
    "read_agent_messages",
    "read_agent_page",
    "read_agent_progress",
    "read_agent_question",
    "read_agent_todos",
    "rename_agent",
    "restart_agent",
    "resume_agent",
    "screen",
    "send_message",
    "set_agent_choice",
    "set_agent_plan",
    "stage_agent_file",
    "wait_for_agent",
];

/// Methods that answer only the caller they serve (a supervised plugin, the
/// coordinator's or a sandbox's link, an agent, or a coordinator), so running
/// them as the owner on an ask never succeeds.
const NOT_AS_OWNER: &[&str] = &[
    "chat_stands",
    "chat_takes",
    "take_waiting",
    "coordinator_invite",
    "coordinator_library",
    "coordinator_remove",
    "delete_bound_chats",
    "deletions_list",
    "deletions_recover_prepared",
    "deletions_transition",
    "group_file",
    "group_kept",
    "group_leave",
    "group_member",
    "group_person",
    "group_read",
    "group_stop",
    "group_turn",
    "list_releases",
    "master_feed",
    "notify_reply",
    "rollout_start",
    "rollout_status",
    "set_declared",
    "team_update",
    "trigger_schedule",
];

/// Whether an agent may ask the owner to run `method`: one the worker's
/// control dispatches, that takes no connection handle, runs as the owner,
/// and is not among those that stay the owner's (`delegated::never_asked`).
pub(crate) fn askable(method: &str) -> bool {
    dispatches(method)
        && !never_asked(method)
        && !HANDLES.contains(&method)
        && !NOT_AS_OWNER.contains(&method)
}

/// Whether `c` shows nothing or changes direction, so a card line could read
/// as something its text is not.
fn disguised(c: char) -> bool {
    let shapes_the_last = matches!(c, '\u{FE00}'..='\u{FE0F}');
    c.is_control() || shapes_the_last || vendetta_kit::secret_card::hidden(c)
}

/// Whether the card shows `text` as it is: apps collapse runs of white space
/// to one space and trim, and hide some characters.
fn faithful(text: &str) -> bool {
    !text.chars().any(disguised)
        && !text.chars().any(|c| c.is_whitespace() && c != ' ')
        && !text.starts_with(' ')
        && !text.ends_with(' ')
        && !text.contains("  ")
}

/// One card line, refused if the card would not show it as it is.
fn line(title: &str, detail: &str) -> Result<(String, String)> {
    ensure!(
        title.chars().count() <= MAX_TITLE && detail.chars().count() <= MAX_DETAIL,
        "{title}: too long to show whole on a card (at most {MAX_DETAIL} characters); \
         the owner must run it themselves"
    );
    ensure!(
        faithful(title) && faithful(detail),
        "{title}: holds spacing or characters a card would not show as they are; \
         the owner must run it themselves"
    );
    Ok((title.to_owned(), detail.to_owned()))
}

/// Words from a worker or a plugin that may be long or odd, for a line the
/// owner reads but nothing depends on.
fn plain(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|c| !disguised(*c) || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.chars().count() <= MAX_DETAIL {
        return text;
    }
    let mut cut: String = text.chars().take(MAX_DETAIL - 1).collect();
    cut.push('…');
    cut
}

/// The card's lines for `method` and `params`: one for the method and one per argument,
/// as compact JSON.
fn lines(method: &str, params: &Value) -> Result<Vec<(String, String)>> {
    let mut lines = vec![line("Method", method)?];
    if let Some(object) = params.as_object() {
        ensure!(
            object.len() <= MAX_LINES,
            "{} arguments: a card shows at most {MAX_LINES}; the owner must run it themselves",
            object.len()
        );
        for (key, value) in object {
            lines.push(line(key, &value.to_string())?);
        }
    }
    Ok(lines)
}

/// The fleet install an agent asks to confirm: what the owner must see and
/// the card's hash covers (its plugin, source, commit and asks), and each
/// worker's state, which moves and so is shown but never hashed.
type Lines = Vec<(String, String)>;

fn fleet(entry: &FleetInstall) -> Result<(Lines, Lines)> {
    ensure!(
        !entry.confirmed,
        "Fleet install {} is confirmed already",
        entry.id
    );
    ensure!(
        !entry.commit.is_empty(),
        "Fleet install {} has no commit read yet; `vendetta plugin fleet list` shows when it has",
        entry.id
    );
    let mut fixed = vec![
        line("Plugin", &entry.plugin)?,
        line("From", &entry.source)?,
        line("Commit", &entry.commit)?,
    ];
    for ask in &entry.asks {
        fixed.push(line("It asks for", ask)?);
    }
    let workers = entry
        .workers
        .iter()
        .map(|worker| {
            let state = match &worker.state {
                InstallState::NeedsConfirm => "waits for you".to_owned(),
                InstallState::Installing => "installing".to_owned(),
                InstallState::Installed => "installed".to_owned(),
                InstallState::Failed { reason } => format!("failed: {reason}"),
                InstallState::Keeps { source } => format!("keeps its own copy from {source}"),
            };
            (plain(&worker.name), plain(&state))
        })
        .collect();
    Ok((fixed, workers))
}

/// The compiled argument validator of each method asked for, built once.
fn validator(method: &str) -> Result<std::sync::Arc<jsonschema::Validator>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static DOCUMENT: OnceLock<Value> = OnceLock::new();
    static VALIDATORS: OnceLock<Mutex<HashMap<String, Arc<jsonschema::Validator>>>> =
        OnceLock::new();
    let cache = VALIDATORS.get_or_init(Default::default);
    if let Some(found) = cache.lock().unwrap().get(method) {
        return Ok(found.clone());
    }
    let document = DOCUMENT.get_or_init(vendetta_protocol::schema::control);
    let Some(entry) = document["methods"]
        .as_array()
        .and_then(|methods| methods.iter().find(|entry| entry["name"] == method))
    else {
        bail!("Unknown method {method}");
    };
    let mut schema = entry["x-arguments"].clone();
    schema["components"] = document["components"].clone();
    let built = Arc::new(jsonschema::validator_for(&schema)?);
    cache
        .lock()
        .unwrap()
        .insert(method.to_owned(), built.clone());
    Ok(built)
}

/// Checks `params` against the method's own arguments, as the worker reads them.
fn valid(method: &str, params: &Value) -> Result<()> {
    validator(method)?
        .validate(params)
        .map_err(|error| anyhow::anyhow!("{method} does not take these arguments: {error}"))
}

/// Where the card reads the coordinator's fleet installs from.
pub(crate) type Installs<'a> = &'a dyn Fn(&mut Control) -> Result<FleetInstalls>;

fn coordinator_installs(owner: &mut Control) -> Result<FleetInstalls> {
    Ok(serde_json::from_value(
        owner.call("plugin_installs", json!({}))?,
    )?)
}

/// The card for `method` with `params`, its hash covering everything the
/// owner's yes depends on.
fn command(
    owner: &mut Control,
    installs: Installs,
    method: &str,
    params: &Value,
) -> Result<Command> {
    let (title, hashed, shown) = if method == "plugin_install_confirm" {
        let id = params["id"].as_u64();
        let Some(id) = id else {
            bail!("plugin_install_confirm takes {{id}}");
        };
        let installs = installs(owner)?;
        let Some(entry) = installs.entries.iter().find(|entry| entry.id == id) else {
            bail!("No fleet install {id}: `vendetta plugin fleet list` shows them");
        };
        let (fixed, workers) = fleet(entry)?;
        (
            format!(
                "installing {} on every worker that turns it on",
                entry.plugin
            ),
            fixed,
            workers,
        )
    } else {
        (
            format!("running {method}"),
            lines(method, params)?,
            Vec::new(),
        )
    };
    let mut hash = Sha256::new();
    hash.update(method.as_bytes());
    hash.update([0]);
    hash.update(params.to_string().as_bytes());
    for (title, detail) in &hashed {
        hash.update([0]);
        hash.update(title.as_bytes());
        hash.update([0]);
        hash.update(detail.as_bytes());
    }
    Ok(Command {
        title,
        hash: hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        changes: hashed.into_iter().chain(shown).collect(),
    })
}

/// `secret_run` for `agent`: the card, then the run once it is allowed.
pub(crate) fn serve(
    control: &mut Control,
    secrets: &Secrets,
    agent: &AgentRef,
    params: Value,
    stop: &AtomicBool,
) -> Result<Value> {
    serve_with(control, secrets, agent, params, stop, &coordinator_installs)
}

/// [`serve`], reading fleet installs from `installs`.
pub(crate) fn serve_with(
    control: &mut Control,
    secrets: &Secrets,
    agent: &AgentRef,
    params: Value,
    stop: &AtomicBool,
    installs: Installs,
) -> Result<Value> {
    let args: SecretRunArgs =
        serde_json::from_value(if params.is_null() { json!({}) } else { params })
            .map_err(|error| anyhow::anyhow!("Invalid arguments: {error}"))?;
    let method = args.method.trim();
    ensure!(
        !never_asked(method),
        "owner_only: {method} is never run on an agent's ask: approvals, secrets and sharing stay \
         yours to decide at the prompt or its card"
    );
    ensure!(
        dispatches(method),
        "{method} is not a method an agent can ask the owner to run"
    );
    ensure!(
        !NOT_AS_OWNER.contains(&method),
        "{method} answers only the caller it serves (a plugin, a link, an agent or a coordinator), \
         so it cannot run as the owner on an ask"
    );
    ensure!(
        askable(method),
        "{method} takes a handle from this connection's list_agents or list_history, which a \
         one-shot ask has none of; ask for it by key where it takes one, or the owner runs it"
    );
    let arguments = match args.params {
        None | Some(Value::Null) => json!({}),
        Some(arguments) if arguments.is_object() => arguments,
        Some(_) => bail!("params is an object: the method's arguments"),
    };
    valid(method, &arguments)?;
    let mut owner = control.as_owner();
    let card = command(&mut owner, installs, method, &arguments)?;
    let asked =
        secrets.command_request(agent, &card, args.wait_ms, args.request.as_deref(), stop)?;
    let answer = |state, result| SecretRunAnswer {
        state,
        request: asked.request.clone(),
        result,
    };
    let done = match asked.state {
        RequestState::Granted => {
            // What the owner allowed is what runs: a card that no longer shows
            // the command as it is now ends here.
            let now = command(&mut owner, installs, method, &arguments)?;
            ensure!(
                now.hash == card.hash,
                "secrets_expired: {method} changed since the owner saw it; ask again"
            );
            ensure!(
                asked
                    .request
                    .as_deref()
                    .is_some_and(|id| secrets.claim_command(id)),
                "secrets_expired: the owner's yes for {method} was used already; ask again"
            );
            let title = agent.title.as_deref().unwrap_or("an agent");
            let outcome = owner.call(method, arguments);
            match &outcome {
                Ok(_) => {
                    eprintln!(
                        "Owner: ran {method} for {title} ({}) as the owner allowed on its card",
                        agent.conversation_key
                    );
                    vendetta_agents::agents::annotations::worker_note(
                        &agent.conversation_key,
                        &format!("Ran {method} as you allowed on its card"),
                    );
                }
                Err(error) => {
                    eprintln!(
                        "Owner: {method} for {title} ({}), allowed on its card, failed",
                        agent.conversation_key
                    );
                    let why = plain(&format!("{error:#}"));
                    vendetta_agents::agents::annotations::worker_note(
                        &agent.conversation_key,
                        &format!("{method} failed after you allowed it on its card: {why}"),
                    );
                }
            }
            answer(RequestState::Granted, Some(outcome?))
        }
        state => answer(state, None),
    };
    Ok(serde_json::to_value(done)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::rpc::coordinator::FleetInstallWorker;

    fn entry() -> FleetInstall {
        FleetInstall {
            id: 4,
            plugin: "notes".into(),
            source: "me/notes".into(),
            commit: "0123456789abcdef".into(),
            asks: vec!["Runs `./notes` as you".into()],
            confirmed: false,
            retry: 0,
            workers: vec![FleetInstallWorker {
                id: "a".into(),
                name: "arch".into(),
                state: InstallState::NeedsConfirm,
            }],
        }
    }

    /// Every method the schema lists is placed: asked for, never asked, takes a
    /// handle, or not dispatched by the control. A new method fails here until
    /// it is placed deliberately in `ASKABLE`, `HANDLES`, or the never lists.
    #[test]
    fn every_method_is_placed_deliberately() {
        const ASKABLE: &[&str] = &[
            "acknowledge_members",
            "adopt_declared",
            "agent_in_window",
            "agent_instructions",
            "agent_location",
            "agent_order",
            "approve_project_item",
            "assign_agents",
            "auto_delete_plan",
            "cancel_prompt",
            "canvas_color",
            "caller_identity",
            "check_links",
            "check_project_file",
            "conversation_unsaved",
            "coordinator_status",
            "create_agent",
            "create_schedule",
            "delete_agent",
            "delete_history",
            "delete_schedule",
            "delete_selection",
            "deliver_first",
            "disable_schedule",
            "edit_prompt",
            "enable_schedule",
            "ephemeral_agents",
            "fleet_resources",
            "focus_window",
            "harness_call",
            "harness_limits",
            "harness_logo",
            "harnesses",
            "hear_prompt",
            "host_create",
            "host_destroy",
            "host_list",
            "host_options",
            "host_start",
            "host_stop",
            "host_update",
            "jobs",
            "keep_agents",
            "launch_options",
            "list_agents",
            "list_history",
            "list_order",
            "list_projects",
            "list_schedules",
            "list_tmux_sessions",
            "list_workers",
            "master_location",
            "move_agent",
            "mute_agents",
            "open_project",
            "overview",
            "owner_agents",
            "people_add",
            "people_connect",
            "people_master",
            "people_overview",
            "people_remove",
            "people_remove_plan",
            "people_rename",
            "people_update",
            "pins",
            "plan_selection",
            "plugin_install_confirm",
            "plugin_install_retry",
            "plugin_installs",
            "plugin_runs",
            "preview_schedule",
            "previous_agent",
            "process_gone",
            "process_replaced",
            "project_colors",
            "project_files",
            "project_set",
            "queue_prompt",
            "read_agent_jobs",
            "read_agent_tool",
            "read_final",
            "read_page",
            "page_state",
            "save_page_state",
            "quiet_schedule",
            "record_prompt",
            "release_agents",
            "resources_snapshot",
            "run_schedule",
            "sandbox_fetch",
            "sandbox_project_create",
            "sandbox_project_finish",
            "sandbox_project_remove",
            "sandbox_project_remove_plan",
            "sandbox_projects",
            "sandbox_recreate",
            "sandbox_runtimes",
            "sandbox_start",
            "sandbox_stats",
            "sandbox_stop",
            "sandbox_update",
            "sandboxes_update_all",
            "schedule_history",
            "schedule_snapshot",
            "schedule_sync",
            "scheduler_status",
            "set_agent_order",
            "skill_list",
            "skill_review",
            "mcp_list",
            "set_managers",
            "set_pin",
            "set_team_choice",
            "set_team_updates",
            "start_declared",
            "start_master",
            "start_scheduler",
            "stop_scheduler",
            "take_back_deletion",
            "team",
            "teams",
            "trust_project",
            "update_schedule",
            "waiting_deletions",
            "window_viewports",
            "worker_memory",
            "worker_set_icon",
            "worker_status",
            "workflow_effective",
            "workflow_install",
            "workflow_remove",
            "workflow_review",
            "workflow_set",
            "workflow_update",
            "workflows",
        ];
        let asked: Vec<&str> = vendetta_protocol::schema::methods()
            .into_iter()
            .filter(|method| askable(method))
            .collect();
        let mut placed: Vec<&str> = ASKABLE.to_vec();
        placed.sort_unstable();
        placed.dedup();
        // Dispatched here: placed. Not dispatched: server-only, never asked.
        assert_eq!(
            asked, placed,
            "a method was added or moved: place it in ASKABLE, HANDLES, or the never lists"
        );
        for method in HANDLES {
            assert!(dispatches(method) || !askable(method), "{method}");
        }
        for never in [
            "answer_agent_approval",
            "answer_agent_dialog",
            "answer_agent_question",
            "owner_agents_confirm",
            "credential_approve",
            "credential_sync",
            "credential_list",
            "credential_forget",
            "sharing_set",
            "sharing_search",
            "sharing_sources",
            "secret_decide",
            "secret_policy_confirm",
            "secret_run",
            "secret_confirm",
            "skill_import",
            "mcp_import",
            "tools_harness_import",
        ] {
            assert!(!askable(never), "{never}");
        }
        for not_owner in [
            "coordinator_invite",
            "coordinator_library",
            "coordinator_remove",
            "delete_bound_chats",
            "deletions_list",
            "deletions_recover_prepared",
            "deletions_transition",
            "list_releases",
            "master_feed",
            "notify_reply",
            "rollout_start",
            "rollout_status",
            "set_declared",
            "team_update",
            "trigger_schedule",
        ] {
            assert!(!askable(not_owner), "{not_owner}");
        }
        for server_only in [
            "service_call",
            "plugin_call",
            "ui_call",
            "send_image",
            "hello",
        ] {
            assert!(!askable(server_only), "{server_only}");
        }
        for method in vendetta_base::settings::owner::DELEGABLE {
            assert!(askable(method), "{method}");
        }
    }

    #[test]
    fn arguments_are_checked_against_the_methods_own() {
        assert!(valid("plugin_install_confirm", &json!({"id": 4})).is_ok());
        assert!(valid("plugin_install_confirm", &json!({"id": "4"})).is_err());
        assert!(valid("plugin_install_confirm", &json!({"id": 4, "x": 1})).is_err());
        assert!(valid("workflow_install", &json!({"source": "/tmp/a"})).is_ok());
        assert!(valid("workflow_install", &json!({})).is_err());
    }

    #[test]
    fn a_pending_fleet_install_shows_what_it_installs_and_asks_for() {
        let mut entry = entry();
        let (fixed, workers) = fleet(&entry).unwrap();
        let titles: Vec<&str> = fixed.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(titles, ["Plugin", "From", "Commit", "It asks for"]);
        assert_eq!(workers, [("arch".to_owned(), "waits for you".to_owned())]);
        // A worker's state moves and a long failure shows cut: neither is in the hash or a refusal.
        entry.workers[0].state = InstallState::Failed {
            reason: format!("line\none {}", "x".repeat(400)),
        };
        let (again, workers) = fleet(&entry).unwrap();
        assert_eq!(fixed, again);
        assert!(workers[0].1.chars().count() <= MAX_DETAIL && !workers[0].1.contains('\n'));
        // Another commit is another card; an entry with none, or confirmed, has none.
        entry.commit = "fedcba9876543210".into();
        assert_ne!(fixed, fleet(&entry).unwrap().0);
        entry.commit.clear();
        assert!(fleet(&entry).is_err());
        let mut done = self::entry();
        done.confirmed = true;
        assert!(fleet(&done).is_err());
    }

    #[test]
    fn a_card_shows_every_argument_as_it_is_or_is_refused() {
        let shown = lines("trust_project", &json!({"folder": "/tmp/a", "n": 1})).unwrap();
        assert_eq!(
            shown,
            [
                ("Method".to_owned(), "trust_project".to_owned()),
                ("folder".to_owned(), "\"/tmp/a\"".to_owned()),
                ("n".to_owned(), "1".to_owned()),
            ]
        );
        for odd in [
            json!({"a": "x".repeat(300)}),
            json!({"a": "gone\u{202e}fdp"}),
            json!({"a": "gone\u{fe0f}"}),
            json!({"a": "a\u{a0}b"}),
            json!({"a": "a\u{3000}b"}),
            json!({"a": "a   b"}),
            json!({" a": "b"}),
        ] {
            assert!(lines("m", &odd).is_err(), "{odd}");
        }
        let many: serde_json::Map<String, Value> = (0..=MAX_LINES)
            .map(|n| (format!("k{n}"), json!(n)))
            .collect();
        assert!(lines("m", &Value::Object(many)).is_err());
    }
}
