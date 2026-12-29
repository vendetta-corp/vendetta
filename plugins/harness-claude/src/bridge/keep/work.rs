//! What goes on around a headless Claude's turns: background work, sub-agents, wake-ups, context,
//! limits, its login and its task list. Known so far is only whether anything still goes on, which
//! keeps Claude from being ended while idle.

use super::Desk;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Work {
    /// Background tasks run.
    tasks: bool,
    /// It set itself a wake-up, which may have come since.
    wakes: bool,
}

impl Work {
    /// For the next keeper ([`super`]).
    pub(super) fn noted(&self) -> Value {
        Value::Null
    }
    pub(super) fn restore(&mut self, _desk: &mut Desk, _noted: &Value) {}
    pub(super) fn rejoined(&mut self, _desk: &mut Desk, claude: &Value) {
        let work = &claude["work_in_flight"];
        self.tasks = work["background_tasks"].as_u64() > Some(0);
        self.wakes = work["session_crons"].as_u64() > Some(0);
    }

    /// Whether something runs on, or wakes it.
    pub(super) fn goes_on(&self) -> bool {
        self.tasks || self.wakes
    }

    pub(super) fn heard(&mut self, _desk: &mut Desk, line: &Value) {
        if line["subtype"] == "background_tasks_changed" {
            self.tasks = line["tasks"]
                .as_array()
                .is_some_and(|tasks| !tasks.is_empty());
        }
        let said = line["message"]["content"].as_array().into_iter().flatten();
        self.wakes |= line["type"] == "assistant"
            && said
                .filter(|block| block["type"] == "tool_use")
                .any(|block| {
                    matches!(
                        block["name"].as_str(),
                        Some("ScheduleWakeup" | "CronCreate")
                    )
                });
    }
}
