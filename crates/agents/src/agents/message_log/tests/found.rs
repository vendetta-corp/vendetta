//! Tests for the constant check: what it finds between a history, the log, a copy and the app.

use super::*;
use crate::agents::message_log::{constant::found, findings::Kind as Found};
use std::collections::BTreeSet;
use vendetta_message_log::Copied;
use vendetta_protocol::{conversation_key, reference::conversation_hash, services::AppChat};

fn of(kind: Found) -> BTreeSet<String> {
    found(|found| found.of(kind))
}

#[test]
fn what_the_log_lacks_is_found_until_it_has_it_or_the_history_drops_it() {
    let desk = Desk::new("constant-history");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chat = keeper.chats[&key()].id.clone();
    keeper.check(&desk.claude, &key()).unwrap();
    assert!(of(Found::History).is_empty() && of(Found::Words).is_empty());

    let reply = rows(&keeper).last().unwrap().key;
    keeper.log().erase(&chat, reply).unwrap();
    keeper.check(&desk.claude, &key()).unwrap();
    assert_eq!(of(Found::History), BTreeSet::from([chat.clone()]));
    // Newer entries push it out of what the harness gives at once: the log lacks it still.
    for n in 0..30 {
        let mut turn = desk.turn(&format!("later {n}"));
        for record in &mut turn {
            record["timestamp"] = json!(format!("2026-10-13T18:{n:02}:00.000Z"));
        }
        desk.write(&turn);
    }
    desk.read(&mut keeper);
    let newest = check::compare(&keeper.log(), &chat, &desk.apps()).unwrap();
    assert!(newest.is_none());
    keeper.check(&desk.claude, &key()).unwrap();
    assert_eq!(of(Found::History), BTreeSet::from([chat.clone()]));

    // A look has it compared again, and one the history has no more is not lacking.
    keeper.checks.clear();
    constant::look(&mut keeper, Instant::now());
    assert!(keeper.checks.contains_key(&key()));
    let missing = &keeper.differing[&key()];
    let read = missing.read(session(&key(), Some(&desk.transcript())));
    let mut apps = desk.claude.history(&read).unwrap().unwrap();
    assert!(missing.stays(&keeper.log(), &chat, &apps).unwrap());
    apps.retain(|entry| !entry.text.ends_with("done one"));
    assert!(!missing.stays(&keeper.log(), &chat, &apps).unwrap());

    keeper.delete(&key()).unwrap();
    assert!(of(Found::History).is_empty());
}

#[test]
fn a_copy_is_wrong_only_where_it_should_have_all() {
    let desk = Desk::new("constant-copy");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chats = [keeper.chats[&key()].id.clone()];
    let room = Room {
        accept: 0,
        delete: 0,
    };
    let mut copy = Copied::open(&desk.folder.path().join("copy"), room).unwrap();
    copy.take(&keeper.log().changes(None, 100, usize::MAX).unwrap())
        .unwrap();
    let mut there = copy.sums(&chats).unwrap();
    let at = there.at.clone().unwrap();
    copier::same(&keeper.log(), &at, &chats, &there).unwrap();
    assert!(of(Found::Copy).is_empty());

    there.chats.get_mut(&chats[0]).unwrap().rows -= 1;
    copier::same(&keeper.log(), &at, &chats, &there).unwrap();
    assert_eq!(of(Found::Copy), BTreeSet::from(chats.clone()));
    // Deleted there, it is not lacking.
    there.chats.clear();
    copier::same(&keeper.log(), &at, &chats, &there).unwrap();
    assert!(of(Found::Copy).is_empty());

    // What came after the place the copy stands at is still on its way.
    desk.write(&desk.turn("two"));
    desk.read(&mut keeper);
    let behind = copy.sums(&chats).unwrap();
    assert_ne!(
        behind.chats[&chats[0]],
        keeper.log().sum(&chats[0]).unwrap()
    );
    copier::same(&keeper.log(), &at, &chats, &behind).unwrap();
    assert!(of(Found::Copy).is_empty());
}

#[test]
fn the_app_and_this_computer_are_compared_both_ways() {
    let desk = Desk::new("constant-app");
    let _entered = desk.instance.enter();
    desk.listed();
    let key = |session: &str| conversation_key("", "fixture", 0, "", session);
    let chat = |topic: &str, key: String, loading| AppChat {
        topic: topic.into(),
        conversation_key: key,
        loading,
    };
    let elsewhere = vendetta_protocol::worker_key(&"ab".repeat(8), &key("theirs"));
    let mut chats = vec![
        chat("1", key("listed"), false),
        chat("2", key("nowhere"), false),
        chat("3", key("live"), true),
        // Another computer's are that one's to check.
        chat("4", elsewhere.expect("a worker's key"), true),
    ];
    let agents = ["live", "unseen"].map(|session| json!({"conversation_key": key(session)}));
    constant::compare(&chats, &agents, Instant::now());
    assert_eq!(
        of(Found::NoChat),
        [conversation_hash(&key("unseen"))].into()
    );
    assert_eq!(of(Found::Loading), ["3".to_owned()].into());
    assert_eq!(of(Found::NoConversation), ["2".to_owned()].into());

    chats[2].loading = false;
    chats.push(chat("5", key("unseen"), false));
    chats.remove(1);
    constant::compare(&chats, &agents, Instant::now());
    for kind in [Found::NoChat, Found::Loading, Found::NoConversation] {
        assert!(of(kind).is_empty(), "{kind:?}");
    }
}
