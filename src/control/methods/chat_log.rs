//! `chat_log*`: this computer's message log, for the owner and their app alone.

use super::*;
use vendetta_agents::agents::message_log::reading;

pub(super) const METHODS: &[Method] = &[
    ("chat_log", read),
    ("chat_log_changes", read),
    ("chat_log_chats", read),
    ("chat_log_file", read),
    ("chat_log_page", read),
    ("chat_log_row", read),
];

fn read(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    // Every link has the owner's rights here.
    ensure!(
        !control.is_coordinator_link(),
        "owner_only: the coordinator reads its copy"
    );
    reading::own(name, arguments)
}
