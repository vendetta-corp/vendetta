//! The checks and notes a Mod adds to a session, told to a headless Claude over its pipe: links,
//! project files, the owner's note and workflows. None is yet.

use super::Desk;
use serde_json::Value;

#[derive(Default)]
pub(super) struct Hooks {}

impl Hooks {
    pub(super) fn heard(&mut self, _desk: &mut Desk, _line: &Value) {}
}
