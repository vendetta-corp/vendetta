//! Retried commands (docs/protocol.md, "Retried commands"): the methods that
//! take a `request_id`, under which a worker runs each at most once.

/// The commands a caller may ask again, under the same `request_id`, after
/// an outcome it could not learn. Not here: reads and waits, which change
/// nothing; `service_call`, whose plugin may do anything and is asked once;
/// and a sandbox link's own `host_take` and `host_reply`, whose payloads may
/// hold a secret and are never written to disk.
pub const RETRIED: &[&str] = &[
    "send_message",
    "send_image",
    "deliver_first",
    "cancel_prompt",
    "create_agent",
    "resume_agent",
    "interrupt_agent",
    "close_agent",
    "close_idle_agent",
    "kill_agent",
    "restart_agent",
    "delete_agent",
    "delete_history",
    "rename_agent",
    "keep_agents",
    "mute_agents",
    "assign_agents",
    "release_agents",
    "set_managers",
    "set_team_updates",
    "quiet_schedule",
    "answer_agent_question",
    "answer_agent_approval",
    "answer_agent_dialog",
];

/// How a worker's answer ends while the first ask of a retried command
/// still runs: the same ID may be asked again for its result.
pub const STILL_RUNNING: &str = "is still running; ask again under the same ID for its result";
