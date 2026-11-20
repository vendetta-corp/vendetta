//! Codex's observer hooks: the events it runs `vendetta hook` on, and what
//! each says of the agent.

use serde_json::{Value, json};
use vendetta_protocol::{State, history::Activity};
use vendetta_provider::{HookSettings, HookStatus};

const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "Stop",
    "Interrupt",
    "SessionEnd",
];

pub(crate) const SETTINGS: HookSettings = HookSettings {
    variable: Some("CODEX_HOME"),
    folder: ".codex",
    file: "hooks.json",
    events: EVENTS,
    arguments: "hook --provider codex",
    handler: |command| json!({"type": "command", "command": command, "timeout": 3}),
    next: "Open /hooks in Codex to review and trust the new vendetta hooks.\nAlready-running sessions are detected through their live processes and transcripts.",
};

/// What `event` says, when it is of `thread` (the hook's own Codex thread),
/// never of another thread's.
pub(crate) fn status(event: &str, value: &Value, thread: Option<&str>) -> Option<HookStatus> {
    if thread.is_some_and(|thread| value["session_id"].as_str() != Some(thread)) {
        return None;
    }
    let tool = value["tool_name"].as_str().unwrap_or_default();
    match event {
        "SessionStart" => Some(HookStatus::new(
            State::Idle,
            "Ready for a prompt",
            Activity::Started,
        )),
        "UserPromptSubmit" => Some(HookStatus::new(
            State::Running,
            "Working",
            Activity::Working,
        )),
        "PreToolUse"
            if tool.contains("request_user_input")
                || value["tool_input"]
                    .to_string()
                    .contains("functions.request_user_input") =>
        {
            Some(HookStatus::new(
                State::Input,
                "Question needs an answer",
                Activity::Input,
            ))
        }
        "PreToolUse" | "PostToolUse" => Some(HookStatus::new(
            State::Running,
            format!("Tool: {tool}"),
            Activity::Working,
        )),
        "PermissionRequest" => Some(HookStatus::new(
            State::Approval,
            format!("Permission: {tool}"),
            Activity::Approval,
        )),
        "Stop" => Some(HookStatus::new(
            State::Input,
            "Turn complete · ready for you",
            Activity::Completed,
        )),
        "Interrupt" => Some(HookStatus::new(
            State::Idle,
            "Interrupted",
            Activity::Interrupted,
        )),
        "SessionEnd" => Some(HookStatus::new(
            State::Idle,
            "Session ended",
            Activity::Stopped,
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_question_and_completion_have_distinct_activities() {
        let activity = |event, value| status(event, &value, None).unwrap().activity;
        assert_eq!(activity("PermissionRequest", json!({})), Activity::Approval);
        assert_eq!(
            activity("PreToolUse", json!({"tool_name": "request_user_input"})),
            Activity::Input
        );
        assert_eq!(activity("Stop", json!({})), Activity::Completed);
    }

    #[test]
    fn events_of_a_foreign_thread_are_ignored() {
        let root = json!({"session_id": "root-thread", "tool_name": "Bash"});
        assert!(status("Stop", &root, Some("codex-parent")).is_none());
        assert_eq!(
            status("Stop", &root, Some("root-thread")).unwrap().state,
            State::Input
        );
    }
}
