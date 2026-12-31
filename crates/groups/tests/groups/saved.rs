//! The group's file, and what of anybody's words leaves the engine.

use crate::desk::Desk;
use vendetta_groups::*;

/// A group with one of everything in its file.
fn full() -> Desk {
    let mut desk = Desk::of(&["Ann", "Bob"]);
    desk.send("@Ann the secret plan");
    desk.reply(0, "@Bob, a secret answer");
    desk.send("@Bob a secret question");
    desk
}

#[test]
fn it_is_read_back_as_it_was() {
    let desk = full();
    assert_eq!(Group::read(&desk.disk.file).as_ref(), Ok(desk.group()));
}

#[test]
fn nothing_that_was_said_is_in_it_or_in_what_a_log_line_could_hold() {
    let mut desk = full();
    assert!(!String::from_utf8_lossy(&desk.disk.file).contains("secret"));
    let n = desk.send_only("@Ann secret");
    let call = desk.disk.calls.front().unwrap().clone();
    let What::Turn { asks, .. } = &call.what else {
        panic!("a turn")
    };
    assert!(asks.text().contains("secret"));
    let row = desk.disk.rows[n as usize - 1].clone();
    let send = desk.message("secret");
    let answer = desk.agents[0].turns[0].replies[0].clone();
    let debug = format!("{call:?} {row:?} {send:?} {answer:?} {:?}", desk.group());
    assert!(!debug.contains("secret"), "{debug}");
}

#[test]
fn a_later_builds_file_is_left_and_a_damaged_one_says_only_where() {
    let desk = full();
    let file = String::from_utf8(desk.disk.file).unwrap();
    let newer = file.replacen("\"version\":1", "\"version\":2,\"more\":1", 1);
    assert_eq!(Group::read(newer.as_bytes()), Err(Unreadable::Newer(2)));
    for damaged in [
        &file[..file.len() / 2],
        "",
        &file.replacen("\"title\"", "\"titel\"", 1),
        &file.replacen("\"The release\"", "7", 1),
    ] {
        let read = Group::read(damaged.as_bytes());
        assert!(matches!(read, Err(Unreadable::Damaged { .. })), "{read:?}");
    }
}

#[test]
fn a_step_that_could_not_be_saved_calls_nobody_and_is_made_up_for() {
    let mut desk = Desk::of(&["Ann"]);
    for fails in 0..4 {
        let title = desk.group().title.clone();
        desk.disk.fails = Some((fails, false));
        if desk
            .keeper
            .entitle(&mut desk.disk, &format!("Title {fails}"))
            .is_err()
        {
            assert_eq!(desk.group().title, title);
        }
        desk.disk.fails = None;
    }
    let saves = desk.disk.saves;
    // The message is written, and the file is not.
    let send = desk.message("@Ann go");
    desk.disk.fails = Some((3, false));
    desk.keeper.send(&mut desk.disk, &send).unwrap();
    assert!(desk.disk.fails.is_none() && desk.disk.calls.is_empty());
    assert_eq!(desk.disk.saves, saves);
    desk.look();
    assert_eq!(desk.agents[0].given.len(), 1);
}
