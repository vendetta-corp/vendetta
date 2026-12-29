//! The checks and notes a Mod adds to a session, told to a headless Claude over its pipe: links,
//! project files, the owner's note and workflows. None is yet.

use super::Desk;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Hooks {}

impl Hooks {
    /// For the next keeper ([`super`]).
    pub(super) fn noted(&self) -> Value {
        Value::Null
    }
    pub(super) fn restore(&mut self, _desk: &mut Desk, _noted: &Value) {}
    pub(super) fn rejoined(&mut self, _desk: &mut Desk, _claude: &Value) {}

    pub(super) fn heard(&mut self, _desk: &mut Desk, _line: &Value) {}
}
