//! The group chats of a worker that is joined to a coordinator: that one keeps them, and answers
//! this worker's owner and their app over the link. It checks who may ask for itself.

use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::time::Duration;
use vendetta_protocol::rpc::{
    chat_log::{COORDINATOR, LogComputer},
    coordinator::{GROUP_LOG, GROUPS_PROTOCOL, JOINING_PROTOCOL},
};

/// A call may wait there for every member's worker in turn.
const CALL: Duration = Duration::from_secs(60);
/// What is read waits on a phone, for the logs that can be read too.
const READ: Duration = Duration::from_secs(8);

/// Whether the owner's groups are the coordinator's: this worker is joined, and shows groups.
pub fn is_used() -> bool {
    super::group_keeper::kept().is_some() && vendetta_base::enrollment::enrolled()
}

/// One of the owner's calls, answered by the coordinator.
pub fn call(method: &str, params: Value) -> Result<Value> {
    ask(method, params, CALL, GROUPS_PROTOCOL)
}

/// What brings it a group that was kept here.
pub(super) fn bring(method: &str, params: Value) -> Result<Value> {
    ask(method, params, CALL, JOINING_PROTOCOL)
}

/// One of `chat_log_*` for the coordinator's own log.
pub fn read(method: &str, params: Value) -> Result<Value> {
    let params = json!({"method": method, "params": params});
    ask(GROUP_LOG, params, READ, GROUPS_PROTOCOL)
}

/// The coordinator's log among those that can be read here; none where it keeps no groups for
/// this worker.
pub fn log() -> Option<LogComputer> {
    let away = LogComputer {
        worker: COORDINATOR.into(),
        failed: true,
        ..LogComputer::default()
    };
    match read("chat_log", json!({})) {
        Ok(log) => Some(serde_json::from_value(log).unwrap_or(away)),
        Err(error) => error.to_string().starts_with("group_away:").then_some(away),
    }
}

fn ask(method: &str, params: Value, within: Duration, speaks: u32) -> Result<Value> {
    let away = || anyhow!("group_away: The coordinator keeps the group chats, and is out of reach");
    let link = vendetta_base::link::link().ok_or_else(away)?;
    ensure!(
        link.protocol() >= speaks,
        "group_off: The coordinator needs an update to keep group chats"
    );
    // Not an answer of the coordinator's: whether it did it is not known, and it may be asked again.
    match (link.lease().map_err(|_| away())?).call(method, params, within) {
        Err(error) if vendetta_protocol_rt::uncertain(&error) => bail!(away()),
        answer => answer,
    }
}
