//! A chat drawn from the message log: what the engine holds and says of it, as frames come and the
//! log answers.
mod common;

use serde_json::{Value, json};
use vendetta_app_wire as wire;
use vendetta_kit::{
    chat::{Chat, Effect},
    log::LogBook,
    models::{AgentState, Delivery},
};

const TOPIC: Option<&str> = Some("t1");

fn snapshot(log: Option<&str>, lines: Value, messages: Value) -> Value {
    let mut topic = json!({"id": "t1", "title": "t", "state": "running", "group": "g",
        "master": false, "manager": false, "read": "0", "created_ms": 1, "muted": false,
        "kept": false, "ephemeral": false, "reload_pending": false});
    if let Some(chat) = log {
        topic["log"] = json!({"worker": "w", "chat": chat});
    }
    json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {}, "groups": [],
        "topics": [topic], "messages": messages, "lines": lines, "root_read": "0", "queues": []})
}

fn line(unread: u32, read_n: u64) -> Value {
    json!({"topic": "t1", "preview": "The last row", "active_ms": 5000, "unread": unread,
        "read_n": read_n, "newest_n": 7, "log_chat": "c"})
}

fn event(seq: u64, kind: &str, mut fields: Value) -> Value {
    (fields["type"], fields["seq"]) = (kind.into(), seq.into());
    fields
}

fn turn(sources: Value, said: Value) -> Value {
    json!({"id": "40", "topic": "t1", "from": "agent", "ts": 6000, "kind": "text", "text": "",
        "format": "progress", "responses": ["One", "Two"], "same": ["x", "y"], "rev": 1,
        "sources": sources, "said": said, "log_chat": "c"})
}

/// The chat's newest page, as the log gives it, read by `book`.
fn read(book: &mut LogBook, rows: &Value) {
    book.connected();
    book.open("w", "c");
    answer(book, rows);
    assert!(book.stand("w", "c").read);
}

/// Answers all `book` asks, of a log whose newest rows are `rows`: whether the app draws the chat
/// again for it.
fn answer(book: &mut LogBook, rows: &Value) -> bool {
    let mut draws = false;
    for _ in 0..10 {
        for ask in book.asks() {
            let at = json!({"epoch": "l", "rev": 9, "seen": 9});
            let answer = match ask.action {
                "computers" => json!({"computers": [{"worker": "w", "name": "W", "at": at}]}),
                "chats" => json!({"chats": []}),
                "page" => json!({"rows": rows, "at": at}),
                "changes" => json!({"at": at}),
                other => panic!("{other}"),
            };
            let changed = book.answered(&ask.id, &answer.to_string());
            draws |= changed.chats.contains(&("w".into(), "c".into()));
        }
    }
    draws
}

fn row(n: u64, source: &str, text: &str) -> Value {
    json!({"chat": "c", "key": n, "rev": n, "n": n, "kind": "reply", "ts": n * 1000, "source": source,
        "message": {"id": format!("c.{n}"), "topic": "c", "from": "agent", "ts": n * 1000,
            "kind": "text", "text": text, "format": "markdown"}})
}

fn drawn(chat: &Chat) -> Vec<&str> {
    let drawn = chat.drawn("t1").iter().filter(|m| !m.is_status());
    drawn.map(|m| m.text.as_str()).collect()
}

#[test]
fn a_change_of_a_running_turn_keeps_which_rows_its_parts_become() {
    let mut chat = Chat::new();
    chat.apply(&snapshot(
        Some("c"),
        json!([line(0, 1)]),
        json!([turn(json!(["a/0", ""]), json!([6000, 0]))]),
    ));
    let change = |seq: u64, from: u32, responses: Value, sources: Value, said: Value| {
        event(
            seq,
            "progress",
            json!({"topic": "t1", "id": "40", "base": seq - 1, "rev": seq, "from": from,
                "responses": responses, "same": responses, "sources": sources, "said": said,
                "edited": 6000 + seq}),
        )
    };
    let held = |chat: &Chat| {
        let message = &chat.list("t1")[0];
        assert_eq!(
            message.responses.as_ref().map(Vec::len),
            Some(message.sources.len())
        );
        (message.sources.clone(), message.said_ms.clone())
    };
    chat.apply(&change(
        2,
        1,
        json!(["Two!", "Three"]),
        json!(["a/1", "a/2"]),
        json!([6500, 7000]),
    ));
    assert_eq!(
        held(&chat),
        (
            vec!["a/0".into(), "a/1".into(), "a/2".into()],
            vec![6000, 6500, 7000]
        )
    );
    // Its last goes.
    chat.apply(&change(3, 2, json!([]), json!([]), json!([])));
    assert_eq!(
        held(&chat),
        (vec!["a/0".into(), "a/1".into()], vec![6000, 6500])
    );
}

#[test]
fn a_chat_is_drawn_from_the_log_while_its_topic_says_so() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    let messages = json!([turn(json!(["a/0", "a/1"]), json!([6000, 6500]))]);
    chat.apply(&snapshot(Some("c"), json!([line(1, 1)]), messages.clone()));
    // Nothing before its rows are read.
    chat.draw_logged("t1", &mut book, 1);
    assert!(drawn(&chat).is_empty());
    read(
        &mut book,
        &json!([row(2, "z", "Before"), row(3, "a/0", "One")]),
    );
    chat.draw_logged("t1", &mut book, 2);
    assert_eq!(drawn(&chat), ["Before", "One", "Two"]);
    // A reply's quote, or what is read aloud, is of what is drawn.
    assert_eq!(chat.shown(TOPIC, "c.2").unwrap().text, "Before");
    assert_eq!(chat.spoken_text(TOPIC, "c.2", false), "Before.");
    // The server can't answer for it any more: from its messages.
    chat.apply(&snapshot(None, json!([]), messages));
    chat.draw_logged("t1", &mut book, 3);
    assert!(chat.logged(TOPIC).is_none());
    assert_eq!(chat.drawn("t1").len(), 1);
}

#[test]
fn a_message_not_confirmed_has_arrived_once_its_row_is_read() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    chat.apply(&snapshot(Some("c"), json!([line(1, 1)]), json!([])));
    chat.add_outgoing("m", &json!({"topic": "t1", "ts": 5, "text": "Mine"}));
    chat.keep_send(
        "m",
        &json!({"type": "send", "client_id": "m", "text": "Mine"}),
    );
    chat.went_to("m", 5);
    chat.apply(
        &json!({"type": "send_failed", "client_id": "m", "unsure": true, "message": "Maybe"}),
    );
    let mut arrived = row(2, "u", "Mine");
    arrived["request"] = json!("m");
    read(&mut book, &json!([arrived]));
    chat.draw_logged("t1", &mut book, 6);
    let message = chat.find_send("m").unwrap();
    assert!(message.error.is_none() && message.unsent.is_none());
    assert!(chat.is_settled("m") && !chat.is_settled("nowhere"));
}

/// What became of it is its row's to say, not that it has one.
#[test]
fn a_message_whose_row_is_read_shows_what_the_row_says_became_of_it() {
    use wire::Receipt::{Cancelled, Dropped, Read, Waiting};
    let accepted = Some(Delivery::Accepted);
    let queued = Some(Delivery::Queued);
    // As the server's row of each state comes, with its receipt.
    for (state, said, delivery, receipt) in [
        ("waiting", Some("waiting"), queued, Some(Waiting)),
        ("given", Some("waiting"), queued, Some(Waiting)),
        ("read", Some("read"), accepted, Some(Read)),
        ("refused", Some("dropped"), accepted, Some(Dropped)),
        ("cancelled", Some("cancelled"), accepted, Some(Cancelled)),
        ("may_have_arrived", None, Some(Delivery::Failed), None),
    ] {
        for echoed in [false, true] {
            let case = format!("{state}, echoed: {echoed}");
            let mut chat = Chat::new();
            let mut book = LogBook::default();
            chat.apply(&snapshot(Some("c"), json!([]), json!([])));
            chat.add_outgoing("m", &json!({"topic": "t1", "ts": 5, "text": "Mine"}));
            let send = json!({"type": "send", "client_id": "m", "text": "Mine"});
            chat.keep_send("m", &send);
            chat.went_to("m", 5);
            if echoed {
                let own = json!({"id": "41", "topic": "t1", "from": "owner", "ts": 5, "kind": "text",
                    "text": "Mine", "format": "plain", "client_id": "m", "log_chat": "c",
                    "sources": ["u"], "said": [5]});
                chat.apply(&event(2, "message", json!({"message": own})));
            }
            chat.fail_unconfirmed_except(&[]);
            let mut row = row(2, "u", "Mine");
            (row["request"], row["kind"], row["state"]) =
                ("m".into(), "message".into(), state.into());
            let mut own = json!({"id": "c.2", "topic": "c", "from": "owner", "ts": 2000,
                "kind": "text", "text": "Mine", "format": "plain", "client_id": "m"});
            if let Some(said) = said {
                own["receipt"] = said.into();
            }
            row["message"] = own;
            read(&mut book, &json!([row]));
            chat.draw_logged("t1", &mut book, 6);
            assert!(chat.held().is_empty(), "{case}: it goes again");
            let shown = chat.drawn("t1")[0].clone();
            let error = (state == "may_have_arrived").then_some("Not confirmed");
            assert_eq!(chat.drawn("t1").len(), 1, "{case}");
            assert_eq!(shown.receipt, receipt, "{case}");
            assert_eq!(shown.error.as_deref(), error, "{case}");
            assert_eq!(shown.offers_send_again(), error.is_some(), "{case}");
            let kept = chat.find_send("m").unwrap();
            assert_eq!(kept.delivery, delivery, "{case}");
            assert_eq!(kept.unsent.is_some(), error.is_some(), "{case}");
            chat.take_changes();
            chat.draw_logged("t1", &mut book, 7);
            assert!(chat.take_changes().messages.is_empty(), "{case}: said once");
            if error.is_none() {
                continue;
            }
            // Under its own ID it runs no more: it goes as a new one, after the warning.
            assert!(shown.may_run_twice() && chat.goes_anew("m"), "{case}");
            assert!(chat.again("m", "n", 8));
            let held = chat.held();
            assert_eq!(held.len(), 1, "{case}");
            assert_eq!(held[0].frame["client_id"], "n", "{case}");
            chat.draw_logged("t1", &mut book, 8);
            let shown = chat.drawn("t1").iter();
            let shown: Vec<_> = shown
                .map(|m| (m.client_id.as_deref(), m.delivery))
                .collect();
            let sending = Some(Delivery::Sending);
            assert_eq!(shown, [(Some("m"), None), (Some("n"), sending)], "{case}");
            // Nor does the old one come back.
            assert!(chat.save_send("m").is_none() && chat.find_send("m").is_none());
        }
    }
}

/// Set aside after its server had echoed it and named its row's chat, it is the new chat's alone.
#[test]
fn a_message_placed_in_another_chat_of_the_log_is_drawn_there() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    let mut first = snapshot(Some("old"), json!([]), json!([]));
    first["features"] = json!({"send_age": true, "personal_hub": false, "narration": false,
        "narration_rewrite": false, "voice_max_seconds": 300});
    chat.apply(&first);
    chat.add_outgoing("m", &json!({"topic": "t1", "ts": 5, "text": "Mine"}));
    let send = json!({"type": "send", "client_id": "m", "text": "Mine"});
    chat.keep_send("m", &send);
    chat.went_to("m", 5);
    let echo = json!({"id": "41", "topic": "t1", "from": "owner", "ts": 5, "kind": "text",
        "text": "Mine", "format": "plain", "client_id": "m", "log_chat": "old",
        "sources": ["u"], "said": [5]});
    chat.apply(&event(2, "message", json!({"message": echo})));
    chat.fail_unconfirmed_except(&[]);
    let mut other = snapshot(Some("c"), json!([]), json!([]));
    (other["epoch"], other["topics"][0]["id"]) = ("e2".into(), "t2".into());
    chat.apply(&other);
    assert_eq!(chat.unplaced().len(), 1);
    chat.place("m", "t2", "n");
    read(&mut book, &json!([row(1, "a/1", "Before")]));
    chat.draw_logged("t2", &mut book, 6);
    let shown: Vec<&str> = chat.drawn("t2").iter().map(|m| m.text.as_str()).collect();
    assert_eq!(shown, ["Before", "Mine"]);
    assert!(chat.drawn("t2")[1].offers_send_again());
    assert!(chat.again("n", "o", 7));
}

/// What was written while `/clear` began another conversation has its row there: it has arrived too,
/// also where the server said of which one it is. Kept on, it would go again at each connection.
#[test]
fn a_message_has_arrived_once_the_conversation_begun_has_its_row() {
    for said in [None, Some("d")] {
        let mut chat = Chat::new();
        let mut book = LogBook::default();
        chat.apply(&snapshot(Some("c"), json!([]), json!([])));
        chat.add_outgoing("m", &json!({"topic": "t1", "ts": 5, "text": "Mine"}));
        chat.keep_send(
            "m",
            &json!({"type": "send", "client_id": "m", "text": "Mine"}),
        );
        chat.went_to("m", 5);
        let list = chat.state.messages.get_mut("t1").unwrap();
        list[0].log_chat = said.map(str::to_owned);
        chat.fail_unconfirmed_except(&[]);
        assert_eq!(chat.held().len(), 1, "it goes at the next connection");
        let mut arrived = row(1, "u", "Mine");
        arrived["request"] = json!("m");
        arrived["chat"] = json!("d");
        let here = json!([row(1, "a/1", "Before")]);
        read_both(&mut book, [&here, &json!([arrived])]);
        chat.draw_logged("t1", &mut book, 6);
        assert_eq!(drawn(&chat), ["Before"], "{said:?}");
        assert!(chat.is_settled("m") && chat.held().is_empty(), "{said:?}");
    }
}

#[test]
fn a_chat_that_gets_its_log_draws_its_messages_until_its_rows_are_read() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    let mut message = turn(json!(["a/0", "a/1"]), json!([6000, 6500]));
    chat.apply(&snapshot(None, json!([]), json!([message])));
    let logged = snapshot(Some("c"), json!([]), json!([]));
    chat.apply(&event(2, "topic", json!({"topic": logged["topics"][0]})));
    chat.draw_logged("t1", &mut book, 1);
    assert!(chat.draws_messages("t1"));
    assert_eq!(chat.drawn("t1").len(), 1);
    (message["rev"], message["log_chat"]) = (2.into(), "c".into());
    chat.apply(&event(3, "edit", json!({"message": message})));
    assert_eq!(chat.drawn("t1").len(), 1);
    read(&mut book, &json!([row(3, "a/0", "One")]));
    chat.draw_logged("t1", &mut book, 2);
    assert!(!chat.draws_messages("t1"));
    assert_eq!(drawn(&chat), ["One", "Two"]);
    // One that has its log as it comes shows nothing before its rows.
    let mut other = Chat::new();
    other.apply(&logged);
    assert!(!other.draws_messages("t1") && other.drawn("t1").is_empty());
}

#[test]
fn the_list_says_the_servers_line_and_what_is_live() {
    let mut chat = Chat::new();
    let live = json!([turn(json!(["a/0", "a/1"]), json!([6000, 6500]))]);
    chat.apply(&snapshot(Some("c"), json!([line(3, 1)]), live));
    let active = |chat: &Chat| chat.activity(&chat.state.topics["t1"]);
    assert_eq!(chat.unread(TOPIC), 3);
    assert_eq!(chat.markable(None), ["t1"]);
    assert_eq!(
        chat.row_preview(TOPIC, AgentState::Idle).unwrap(),
        "The last row"
    );
    assert_eq!(active(&chat), 6000);
    let running = chat.row_preview(TOPIC, AgentState::Running).unwrap();
    assert!(running.contains("Two"), "{running}");
    // A line of a chat it had before says nothing.
    let mut old = line(7, 1);
    old["log_chat"] = "old".into();
    chat.apply(&event(2, "chat_line", old));
    assert_eq!(chat.unread(TOPIC), 0);
    chat.apply(&event(3, "chat_line", line(2, 1)));
    assert_eq!(chat.unread(TOPIC), 2);
    chat.apply(&event(4, "topic_deleted", json!({"topic": "t1"})));
    assert!(chat.state.lines.is_empty());
}

#[test]
fn reading_moves_the_rows_mark_of_the_chat_it_has_now() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    chat.apply(&snapshot(Some("c"), json!([line(2, 1)]), json!([])));
    assert_eq!(chat.mark_rows_read(TOPIC, false), None);
    read(
        &mut book,
        &json!([row(2, "z", "Before"), row(3, "a/0", "One")]),
    );
    chat.draw_logged("t1", &mut book, 2);
    // The line says seven, of which three are here: the rest is marked once drawn.
    assert_eq!(chat.mark_rows_read(TOPIC, false), Some((3, "c".into())));
    assert_eq!(chat.unread(TOPIC), 2);
    assert_eq!(chat.mark_rows_read(TOPIC, false), None);
    let mut later = LogBook::default();
    read(
        &mut later,
        &json!([row(3, "a/0", "One"), row(7, "a/1", "Two")]),
    );
    chat.draw_logged("t1", &mut later, 3);
    assert_eq!(chat.mark_rows_read(TOPIC, false), Some((7, "c".into())));
    assert_eq!(chat.unread(TOPIC), 0);
    assert_eq!(chat.mark_rows_read(TOPIC, false), None);
    // From the list, with what is not drawn here.
    chat.draw_logged("t1", &mut book, 4);
    chat.apply(&event(2, "chat_line", line(1, 3)));
    assert_eq!(chat.mark_rows_read(TOPIC, false), None);
    assert_eq!(chat.mark_rows_read(TOPIC, true), Some((7, "c".into())));
    chat.apply(&event(3, "chat_line", line(0, 3)));
    // Another device's.
    let read_n = |chat: &Chat| chat.state.lines["t1"].read_n;
    let told = |seq, n, of: &str| {
        event(
            seq,
            "read",
            json!({"topic": "t1", "upto": "0", "n": n, "log_chat": of}),
        )
    };
    chat.apply(&told(4, 9, "old"));
    assert_eq!(read_n(&chat), 3);
    chat.apply(&told(5, 5, "c"));
    assert_eq!(read_n(&chat), 5);
}

fn at(id: u64) -> Value {
    json!({"id": id.to_string(), "topic": "t1", "from": "agent", "ts": id * 1000, "kind": "text",
        "text": format!("m{id}"), "format": "markdown"})
}

/// A chat with what lies between messages 2 and 40 missing; what is asked for as that shows.
fn with_a_gap(draws: Option<&mut LogBook>) -> (Chat, Vec<Effect>) {
    let mut chat = Chat::new();
    let mut first = snapshot(Some("c"), json!([]), json!([at(1), at(2)]));
    first["older"] = json!(["t1"]);
    chat.apply(&first);
    if let Some(book) = draws {
        chat.draw_logged("t1", book, 1);
    }
    let mut next = snapshot(Some("c"), json!([]), json!([at(40), at(41)]));
    (next["seq"], next["older"]) = (50.into(), json!(["t1"]));
    let asked = chat.apply(&next);
    (chat, asked)
}

fn asks_older(effects: &[Effect]) -> bool {
    let is_older =
        |effect: &Effect| matches!(effect, Effect::Older { before, .. } if before == "40");
    effects.iter().any(is_older)
}

#[test]
fn what_is_missing_among_the_messages_is_asked_for_unless_the_log_is_drawn() {
    // An app that draws none of the log.
    assert!(asks_older(&with_a_gap(None).1));
    let mut book = LogBook::default();
    let (mut chat, asked) = with_a_gap(Some(&mut book));
    assert!(!asks_older(&asked));
    // The server can't answer for it any more.
    let mut topic = snapshot(None, json!([]), json!([]))["topics"][0].clone();
    topic["title"] = "u".into();
    assert!(asks_older(&chat.apply(&event(
        51,
        "topic",
        json!({"topic": topic})
    ))));
}

#[test]
fn a_page_read_again_keeps_the_ids_that_are_drawn() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    let live = json!([turn(json!(["a/0", "a/1"]), json!([6000, 6500]))]);
    chat.apply(&snapshot(Some("c"), json!([line(1, 1)]), live));
    read(&mut book, &json!([row(2, "z", "Before")]));
    chat.draw_logged("t1", &mut book, 1);
    let ids = |chat: &Chat| {
        let drawn = chat.drawn("t1").iter().filter(|m| !m.is_status());
        drawn.map(|m| m.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(ids(&chat), ["c.2", "40~0", "40~1"]);
    // The log is another one: its chats are read from their newest again.
    book.told(Some("w"));
    let ask = book.asks().remove(0);
    book.answered(&ask.id, &json!({"anew": true}).to_string());
    let rows = json!([
        row(2, "z", "Before"),
        row(6, "a/0", "One"),
        row(7, "a/1", "Two")
    ]);
    read(&mut book, &rows);
    chat.draw_logged("t1", &mut book, 2);
    assert_eq!(ids(&chat), ["c.2", "40~0", "40~1"]);
}

#[test]
fn what_never_got_its_row_has_its_minute_again_after_a_reconnect_with_nothing_new() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    let lost = json!([{"id": "41", "topic": "t1", "from": "agent", "ts": 6000, "kind": "text",
        "text": "Lost", "format": "markdown", "sources": ["a/1"], "said": [6000], "log_chat": "c"}]);
    let mut idle = snapshot(Some("c"), json!([line(0, 1)]), lost);
    idle["topics"][0]["state"] = "idle".into();
    let unlogged = |chat: &Chat| chat.drawn("t1").iter().any(|m| m.unlogged);
    let rows = json!([row(1, "z", "Before")]);
    chat.apply(&idle);
    read(&mut book, &rows);
    assert_eq!(chat.draw_logged("t1", &mut book, 1_000), Some(60_000));

    // The snapshot draws it before the first changes are answered: no minute passes meanwhile.
    book.connected();
    chat.apply(&idle);
    assert_eq!(chat.draw_logged("t1", &mut book, 11_000), None);
    assert!(answer(&mut book, &rows), "the chat is drawn again");
    assert_eq!(chat.draw_logged("t1", &mut book, 12_000), Some(60_000));
    assert!(!unlogged(&chat));
    // Only the connection's first: later ones with nothing new draw nothing.
    book.told(Some("w"));
    assert!(!answer(&mut book, &rows));
    assert_eq!(chat.draw_logged("t1", &mut book, 72_000), None);
    assert!(unlogged(&chat));
}

#[test]
fn nothing_is_said_to_have_no_row_while_offline() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    let lost = json!([{"id": "41", "topic": "t1", "from": "agent", "ts": 6000, "kind": "text",
        "text": "Lost", "format": "markdown", "sources": ["a/1"], "said": [6000], "log_chat": "c"}]);
    let mut idle = snapshot(Some("c"), json!([line(0, 1)]), lost);
    idle["topics"][0]["state"] = "idle".into();
    let unlogged = |chat: &Chat| chat.drawn("t1").iter().any(|m| m.unlogged);
    let rows = json!([row(1, "z", "Before")]);
    chat.apply(&idle);
    read(&mut book, &rows);
    assert_eq!(chat.draw_logged("t1", &mut book, 1_000), Some(60_000));
    book.disconnected();
    for now in [2_000, 61_000, 600_000] {
        assert_eq!(chat.draw_logged("t1", &mut book, now), None);
        assert!(!unlogged(&chat));
    }
    book.connected();
    assert!(answer(&mut book, &rows));
    assert_eq!(chat.draw_logged("t1", &mut book, 601_000), Some(60_000));
    chat.draw_logged("t1", &mut book, 661_000);
    assert!(unlogged(&chat));
}

#[test]
fn a_copy_draws_what_the_first_did() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    let live = json!([turn(json!(["a/0", "a/1"]), json!([6000, 6500]))]);
    chat.apply(&snapshot(Some("c"), json!([line(1, 1)]), live));
    read(&mut book, &json!([row(2, "z", "Before")]));
    chat.draw_logged("t1", &mut book, 1);
    let copy = chat.copied();
    assert_eq!(drawn(&copy), ["Before", "One", "Two"]);
    assert_eq!(copy.drawn_span("t1"), chat.drawn_span("t1"));
    assert_eq!(copy.active("t1"), Some(6000));
}

#[test]
fn the_first_question_of_a_chat_stands_above_its_reply_before_the_log_has_its_place() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    let sent = json!({"id": "39", "topic": "t1", "from": "owner", "ts": 5000, "kind": "text",
        "text": "Question", "format": "plain", "receipt": "read", "client_id": "p1",
        "sources": ["u1"], "said": [5000], "log_chat": "c"});
    let mut waits = row(1, "u1", "Question");
    (waits["kind"], waits["state"], waits["request"]) =
        ("message".into(), "given".into(), "p1".into());
    waits["message"]["from"] = "owner".into();
    waits.as_object_mut().unwrap().remove("n");
    let live = json!([sent, turn(json!(["a/0", "a/1"]), json!([6000, 6500]))]);
    chat.apply(&snapshot(Some("c"), json!([line(0, 0)]), live));
    read(&mut book, &json!([waits]));
    chat.draw_logged("t1", &mut book, 7000);
    assert_eq!(drawn(&chat), ["Question", "One", "Two"]);
}

/// Replies 1 to `to` as a server from before the log's rows were named sends them, or again as a newer one does.
fn plain(from: u64, to: u64, history: bool) -> Value {
    let reply = |n: u64| {
        let mut message = json!({"id": n.to_string(), "topic": "t1", "from": "agent", "ts": n * 1000,
            "kind": "text", "text": format!("Reply {n}"), "format": "markdown"});
        if history {
            message["history"] = true.into();
        }
        message
    };
    (from..=to).map(reply).collect()
}

fn replies(to: u64) -> Vec<String> {
    (1..=to).map(|n| format!("Reply {n}")).collect()
}

/// The app started again with what it saved.
fn restarted(chat: &Chat) -> Chat {
    let mut next = Chat::new();
    assert!(next.load_meta(&chat.save_meta()));
    assert!(next.load_chat("t1", &chat.save_chat("t1")));
    next
}

/// The book of a log that has the first `to` replies.
fn logged(to: u64) -> LogBook {
    let mut book = LogBook::default();
    let rows: Value = (1..=to)
        .map(|n| row(n, &format!("a/{n}"), &format!("Reply {n}")))
        .collect();
    read(&mut book, &rows);
    book
}

/// The snapshot of a server that names rows, with the newest messages of before as history.
fn updated(messages: Value) -> Value {
    let line = json!({"topic": "t1", "preview": "x", "active_ms": 30000, "unread": 0, "read_n": 30,
        "newest_n": 30, "log_chat": "c"});
    let mut snapshot = snapshot(Some("c"), json!([line]), messages);
    (snapshot["epoch"], snapshot["older"]) = ("e2".into(), json!(["t1"]));
    snapshot["topics"][0]["state"] = "idle".into();
    snapshot
}

/// What was saved before the server named rows is drawn once, whichever was updated first.
#[test]
fn what_an_older_version_saved_shows_once_beside_its_rows() {
    // As the app before saved it: with nothing of which messages name a row.
    let mut old = Chat::new();
    old.apply(&snapshot(None, json!([]), plain(1, 30, false)));
    assert!(!old.save_meta().contains("unnamed\""));

    // The app and the server at once, or the app first: it holds the newest as they came.
    let mut chat = restarted(&old);
    chat.apply(&updated(plain(11, 30, true)));
    assert!(chat.draws_messages("t1"), "its rows are not here yet");
    assert_eq!(chat.drawn("t1").len(), 30);
    let mut book = logged(30);
    chat.draw_logged("t1", &mut book, 1);
    assert_eq!(drawn(&chat), replies(30));
    let mut again = restarted(&chat);
    again.draw_logged("t1", &mut book, 2);
    assert_eq!(drawn(&again), replies(30), "nor after the next start");

    // The server first: the app resumes with no snapshot, and a `topic` event names the log.
    let mut chat = restarted(&old);
    chat.apply(&json!({"type": "welcome", "epoch": "e", "seq": 1, "device": "d", "features": {}}));
    let topic = updated(json!([]))["topics"][0].clone();
    chat.apply(&event(2, "topic", json!({"topic": topic})));
    chat.draw_logged("t1", &mut book, 1);
    assert_eq!(drawn(&chat), replies(30));
}

/// Message `id` of before, or of now, with `more` of its own.
fn one(id: u64, from: &str, text: &str, more: Value) -> Value {
    let mut message = json!({"id": id.to_string(), "topic": "t1", "from": from, "ts": id * 1000,
        "kind": "text", "text": text, "format": "plain"});
    let more = more.as_object().unwrap().clone();
    message.as_object_mut().unwrap().extend(more);
    message
}

/// The `topic` event of the chat, with a `log` or none.
fn named(seq: u64, log: Option<&str>) -> Value {
    let mut topic = snapshot(log, json!([]), json!([]))["topics"][0].clone();
    topic["state"] = "idle".into();
    event(seq, "topic", json!({"topic": topic}))
}

#[test]
fn what_never_gets_a_row_shows_beside_what_an_older_version_saved() {
    let question = json!({"format": "question", "buttons": [[{"text": "A", "data": "a"}]],
        "question": {"review": false, "prompt": "Which?", "multi": false, "freeform": false,
            "options": [], "actions": [], "extras": [], "submits_on_pick": true}});
    let mut before = plain(1, 3, false);
    before.as_array_mut().unwrap().extend([
        one(
            4,
            "owner",
            "Read",
            json!({"receipt": "read", "outcome": "accepted"}),
        ),
        one(5, "agent", "Alert", json!({"alert": "bell"})),
        one(
            6,
            "agent",
            "Alert in Markdown",
            json!({"alert": "bell", "format": "markdown"}),
        ),
        one(
            7,
            "agent",
            "Timer",
            json!({"timer": {"id": "x", "ends_ms": 99, "state": "done"}}),
        ),
        one(8, "agent", "Notice", json!({})),
        one(
            9,
            "owner",
            "Dropped",
            json!({"receipt": "dropped", "reason": "It ended"}),
        ),
        one(10, "owner", "Cancelled", json!({"receipt": "cancelled"})),
        one(
            11,
            "owner",
            "Rejected",
            json!({"outcome": "rejected", "reason": "No"}),
        ),
        one(12, "owner", "Waits", json!({"receipt": "waiting"})),
        one(13, "agent", "Which?", question),
    ]);
    let held = before.as_array().unwrap().len();
    let mut old = Chat::new();
    old.apply(&snapshot(None, json!([]), before));
    assert_eq!(old.list("t1").len(), held);
    let kept = [
        "Alert",
        "Alert in Markdown",
        "Timer",
        "Notice",
        "Dropped",
        "Cancelled",
        "Rejected",
        "Waits",
        "Which?",
    ];
    let shows = |chat: &Chat, also: &[&str]| {
        let mut shown = drawn(chat);
        shown.sort_unstable();
        let mut all: Vec<&str> = [&["Reply 1", "Reply 2", "Reply 3"], &kept[..], also].concat();
        all.sort_unstable();
        assert_eq!(shown, all);
    };
    let mut snapshot = updated(plain(1, 3, true));
    snapshot["waiting"] = json!([{"topic": "t1", "id": "12", "receipt": "waiting"}]);
    // The app first or both at once; and the server first, which only names the log.
    for update in [snapshot, named(2, Some("c"))] {
        let mut chat = restarted(&old);
        chat.apply(&update);
        let mut book = logged(3);
        chat.draw_logged("t1", &mut book, 1);
        shows(&chat, &[]);
        // What waited over the update and never came to its agent says so.
        for (seq, receipt) in [(3, "dropped"), (4, "cancelled")] {
            let ended = json!({"topic": "t1", "id": "12", "receipt": receipt});
            chat.apply(&event(seq, "receipt", ended));
            chat.draw_logged("t1", &mut book, 2);
            shows(&chat, &[]);
        }
        let since = one(14, "agent", "Since", json!({"format": "markdown"}));
        chat.apply(&event(5, "message", json!({"message": since})));
        chat.draw_logged("t1", &mut book, 3);
        shows(&chat, &["Since"]);
        // Its `log` goes and comes back, over a start.
        chat.apply(&named(6, None));
        let mut chat = restarted(&chat);
        chat.apply(&named(7, Some("c")));
        chat.draw_logged("t1", &mut book, 4);
        shows(&chat, &["Since"]);
    }
}

/// Reply `n` as a server that names rows sends it live.
fn sourced(n: u64) -> Value {
    let more = json!({"format": "markdown", "sources": [format!("a/{n}")], "said": [n * 1000]});
    one(n, "agent", &format!("Reply {n}"), more)
}

/// An alert as message 31, and as 32 a message that its agent never got.
fn without_a_row() -> [Value; 2] {
    [
        one(31, "agent", "Alert", json!({"alert": "bell"})),
        one(32, "owner", "Dropped", json!({"receipt": "dropped"})),
    ]
}

/// Draws the chat, also as after a start: the first `to` replies once, and `more` after them.
#[track_caller]
fn shows_once(chat: &mut Chat, to: u64, more: &[&str]) {
    let mut all = replies(to);
    all.extend(more.iter().map(|text| (*text).to_owned()));
    chat.draw_logged("t1", &mut logged(to), 1);
    assert_eq!(drawn(chat), all);
    let mut again = restarted(chat);
    again.draw_logged("t1", &mut logged(to), 2);
    assert_eq!(drawn(&again), all, "after a start");
}

/// Replies 11 to 30 as an older app saved them, what never gets a row among them, and the older
/// ones, which the server named as the owner scrolled up to them.
fn scrolled_up() -> Chat {
    let mut before = plain(11, 30, false);
    before.as_array_mut().unwrap().extend(without_a_row());
    let mut first = snapshot(None, json!([]), before);
    first["older"] = json!(["t1"]);
    let mut old = Chat::new();
    old.apply(&first);
    let mut chat = restarted(&old);
    chat.apply(
        &json!({"type": "older_result", "request": "r", "topic": "t1", "before": "11",
        "messages": (1..=10).map(sourced).collect::<Vec<_>>(), "more": false}),
    );
    assert_eq!(chat.list("t1").len(), 32);
    chat
}

#[test]
fn what_an_older_version_saved_shows_once_below_older_pages_that_name_their_rows() {
    // By the snapshot of the updated server, or by a `topic` event that names the log.
    for update in [updated(plain(11, 30, true)), named(2, Some("c"))] {
        let mut chat = scrolled_up();
        chat.apply(&update);
        shows_once(&mut chat, 30, &["Alert", "Dropped"]);
        // What comes since is new, also with no row named.
        let since = one(33, "agent", "Since", json!({"format": "markdown"}));
        chat.apply(&event(3, "message", json!({"message": since})));
        shows_once(&mut chat, 30, &["Alert", "Dropped", "Since"]);
        // So it is as the `log` goes and comes back.
        chat.apply(&named(4, None));
        assert_eq!(chat.drawn("t1").len(), 33);
        let mut chat = restarted(&chat);
        chat.apply(&named(5, Some("c")));
        shows_once(&mut chat, 30, &["Alert", "Dropped", "Since"]);
    }
}

#[test]
fn a_snapshot_that_names_the_rows_of_some_messages_shows_each_once() {
    let some = |history: bool| {
        let mut messages = plain(1, 30, history);
        for n in (3..=30).step_by(3) {
            messages[n as usize - 1] = sourced(n);
        }
        messages.as_array_mut().unwrap().extend(without_a_row());
        messages
    };
    // It is held so as the chat gets its `log`, and told so again with it.
    let mut held = Chat::new();
    held.apply(&snapshot(None, json!([]), some(false)));
    for update in [updated(some(true)), updated(json!([])), named(2, Some("c"))] {
        let mut chat = restarted(&held);
        chat.apply(&update);
        shows_once(&mut chat, 30, &["Alert", "Dropped"]);
    }
    // To a phone that holds nothing yet.
    let mut chat = Chat::new();
    chat.apply(&updated(some(true)));
    shows_once(&mut chat, 30, &["Alert", "Dropped"]);
}

#[test]
fn a_running_turn_that_says_a_part_has_no_row_goes_on_as_its_chat_gets_a_log() {
    let mut messages = plain(1, 3, false);
    let running = turn(json!(["", ""]), json!([6000, 6500]));
    messages.as_array_mut().unwrap().push(running);
    let mut chat = Chat::new();
    chat.apply(&snapshot(None, json!([]), messages));
    chat.apply(&event(
        2,
        "topic",
        json!({"topic": snapshot(Some("c"), json!([]), json!([]))["topics"][0]}),
    ));
    shows_once(&mut chat, 3, &["One", "Two"]);
}

/// A chat that moves to another endpoint, under another ID there, keeps which messages are from before.
#[test]
fn what_came_since_stays_new_as_the_chat_moves_to_another_endpoint() {
    let frame = |epoch: &str, id: &str, key: Option<&str>, log: Option<&str>| {
        let mut frame = snapshot(log, json!([]), json!([]));
        frame["epoch"] = epoch.into();
        let topic = &mut frame["topics"][0];
        (topic["id"], topic["state"]) = (id.into(), "idle".into());
        if let Some(key) = key {
            topic["fleet_key"] = key.into();
        }
        frame
    };
    let key = Some("conversation");
    let start = || {
        let mut chat = scrolled_up();
        chat.apply(&frame("e", "t1", key, Some("c")));
        let since = one(33, "agent", "Since", json!({"format": "markdown"}));
        chat.apply(&event(2, "message", json!({"message": since})));
        chat
    };
    let all = ["Alert", "Dropped", "Since"];
    // The other endpoint has the chat's log at once, or first none, and back again.
    for log in [Some("c"), None] {
        let mut chat = start();
        chat.apply(&frame("desk", "t9", key, log));
        assert_eq!(chat.list("t9").len(), 33);
        chat.apply(&frame("e", "t1", key, Some("c")));
        shows_once(&mut chat, 30, &all);
    }
    // The other names its key only later, by an event or a snapshot; until then it is set aside.
    let late = frame("desk", "t1", key, Some("c"));
    let by_event = event(2, "topic", json!({"topic": late["topics"][0]}));
    for claims in [by_event, late] {
        for log in [Some("c"), None] {
            let mut chat = start();
            chat.apply(&frame("other", "t9", key, Some("c")));
            chat.apply(&frame("desk", "t1", None, log));
            assert!(chat.list("t1").is_empty());
            chat.apply(&claims);
            shows_once(&mut chat, 30, &all);
        }
    }
}

#[test]
fn a_message_that_waited_over_the_update_and_was_read_is_its_row() {
    let mut before = plain(1, 3, false);
    let waits = one(4, "owner", "Waits", json!({"receipt": "waiting"}));
    before.as_array_mut().unwrap().push(waits);
    let mut chat = Chat::new();
    chat.apply(&snapshot(None, json!([]), before));
    chat.apply(&named(2, Some("c")));
    let mut book = logged(3);
    chat.draw_logged("t1", &mut book, 1);
    assert_eq!(drawn(&chat).last(), Some(&"Waits"));
    let read = json!({"topic": "t1", "id": "4", "receipt": "read"});
    chat.apply(&event(3, "receipt", read));
    chat.draw_logged("t1", &mut book, 2);
    assert_eq!(drawn(&chat), replies(3));
}

#[test]
fn what_the_owner_just_sent_stays_as_the_chat_gets_its_log() {
    let mut chat = Chat::new();
    let command = json!({"outcome": "accepted", "sources": [""]});
    let sent = json!([
        one(1, "owner", "/status", command),
        one(2, "owner", "On its way", json!({}))
    ]);
    chat.apply(&snapshot(None, json!([]), sent));
    chat.apply(&named(2, Some("c")));
    let mut book = logged(0);
    chat.draw_logged("t1", &mut book, 1);
    assert_eq!(drawn(&chat), ["/status", "On its way"]);
    // Its agent has it: it is its row from here on.
    let outcome = json!({"topic": "t1", "id": "2", "outcome": "accepted"});
    chat.apply(&event(3, "outcome", outcome));
    chat.apply(&event(
        4,
        "receipt",
        json!({"topic": "t1", "id": "2", "receipt": "read"}),
    ));
    let mut asked = row(1, "u/1", "On its way");
    (asked["kind"], asked["message"]["from"]) = ("message".into(), "owner".into());
    asked["message"]["format"] = "plain".into();
    let mut book = LogBook::default();
    read(&mut book, &json!([asked]));
    chat.draw_logged("t1", &mut book, 2);
    let mut shown = drawn(&chat);
    shown.sort_unstable();
    assert_eq!(shown, ["/status", "On its way"]);
}

#[test]
fn a_chat_not_opened_since_shows_what_is_held_until_its_rows_come() {
    let mut chat = Chat::new();
    chat.apply(&snapshot(None, json!([]), plain(1, 5, false)));
    chat.apply(&updated(plain(1, 5, true)));
    let mut chat = restarted(&chat);
    let mut book = LogBook::default();
    book.open("w", "c");
    chat.draw_logged("t1", &mut book, 1);
    assert_eq!(drawn(&chat), replies(5));
    chat.draw_logged("t1", &mut logged(6), 2);
    assert_eq!(drawn(&chat), replies(6));
}

#[test]
fn a_chat_is_read_only_once_its_rows_show() {
    let mut chat = Chat::new();
    let live = json!([{"id": "41", "topic": "t1", "from": "agent", "ts": 6000, "kind": "text",
        "text": "Unseen", "format": "markdown", "sources": ["a/9"], "said": [6000], "log_chat": "c"}]);
    chat.apply(&snapshot(Some("c"), json!([line(3, 1)]), live.clone()));
    let mut book = LogBook::default();
    book.open("w", "c");
    chat.draw_logged("t1", &mut book, 1);
    assert_eq!(chat.mark_shown_read(TOPIC, false), (None, None));
    assert_eq!(chat.unread(TOPIC), 3);
    chat.draw_logged("t1", &mut logged(7), 2);
    let marked = chat.mark_shown_read(TOPIC, false);
    assert_eq!(marked, (Some(41), Some((7, "c".into()))));
    assert_eq!(chat.unread(TOPIC), 0);
    // From a list it is read without being opened.
    let mut chat = Chat::new();
    chat.apply(&snapshot(Some("c"), json!([line(3, 1)]), live));
    let marked = chat.mark_shown_read(TOPIC, true);
    assert_eq!(marked, (Some(41), Some((7, "c".into()))));
}

/// Answers all `book` asks, of a log with the chats `c` and `d`.
fn read_both(book: &mut LogBook, rows: [&Value; 2]) {
    book.connected();
    for (chat, rows) in ["c", "d"].into_iter().zip(rows) {
        book.open("w", chat);
        answer(book, rows);
        assert!(book.stand("w", chat).read);
    }
}

/// `/clear` began another conversation as the owner wrote, and the server started anew since.
#[test]
fn a_message_goes_from_a_chat_once_another_is_seen_to_have_its_row() {
    let request = "c0000000000000000000000000000000000000005";
    let sent = json!({"id": "50", "topic": "t1", "from": "owner", "ts": 9000, "kind": "text",
        "text": "Next", "format": "plain", "client_id": request, "outcome": "accepted",
        "log_chat": "c"});
    let mut said = turn(json!(["d/2"]), json!([9500]));
    (said["log_chat"], said["responses"], said["same"]) =
        (Value::Null, json!(["Here"]), json!(["z"]));
    let mut chat = Chat::new();
    chat.apply(&snapshot(Some("c"), json!([]), json!([said, sent])));
    let mut asked = row(1, "d/1", "Next");
    (asked["request"], asked["kind"]) = (request.into(), "message".into());
    let mut answered = row(2, "d/2", "Here");
    (asked["chat"], answered["chat"]) = ("d".into(), "d".into());
    let here = json!([row(1, "a/1", "Before")]);

    let mut book = LogBook::default();
    read(&mut book, &here);
    chat.draw_logged("t1", &mut book, 1);
    assert_eq!(
        drawn(&chat).len(),
        3,
        "where it was written, until its row is known"
    );
    read_both(&mut book, [&here, &json!([asked, answered])]);
    chat.draw_logged("t1", &mut book, 2);
    assert_eq!(drawn(&chat), ["Before"]);
    // Also once the other chat's rows are let go.
    let mut later = LogBook::default();
    read(&mut later, &here);
    chat.draw_logged("t1", &mut later, 3);
    assert_eq!(drawn(&chat), ["Before"]);
}

/// The copy of a conversation has the same records: what its server said is of this chat stays.
#[test]
fn a_reply_stays_in_the_chat_it_is_said_to_be_of_though_a_copy_has_its_row() {
    let mut chat = Chat::new();
    let messages = json!([turn(json!(["a/1", "a/2"]), json!([6000, 6500]))]);
    chat.apply(&snapshot(Some("c"), json!([]), messages));
    let before = row(1, "a/0", "Before");
    let mut copies = [before.clone(), row(2, "a/1", "One")];
    for copy in &mut copies {
        copy["chat"] = "d".into();
    }
    let mut book = LogBook::default();
    read_both(&mut book, [&json!([before]), &json!(copies)]);
    chat.draw_logged("t1", &mut book, 1);
    assert_eq!(drawn(&chat), ["Before", "One", "Two"]);
}

/// A reply may land while its server knows nothing yet of the `/clear` before it, and is said to be
/// of the chat that was left. The conversation begun has none of that one's records.
#[test]
fn a_reply_goes_from_the_chat_left_once_the_one_begun_has_its_row() {
    let mut chat = Chat::new();
    let messages = json!([turn(json!(["d/1", "d/2"]), json!([6000, 6500]))]);
    chat.apply(&snapshot(Some("c"), json!([]), messages));
    let here = json!([row(1, "a/1", "Before")]);
    let mut begun = [row(1, "d/1", "One"), row(2, "d/2", "Two")];
    for row in &mut begun {
        row["chat"] = "d".into();
    }
    let mut book = LogBook::default();
    read(&mut book, &here);
    chat.draw_logged("t1", &mut book, 1);
    assert_eq!(drawn(&chat), ["Before", "One", "Two"]);
    read_both(&mut book, [&here, &json!(begun)]);
    chat.draw_logged("t1", &mut book, 2);
    assert_eq!(drawn(&chat), ["Before"]);
}

/// Every server knows the row, as it does not another's ID of a live message.
#[test]
fn a_reply_names_the_row_its_message_became() {
    let mut chat = Chat::new();
    let mut book = LogBook::default();
    let messages = json!([turn(json!(["a/0"]), json!([6000]))]);
    chat.apply(&snapshot(Some("c"), json!([]), messages));
    assert_eq!(chat.replied(TOPIC, "40"), "40");
    read(&mut book, &json!([row(3, "a/0", "One")]));
    chat.draw_logged("t1", &mut book, 1);
    let id = chat.drawn("t1")[0].id.clone();
    assert_eq!(chat.replied(TOPIC, &id), "c.3");
}

/// An app and a server of other versions word why a chat lacks messages otherwise: the chat stays,
/// on the wire and in what the app saved. `history`, the installed versions' field, is never sent.
#[test]
fn a_chat_stays_whatever_another_version_says_it_lacks() {
    let said = |field: &str, word: &str| {
        let mut frame = snapshot(None, json!([]), json!([]));
        frame["topics"][0][field] = json!(word);
        let mut chat = Chat::new();
        chat.apply(&frame);
        let topic = chat.state.topics.get("t1").expect("the chat is listed");
        let saved = serde_json::to_value(topic).unwrap();
        assert!(saved.get("history").is_none(), "{saved}");
        (topic.lacks.is_some(), saved)
    };
    let (known, saved) = said("lacks", "missing");
    assert!(known);
    assert!(!said("lacks", "a later version's").0);
    for word in ["failed", "retrying", "missing"] {
        assert!(!said("history", word).0, "{word}");
    }
    for (field, word, known) in [
        ("lacks", "missing", true),
        ("lacks", "a later version's", false),
        ("history", "retrying", true),
    ] {
        let mut saved = saved.clone();
        saved[field] = json!(word);
        let topic: vendetta_kit::models::Topic = serde_json::from_value(saved).unwrap();
        assert_eq!(topic.lacks.is_some(), known, "{field} {word}");
    }
}

/// A note between people has no row. A restarted server reads it back as `history` under another
/// ID, before the snapshot's end or after: a device that held it and one that did not draw it once,
/// where it was said.
#[test]
fn a_note_read_back_by_a_restarted_server_is_drawn_where_it_was_said() {
    let note = |id: &str, name: &str, history: bool| {
        json!({"id": id, "topic": "t1", "from": "owner", "ts": 1500, "kind": "text",
            "text": "Ana's note", "format": "plain", "same": ["note:7"], "history": history,
            "note": {"by": {"name": "ana", "display_name": name}, "mentions": []}, "log_chat": "c"})
    };
    let rows = json!([row(1, "a/0", "One"), row(2, "a/1", "Two")]);
    let all = ["One", "Ana's note", "Two"];
    let back = note("1500507", "Ana Maria", true);
    for held in [true, false] {
        for in_snapshot in [true, false] {
            let mut chat = Chat::new();
            let mut book = LogBook::default();
            read(&mut book, &rows);
            if held {
                chat.apply(&snapshot(Some("c"), json!([]), json!([])));
                chat.apply(&event(
                    2,
                    "message",
                    json!({"message": note("40", "Ana", false)}),
                ));
                chat.draw_logged("t1", &mut book, 9_000);
                assert_eq!(drawn(&chat), all);
            }
            let brought = if in_snapshot {
                json!([back])
            } else {
                json!([])
            };
            let mut again = snapshot(Some("c"), json!([]), brought);
            again["epoch"] = json!("e2");
            chat.apply(&again);
            if !in_snapshot {
                chat.apply(&event(2, "message", json!({ "message": back })));
            }
            chat.draw_logged("t1", &mut book, 9_500);
            assert_eq!(
                drawn(&chat),
                all,
                "held {held}, in the snapshot {in_snapshot}"
            );
            let mut notes = chat.drawn("t1").iter().filter_map(|m| m.note.as_ref());
            assert_eq!(notes.next().unwrap().by.display_name, "Ana Maria");
        }
    }
}

fn text(reset: bool, blocks: Value) -> Value {
    json!({"type": "reply_text", "topic": "t1", "reset": reset, "blocks": blocks})
}

#[test]
fn a_reply_shows_as_it_is_written_and_nothing_of_it_stays() {
    let (mut chat, mut book) = (Chat::new(), LogBook::default());
    let mut snap = snapshot(Some("c"), json!([line(0, 7)]), json!([]));
    assert!(
        chat.live_text_frame(TOPIC).is_none(),
        "the server has not said that it tells any"
    );
    snap["features"] = json!({"personal_hub": false, "narration": false, "narration_rewrite": false,
        "voice_max_seconds": 0, "live_text": true});
    chat.apply(&snap);
    assert_eq!(
        chat.live_text_frame(TOPIC),
        Some(json!({"type": "live_text", "topic": "t1"}))
    );
    read(&mut book, &json!([]));
    let unread = chat.unread(TOPIC);
    chat.take_changes();
    let mut told = |chat: &mut Chat, reset, blocks| {
        chat.apply(&text(reset, blocks));
        // The app draws the chats that changed again.
        let is_told = chat.take_changes().messages.contains_key("t1");
        chat.draw_logged("t1", &mut book, 1);
        let drawn = chat.drawn("t1").iter().filter(|m| m.writing);
        (is_told, drawn.map(|m| m.text.clone()).collect::<Vec<_>>())
    };
    let says = |all: &[&str]| {
        all.iter()
            .map(|text| (*text).to_owned())
            .collect::<Vec<_>>()
    };
    let hello = json!([{"block": "k.1", "at": 0, "text": "Héll"}]);
    assert_eq!(told(&mut chat, true, hello), (true, says(&["Héll"])));
    let more =
        json!([{"block": "k.1", "at": 5, "text": "o"}, {"block": "k.9", "at": 4, "text": "?"}]);
    assert_eq!(
        told(&mut chat, false, more.clone()),
        (true, says(&["Héllo"]))
    );
    assert!(
        !told(&mut chat, false, json!([])).0,
        "nothing new draws nothing"
    );
    // Told again from a place before, as the server starts over in the middle.
    let again = json!([{"block": "k.1", "at": 1, "text": "i"}]);
    assert_eq!(told(&mut chat, false, again).1, says(&["Hi"]));
    let whole = json!([{"block": "k.1", "at": 2, "text": "", "source": "s1"},
        {"block": "k.2", "at": 0, "text": "Next"}]);
    assert_eq!(told(&mut chat, false, whole).1, says(&["Hi", "Next"]));
    // Starting over leaves what is a row; taken back, that goes too.
    assert_eq!(told(&mut chat, true, json!([])).1, says(&["Hi"]));
    let gone = json!([{"block": "k.1", "at": 0, "text": "", "gone": true}]);
    assert_eq!(told(&mut chat, false, gone).1, says(&[]));

    // It is not saved, copied, or counted.
    assert_eq!(
        told(
            &mut chat,
            false,
            json!([{"block": "k.3", "at": 0, "text": "Secret"}])
        )
        .1
        .len(),
        1
    );
    assert!(!chat.save_meta().contains("Secret") && !chat.save_chat("t1").contains("Secret"));
    assert!(
        chat.copied().state.written.is_empty() && chat.state.messages.values().all(Vec::is_empty)
    );
    assert_eq!(chat.unread(TOPIC), unread);
    // The link goes; it comes back; the chat is another conversation: nothing of it is left.
    let ends: [&dyn Fn(&mut Chat); 3] = [
        &|chat| chat.unlinked(),
        &|chat| drop(chat.apply(&snap)),
        &|chat| {
            let mut topic = snap["topics"][0].clone();
            topic["log"]["chat"] = json!("another");
            chat.apply(&event(2, "topic", json!({"topic": topic})));
        },
    ];
    for end in ends {
        assert_eq!(
            told(
                &mut chat,
                true,
                json!([{"block": "k.4", "at": 0, "text": "Open"}])
            )
            .1
            .len(),
            1
        );
        end(&mut chat);
        assert!(chat.take_changes().messages.contains_key("t1"));
        assert!(chat.state.written.is_empty());
    }
}

#[test]
fn text_that_comes_before_the_chats_rows_or_its_log_is_drawn_with_them() {
    let hello = json!([{"block": "k.1", "at": 0, "text": "Hel"}]);
    let more = json!([{"block": "k.1", "at": 3, "text": "lo"}]);
    // The chat is opened: its text is here before its first page.
    let (mut chat, mut book) = (Chat::new(), LogBook::default());
    let snap = snapshot(Some("c"), json!([line(0, 7)]), json!([]));
    chat.apply(&snap);
    chat.apply(&text(true, hello.clone()));
    chat.draw_logged("t1", &mut book, 1);
    assert!(chat.drawn("t1").iter().all(|m| !m.writing));
    chat.apply(&text(false, more.clone()));
    chat.draw_logged("t1", &mut book, 2);
    read(&mut book, &json!([]));
    chat.draw_logged("t1", &mut book, 3);
    assert_eq!(chat.drawn("t1").last().unwrap().text, "Hello");

    // A new chat has no log yet as its first reply begins.
    let (mut chat, mut book) = (Chat::new(), LogBook::default());
    chat.apply(&snapshot(None, json!([line(0, 7)]), json!([])));
    chat.apply(&text(true, hello));
    chat.draw_logged("t1", &mut book, 1);
    chat.apply(&event(2, "topic", json!({"topic": snap["topics"][0]})));
    read(&mut book, &json!([]));
    chat.apply(&text(false, more));
    chat.draw_logged("t1", &mut book, 2);
    assert_eq!(chat.drawn("t1").last().unwrap().text, "Hello");

    // A piece is missing: the name is taken still, by which its row takes the place.
    let last = json!([{"block": "k.1", "at": 9, "text": "!", "source": "s1"}]);
    chat.apply(&text(false, last));
    assert_eq!(chat.state.written["t1"][0].source.as_deref(), Some("s1"));
}

/// The log's rows are `rows` as of `rev`: `book` hears of it, and asks.
fn changes(book: &mut LogBook, rev: u64, rows: &[Value]) {
    book.connected();
    book.open("w", "c");
    let at = json!({"epoch": "l", "rev": rev, "seen": rev});
    let rows = rows.iter().cloned().map(|mut row| {
        row["rev"] = json!(rev);
        row
    });
    let rows: Vec<Value> = rows.collect();
    for _ in 0..10 {
        for ask in book.asks() {
            let answer = match ask.action {
                "computers" => json!({"computers": [{"worker": "w", "name": "W", "at": at}]}),
                "chats" => json!({"chats": []}),
                "page" | "changes" => json!({"rows": rows, "at": at}),
                other => panic!("{other}"),
            };
            book.answered(&ask.id, &answer.to_string());
        }
    }
}

#[test]
fn the_fixture_of_a_reply_being_written_draws_as_it_says() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../fixtures/kit/written.json")).unwrap();
    let (mut chat, mut book) = (Chat::new(), LogBook::default());
    chat.apply(&snapshot(Some("c"), json!([line(0, 7)]), json!([])));
    // After the page's, which has `rev` 9.
    let mut rev = 9;
    for step in fixture["steps"].as_array().unwrap() {
        if let Some(rows) = step["rows"].as_array() {
            if book.stand("w", "c").read {
                rev += 1;
                changes(&mut book, rev, rows);
            } else {
                read(&mut book, &step["rows"]);
            }
        } else if step["unlinked"] == true {
            chat.unlinked();
        } else {
            chat.apply(&step["frame"]);
        }
        chat.draw_logged("t1", &mut book, 5_000);
        let drawn = chat.drawn("t1").iter().map(|m| {
            let mut drawn = json!({"id": m.id, "text": m.text});
            if m.writing {
                drawn["writing"] = json!(true);
                assert!(!m.may_be_spoken(), "{}", step["what"]);
            }
            drawn
        });
        let drawn: Vec<Value> = drawn.collect();
        assert_eq!(json!(drawn), step["draws"], "{}", step["what"]);
    }
}
