//! What agy's transcript adds to its hooks: an interrupted turn. agy runs no
//! hook when its turn is cancelled (Esc or Ctrl+C), and records the step it
//! cut short `CANCELED`; while that is its last record, the agent is idle.
//! Every other status is its hooks'.

use serde_json::Value;
use vendetta_harness::{Observed, StatusRecords};
use vendetta_protocol::State;

#[derive(Default)]
pub struct Transcript {
    /// When the last record, a cancelled step, was read.
    cancelled: Option<i64>,
}

impl StatusRecords for Transcript {
    /// Its transcripts name no conversation: its path does.
    fn header(&mut self, _record: &Value) -> Option<(String, bool)> {
        None
    }

    fn observe(&mut self, record: &Value) {
        self.cancelled =
            (record["status"] == "CANCELED").then(|| chrono::Utc::now().timestamp_millis());
    }

    fn status(&self) -> Option<Observed> {
        Some(Observed {
            state: State::Idle,
            question_pending: false,
            question_call: None,
            detail: "Interrupted".into(),
            updated_ms: self.cancelled?,
            limit_resets_ms: None,
            turn: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_cancelled_last_step_says_anything() {
        let mut transcript = Transcript::default();
        assert!(transcript.status().is_none());
        transcript.observe(&json!({"type": "USER_INPUT", "status": "DONE"}));
        assert!(transcript.status().is_none());
        transcript.observe(&json!({"type": "PLANNER_RESPONSE", "status": "CANCELED"}));
        let status = transcript.status().unwrap();
        assert_eq!(
            (status.state, status.detail.as_str()),
            (State::Idle, "Interrupted")
        );
        transcript.observe(&json!({"type": "USER_INPUT", "status": "DONE"}));
        assert!(transcript.status().is_none());
    }
}
