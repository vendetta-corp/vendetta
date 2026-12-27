//! Tests for the constant check: what it finds between a history, the log, a copy and the app.

use super::*;
use crate::agents::message_log::{constant::found, findings::Kind as Found};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
};
use vendetta_harness::wire::{Hello, HistoryEntry, LogPart};
use vendetta_message_log::{Content, Copied, Message, State};
use vendetta_protocol::{
    conversation_key,
    reference::conversation_hash,
    services::{
        AppChat,
        AppHistory::{self, Lacks, Shown, Waits},
    },
};

pub(super) fn of(kind: Found) -> BTreeSet<String> {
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
    let missing = found(|found| found.lost(&chat)).unwrap();
    let session = session(&key(), Some(&desk.transcript()));
    let stays = |ask: &dyn Fn(&HistoryRead) -> Option<Vec<HistoryEntry>>| {
        missing.stays(&keeper.log, &chat, &session, ask).unwrap()
    };
    let ask = |read: &HistoryRead| {
        assert!(keeper.log.try_lock().is_ok(), "the log is free meanwhile");
        desk.claude.history(read).unwrap()
    };
    assert_eq!(stays(&ask), Some(true));
    let without = |read: &HistoryRead| {
        let mut apps = ask(read)?;
        apps.retain(|entry| !entry.text.ends_with("done one"));
        Some(apps)
    };
    assert_eq!(stays(&without), Some(false));
    assert_eq!(stays(&|_| None), None);

    keeper.delete(&key()).unwrap();
    assert!(of(Found::History).is_empty());
}

#[test]
fn a_message_the_agent_never_took_is_no_difference_and_hides_none() {
    let desk = Desk::new("constant-untaken");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chat = keeper.chats[&key()].id.clone();
    for state in [State::MayHaveArrived, State::Refused, State::Cancelled] {
        let message = Message {
            request: format!("{state:?}"),
            why: None,
            content: Content {
                text: format!("{MARK} {state:?}"),
                ..Content::default()
            },
        };
        let row = keeper.log().accept(&chat, &message).unwrap();
        keeper.log().give(&chat, row.key, None).unwrap();
        keeper.log().settle(&chat, row.key, state, None).unwrap();
        let newest = rows(&keeper).pop().unwrap();
        assert_eq!((newest.key, newest.state), (row.key, Some(state)));
        keeper.check(&desk.claude, &key()).unwrap();
        assert!(of(Found::History).is_empty(), "{state:?}");
    }
    let replies = rows(&keeper);
    let reply = replies.iter().find(|row| row.kind == Kind::Reply).unwrap();
    keeper.log().erase(&chat, reply.key).unwrap();
    keeper.check(&desk.claude, &key()).unwrap();
    assert_eq!(of(Found::History), BTreeSet::from([chat]));
}

/// The same words twice are two entries: one that the log has does not stand for one it lacks.
#[test]
fn a_lost_entry_is_not_taken_for_another_with_the_same_words() {
    let desk = Desk::new("constant-twice");
    let _entered = desk.instance.enter();
    let mut n = 0;
    let mut say = |said: &str, at: &str| {
        n += 1;
        let mut record = desk.record(&format!("said-{n}"), "user", "", json!(said));
        record["timestamp"] = json!(at);
        let mut reply = desk.record(
            &format!("reply-{n}"),
            "assistant",
            "end_turn",
            json!([{"type": "text", "text": format!("answer {n}")}]),
        );
        reply["timestamp"] = json!(at);
        desk.write(&[record, reply]);
    };
    say("begin", "2026-10-13T17:00:00.000Z");
    // Long before, a moment before, and long after the one that is lost.
    say("go on", "2026-10-13T17:10:00.000Z");
    say("go on", "2026-10-13T17:30:00.000Z");
    say("go on", "2026-10-13T17:30:20.000Z");
    say("go on", "2026-10-13T17:50:00.000Z");
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chat = keeper.chats[&key()].id.clone();
    keeper.check(&desk.claude, &key()).unwrap();
    assert!(of(Found::History).is_empty());

    let lost = rows(&keeper)
        .iter()
        .filter(|row| row.text == "go on")
        .nth(2)
        .unwrap()
        .key;
    keeper.log().erase(&chat, lost).unwrap();
    keeper.check(&desk.claude, &key()).unwrap();
    assert_eq!(of(Found::History), BTreeSet::from([chat.clone()]));
    // Pushed out of the newest, it is looked for by its time.
    for minute in 0..40 {
        say(
            &format!("later {minute}"),
            &format!("2026-10-13T18:{minute:02}:00.000Z"),
        );
    }
    desk.read(&mut keeper);
    let newest = check::compare(&keeper.log(), &chat, &desk.apps()).unwrap();
    assert!(newest.is_none());
    keeper.check(&desk.claude, &key()).unwrap();
    assert_eq!(of(Found::History), BTreeSet::from([chat]));
}

/// Claude, whose transcripts cannot be read for the log while `fails`.
struct Failing<'a> {
    claude: &'a Served,
    fails: AtomicBool,
}

impl Harness for Failing<'_> {
    fn hello(&self) -> Result<Hello> {
        self.claude.hello()
    }
    fn history(&self, read: &HistoryRead) -> Result<Option<Vec<HistoryEntry>>> {
        self.claude.history(read)
    }
    fn log_part(&self, read: &LogRead) -> Result<Option<LogPart>> {
        anyhow::ensure!(!self.fails.load(Ordering::Relaxed), "it cannot be read");
        self.claude.log_part(read)
    }
}

#[test]
fn a_transcript_that_could_not_be_read_is_tried_again_and_compared_meanwhile() {
    let desk = Desk::new("constant-unread");
    let _entered = desk.instance.enter();
    let harness = Failing {
        claude: &desk.claude,
        fails: false.into(),
    };
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    assert!(!keeper.read_on(&harness, &key()).unwrap());
    let chat = keeper.chats[&key()].id.clone();
    keeper.checks.clear();

    desk.write(&desk.turn("two"));
    harness.fails.store(true, Ordering::Relaxed);
    let mut pauses = Vec::new();
    for _ in 0..7 {
        assert!(!keeper.read_on(&harness, &key()).unwrap());
        pauses.push(keeper.unread[&key()].1.as_secs());
        // Not before its time, however often it is looked at.
        keeper.look(|_, _| true);
        assert!(keeper.queue.is_empty());
    }
    assert_eq!(pauses, [30, 60, 120, 240, 480, 600, 600]);
    assert!(keeper.checks.contains_key(&key()));
    keeper.check(&harness, &key()).unwrap();
    assert_eq!(of(Found::History), BTreeSet::from([chat]));

    // It didn't change since, and is read all the same.
    harness.fails.store(false, Ordering::Relaxed);
    keeper.unread.get_mut(&key()).unwrap().0 = Instant::now();
    keeper.look(|_, _| true);
    assert_eq!(keeper.queue, [key()]);
    assert!(!keeper.read_on(&harness, &key()).unwrap());
    assert!(keeper.unread.is_empty());
    assert_eq!(kinds(&rows(&keeper)), [TURN, TURN].concat());
    keeper.check(&harness, &key()).unwrap();
    assert!(of(Found::History).is_empty());
}

#[test]
fn a_comparison_stopped_by_a_change_has_its_turn_again() {
    let desk = Desk::new("constant-changing");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chat = keeper.chats[&key()].id.clone();
    desk.write(&desk.turn("two"));
    keeper.checks.clear();
    keeper.check(&desk.claude, &key()).unwrap();
    assert!(keeper.checks[&key()] > Instant::now());
    let missed = || found(|found| found.missed_of(Found::History));
    assert_eq!(missed(), BTreeSet::from([chat]));
    desk.read(&mut keeper);
    keeper.check(&desk.claude, &key()).unwrap();
    assert!(missed().is_empty() && of(Found::History).is_empty());
}

#[test]
fn a_listed_conversation_that_is_not_in_the_log_is_found() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("constant-not-kept");
    let _entered = desk.instance.enter();
    desk.listed();
    let mut keeper = desk.keeper();
    keeper.targets.clear();
    keeper.list(Instant::now()).unwrap();
    let listed = ("fixture".to_owned(), "listed".to_owned());
    let name = constant::hash(&listed);
    let missed = || found(|found| found.missed_of(Found::NotKept));
    // It is still to be read.
    constant::look(&mut keeper, Instant::now());
    assert!(of(Found::NotKept).is_empty());
    assert_eq!(missed(), BTreeSet::from([name.clone()]));
    keeper.queue.clear();
    constant::look(&mut keeper, Instant::now());
    assert_eq!(of(Found::NotKept), BTreeSet::from([name]));
    // Read to its end, it was not the conversation's.
    let there = keeper.targets[&listed].path.as_deref().and_then(stamp);
    keeper.read_to_end(&listed, there);
    constant::look(&mut keeper, Instant::now());
    assert!(of(Found::NotKept).is_empty());
    // One deleted here is not lacking.
    keeper.read.clear();
    keeper.targets.get_mut(&listed).unwrap().live = false;
    keeper
        .log()
        .delete_conversation(&listed.0, &listed.1)
        .unwrap();
    constant::look(&mut keeper, Instant::now());
    assert!(of(Found::NotKept).is_empty() && missed().is_empty());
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
fn a_comparison_with_the_copy_that_was_cut_goes_on_where_it_was() {
    let desk = Desk::new("constant-cut");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let first = keeper.chats[&key()].clone();
    for n in 0..59 {
        let mut chat = first.clone();
        chat.id = format!("chat-{n}");
        chat.conversation = Some(format!("conversation-{n}"));
        keeper.log().put_chat(&chat).unwrap();
        let message = Message {
            request: format!("request-{n}"),
            why: None,
            content: Content::default(),
        };
        keeper.log().accept(&chat.id, &message).unwrap();
    }
    copier::opened(&keeper.log);
    let room = Room {
        accept: 0,
        delete: 0,
    };
    let mut copy = Copied::open(&desk.folder.path().join("copy"), room).unwrap();
    copy.take(&keeper.log().changes(None, 1000, usize::MAX).unwrap())
        .unwrap();
    // The chats asked about until the call that fails, if any does.
    let compare = |fails: usize| {
        let mut asked = Vec::new();
        let mut calls = 0;
        let done = copier::compare_copy(|chats| {
            calls += 1;
            if calls == fails {
                return Err(anyhow::anyhow!("the link is down").into());
            }
            asked.extend_from_slice(chats);
            Ok(copy.sums(chats).unwrap())
        });
        assert_eq!(done.is_err(), fails > 0);
        asked
    };
    assert!(compare(1).is_empty());
    let mut all = compare(2);
    assert_eq!(all.len(), 25);
    let saved = fs::read_to_string(directory().join("check.json")).unwrap();
    assert!(saved.contains("chat-"), "over a restart too");
    all.extend(compare(0));
    assert_eq!(all.len(), 60);
    assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), 60);
    assert!(compare(0).is_empty() && of(Found::Copy).is_empty());
}

#[test]
fn the_app_and_this_computer_are_compared_both_ways() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("constant-app");
    let _entered = desk.instance.enter();
    desk.listed();
    let key = |session: &str| conversation_key("", "fixture", 0, "", session);
    let chat = |topic: &str, key: String, history: AppHistory| AppChat {
        topic: topic.into(),
        conversation_key: key,
        history,
    };
    let elsewhere = vendetta_protocol::worker_key(&"ab".repeat(8), &key("theirs"));
    let boxed = vendetta_protocol::sandbox_key("box", &key("inside"));
    let mut chats = vec![
        chat("1", key("listed"), Shown),
        chat("2", key("nowhere"), Shown),
        chat("3", key("live"), Lacks),
        // Another computer's are that one's to check.
        chat("4", elsewhere.expect("a worker's key"), Lacks),
        // And a sandbox's may be stopped.
        chat("6", boxed.expect("a sandbox's key"), Lacks),
    ];
    let agents = ["live", "unseen"].map(|session| json!({"conversation_key": key(session)}));
    constant::compare(&chats, &agents, Instant::now());
    assert_eq!(
        of(Found::NoChat),
        [conversation_hash(&key("unseen"))].into()
    );
    assert_eq!(of(Found::Loading), ["3".to_owned()].into());
    assert_eq!(of(Found::NoConversation), ["2".to_owned()].into());

    chats[2].history = Shown;
    chats.push(chat("5", key("unseen"), Shown));
    chats.remove(1);
    constant::compare(&chats, &agents, Instant::now());
    for kind in [Found::NoChat, Found::Loading, Found::NoConversation] {
        assert!(of(kind).is_empty(), "{kind:?}");
    }
}

#[test]
fn a_chat_whose_harness_is_switched_off_is_not_wrong_in_the_app() {
    let desk = Desk::new("constant-off");
    let _entered = desk.instance.enter();
    let chats = [("1", Lacks), ("2", Waits)].map(|(topic, history)| AppChat {
        topic: topic.into(),
        conversation_key: conversation_key("", "switched-off", 0, "", topic),
        history,
    });
    for _ in 0..2 {
        constant::compare(&chats, &[], Instant::now());
        assert!(of(Found::Loading).is_empty());
        // The daily line says that they were not compared.
        assert_eq!(found(|found| found.missed_of(Found::Loading)).len(), 2);
    }
}

/// The app reads the chats nobody opened one at a time, those of all computers in one row.
#[test]
fn a_chat_that_waits_for_its_turn_is_wrong_only_once_the_row_stands_still() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("constant-row");
    let _entered = desk.instance.enter();
    let own = |n: usize| conversation_key("", "fixture", 0, "", &format!("own-{n}"));
    let theirs = |n: usize| {
        let key = conversation_key("", "fixture", 0, "", &format!("theirs-{n}"));
        vendetta_protocol::worker_key(&"ab".repeat(8), &key).unwrap()
    };
    let look = |read: usize| {
        let waits = |n: usize| if n < read { Shown } else { Waits };
        let chats: Vec<AppChat> = (0..6)
            .map(|n| AppChat {
                topic: n.to_string(),
                conversation_key: if n < 4 { theirs(n) } else { own(n) },
                history: waits(n),
            })
            .collect();
        constant::compare(&chats, &[], Instant::now());
        (
            of(Found::Loading).len(),
            found(|found| found.missed_of(Found::Loading)).len(),
        )
    };
    // The first look has nothing to go by, and then others' have their turn first.
    assert_eq!(look(0), (0, 2));
    assert_eq!(look(1), (0, 2));
    assert_eq!(look(3), (0, 2));
    assert_eq!(look(3), (2, 0));
    // Found before, they stay found until they are read.
    assert_eq!(look(5), (1, 1));
    assert_eq!(look(6), (0, 0));
}

/// A permission's decision is written with the part its call was read in: between a reply and what
/// takes that back, when that comes later.
#[test]
fn a_reply_taken_back_after_a_decision_is_no_difference() {
    let desk = Desk::new("constant-decided");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let start = crate::agents::discovery::process_start(std::process::id());
    keeper.targets.get_mut(&key()).unwrap().process = Some((std::process::id(), start));
    keeper.asks = |_, _| {
        let end = |call: &str| vendetta_harness::native::DialogEnd {
            call: call.into(),
            tool: "Bash".into(),
            allowed: true,
            at_ms: 7,
            subagent: false,
            owner: true,
        };
        Some(Told {
            fates: Vec::new(),
            rows: Vec::new(),
            dialog_ends: ["back-tool", "passed-tool"].map(end).into(),
        })
    };
    let feedback = format!(
        "Stop hook feedback:\n{}",
        vendetta_harness::native::LINKS_NOTICE
    );
    for (name, next, what) in [
        ("back", &*feedback, "sent_back"),
        ("passed", "Continue", "continued"),
    ] {
        let mut turn = desk.turn(name);
        if what == "continued" {
            turn[4]["isApiErrorMessage"] = json!(true);
            turn[4]["error"] = json!("server_error");
            turn[4]["message"]["model"] = json!("<synthetic>");
        }
        desk.write(&turn);
        desk.read(&mut keeper);
        let mut record = desk.record(&format!("{name}-next"), "user", "", json!(next));
        match what {
            "continued" => record["origin"] = json!({"kind": "plugin", "name": "vendetta"}),
            _ => record["isMeta"] = json!(true),
        }
        desk.write(&[record]);
        desk.write(&desk.turn(&format!("after-{name}")));
        desk.read(&mut keeper);
        let said: Vec<Value> = (rows(&keeper).iter())
            .filter(|row| row.kind == Kind::Notice)
            .map(|row| serde_json::from_str(row.data.as_deref().unwrap()).unwrap())
            .collect();
        let last = said[said.len() - 2..].iter().map(|data| &data["what"]);
        assert_eq!(last.collect::<Vec<_>>(), ["decision", what]);
        let taken = format!("{MARK} done {name}");
        assert!(desk.apps().iter().all(|entry| entry.text != taken));
        keeper.check(&desk.claude, &key()).unwrap();
        assert!(of(Found::History).is_empty(), "{what}");
    }
}
