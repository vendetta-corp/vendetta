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
    /// That call is the question itself, not code that asks it.
    asks: bool,
    /// The current turn ended on the account's usage limit.
    limited: bool,
    /// Why the current turn ends as failed, if the error is its last word.
    failed: Option<&'static str>,
    /// When the account's usage limit resets, as its newest exhausted rate-limit
    /// window says: the latest reset of the windows at 100%.
    exhausted_until_ms: Option<i64>,
    /// The id Codex gave the turn its records belong to.
    turn: Option<String>,
    /// A turn record opened `turn` since the last turn ended or prompt: a
    /// prompt that no record opened must not run under the ended turn's id.
    opened: bool,
}

/// The detail of an agent at its usage limit.
pub(crate) const LIMITED: &str = "Usage limit reached";

impl StatusRecords for Rollout {
    fn header(&mut self, record: &Value) -> Option<(String, bool)> {
        let payload = &record["payload"];
        let id = payload["id"].as_str()?.to_owned();
        // A terminal's own conversation is `cli`, or `vscode` where the shared
        // server runs it; a sub-agent's source is an object.
        let root = payload["source"]
            .as_str()
            .is_some_and(|source| matches!(source, "cli" | "exec" | "vscode"));
        Some((id, root))
    }

    fn observe(&mut self, record: &Value) {
        self.event(record);
    }

    fn status(&self) -> Option<Observed> {
        self.status.clone()
    }
}

/// The turn id a record names: a short token, never free text.
fn turn_id(payload: &Value) -> Option<String> {
    let id = payload["turn_id"].as_str()?;
    (!id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)))
    .then(|| id.to_owned())
}

impl Rollout {
    fn event(&mut self, value: &Value) {
        let p = &value["payload"];
        let kind = match crate::prompt(value) {
            Some(_) => "user_message",
            None => p["type"].as_str().unwrap_or_default(),
        };
        let record = value["type"].as_str().unwrap_or_default();
        if record == "event_msg" && matches!(kind, "task_started" | "turn_started") {
            // A turn record that names none is a turn with no id, never the last one's.
            self.turn = turn_id(p);
            self.opened = self.turn.is_some();
        } else if record == "turn_context"
            && let Some(id) = turn_id(p)
        {
            // The same turn's record again (it follows the prompt) opens nothing new.
            if self.turn.as_deref() != Some(id.as_str()) {
                self.opened = true;
            }
            self.turn = Some(id);
            // The id of a turn already running is published as soon as it is known.
            if let Some(status) = self.status.as_mut().filter(|s| s.state == State::Running) {
                status.turn = self.turn.clone();
            }
        } else if record == "event_msg" && kind == "user_message" {
            // A prompt no turn record opened is a turn with no id; one that
            // was opened used its record up.
            if !self.opened {
                self.turn = None;
            }
            self.opened = false;
        }
        // A record ends the turn: it carries the id, and no later record does.
        let ends = record == "event_msg"
            && match kind {
                "task_complete" | "task_completed" | "turn_completed" | "turn_aborted" => true,
                "error" => p["codex_error_info"] == "usage_limit_exceeded",
                _ => false,
            };
        if record == "response_item" {
            // The turn went on after an error: that one did not end it.
            self.failed = None;
        }
        let mut next = None;
        let mut question_pending = false;
        match value["type"].as_str().unwrap_or_default() {
            "event_msg" => match kind {
                "task_started" | "user_message" => {
                    self.pending_input = None;
                    self.limited = false;
                    self.failed = None;
                    next = Some((State::Running, "Working".into()));
                }
                // The turn ends after the error that ended it: a limited one stays limited.
                "task_complete" | "task_completed" | "turn_completed" if self.limited => {}
                "task_complete" | "task_completed" | "turn_completed" => {
                    self.pending_input = None;
                    let detail = match self.failed.take() {
                        Some(cause) => format!("Agent error · {cause}"),
                        None => "Turn complete · ready for you".into(),
                    };
                    next = Some((State::Input, detail));
                }
                "error" if p["codex_error_info"] == "usage_limit_exceeded" => {
                    self.pending_input = None;
                    self.limited = true;
                    next = Some((State::Limited, LIMITED.into()));
                }
                // The turn's end follows the error that ended it.
                "error" => self.failed = failure(&p["codex_error_info"]).or(self.failed),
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
                    self.failed = None;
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
                    if crate::questions::waits(name, input) {
                        self.pending_input = p["call_id"].as_str().map(String::from);
                        self.asks = crate::questions::asks(name);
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
                question_call: self
                    .pending_input
                    .as_deref()
                    .filter(|_| question_pending && self.asks)
                    .map(vendetta_harness::edits::key_of),
                detail,
                turn: self.turn.clone(),
                updated_ms: value["timestamp"]
                    .as_str()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|t| t.timestamp_millis())
                    .unwrap_or(previous),
            });
        }
        if ends {
            self.turn = None;
            self.opened = false;
        }
    }
}

/// Why the turn an error ends failed, in Vendetta's words and never the
/// provider's; `None` for an error that ends no turn.
fn failure(info: &Value) -> Option<&'static str> {
    // A kind with details is an object keyed by it.
    let kind = info
        .as_str()
        .or_else(|| info.as_object()?.keys().next().map(String::as_str));
    Some(match kind.unwrap_or_default() {
        "thread_rollback_failed" | "active_turn_not_steerable" => return None,
        "context_window_exceeded" => "the conversation is too long for the model",
        "unauthorized" => "login refused, sign in again",
        "server_overloaded" => "the model is overloaded",
        "internal_server_error" => "the provider had an internal error",
        "http_connection_failed"
        | "response_stream_connection_failed"
        | "response_stream_disconnected"
        | "response_too_many_failed_attempts" => "the connection to the provider failed",
        _ => "needs attention",
    })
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
    fn a_status_carries_the_turn_id_its_rollout_names() {
        let mut rollout = Rollout::default();
        let event = |kind: &str, turn: &str| json!({"type":"event_msg","payload":{"type":kind,"turn_id":turn}});
        rollout.observe(&event("task_started", "t1"));
        assert_eq!(rollout.status().unwrap().turn.as_deref(), Some("t1"));
        // Records of the turn that name none keep it, through its end.
        rollout.observe(&json!({"type":"response_item","payload":{"type":"reasoning"}}));
        rollout.observe(&event("task_complete", "t1"));
        let ended = rollout.status().unwrap();
        assert_eq!(
            (ended.state, ended.turn.as_deref()),
            (State::Input, Some("t1"))
        );
        rollout.observe(&event("task_started", "t2"));
        assert_eq!(rollout.status().unwrap().turn.as_deref(), Some("t2"));
        // An id that is not a short token is none.
        rollout.observe(&event("task_started", "not a token"));
        assert_eq!(rollout.status().unwrap().turn, None);
    }

    #[test]
    fn a_prompt_no_turn_record_opened_never_runs_under_the_ended_turns_id() {
        let mut rollout = Rollout::default();
        let event = |kind: &str| json!({"type":"event_msg","payload":{"type":kind}});
        rollout
            .observe(&json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}));
        rollout.observe(&event("user_message"));
        // Its own prompt opened by its turn record keeps the id.
        assert_eq!(rollout.status().unwrap().turn.as_deref(), Some("t1"));
        rollout.observe(&event("task_complete"));
        // A prompt with no turn record before it: no id, not t1.
        rollout.observe(&event("user_message"));
        let status = rollout.status().unwrap();
        assert_eq!((status.state, status.turn), (State::Running, None));
        // A turn record naming it mid-run is published as it arrives.
        rollout.observe(&json!({"type":"turn_context","payload":{"turn_id":"t2"}}));
        assert_eq!(rollout.status().unwrap().turn.as_deref(), Some("t2"));
        // A turn record without an id changes nothing mid-turn.
        rollout.observe(&json!({"type":"turn_context","payload":{"cwd":"/"}}));
        assert_eq!(rollout.status().unwrap().turn.as_deref(), Some("t2"));
        // A turn record that names no id is a turn with none.
        rollout.observe(&event("task_complete"));
        rollout.observe(&event("task_started"));
        assert_eq!(rollout.status().unwrap().turn, None);
    }

    #[test]
    fn no_record_after_a_turns_end_runs_under_its_id() {
        for end in [
            "task_complete",
            "task_completed",
            "turn_completed",
            "turn_aborted",
        ] {
            let mut rollout = Rollout::default();
            let event = |kind: &str| json!({"type":"event_msg","payload":{"type":kind}});
            rollout.observe(
                &json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}),
            );
            rollout.observe(&event(end));
            // The end names the turn it ended...
            assert_eq!(
                rollout.status().unwrap().turn.as_deref(),
                Some("t1"),
                "{end}"
            );
            // ...and a next turn's records that open none carry none.
            rollout.observe(&json!({"type":"turn_context","payload":{"cwd":"/"}}));
            rollout.observe(&json!({"type":"response_item","payload":{"type":"reasoning"}}));
            let status = rollout.status().unwrap();
            assert_eq!((status.state, status.turn), (State::Running, None), "{end}");
        }
        // A second prompt in a turn its record opened, and one after it, name none
        // of a turn that ended.
        let mut rollout = Rollout::default();
        let event = |kind: &str| json!({"type":"event_msg","payload":{"type":kind}});
        rollout
            .observe(&json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}));
        rollout.observe(&event("user_message"));
        rollout.observe(&event("user_message"));
        assert_eq!(rollout.status().unwrap().turn, None);
        // The turn's record repeating its id after the prompt re-opens nothing.
        let mut rollout = Rollout::default();
        let context = json!({"type":"turn_context","payload":{"turn_id":"t1"}});
        rollout
            .observe(&json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}));
        rollout.observe(&event("user_message"));
        rollout.observe(&context);
        rollout.observe(&event("user_message"));
        assert_eq!(rollout.status().unwrap().turn, None);
        // A usage limit ends the turn too.
        let mut rollout = Rollout::default();
        rollout
            .observe(&json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t1"}}));
        rollout.observe(&json!({"type":"event_msg","payload":{"type":"error","codex_error_info":"usage_limit_exceeded"}}));
        let limited = rollout.status().unwrap();
        assert_eq!(
            (limited.state, limited.turn.as_deref()),
            (State::Limited, Some("t1"))
        );
        rollout.observe(&json!({"type":"response_item","payload":{"type":"reasoning"}}));
        assert_eq!(rollout.status().unwrap().turn, None);
    }

    #[test]
    fn unrelated_tool_output_does_not_clear_pending_question() {
        let mut rollout = Rollout::default();
        rollout.observe(&json!({"type":"response_item","payload":{"type":"function_call","name":"request_user_input","call_id":"q"}}));
        rollout.observe(&json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"other"}}));
        assert_eq!(state(&rollout), State::Input);
        assert!(rollout.status().unwrap().question_pending);
        let call = rollout.status().unwrap().question_call;
        assert_eq!(call, Some(vendetta_harness::edits::key_of("q")));
        rollout.observe(
            &json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"q"}}),
        );
        assert_eq!(state(&rollout), State::Running);
    }

    #[test]
    fn a_sub_agents_rollout_is_not_the_agents_own() {
        let mut rollout = Rollout::default();
        let header =
            |source: &str| json!({"type":"session_meta","payload":{"id":"t","source":source}});
        assert_eq!(rollout.header(&header("cli")), Some(("t".into(), true)));
        assert_eq!(rollout.header(&header("exec")), Some(("t".into(), true)));
        // As the shared server writes a terminal's.
        assert_eq!(rollout.header(&header("vscode")), Some(("t".into(), true)));
        let sub_agent = json!({"type":"session_meta","payload":{"id":"t","source":
            {"subagent":{"thread_spawn":{"parent_thread_id":"p","depth":1}}}}});
        assert_eq!(rollout.header(&sub_agent), Some(("t".into(), false)));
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

    #[test]
    fn a_turn_that_ends_on_an_error_says_so_in_fixed_words_until_the_next() {
        let event = |payload: Value| json!({"type":"event_msg","payload":payload});
        let error = |info: Value| {
            event(json!({"type":"error","message":"PRIVATE","codex_error_info":info}))
        };
        let done = event(json!({"type":"task_complete"}));
        let turn = |between: &[Value]| {
            let mut rollout = Rollout::default();
            rollout.observe(&event(json!({"type":"user_message"})));
            for record in between {
                rollout.observe(record);
            }
            assert_eq!(state(&rollout), State::Running, "the turn's end ends it");
            rollout.observe(&done);
            let status = rollout.status().unwrap();
            assert_eq!(status.state, State::Input);
            (status.detail.clone(), rollout)
        };
        let complete = "Turn complete · ready for you";
        for (info, detail) in [
            (json!("other"), "Agent error · needs attention"),
            (json!(null), "Agent error · needs attention"),
            (
                json!("unauthorized"),
                "Agent error · login refused, sign in again",
            ),
            (
                json!({"http_connection_failed":{"http_status_code":502}}),
                "Agent error · the connection to the provider failed",
            ),
            (json!("thread_rollback_failed"), complete),
        ] {
            assert_eq!(turn(&[error(info.clone())]).0, detail, "{info}");
        }
        // The turn went on after it.
        let went_on = json!({"type":"response_item","payload":{"type":"reasoning"}});
        assert_eq!(turn(&[error(json!("other")), went_on]).0, complete);
        // The next turn starts clean.
        let mut rollout = turn(&[error(json!("other"))]).1;
        rollout.observe(&event(json!({"type":"user_message"})));
        rollout.observe(&done);
        assert_eq!(rollout.status().unwrap().detail, complete);
    }
}
