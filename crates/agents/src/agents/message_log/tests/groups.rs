//! A group's chat is in the log like any other, and is no agent's: nothing takes it for a
//! conversation without a transcript, and it is listed only where groups are kept.

use super::*;
use crate::agents::{
    group_keeper::{self, Here},
    message_log::{constant, findings::Kind as Found, reading},
};
use std::sync::mpsc;
use vendetta_message_log::{Copied, Room, Sums};
use vendetta_protocol::services::{AppChat, AppHistory};

const ID: &str = "7c1f09ab52e6d344";

/// Its log has one group, in which something was said.
fn with_group(desk: &Desk) -> Keeper {
    let keeper = desk.keeper();
    let mut log = keeper.log();
    let chat = Chat {
        id: "c-1".into(),
        home: "here".into(),
        term: 1,
        harness: GROUP.into(),
        conversation: Some(ID.into()),
        project: None,
        title: Some("Launch".into()),
        created_ms: 1,
        read_n: 0,
        muted: false,
        moved_from: None,
    };
    log.put_chat(&chat).unwrap();
    let said = Entry {
        source: Source {
            id: "send:one".into(),
            part: 0,
        },
        kind: Kind::Message,
        request: None,
        content: Content {
            at_ms: 1,
            text: MARK.into(),
            ..Content::default()
        },
    };
    log.append(&chat.id, &[said], None).unwrap();
    drop(log);
    keeper
}

fn listed(keeper: &Keeper) -> usize {
    let log = keeper.log();
    let source = reading::Source::Own(&log);
    let listed = reading::answer(&source, "chat_log_chats", json!({})).unwrap();
    listed["chats"].as_array().unwrap().len()
}

#[test]
fn a_group_is_listed_only_where_groups_are_kept() {
    let desk = Desk::new("log-group-listed");
    let _entered = desk.instance.enter();
    let keeper = with_group(&desk);
    assert_eq!(listed(&keeper), 0);
    let here = Here {
        tmux_socket: desk.folder.path().join("no-tmux"),
        scans: Default::default(),
        publish: Box::new(|_| ()),
        tell: Box::new(|_| ()),
        people: Box::new(|| Ok(Vec::new())),
    };
    group_keeper::start(here, || mpsc::channel().1).unwrap();
    assert_eq!(listed(&keeper), 1);
}

#[test]
fn a_group_is_no_conversation_that_is_missing() {
    let desk = Desk::new("log-group-checks");
    let _entered = desk.instance.enter();
    drop(with_group(&desk));
    // Opened again, as after a restart.
    let mut keeper = desk.keeper();
    keeper.targets.clear();
    assert!(keeper.chats.is_empty());
    Desk::until_idle(&mut keeper);
    assert_eq!(keeper.log().chats().unwrap().len(), 1);

    let shown = AppChat {
        conversation_key: vendetta_protocol::logged_key(GROUP, ID),
        topic: "group".into(),
        history: AppHistory::Lacks,
    };
    // Found wrong twice in a row is what is told.
    let later = Instant::now() + Duration::from_secs(24 * 60 * 60);
    for now in [Instant::now(), later] {
        constant::compare(std::slice::from_ref(&shown), &[], now);
    }
    for kind in [Found::NoChat, Found::Loading, Found::NoConversation] {
        assert!(constant::found(|found| found.of(kind)).is_empty());
        assert!(constant::found(|found| found.missed_of(kind)).is_empty());
    }
}

#[test]
fn a_group_is_in_no_copy_and_compared_with_none() {
    let desk = Desk::new("log-group-copied");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("mine"));
    let mut keeper = with_group(&desk);
    desk.read(&mut keeper);
    copier::opened(&keeper.log);
    let room = Room {
        accept: 0,
        delete: 0,
    };
    let mut copy = Copied::open(&desk.folder.path().join("copy"), room).unwrap();
    let mut take = |keeper: &Keeper| {
        let at = copy.answer().unwrap().at;
        let mut step = keeper.log().changes(at.as_ref(), 100, usize::MAX).unwrap();
        step.leave_out(GROUP);
        let sent = serde_json::to_string(&step).unwrap();
        assert!(!sent.contains(ID) && !sent.contains("send:one"));
        copy.take(&step).unwrap();
        assert_eq!(copy.log().position().unwrap().rev, step.to.rev);
        copy.log().chats().unwrap().len()
    };
    assert_eq!(take(&keeper), 1);
    let compared = |keeper: &Keeper| {
        let mut asked = Vec::new();
        let compared = copier::compare_copy(|chats| {
            asked.extend_from_slice(chats);
            Ok(Sums {
                at: Some(keeper.log().position().unwrap()),
                ..Sums::default()
            })
        });
        assert!(compared.is_ok());
        asked
    };
    assert_eq!(compared(&keeper), [keeper.chats[&key()].id.clone()]);
    // Nor is the copy told that it was deleted.
    keeper.log().delete_conversation(GROUP, ID).unwrap();
    let gone = keeper.log().changes(None, 100, usize::MAX).unwrap();
    assert!(serde_json::to_string(&gone).unwrap().contains(ID));
    assert_eq!(take(&keeper), 1);
}

/// By its code an app holds the message that needs the log, and asks again.
#[test]
fn a_log_that_stays_busy_says_to_ask_again() {
    let desk = Desk::new("log-busy");
    desk.instance.set_time_scale(0.001);
    let error = desk.instance.run(|| {
        let log = desk.keeper().log.clone();
        let _held = log.lock().unwrap();
        reading::wait(&log).err().unwrap()
    });
    assert!(vendetta_protocol_rt::unanswered(&error), "{error}");
}
