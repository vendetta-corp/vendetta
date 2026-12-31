//! When a group is at rest, and which members it still waits for.

use crate::{desk::Desk, workers::Is};

#[test]
fn a_group_waits_on_whom_it_asked_and_is_at_rest_once_all_answered() {
    let mut desk = Desk::of(&["Api", "Web"]);
    assert!(desk.group().is_at_rest());
    assert!(!desk.group().waits_on(1) && !desk.group().follows(1));

    desk.send("@Api look");
    assert!(!desk.group().is_at_rest());
    assert!(desk.group().waits_on(1));
    assert!(!desk.group().follows(2), "nobody asked it");

    desk.reply(0, "Done.");
    assert!(desk.group().is_at_rest());
    assert!(!desk.group().waits_on(1));
    assert!(
        desk.group().follows(1),
        "a background job may still bring a reply"
    );
}

#[test]
fn what_is_held_leaves_a_group_at_rest() {
    let mut desk = Desk::of(&["Api", "Web"]);
    desk.is(1, Is::Exited);
    desk.send("@Api look");
    desk.reply(0, "@Web your turn");
    assert!(desk.group().is_at_rest());
}
