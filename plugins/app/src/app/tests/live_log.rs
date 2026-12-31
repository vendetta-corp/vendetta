//! Chats that name their log: when they do, and what a list says of those nobody opened.

use super::*;
use crate::app::live_log::{KeptChat, ReadTo, RowRead};

/// Given while the app was off: no message brought what it links.
#[test]
fn a_reply_read_from_the_log_gets_the_files_it_links_on_this_computer_alone() {
    let (_directory, hub, mut app) = hub();
    let files = tempfile::tempdir().unwrap();
    let plot = files.path().join("plot.png");
    fs::write(&plot, png(3, 2)).unwrap();
    let text = format!("Here: ![plot]({})", plot.display());
    let mut row: vendetta_protocol::rpc::chat_log::LogRow = serde_json::from_value(json!({
        "chat": "log", "key": 1, "n": 1, "rev": 1, "kind": "reply", "at_ms": 1000, "text": text,
    }))
    .unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let own = conversation("one");
    let elsewhere = vendetta_protocol::worker_key("0123456789abcdef", &own).unwrap();
    let boxed = vendetta_protocol::sandbox_key("box", &own).unwrap();
    // Said an hour before the file was written, the reply meant another at its path.
    let hour = 3_600_000;
    for (key, ago, kept) in [
        (elsewhere, 0, 0),
        (boxed, 0, 0),
        (own.clone(), hour, 0),
        (own, 0, 1),
    ] {
        row.at_ms = now - ago;
        let topic = app.create("✓ shop / One", None).unwrap().thread;
        hub.lock().set_chats(vec![BoundChat {
            topic: topic.clone().unwrap(),
            conversation_key: key.clone(),
            ..Default::default()
        }]);
        let read = || hub.log_message(&hub.lock(), &topic, &row).unwrap();
        assert!(read().blobs.is_empty());
        app.new_tick();
        assert_eq!(read().blobs.len(), kept, "{key}");
    }
}

struct Desk {
    _directory: tempfile::TempDir,
    hub: Arc<Hub>,
    /// Two chats, the second muted.
    chats: [String; 2],
}

fn conversation(name: &str) -> String {
    vendetta_protocol::serialized_key("conversation", &["claude", name])
}

fn kept(log: &str, n: u64, at_ms: i64, said: &str) -> KeptChat {
    KeptChat {
        log: wire::ChatInLog {
            worker: String::new(),
            chat: log.into(),
        },
        n,
        at_ms,
        created_ms: 1,
        said: Some((at_ms, said.into())),
        queue: Vec::new(),
        by: None,
        queue_only: false,
    }
}

impl Desk {
    fn new() -> Self {
        let (directory, hub, mut app) = hub();
        let group = app.create_group("shop", "shop").unwrap();
        let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
        let chats = [chat("✓ shop / One"), chat("✓ shop / Two")];
        let desk = Self {
            _directory: directory,
            hub,
            chats,
        };
        desk.bind(&desk.hub, "one");
        desk
    }

    /// The first chat has the conversation `first`, the muted one its own.
    fn bind(&self, hub: &Hub, first: &str) {
        let bound = |topic: &String, name: &str, muted| BoundChat {
            topic: topic.clone(),
            conversation_key: conversation(name),
            muted,
            ..Default::default()
        };
        let [one, two] = &self.chats;
        let chats = vec![bound(one, first, false), bound(two, "two", true)];
        hub.lock().set_chats(chats);
    }

    fn list(&self, name: &str, chat: KeptChat) {
        let chats = vec![(conversation(name), chat)];
        self.hub.lock().logs_listed("", chats, false);
    }

    /// A final reply comes live in a chat, of the row `source` said at `said_ms`.
    fn reply(&self, chat: usize, source: &str, said_ms: i64) -> String {
        let mut state = self.hub.lock();
        let id = state.next_id().to_string();
        let topic = Some(self.chats[chat].clone());
        let text = format!("words of {source}");
        let mut message = wire::Message::new(
            id.clone(),
            topic,
            Sender::Agent,
            1,
            Kind::Text,
            text.clone(),
        );
        message.format = TextFormat::Markdown;
        message.anchor = Some(vendetta_protocol::reference::reply_anchor(&text));
        message.quiet = state.quiet_in(message.topic.as_deref(), false);
        if !source.is_empty() {
            (message.sources, message.said) = (vec![source.into()], vec![said_ms]);
        }
        state.push_message(message);
        id
    }

    fn log(&self, chat: usize) -> Option<String> {
        let state = self.hub.lock();
        let topic = state.topic(&self.chats[chat]).unwrap();
        state.wire_topic(topic).log.map(|log| log.chat)
    }

    fn line(&self, chat: usize) -> wire::ChatLine {
        let snapshot = self.hub.lock().snapshot("", Default::default());
        let lines = snapshot.lines.into_iter();
        let mut of = lines.filter(|line| line.topic == self.chats[chat]);
        of.next().expect("a line")
    }

    /// The events of these kinds since the last call for them.
    fn events(&self, from: &mut u64, kinds: &[&str]) -> Vec<Value> {
        let recorded = self.hub.lock().recorded();
        let events = recorded.into_iter().filter(|(seq, _)| *seq > *from);
        let events: Vec<_> = events.collect();
        *from = events.last().map_or(*from, |(seq, _)| *seq);
        let events = events
            .iter()
            .map(|(_, event)| serde_json::from_str(event).unwrap());
        let is_one = |event: &Value| kinds.contains(&event["type"].as_str().unwrap());
        events.filter(is_one).collect()
    }

    fn read(&self, chat: usize, upto: u64, row: Option<(&str, u64, i64)>) {
        let row = row.map(|(log_chat, n, at_ms)| RowRead {
            log_chat: log_chat.into(),
            n,
            at_ms,
        });
        let topic = Some(self.chats[chat].clone());
        self.hub
            .lock()
            .read_to(&[ReadTo { topic, upto, row }])
            .unwrap();
    }
}

#[test]
fn a_chat_names_its_log_once_that_has_it_and_no_more_once_the_log_is_gone() {
    let desk = Desk::new();
    let mut from = 0;
    desk.reply(0, "a", 9_000);
    assert_eq!(desk.log(0), None);
    assert!(desk.events(&mut from, &["chat_line"]).is_empty());
    desk.list("one", kept("log", 4, 9_000, "words of a"));
    assert_eq!(desk.log(0).as_deref(), Some("log"));
    let told = desk.events(&mut from, &["chat_line", "topic", "edit"]);
    let kinds: Vec<_> = told.iter().map(|event| event["type"].clone()).collect();
    // What it holds learns whose rows it names; the list's words are there once the chat turns to it.
    assert_eq!(kinds, ["edit", "chat_line", "topic"]);
    assert_eq!(told[0]["message"]["log_chat"], "log");
    assert_eq!(
        told[2]["topic"]["log"],
        json!({"worker": "", "chat": "log"})
    );
    // Behind for a moment again, as with each new reply, it stays.
    desk.reply(0, "b", 20_000);
    assert_eq!(desk.log(0).as_deref(), Some("log"));

    // Gone, or its computer's log no longer read, the chat names none.
    for whole in [false, true] {
        match whole {
            false => desk.hub.lock().logs_gone("", &["log".into()]),
            true => desk.hub.lock().logs_listed("", Vec::new(), true),
        }
        assert_eq!(desk.log(0), None);
        let told = desk.events(&mut from, &["topic"]);
        assert!(told.last().unwrap()["topic"].get("log").is_none());
        let state = desk.hub.lock();
        assert!(state.snapshot("", Default::default()).lines.is_empty());
        drop(state);
        desk.list("one", kept("log", 5, 20_000, "words of b"));
        assert_eq!(desk.log(0).as_deref(), Some("log"));
    }
}

#[test]
fn a_list_says_what_is_new_in_chats_nobody_opened() {
    let desk = Desk::new();
    let mut from = 0;
    desk.list("one", kept("log", 7, 1_000, "before"));
    desk.list("two", kept("muted", 2, 500, "quiet"));
    // Nothing is unread, so all of it was read.
    let line = desk.line(0);
    assert_eq!((line.unread, line.read_n, line.newest_n), (0, 7, 7));
    assert_eq!(
        (line.preview.as_deref(), line.active_ms),
        (Some("before"), 1_000)
    );
    desk.events(&mut from, &[]);

    desk.reply(0, "a", 2_000);
    desk.reply(1, "m", 2_000);
    let line = desk.line(0);
    assert_eq!(
        (line.unread, line.active_ms),
        (1, 2_000),
        "before its row comes"
    );
    assert_eq!(line.preview.as_deref(), Some("words of a"));
    assert!(line.read_n < line.newest_n);
    let told = desk.events(&mut from, &["chat_line"]);
    assert_eq!(told.len(), 2, "one for each chat: {told:?}");
    // A muted chat has its words and no count.
    let muted = desk.line(1);
    assert_eq!(
        (muted.unread, muted.preview.as_deref()),
        (0, Some("words of m"))
    );

    // Its row comes: the same words, a place further.
    desk.list("one", kept("log", 9, 2_000, "words of a"));
    let line = desk.line(0);
    assert_eq!((line.unread, line.read_n, line.newest_n), (1, 7, 9));
    assert_eq!(desk.hub.lock().unread(), 1, "as the badge has it");
    // The same again tells nobody anything.
    desk.events(&mut from, &[]);
    desk.list("one", kept("log", 9, 2_000, "words of a"));
    assert!(desk.events(&mut from, &["chat_line", "topic"]).is_empty());

    // Muted with something unread, the count goes, and comes back.
    let topic = desk.chats[0].clone();
    for (muted, unread) in [(true, 0), (false, 1)] {
        desk.hub.lock().set_chats(vec![BoundChat {
            topic: topic.clone(),
            conversation_key: conversation("one"),
            muted,
            ..Default::default()
        }]);
        assert_eq!(desk.line(0).unread, unread);
    }
}

#[test]
fn a_chat_read_on_one_device_is_read_on_all_whichever_way_each_draws_it() {
    let desk = Desk::new();
    let mut from = 0;
    desk.list("one", kept("log", 1, 1_000, "before"));
    let first = desk.reply(0, "a", 10_000);
    let second = desk.reply(0, "b", 20_000);
    desk.list("one", kept("log", 5, 20_000, "words of b"));
    assert_eq!(desk.line(0).unread, 2);
    desk.events(&mut from, &[]);

    // A row of another chat, as one it had before, moves nothing.
    desk.read(0, 0, Some(("other", 5, 20_000)));
    assert_eq!(desk.line(0).unread, 2);
    // One that draws rows read the first.
    desk.read(0, 0, Some(("log", 3, 10_000)));
    let line = desk.line(0);
    assert_eq!((line.unread, line.read_n), (1, 3));
    let read = desk.events(&mut from, &["read"]);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0]["upto"], first);
    assert_eq!(
        (&read[0]["n"], &read[0]["log_chat"]),
        (&json!(3), &json!("log"))
    );
    // One with none of them has not read less again.
    desk.read(0, 0, Some(("log", 2, 5_000)));
    assert_eq!(desk.line(0).read_n, 3);
    assert!(desk.events(&mut from, &["read"]).is_empty());

    // An app of before reads the second by its message.
    desk.read(0, second.parse().unwrap(), None);
    let line = desk.line(0);
    assert_eq!((line.unread, line.read_n), (0, 5));
    let read = desk.events(&mut from, &["read"]);
    assert_eq!(
        (&read[0]["upto"], &read[0]["n"]),
        (&json!(second), &json!(5))
    );
    assert_eq!(desk.hub.lock().unread(), 0);

    // Its row in place of its message, as from a list.
    let third = desk.reply(0, "c", 30_000);
    desk.list("one", kept("log", 6, 30_000, "words of c"));
    assert_eq!(desk.line(0).unread, 1);
    desk.read(0, 0, Some(("log", 6, 30_000)));
    assert_eq!((desk.line(0).unread, desk.hub.lock().unread()), (0, 0));
    assert_eq!(desk.events(&mut from, &["read"])[0]["upto"], third);
    // A row of the turn's work alone is read with no message.
    desk.list("one", kept("log", 7, 31_000, "words of c"));
    desk.read(0, 0, Some(("log", 7, 31_000)));
    assert_eq!(desk.line(0).read_n, 7);
}

#[test]
fn a_chat_read_through_the_coordinator_is_read_here_too() {
    let desk = Desk::new();
    desk.hub
        .lock()
        .set_worker_id(Some("00112233aabbccdd".into()));
    desk.list("one", kept("log", 1, 1_000, "before"));
    let id: u64 = desk.reply(0, "a", 10_000).parse().unwrap();
    desk.list("one", kept("log", 2, 10_000, "words of a"));
    let mut state = desk.hub.lock();
    let mut reads = state.fleet_reads().unwrap();
    let key = state.topic_fleet_key(&desk.chats[0]).unwrap();
    reads.insert(key, id);
    state.take_fleet_reads(&reads).unwrap();
    drop(state);
    let line = desk.line(0);
    assert_eq!((line.unread, line.read_n), (0, 2));
}

#[test]
fn what_was_unread_before_a_restart_is_unread_after_it_and_read_by_its_rows() {
    let mut desk = Desk::new();
    desk.list("one", kept("log", 1, 1_000, "before"));
    let read: u64 = desk.reply(0, "a", 10_000).parse().unwrap();
    desk.read(0, read, None);
    let landed = |id: &str| (id.parse::<u64>().unwrap() / 1000).cast_signed();
    let first = desk.reply(0, "b", 20_000);
    let second = desk.reply(0, "c", 30_000);

    // It holds no messages now, and no place of what was read.
    desk.hub = Arc::new(Hub::open(desk._directory.path().to_path_buf()).unwrap());
    desk.bind(&desk.hub, "one");
    desk.list("one", kept("log", 9, landed(&second), "words of c"));
    let line = desk.line(0);
    assert_eq!((line.unread, line.read_n), (2, 0));
    let unplaced = desk.hub.lock().unplaced_reads(LogOf::Computer);
    let read_ms = (read / 1000).cast_signed();
    assert_eq!(unplaced.len(), 1);
    assert_eq!(
        (unplaced[0].1.chat.as_str(), unplaced[0].2),
        ("log", read_ms)
    );
    assert!(
        desk.hub.lock().unplaced_reads(LogOf::Computer).is_empty(),
        "asked once"
    );
    let log = unplaced[0].1.clone();
    desk.hub.lock().place_read(&desk.chats[0], &log, 5);
    assert_eq!(desk.line(0).read_n, 5);

    // Read up to its newest row, all of it is.
    assert!(landed(&first) <= landed(&second));
    desk.read(0, 0, Some(("log", 9, landed(&second))));
    let line = desk.line(0);
    assert_eq!((line.unread, line.read_n), (0, 9));
    assert_eq!(desk.hub.lock().unread(), 0);
}

#[test]
fn after_a_clear_the_chat_names_the_new_log_and_what_was_said_before_none_of_it() {
    let desk = Desk::new();
    desk.list("one", kept("log", 1, 1_000, "before"));
    let old = desk.reply(0, "a", 10_000);
    desk.bind(&desk.hub, "next");
    assert_eq!(desk.log(0), None, "until that has one");
    desk.list("next", kept("new", 0, 0, ""));
    let topic = Some(desk.chats[0].clone());
    let log_chat = |id: &str| {
        desk.hub
            .lock()
            .message(&topic, id)
            .unwrap()
            .log_chat
            .clone()
    };
    assert_eq!(log_chat(&old).as_deref(), Some("log"));
    let new = desk.reply(0, "b", 20_000);
    desk.list("next", kept("new", 1, 20_000, "words of b"));
    assert_eq!(desk.log(0).as_deref(), Some("new"));
    assert_eq!(log_chat(&new).as_deref(), Some("new"));
    assert_eq!(desk.line(0).log_chat, "new");
}

/// The same on the coordinator, whose keys name the computer: a message from before the chat had a
/// log is of none, not of the one the chat names next.
#[test]
fn after_a_clear_on_the_coordinator_an_old_message_is_not_of_the_new_log() {
    const WORKER: &str = "57d7de7dc0f986f4";
    let desk = Desk::new();
    let there = |name| vendetta_protocol::worker_key(WORKER, &conversation(name)).unwrap();
    let bind = |name| {
        desk.hub.lock().set_chats(vec![BoundChat {
            topic: desk.chats[0].clone(),
            conversation_key: there(name),
            ..Default::default()
        }]);
    };
    bind("one");
    let old = desk.reply(0, "a", 10_000);
    bind("next");
    let mut chat = kept("new", 1, 20_000, "words of b");
    chat.log.worker = WORKER.into();
    let mut state = desk.hub.lock();
    state.logs_listed(WORKER, vec![(there("next"), chat)], true);
    let message = state.message(&Some(desk.chats[0].clone()), &old).unwrap();
    assert_eq!(message.log_chat.as_deref(), Some(""));
    drop(state);
    assert_eq!(desk.log(0).as_deref(), Some("new"));
}

#[test]
fn a_whole_list_without_a_conversation_s_newer_log_names_the_older() {
    let desk = Desk::new();
    let mut newer = kept("newer", 1, 1_000, "after");
    newer.created_ms = 2;
    desk.list("one", newer);
    let older = vec![(conversation("one"), kept("older", 1, 1_000, "before"))];
    desk.hub.lock().logs_listed("", older, true);
    assert_eq!(desk.log(0).as_deref(), Some("older"));
}

/// On the coordinator two computers' chats may be told apart by their computer alone.
#[test]
fn a_chat_of_another_computer_names_that_one_s_log() {
    const WORKER: &str = "57d7de7dc0f986f4";
    let desk = Desk::new();
    let there = vendetta_protocol::worker_key(WORKER, &conversation("one")).unwrap();
    let mut state = desk.hub.lock();
    state.set_worker_id(Some("00112233aabbccdd".into()));
    assert_eq!(
        state.log_key(WORKER, &conversation("one")).as_ref(),
        Some(&there)
    );
    let own = state.log_key("00112233aabbccdd", &conversation("one"));
    assert_eq!(own, Some(conversation("one")));
    state.set_chats(vec![BoundChat {
        topic: desk.chats[0].clone(),
        conversation_key: there.clone(),
        ..Default::default()
    }]);
    let on = |worker: &str, log: &str| {
        let mut chat = kept(log, 1, 1_000, log);
        chat.log.worker = worker.into();
        chat
    };
    let own = vec![(conversation("one"), on("00112233aabbccdd", "own"))];
    state.logs_listed("00112233aabbccdd", own, true);
    state.logs_listed(WORKER, vec![(there, on(WORKER, "theirs"))], true);
    assert_eq!(state.logged_workers(LogOf::Computer).len(), 2);
    drop(state);
    assert_eq!(desk.log(0).as_deref(), Some("theirs"));
    // One computer's logs gone, the other's stay.
    desk.hub
        .lock()
        .logs_listed("00112233aabbccdd", Vec::new(), true);
    assert_eq!(desk.log(0).as_deref(), Some("theirs"));
    desk.hub.lock().logs_listed(WORKER, Vec::new(), true);
    assert_eq!(desk.log(0), None);
}

/// The queue is what the log says of it, told once per change; a log that has that alone draws no
/// chat.
#[test]
fn a_queue_is_shown_as_the_log_has_it() {
    use vendetta_protocol::rpc::chat_log::QueuedRow;
    let desk = Desk::new();
    let one = desk.chats[0].clone();
    let row = |prompt: &str, state: &str, paused| QueuedRow {
        prompt: prompt.into(),
        text: format!("words of {prompt}"),
        state: state.into(),
        paused,
    };
    let list = |queue: Vec<QueuedRow>| {
        let chat = KeptChat {
            queue,
            by: None,
            queue_only: true,
            ..kept("log-1", 3, 10, "")
        };
        let from = desk.hub.lock().seq;
        desk.list("one", chat);
        let state = desk.hub.lock();
        let told = state.events.iter().filter(|(seq, _)| *seq > from);
        told.filter(|(_, event)| {
            let event: Value = serde_json::from_str(&event.text()).unwrap();
            event["type"] == "queue"
        })
        .count()
    };
    let rows = || {
        vec![
            row("sent", "given", false),
            row("lost", "may_have_arrived", false),
            row("next", "waiting", true),
        ]
    };
    assert_eq!(list(rows()), 1);
    assert_eq!(list(rows()), 0, "nothing changed");
    let queue = serde_json::to_value(desk.hub.lock().queue(&one)).unwrap();
    let expected = json!({"topic": one, "sending": "sent", "paused": true, "items": [
        {"id": "lost", "text": "words of lost", "unconfirmed": true},
        {"id": "next", "text": "words of next"},
    ]});
    assert_eq!(queue, expected);
    assert!(desk.hub.lock().topic_log(&one).is_none());
    let chat = Destination {
        channel: CHANNEL.into(),
        thread: Some(one),
        group: None,
    };
    assert!(desk.hub.lock().owner_not_done(&chat));
    assert_eq!(list(Vec::new()), 1);
    assert!(!desk.hub.lock().owner_not_done(&chat));
}

/// The state with the group and its log, whose newest row is `n`.
fn list_group(state: &mut State, n: u64) {
    let chat = kept("log", n, n.cast_signed() * 1_000, "words");
    let key = vendetta_protocol::logged_key("group", "00000000000000a1");
    state.logs_listed("", vec![(key, chat)], false);
}

fn a_group() -> vendetta_protocol::rpc::group_chats::GroupChat {
    let group = json!({"id": "00000000000000a1", "title": "Shop", "created_ms": 1,
        "members": [], "asks": []});
    serde_json::from_value(group).unwrap()
}

/// Looks at the group's rows as the plugin does, all of them replies; gives those looked at.
fn count_replies(state: &mut State) -> Vec<u64> {
    let mut looked = Vec::new();
    for group in state.uncounted_groups() {
        let kept = state.kept_of(&group.topic).unwrap().n;
        let rows: Vec<_> = (group.counted + 1..=kept)
            .map(|n| crate::app::groups::GroupRow {
                n,
                at_ms: n.cast_signed() * 1_000,
                counts: true,
                to_you: None,
            })
            .collect();
        state.count_group(&group.topic, &group.log, &rows);
        looked.extend(rows.iter().map(|row| row.n));
    }
    looked
}

fn group_line(state: &State, topic: &str) -> (u32, u64, u64) {
    let line = state.log_line(topic).unwrap();
    (line.unread, line.read_n, line.newest_n)
}

/// A group looked at up to row 3, with nothing unread.
fn read_group(state: &mut State) -> String {
    list_group(state, 3);
    let listed = crate::app::groups::Listed::owners(vec![a_group()]);
    state.groups_listed(listed).unwrap();
    let topic = state.group_topic("00000000000000a1").unwrap();
    assert_eq!(group_line(state, &topic), (0, 3, 3));
    topic
}

#[test]
fn replies_that_land_in_a_group_while_the_app_is_off_are_unread() {
    let desk = Desk::new();
    let topic = read_group(&mut desk.hub.lock());

    let again = Hub::open(desk._directory.path().to_path_buf()).unwrap();
    let mut state = again.lock();
    list_group(&mut state, 5);
    assert_eq!(count_replies(&mut state), [4, 5]);
    assert_eq!(group_line(&state, &topic).0, 2);
    // Neither the same list again nor another start counts them once more.
    list_group(&mut state, 5);
    assert!(count_replies(&mut state).is_empty());
    assert_eq!(group_line(&state, &topic).0, 2);
    drop(state);
    let again = Hub::open(desk._directory.path().to_path_buf()).unwrap();
    let mut state = again.lock();
    list_group(&mut state, 5);
    assert!(count_replies(&mut state).is_empty());
    assert_eq!(group_line(&state, &topic).0, 2);
    // Read up to the newest, nothing is unread, after a start neither.
    let upto = *state.topic(&topic).unwrap().unread.last().unwrap();
    state.mark_reads(&[(Some(topic.clone()), upto)]).unwrap();
    assert_eq!(group_line(&state, &topic), (0, 5, 5));
    drop(state);
    let again = Hub::open(desk._directory.path().to_path_buf()).unwrap();
    let mut state = again.lock();
    list_group(&mut state, 5);
    assert!(count_replies(&mut state).is_empty());
    assert_eq!(group_line(&state, &topic), (0, 5, 5));
}

/// It was said before what was read last, and landed after.
#[test]
fn a_reply_nobody_looked_at_is_unread_though_the_read_row_is_found_behind_it() {
    let desk = Desk::new();
    let mut state = desk.hub.lock();
    let topic = read_group(&mut state);
    list_group(&mut state, 5);
    let log = state.topic_log(&topic).unwrap();
    state.place_read(&topic, &log, 5);
    assert_eq!(state.row_read_of(&topic), 3);
    assert_eq!(count_replies(&mut state), [4, 5]);
    assert_eq!(group_line(&state, &topic).0, 2);
}

#[test]
fn a_reply_that_lands_while_a_group_s_log_is_gone_is_unread() {
    let desk = Desk::new();
    let mut state = desk.hub.lock();
    let topic = read_group(&mut state);
    state.logs_listed("", Vec::new(), true);
    assert!(state.topic_log(&topic).is_none());
    list_group(&mut state, 4);
    assert_eq!(count_replies(&mut state), [4]);
    assert_eq!(group_line(&state, &topic).0, 1);
    // Gone and back with nothing new, it counts nothing twice.
    state.logs_listed("", Vec::new(), true);
    list_group(&mut state, 4);
    assert!(count_replies(&mut state).is_empty());
    assert_eq!(group_line(&state, &topic).0, 1);
}

#[test]
fn the_first_reply_in_a_group_just_made_is_unread_though_the_log_had_it_before() {
    let desk = Desk::new();
    let mut state = desk.hub.lock();
    let none = crate::app::groups::Listed::owners(Vec::new());
    state.groups_listed(none).unwrap();
    list_group(&mut state, 1);
    let topic = state.group_made(a_group()).unwrap();
    assert_eq!(count_replies(&mut state), [1]);
    assert_eq!(group_line(&state, &topic).0, 1);
}

/// The device saw the row before the app looked at it.
#[test]
fn a_reply_a_device_read_before_it_was_looked_at_stays_read() {
    let desk = Desk::new();
    let mut state = desk.hub.lock();
    let topic = read_group(&mut state);
    list_group(&mut state, 5);
    let row = RowRead {
        log_chat: "log".into(),
        n: 5,
        at_ms: 5_000,
    };
    let read = ReadTo {
        topic: Some(topic.clone()),
        upto: 5_000_005,
        row: Some(row),
    };
    state.read_to(&[read]).unwrap();
    assert_eq!(count_replies(&mut state), [4, 5]);
    assert_eq!(group_line(&state, &topic), (0, 5, 5));
}

/// The log has the group before it is listed, and a reply lands before anyone looked at its rows.
#[test]
fn a_reply_that_lands_as_a_group_is_first_listed_is_looked_at() {
    let desk = Desk::new();
    let mut state = desk.hub.lock();
    list_group(&mut state, 2);
    let listed = crate::app::groups::Listed::owners(vec![a_group()]);
    state.groups_listed(listed).unwrap();
    list_group(&mut state, 3);
    let uncounted = state.uncounted_groups();
    assert_eq!(uncounted.len(), 1, "it was taken as read");
    assert_eq!(uncounted[0].counted, 2);
}
