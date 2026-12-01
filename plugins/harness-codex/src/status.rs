//! What a Codex rollout says of its agent's status: its event and response
//! records, as Codex writes them while it works.

use serde_json::Value;
use vendetta_harness::{Observed, StatusRecords};
use vendetta_protocol::State;

/// A rollout's status as read so far.
#[derive(Default)]
pub(crate) struct Rollout {
    status: Option<Observed>,
    /// The call of a question awaiting its answer.
    pending_input: Option<String>,
    /// The current turn ended on the account's usage limit.
    limited: bool,
    /// When the account's usage limit resets, as its newest exhausted rate-limit
    /// window says: the latest reset of the windows at 100%.
    exhausted_until_ms: Option<i64>,
}

/// The detail of an agent at its usage limit.
pub(crate) const LIMITED: &str = "Usage limit reached";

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
                    self.limited = false;
                    next = Some((State::Running, "Working".into()));
                }
                // The turn ends after the error that ended it: a limited one stays limited.
                "task_complete" | "task_completed" if self.limited => {}
                "task_complete" | "task_completed" => {
                    self.pending_input = None;
                    next = Some((State::Input, "Turn complete · ready for you".into()));
                }
                "error" if p["codex_error_info"] == "usage_limit_exceeded" => {
                    self.pending_input = None;
                    self.limited = true;
                    next = Some((State::Limited, LIMITED.into()));
                }
                "token_count" if p["rate_limits"].is_object() => {
                    self.exhausted_until_ms = exhausted_until(&p["rate_limits"]);
                    // A reset learned after the error that ended the turn.
                    if self.limited
                        && let Some(status) = &mut self.status
                        && status.limit_resets_ms != self.exhausted_until_ms
                        && self.exhausted_until_ms.is_some()
                    {
                        status.limit_resets_ms = self.exhausted_until_ms;
                    }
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
                limit_resets_ms: (state == State::Limited)
                    .then_some(self.exhausted_until_ms)
                    .flatten(),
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

/// The latest reset among a `rate_limits` record's windows at 100%.
fn exhausted_until(limits: &Value) -> Option<i64> {
    ["primary", "secondary"]
        .into_iter()
        .map(|key| &limits[key])
        .filter(|window| {
            window["used_percent"]
                .as_f64()
                .is_some_and(|used| used >= 100.0)
        })
        .filter_map(|window| window["resets_at"].as_i64())
        .map(|seconds| seconds.saturating_mul(1000))
        .max()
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

    #[test]
    fn a_turn_ended_on_the_usage_limit_reads_limited_until_the_next_turn() {
        let mut rollout = Rollout::default();
        let limits = |used: f64| {
            json!({"type":"event_msg","payload":{"type":"token_count","rate_limits":{
                "primary":{"used_percent":40.0,"window_minutes":300,"resets_at":1_800_000_000},
                "secondary":{"used_percent":used,"window_minutes":10080,"resets_at":1_800_500_000}}}})
        };
        rollout.observe(&json!({"type":"event_msg","payload":{"type":"task_started"}}));
        rollout.observe(&limits(99.0));
        rollout.observe(&json!({"type":"event_msg","payload":{"type":"error",
            "message":"You've hit your usage limit.","codex_error_info":"usage_limit_exceeded"}}));
        // The window's exhaustion is learned after the error.
        assert_eq!(state(&rollout), State::Limited);
        assert_eq!(rollout.status().unwrap().limit_resets_ms, None);
        rollout.observe(&limits(100.0));
        rollout.observe(&json!({"type":"event_msg","payload":{"type":"task_complete"}}));
        let status = rollout.status().unwrap();
        assert_eq!(
            (status.state, status.detail.as_str()),
            (State::Limited, LIMITED)
        );
        assert_eq!(status.limit_resets_ms, Some(1_800_500_000_000));
        // Another error is no limit; the next turn runs.
        rollout.observe(&json!({"type":"event_msg","payload":{"type":"user_message"}}));
        assert_eq!(state(&rollout), State::Running);
        rollout.observe(
            &json!({"type":"event_msg","payload":{"type":"error","codex_error_info":"other"}}),
        );
        rollout.observe(&json!({"type":"event_msg","payload":{"type":"task_complete"}}));
        assert_eq!(state(&rollout), State::Input);
        assert_eq!(rollout.status().unwrap().limit_resets_ms, None);
    }
}
