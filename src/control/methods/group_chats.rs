//! `group_*` of the owner (docs/protocol.md, "Group chats"): what they and their app ask of the
//! groups this worker keeps. The members' side is [`super::groups`].

#[cfg(test)]
mod tests;

use super::*;
use vendetta_agents::agents::{group_calls, group_keeper, staged};

pub(super) const METHODS: &[Method] = &[
    ("group_list", asked),
    ("group_create", asked),
    ("group_delete", asked),
    ("group_add", asked),
    ("group_remove", asked),
    ("group_rename", asked),
    ("group_attach", asked),
    ("group_send", asked),
    ("group_interrupt", asked),
    ("group_ask_again", asked),
    ("group_cancel_ask", asked),
];

fn asked(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    // Each of these links has the owner's rights elsewhere.
    ensure!(
        !control.is_coordinator_link()
            && !control.is_sandbox_link()
            && !control.for_agent
            && !control.sandboxes_only
            && control.person.is_none(),
        "owner_only: {name} is for the owner on this computer and their app"
    );
    let groups =
        group_keeper::kept().context("group_off: Group chats are switched off on this computer")?;
    ensure!(
        !vendetta_base::enrollment::enrolled(),
        "group_elsewhere: Group chats don't work yet on a computer that is joined to a coordinator"
    );
    group_calls::answer(&groups, &staged::folder(), name, arguments)
}
