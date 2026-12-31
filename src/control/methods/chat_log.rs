//! `chat_log*`: this computer's message log, that of the groups the coordinator keeps, and those
//! of who shares chats with its person, for the owner and their app alone.

use super::*;
use vendetta_agents::agents::{group_link, message_log::reading};
use vendetta_protocol::rpc::chat_log::{COORDINATOR, ChatLogs};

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
    if let Some(answer) = vendetta_people::people::peers::log::read(name, &arguments)? {
        return Ok(answer);
    }
    if !group_link::is_used() || !super::group_chats::may_ask(control) {
        return reading::own(name, arguments);
    }
    match name {
        "chat_log" if arguments["people"] != true => {
            let own = reading::own(name, arguments)?;
            let mut logs: ChatLogs = serde_json::from_value(own)?;
            logs.computers.extend(group_link::log());
            Ok(serde_json::to_value(logs)?)
        }
        _ if reading::worker(&arguments) == COORDINATOR => group_link::read(name, arguments),
        _ => reading::own(name, arguments),
    }
}
