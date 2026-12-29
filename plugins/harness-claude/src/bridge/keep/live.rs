//! What a headless Claude is writing right now, for `read_agent_live`. Nothing is kept yet.

use super::Desk;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Live {}

impl Live {
    /// For the next keeper ([`super`]).
    pub(super) fn noted(&self) -> Value {
        Value::Null
    }
    pub(super) fn restore(&mut self, _desk: &mut Desk, _noted: &Value) {}
    pub(super) fn rejoined(&mut self, _desk: &mut Desk, _claude: &Value) {}

    pub(super) fn heard(&mut self, _desk: &mut Desk, _line: &Value) {}
}
