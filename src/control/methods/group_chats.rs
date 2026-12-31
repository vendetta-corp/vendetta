//! `group_*` of the owner (docs/protocol.md, "Group chats"): what they and their app ask of the
//! groups this worker keeps, or the coordinator it is joined to. The members' side is [`super::groups`].

#[cfg(test)]
mod tests;

use super::*;
use vendetta_agents::agents::{group_calls, group_keeper, group_link, staged};

pub(super) const METHODS: &[Method] = &[
    ("group_list", asked),
    ("group_create", asked),
    ("group_delete", asked),
    ("group_add", asked),
    ("group_add_person", asked),
    ("group_remove", asked),
    ("group_rename", asked),
    ("group_mute", asked),
    ("group_attach", asked),
    ("group_send", asked),
    ("group_interrupt", asked),
    ("group_ask_again", asked),
    ("group_cancel_ask", asked),
];

/// Whether the owner asks on this computer, or their app: each of these links has the owner's
/// rights elsewhere.
pub(super) fn may_ask(control: &Control) -> bool {
    !control.is_coordinator_link()
        && !control.is_sandbox_link()
        && !control.for_agent
        && !control.sandboxes_only
        && control.person.is_none()
}

fn asked(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    ensure!(
        may_ask(control),
        "owner_only: {name} is for the owner on this computer and their app"
    );
    ensure!(
        !group_keeper::is_starting(),
        "{}: {}",
        vendetta_protocol::WORKER_STARTING,
        Refusal::Starting
    );
    let groups =
        group_keeper::kept().context("group_off: Group chats are switched off on this computer")?;
    if group_link::is_used() {
        return group_link::answer(&groups, name, arguments);
    }
    group_calls::answer(&groups, &staged::folder(), name, arguments)
}
