//! What a Codex rollout says of its agent's status: its event and response
//! records, as Codex writes them while it works.

use serde_json::Value;
use vendetta_protocol::State;
use vendetta_provider::{Observed, StatusRecords};

/// A rollout's status as read so far.
#[derive(Default)]
pub(crate) struct Rollout {
    status: Option<Observed>,
    /// The call of a question awaiting its answer.
    pending_input: Option<String>,
}

impl StatusRecords for Rollout {
    fn header(&mut self, record: &Value) -> Option<(String, bool)> {
        let payload = &record["payload"];
        let id = payload["id"].as_str()?.to_owned();
        let root = payload["source"]
            .as_str()
            .is_some_and(|source| matches!(source, "cli" | "exec"));
        Some((id, root))
    }

    fn observe(&mut self, record: &Value) {
        self.event(record);
    }

    fn status(&self) -> Option<Observed> {
        self.status.clone()
    }
}

impl Rollout {
    fn event(&mut self, value: &Value) {
        let p = &value["payload"];
        let kind = p["type"].as_str().unwrap_or_default();
        let mut next = None;
        let mut question_pending = false;
        match value["type"].as_str().unwrap_or_default() {
            "event_msg" => match kind {
                "task_started" | "user_message" => {
                    self.pending_input = None;
                    next = Some((State::Running, "Working".into()));
                }
                "task_complete" | "task_completed" => {
                    self.pending_input = None;
                    next = Some((State::Input, "Turn complete · ready for you".into()));
                }
                "turn_aborted" => {
                    self.pending_input = None;
                    next = Some((State::Idle, "Interrupted".into()));
                }
                "request_user_input" => {
                    question_pending = true;
                    next = Some((State::Input, "Question needs an answer".into()))
                }
                "exec_approval_request" | "apply_patch_approval_request" => {
                    next = Some((State::Approval, "Permission requested".into()))
                }
                _ => {}
            },
            "response_item" => match kind {
                "function_call" | "custom_tool_call" => {
                    let name = p["name"].as_str().unwrap_or("tool");
                    let input = p["input"]
                        .as_str()
                        .or_else(|| p["arguments"].as_str())
                        .unwrap_or_default();
                    if name.contains("request_user_input")
                        || input.contains("functions.request_user_input")
                    {
                        self.pending_input = p["call_id"].as_str().map(String::from);
                        question_pending = true;
                        next = Some((State::Input, "Question needs an answer".into()));
                    } else {
                        next = Some((State::Running, format!("Tool: {name}")));
                    }
                }
                "function_call_output" | "custom_tool_call_output" => {
                    if self.pending_input.as_deref() == p["call_id"].as_str() {
                        self.pending_input = None;
                    }
                    if self.pending_input.is_none() {
                        next = Some((State::Running, "Working".into()));
                    }
                }
                "reasoning" if self.pending_input.is_none() => {
                    next = Some((State::Running, "Thinking".into()));
                }
                _ => {}
            },
            _ => {}
        }
        if let Some((state, detail)) = next {
            let previous = self.status.as_ref().map_or(0, |status| status.updated_ms);
            self.status = Some(Observed {
                state,
                question_pending,
                detail,
                updated_ms: value["timestamp"]
                    .as_str()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|t| t.timestamp_millis())
                    .unwrap_or(previous),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(rollout: &Rollout) -> State {
        rollout
            .status()
            .map_or(State::Unknown, |status| status.state)
    }

    #[test]
    fn completed_turn_and_interrupt_do_not_stay_running() {
        let mut rollout = Rollout::default();
        for kind in ["task_started", "task_complete"] {
            rollout.observe(&json!({"type":"event_msg","payload":{"type":kind}}));
        }
        assert_eq!(state(&rollout), State::Input);
        rollout.observe(&json!({"type":"event_msg","payload":{"type":"turn_aborted"}}));
        assert_eq!(state(&rollout), State::Idle);
    }

    #[test]
    fn unrelated_tool_output_does_not_clear_pending_question() {
        let mut rollout = Rollout::default();
        rollout.observe(&json!({"type":"response_item","payload":{"type":"function_call","name":"request_user_input","call_id":"q"}}));
        rollout.observe(&json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"other"}}));
        assert_eq!(state(&rollout), State::Input);
        assert!(rollout.status().unwrap().question_pending);
        rollout.observe(
            &json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"q"}}),
        );
        assert_eq!(state(&rollout), State::Running);
    }

    #[test]
    fn only_a_cli_or_exec_rollout_is_the_agents_own() {
        let mut rollout = Rollout::default();
        let header =
            |source: &str| json!({"type":"session_meta","payload":{"id":"t","source":source}});
        assert_eq!(rollout.header(&header("cli")), Some(("t".into(), true)));
        assert_eq!(rollout.header(&header("exec")), Some(("t".into(), true)));
        assert_eq!(
            rollout.header(&header("subagent")),
            Some(("t".into(), false))
        );
        assert_eq!(rollout.header(&json!({"type":"other"})), None);
    }
}
