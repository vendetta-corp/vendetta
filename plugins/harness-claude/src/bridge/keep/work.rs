//! What goes on around a headless Claude's turns: background work, sub-agents, wake-ups, context,
//! limits, its login and its task list. Nothing of it is told yet.

use super::Desk;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Work {}

impl Work {
    /// For the next keeper ([`super`]).
    pub(super) fn noted(&self) -> Value {
        Value::Null
    }
    pub(super) fn restore(&mut self, _desk: &mut Desk, _noted: &Value) {}
    pub(super) fn rejoined(&mut self, _desk: &mut Desk, _claude: &Value) {}

    pub(super) fn heard(&mut self, _desk: &mut Desk, _line: &Value) {}
}
