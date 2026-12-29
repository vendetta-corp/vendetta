//! What a headless Claude is writing right now, for `read_agent_live`. Nothing is kept yet.

use super::Desk;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Live {}

impl Live {
    pub(super) fn heard(&mut self, _desk: &mut Desk, _line: &Value) {}
}
