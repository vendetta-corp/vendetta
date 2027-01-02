//! Where each method of the control socket runs when what it names is another
//! worker's or a sandbox's: one table of every method [`crate::schema`] lists.
//! The worker's fleet route and its sandbox route forward by it, and refuse a
//! call that names an agent they cannot reach. A method missing here fails
//! `every_method_says_where_it_runs`, so a new one is never answered by the
//! wrong worker unnoticed.

/// Who may make a call of an agent another worker or a sandbox runs. The worker
/// asked checks it: the one that runs the agent takes the call as its owner's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    /// Whoever may make it of this worker's own agents.
    Anyone,
    /// The owner, or this worker itself.
    OwnerOrWorker,
    Owner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// It runs where the agent or conversation it names does, which these
    /// arguments name: a handle (`id`) or keys.
    Agent(&'static [&'static str], Asker),
    /// This worker answers for the whole fleet: it merges the workers'
    /// listings, changes a record the coordinator shares, or asks the worker
    /// concerned itself.
    Fleet,
    /// It runs on the worker that gave the id it names, of a prompt, an alert,
    /// or a secret request, which these may ask of another's.
    Given(Asker),
    /// It runs on the worker whose conversation `conversation_key` names, which
    /// keeps what it is about and never passes it into a sandbox. Only for a
    /// plugin that speaks for the owner, such as the app.
    Kept,
    /// It runs on the worker `at` names, for the owner only (`jobs` for this
    /// worker's agents too, and what `[owner] agents_may` names where both
    /// workers let agents), else on this one.
    At,
    /// It is this worker's alone, and why.
    Here(&'static str),
}

/// The arguments that name agents, in any method.
pub const NAMES: &[&str] = &[
    "id",
    "conversation_key",
    "process_key",
    "key",
    "agent",
    "agents",
    "manager",
    "managers",
    "members",
    "previous",
    "current",
];

use Asker::{Anyone, Owner, OwnerOrWorker};
use Reach::{Agent, At, Fleet, Given, Here, Kept};

/// The reads of what an agent does now and whether it is there: small ones, so
/// a place that takes long to answer one hangs, where a transcript or a file
/// may only be slow to arrive.
pub const STATE_READS: &[&str] = &[
    "agent_commands",
    "agent_info",
    "agent_place",
    "conversation_unsaved",
    "idle_agent_status",
    "process_gone",
    "process_replaced",
    "read_agent",
    "read_agent_approval",
    "read_agent_dialog",
    "read_agent_progress",
    "read_agent_question",
    "read_agent_todos",
];

/// What another person's machine answers of an agent shared from it: everything
/// but stopping, deleting, and the sandbox's own, which stay with the sharer.
pub const SHARED: &[&str] = &[
    "agent_commands",
    "agent_info",
    "answer_agent_question",
    "interrupt_agent",
    "prepare_agent_messages",
    "read_agent_file_image",
    "read_agent_history",
    "read_agent_live",
    "read_agent_messages",
    "read_agent_page",
    "read_agent_progress",
    "read_agent_question",
    "read_agent_todos",
    "read_agent_jobs",
    "read_agent_tool",
    "resume_agent",
    "screen",
    "send_image",
    "send_message",
    "wait_for_agent",
];

/// The owner's to call: of plugins, only one that speaks for them (the app,
/// Telegram, Discord) may, wherever what it names runs. Who else may is each
/// method's own to say.
pub const OF_THE_OWNER: &[&str] = &[
    "adopt_declared",
    "answer_agent_approval",
    "answer_agent_dialog",
    "approve_project_item",
    "coordinator_invite",
    "coordinator_library",
    "coordinator_remove",
    "credential_approve",
    "credential_forget",
    "credential_sync",
    "delete_agent",
    "delete_history",
    "delete_selection",
    "ephemeral_agents",
    "host_create",
    "host_destroy",
    "host_start",
    "host_stop",
    "host_update",
    "keep_agents",
    "move_agent",
    "people_add",
    "people_connect",
    "people_master",
    "people_remove",
    "people_rename",
    "people_update",
    "project_set",
    "rollout_start",
    "sandbox_project_remove",
    "sandbox_recreate",
    "share",
    "sharing_search",
    "sharing_set",
    "start_declared",
    "take_back_deletion",
    "trust_project",
    "unshare",
    "worker_set_icon",
];

const ID: &[&str] = &["id"];
const ID_OR_CONVERSATION: &[&str] = &["id", "conversation_key"];

/// Every method, by where it runs.
const TABLE: &[(Reach, &[&str])] = &[
    (
        Agent(ID, Anyone),
        &[
            "agent_place",
            "answer_agent_question",
            "close_agent",
            "close_idle_agent",
            "idle_agent_status",
            "interrupt_agent",
            "kill_agent",
            "prepare_agent_messages",
            "read_agent",
            "read_agent_approval",
            "read_agent_dialog",
            "read_agent_history",
            "read_agent_live",
            "read_agent_messages",
            "read_agent_progress",
            "read_agent_question",
            "read_agent_todos",
            "restart_agent",
            "resume_agent",
            "send_image",
            "send_message",
            "wait_for_agent",
        ],
    ),
    (
        Agent(ID_OR_CONVERSATION, Anyone),
        &["agent_commands", "agent_info", "rename_agent"],
    ),
    (
        Agent(ID, Owner),
        &[
            "answer_agent_approval",
            "answer_agent_dialog",
            "read_agent_file",
            "read_agent_file_image",
            "read_agent_page",
            "screen",
            "stage_agent_file",
        ],
    ),
    (Agent(ID_OR_CONVERSATION, Owner), &["set_agent_choice"]),
    (
        Agent(&["conversation_key"], Owner),
        &["read_agent_jobs", "read_agent_tool"],
    ),
    (Agent(&["key"], Owner), &["agent_instructions"]),
    (
        Agent(&["agents"], Owner),
        &["ephemeral_agents", "keep_agents"],
    ),
    (Agent(&["agent"], Anyone), &["deliver_first"]),
    (Agent(&["process_key"], Anyone), &["process_gone"]),
    (
        Agent(&["previous", "current"], Anyone),
        &["process_replaced"],
    ),
    (
        Agent(&["conversation_key", "process_key"], Anyone),
        &["conversation_unsaved"],
    ),
    (Given(Anyone), &["prompts"]),
    (
        Given(OwnerOrWorker),
        &[
            "cancel_alert",
            "cancel_prompt",
            "edit_prompt",
            "hear_prompt",
            "queue_prompt",
        ],
    ),
    (Given(Owner), &["secret_decide"]),
    // Listings merged across the workers.
    (
        Fleet,
        &[
            "agent_notes",
            "alerts",
            "fleet_resources",
            "harness_limits",
            "launch_options",
            "list_agents",
            "list_history",
            "list_projects",
            "list_sandboxes",
            "list_workers",
            "live",
            "notifications",
            "overview",
            "project_files",
            "resources_snapshot",
            "schedule_history",
            "secret_requests",
            "services",
            "ui_contributions",
        ],
    ),
    // Records the coordinator keeps for every worker.
    (
        Fleet,
        &[
            "acknowledge_members",
            "agent_order",
            "assign_agents",
            "create_schedule",
            "delete_schedule",
            "disable_schedule",
            "enable_schedule",
            "list_order",
            "list_schedules",
            "mute_agents",
            "pins",
            "project_colors",
            "project_set",
            "release_agents",
            "schedule_snapshot",
            "set_agent_order",
            "set_managers",
            "set_pin",
            "set_team_choice",
            "set_team_updates",
            "take_back_deletion",
            "team",
            "teams",
            "update_schedule",
            "waiting_deletions",
        ],
    ),
    // The coordinator's own, asked over the link.
    (
        Fleet,
        &[
            "coordinator_invite",
            "coordinator_library",
            "coordinator_remove",
            "coordinator_status",
            "credential_approve",
            "credential_forget",
            "credential_list",
            "credential_sync",
            "list_releases",
            "plugin_install_confirm",
            "plugin_install_retry",
            "plugin_installs",
            "plugin_runs",
            "rollout_start",
            "rollout_status",
            "worker_set_icon",
        ],
    ),
    // Each asks the worker concerned itself.
    (
        Fleet,
        &[
            "create_agent",
            "delete_agent",
            "master_feed",
            "move_agent",
            "plugin_prompt",
            "read_final",
            "run_schedule",
            "service_call",
            "start_master",
            "trigger_schedule",
            "ui_call",
            "ui_page",
        ],
    ),
    (
        At,
        &[
            "adopt_declared",
            "approve_project_item",
            "host_create",
            "host_destroy",
            "host_list",
            "host_options",
            "host_start",
            "host_stop",
            "host_update",
            "jobs",
            "page_state",
            "read_page",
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
            "save_page_state",
            "start_declared",
            "trust_project",
        ],
    ),
    // Notes between people.
    (Kept, &["add_person_note", "chat_people", "person_notes"]),
    (
        Here("it acts on this machine's own terminals and windows"),
        &[
            "agent_in_window",
            "agent_location",
            "canvas_color",
            "chooser_focus_master",
            "chooser_shown",
            "confirm_master_start",
            "focus_agent",
            "focus_sandbox_agent",
            "focus_window",
            "list_tmux_sessions",
            "master_location",
            "open_project",
            "previous_agent",
            "window_viewports",
        ],
    ),
    (
        Here("`delete_agent` deletes another worker's conversation"),
        &[
            "delete_history",
            "delete_selection",
            "plan_history_deletion",
            "plan_selection",
        ],
    ),
    (
        Here("an agent asks it about itself, on its own worker"),
        &[
            "agent_key",
            "agent_plan",
            "alert",
            "caller_identity",
            "live_end",
            "live_set",
            "notify_reply",
            "secret_ask",
            "secret_caller",
            "secret_confirm",
            "secret_fill",
            "secret_request",
            "secret_reveal",
            "secret_run",
            "secret_save",
            "secret_save_check",
            "secret_search",
            "set_agent_plan",
        ],
    ),
    (
        Here("the scheduler asks it of the worker it runs beside"),
        &["quiet_schedule", "record_prompt"],
    ),
    (
        Here("a plugin tells or asks the worker that runs it"),
        &[
            "actions",
            "activity",
            "agent_note",
            "annotate_agents",
            "app_address",
            "bind_session_profile",
            "command_feed_take",
            "command_mode",
            "deletions_list",
            "deletions_recover_prepared",
            "deletions_transition",
            "deliver_notifications",
            "dictation_state",
            "expose_public",
            "expose_report",
            "expose_sync",
            "expose_targets",
            "git_report",
            "git_targets",
            "harness_call",
            "hold_alerts",
            "lease_fence",
            "notification_delivered",
            "picture_read",
            "pictures",
            "picture_report",
            "picture_targets",
            "plugin_offers",
            "plugin_secret_read",
            "plugin_secret_references",
            "plugin_secret_save",
            "plugin_secret_update",
            "provider_inherits",
            "provider_targets",
            "proxy_report",
            "proxy_sync",
            "proxy_target",
            "proxy_targets",
            "public_address",
            "raise_event",
            "report_dictation",
            "report_health",
            "report_shown",
            "secret_approvals_confirmed",
            "secret_config",
            "secret_confirmed",
            "service_reply",
            "service_take",
            "set_actions",
            "set_command_mode",
            "set_harness",
            "set_providers",
            "set_services",
            "share_items_report",
            "subscribe",
            "tailnet",
            "test_notification",
            "tools_caller",
            "tools_report",
            "tools_status",
            "tools_targets",
            "ui_remove_page",
            "ui_reply",
            "ui_set_contributions",
            "ui_set_page",
            "ui_take",
        ],
    ),
    (
        Here("a plugin's own command runs on this machine or a sandbox's host"),
        &["plugin_call"],
    ),
    (
        Here("it sets the reserved keys for this server's own page-letter assignment"),
        &["ui_page_keys"],
    ),
    (
        Here("a sandbox's host or the coordinator asks it over its link"),
        &[
            "agent_known",
            "chat_stands",
            "chat_takes",
            "claude_push",
            "claude_sync",
            "delete_bound_chats",
            "group_file",
            "group_kept",
            "group_leave",
            "group_member",
            "group_person",
            "group_read",
            "group_stop",
            "group_turn",
            "host_calls",
            "host_reply",
            "host_take",
            "remote_service_call",
            "schedule_remove",
            "schedule_sync",
            "schedule_upsert",
            "set_declared",
            "take_waiting",
            "team_update",
            "transcript_part",
        ],
    ),
    // docs/dev/coordinator.md, "Behavior to preserve".
    (
        Here("people and shares stay on the admin's worker"),
        &[
            "leave_share",
            "people",
            "people_add",
            "people_connect",
            "people_master",
            "people_overview",
            "people_remove",
            "people_remove_plan",
            "people_rename",
            "people_update",
            "share",
            "shares",
            "sharing_search",
            "sharing_set",
            "sharing_sources",
            "unshare",
        ],
    ),
    (
        Here("a person's own worker asks the host's for the groups they are in, over their link"),
        &[
            "person_group_file",
            "person_group_leave",
            "person_group_read",
            "person_group_send",
            "person_group_stop",
            "person_groups",
        ],
    ),
    (
        Here("a computer reads its own message log alone; the coordinator has the copies"),
        &[
            "chat_log",
            "chat_log_changes",
            "chat_log_chats",
            "chat_log_file",
            "chat_log_page",
            "chat_log_row",
        ],
    ),
    (
        Here(
            "the coordinator keeps the groups of the workers that joined it; one joined to none, its own",
        ),
        &[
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
        ],
    ),
    (
        Here("it is this worker's own library, login, policy, or state"),
        &[
            "auto_delete_plan",
            "check_links",
            "check_project_file",
            "claude_login",
            "config_reload",
            "git_login",
            "harness_logo",
            "harnesses",
            "hello",
            "mcp_add",
            "mcp_import",
            "mcp_list",
            "mcp_login_begin",
            "mcp_login_finish",
            "mcp_remove",
            "owner_agents",
            "owner_agents_confirm",
            "preview_schedule",
            "scheduler_status",
            "secret_audit",
            "secret_grants",
            "secret_policy",
            "secret_policy_confirm",
            "secret_policy_set",
            "secret_revoke",
            "secret_status",
            "skill_import",
            "skill_install",
            "skill_list",
            "skill_remove",
            "skill_review",
            "skill_update",
            "skip_set",
            "start_scheduler",
            "stop_scheduler",
            "tools_harness_import",
            "worker_memory",
            "worker_status",
            "workflow_effective",
            "workflow_install",
            "workflow_remove",
            "workflow_review",
            "workflow_set",
            "workflow_update",
            "workflows",
        ],
    ),
];

/// Where `method` runs; `None` for no method of the control socket.
pub fn reach(method: &str) -> Option<Reach> {
    TABLE
        .iter()
        .find(|(_, methods)| methods.contains(&method))
        .map(|(reach, _)| *reach)
}

/// Every method of an agent's, with the arguments that name it and who may
/// make it of another worker's.
pub fn of_agents() -> impl Iterator<Item = (&'static str, &'static [&'static str], Asker)> {
    TABLE.iter().flat_map(|(reach, methods)| {
        let named = match reach {
            Agent(names, asker) => Some((*names, *asker)),
            _ => None,
        };
        methods
            .iter()
            .filter_map(move |method| named.map(|(names, asker)| (*method, names, asker)))
    })
}

/// Every method that runs on the worker `at` names.
pub fn at_a_worker() -> impl Iterator<Item = &'static str> {
    TABLE
        .iter()
        .filter(|(reach, _)| *reach == At)
        .flat_map(|(_, methods)| methods.iter().copied())
}

/// The reads: a call of one leaves everything as it was.
pub fn is_read_method(name: &str) -> bool {
    reads_recent_scan(name)
        || matches!(
            name,
            "agent_commands"
                | "agent_in_window"
                | "app_snapshot"
                | "auto_delete_plan"
                | "caller_identity"
                | "chat_log"
                | "chat_log_changes"
                | "chat_log_chats"
                | "chat_log_file"
                | "chat_log_page"
                | "chat_log_row"
                | "chat_people"
                | "check_links"
                | "check_project_file"
                | "conversation_unsaved"
                | "coordinator_status"
                | "deletions_list"
                | "expose_targets"
                | "fleet_resources"
                | "harness_limits"
                | "harness_logo"
                | "harnesses"
                | "launch_options"
                | "list_tmux_sessions"
                | "list_workers"
                | "notifications"
                | "page_state"
                | "person_notes"
                | "picture_targets"
                | "pictures"
                | "pins"
                | "plugin_offers"
                | "plugin_runs"
                | "waiting_deletions"
                | "preview_schedule"
                | "read_page"
                | "process_gone"
                | "process_replaced"
                | "project_files"
                | "prompts"
                | "read_agent"
                | "sandbox_projects"
                | "sandbox_stats"
                | "schedule_snapshot"
                | "screen"
                | "service_call"
                | "admin_service_call"
                | "proxy_call"
                | "service_reply"
                | "service_take"
                | "services"
                | "shares_with_me"
                | "team"
                | "tools_targets"
                | "ui_contributions"
                | "ui_page"
                | "ui_set_page"
                | "worker_status"
        )
}

/// Whether a call of another worker's changes nothing here, so that asking it
/// twice is as good as once: the reads above, and those of its own machine.
pub fn changes_nothing(method: &str) -> bool {
    is_read_method(method)
        || matches!(
            method,
            "agent_instructions"
                | "agent_place"
                | "host_list"
                | "host_options"
                | "jobs"
                | "prepare_agent_messages"
                | "read_agent_file"
                | "read_agent_file_image"
                | "read_final"
                | "sandbox_project_remove_plan"
                | "sandbox_runtimes"
                | "wait_for_agent"
        )
}

/// The reads a connection serves on a recent scan (`Control::read`):
/// they change nothing, and each checks again freshly what it then reads
/// of one agent. Writes, waits for an agent to appear, and `read_agent`,
/// which says whether an agent takes input now, scan afresh.
pub fn reads_recent_scan(method: &str) -> bool {
    matches!(
        method,
        "list_agents"
            | "list_history"
            | "list_order"
            | "list_projects"
            | "list_sandboxes"
            | "agent_info"
            | "overview"
            | "teams"
            | "people_overview"
            | "idle_agent_status"
            | "project_colors"
            | "read_agent_history"
            | "read_agent_live"
            | "read_agent_messages"
            | "read_agent_progress"
            | "read_agent_jobs"
            | "read_agent_tool"
            | "read_agent_todos"
            | "read_agent_question"
            | "read_agent_approval"
            | "read_agent_dialog"
            | "read_agent_page"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::typed_methods;
    use std::collections::BTreeSet;

    #[test]
    fn every_method_says_where_it_runs() {
        let mut placed = BTreeSet::new();
        for method in TABLE.iter().flat_map(|(_, methods)| methods.iter()) {
            assert!(placed.insert(*method), "{method} is placed twice");
        }
        let methods: BTreeSet<&str> = crate::schema::methods().into_iter().collect();
        let missing: Vec<_> = methods.difference(&placed).collect();
        assert!(
            missing.is_empty(),
            "say in TABLE where these run when what they name is another worker's or a sandbox's: {missing:?}"
        );
        let stale: Vec<_> = placed.difference(&methods).collect();
        assert!(stale.is_empty(), "no method of the socket: {stale:?}");
    }

    /// The arguments `method` takes, of its schema.
    fn arguments(method: &str) -> BTreeSet<String> {
        let (_, describe) = typed_methods()
            .into_iter()
            .find(|(typed, _)| *typed == method)
            .unwrap();
        let mut generator = schemars::generate::SchemaSettings::draft2020_12().into_generator();
        let (arguments, _) = describe(&mut generator);
        // Arguments two methods share are behind a reference.
        let shared = arguments["$ref"]
            .as_str()
            .and_then(|to| generator.definitions().get(to.rsplit('/').next()?));
        shared.unwrap_or(&arguments)["properties"]
            .as_object()
            .map(|taken| taken.keys().cloned().collect())
            .unwrap_or_default()
    }

    #[test]
    fn a_method_takes_the_arguments_that_say_where_it_runs() {
        for (method, names, _) in of_agents() {
            let taken = arguments(method);
            for name in names {
                assert!(NAMES.contains(name), "{method}: {name} is not in NAMES");
                assert!(taken.contains(*name), "{method} takes no {name}: {taken:?}");
            }
        }
        for method in at_a_worker() {
            assert!(arguments(method).contains("at"), "{method} takes no at");
        }
    }

    /// The methods that take an argument agents are named by and are not in an
    /// [`Agent`] row, each looked at: nothing else sends such a call to the
    /// agent's worker.
    const REVIEWED: &[&[&str]] = &[
        // An agent's, and this worker's alone or kept by its worker, as its row says.
        &[
            "add_person_note",
            "adopt_declared",
            "agent_known",
            "agent_note",
            "alert",
            "bind_session_profile",
            "chat_people",
            "chat_stands",
            "chat_takes",
            "take_waiting",
            "confirm_master_start",
            "focus_agent",
            "focus_sandbox_agent",
            "group_add",
            "group_create",
            "group_file",
            "group_member",
            "group_read",
            "group_stop",
            "group_turn",
            "live_end",
            "live_set",
            "person_notes",
            "picture_read",
            "plan_history_deletion",
            "plan_selection",
            "quiet_schedule",
            "record_prompt",
            "report_shown",
            "team_update",
            "transcript_part",
        ],
        // An agent's, which its handler sends on or the coordinator records.
        &[
            "acknowledge_members",
            "assign_agents",
            "create_agent",
            "delete_agent",
            "list_history",
            "move_agent",
            "mute_agents",
            "plugin_prompt",
            "prompts",
            "release_agents",
            "set_agent_order",
            "set_managers",
            "set_pin",
            "set_team_choice",
            "set_team_updates",
            "take_back_deletion",
            "team",
        ],
        // The argument names something else, such as a schedule or a share.
        &[
            "approve_project_item",
            "cancel_alert",
            "chat_log_row",
            "coordinator_library",
            "coordinator_remove",
            "create_schedule",
            "delete_schedule",
            "deletions_recover_prepared",
            "deletions_transition",
            "disable_schedule",
            "enable_schedule",
            "expose_report",
            "git_report",
            "harness_logo",
            "leave_share",
            "notification_delivered",
            "plugin_install_confirm",
            "plugin_install_retry",
            "project_set",
            "proxy_report",
            "run_schedule",
            "schedule_history",
            "schedule_remove",
            "start_declared",
            "tools_report",
            "trigger_schedule",
            "trust_project",
            "unshare",
            "update_schedule",
            "worker_set_icon",
            "workflow_set",
        ],
    ];

    /// Arguments that list agents or conversations inside their own records,
    /// as `plan_selection` does.
    const LISTS: &[&str] = &["targets", "entries", "scopes"];

    #[test]
    fn a_method_that_may_name_an_agent_is_an_agents_or_reviewed() {
        let reviewed: BTreeSet<&str> = REVIEWED.iter().copied().flatten().copied().collect();
        let may_name: BTreeSet<&str> = TABLE
            .iter()
            .filter(|(reach, _)| !matches!(reach, Agent(..)))
            .flat_map(|(_, methods)| methods.iter().copied())
            .filter(|method| {
                arguments(method)
                    .iter()
                    .any(|name| NAMES.iter().chain(LISTS).any(|known| known == name))
            })
            .collect();
        let missed: Vec<_> = may_name.difference(&reviewed).collect();
        assert!(
            missed.is_empty(),
            "these may name another worker's agent, which only an Agent row sends there; \
             give them one, or add them to REVIEWED: {missed:?}"
        );
        let stale: Vec<_> = reviewed.difference(&may_name).collect();
        assert!(stale.is_empty(), "no longer to review: {stale:?}");
    }
}
