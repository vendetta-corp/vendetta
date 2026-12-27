//! A message that waited while its agent worked and was read in the middle of a turn, drawn from the
//! records in every order in which they can come: the chat has it once.
use serde_json::{Value, json};
use vendetta_kit::{chat::Chat, log::LogBook};

const CHAT: &str = "c";
const REQUEST: &str = "2549014F-0000-4000-8000-000000000001";

fn event(seq: u64, kind: &str, mut fields: Value) -> Value {
    (fields["type"], fields["seq"]) = (kind.into(), seq.into());
    fields
}

fn tool(key: u64, n: u64, rev: u64) -> Value {
    json!({"chat": CHAT, "key": key, "n": n, "rev": rev, "kind": "tool", "ts": 1000 * key,
        "source": format!("k{key}"), "name": "Bash", "line": format!("⏺ Bash(w{key})"), "failed": false})
}

/// The message's row: `n` once it was read.
fn sent(state: &str, n: Option<u64>, rev: u64) -> Value {
    let mut row = json!({"chat": CHAT, "key": 4, "rev": rev, "kind": "message", "state": state,
        "ts": 4000, "source": REQUEST, "request": REQUEST,
        "message": {"id": "c.4", "topic": CHAT, "from": "owner", "ts": 4000, "kind": "text",
            "text": "And this?", "format": "plain"}});
    if let Some(n) = n {
        row["n"] = n.into();
    }
    row
}

fn live(receipt: Option<&str>, name: Option<&str>) -> Value {
    let mut message = json!({"id": "50", "topic": "t1", "from": "owner", "ts": 4100, "kind": "text",
        "text": "And this?", "format": "plain", "client_id": REQUEST, "same": ["x1"]});
    if let Some(name) = name {
        message["sources"] = json!([name]);
        message["said"] = json!([4000]);
        message["log_chat"] = CHAT.into();
    }
    if let Some(receipt) = receipt {
        message["receipt"] = receipt.into();
    }
    message
}

fn turn(tools: u64) -> Value {
    let keys: Vec<u64> = (5..5 + tools).collect();
    let mark = vendetta_app_wire::EDIT_MARK;
    let said = keys
        .iter()
        .map(|key| format!("⏺ Bash(w{key}){mark}k{key}{mark}"));
    json!({"id": "40", "topic": "t1", "from": "agent", "ts": 3000, "kind": "text", "text": "Working",
        "format": "progress", "responses": said.collect::<Vec<_>>(),
        "same": keys.iter().map(|key| format!("t{key}")).collect::<Vec<_>>(),
        "sources": keys.iter().map(|_| "").collect::<Vec<_>>(),
        "said": keys.iter().map(|key| key * 1000).collect::<Vec<_>>(), "log_chat": CHAT})
}

/// Reads the log as it stands after `step` of `log`.
fn read(book: &mut LogBook, log: &[Vec<Value>], step: usize) {
    for _ in 0..6 {
        for ask in book.asks() {
            let rev = 10 * (step as u64 + 1);
            let at = json!({"epoch": "l", "rev": rev, "seen": rev});
            let rows = &log[step];
            let answer = match ask.action {
                "computers" => json!({"computers": [{"worker": "w", "name": "W", "at": at}]}),
                "chats" => json!({"chats": []}),
                "page" => json!({"rows": rows, "at": at}),
                "changes" => json!({"rows": rows, "at": at}),
                other => panic!("{other}"),
            };
            book.answered(&ask.id, &answer.to_string());
        }
    }
}

#[test]
fn a_message_read_in_the_middle_of_a_turn_shows_once_in_whatever_order_its_records_come() {
    // Named by its request; by its entry in the transcript; never.
    for name in [Some(REQUEST), Some("u4/0"), None] {
        let wrong = not_once(name);
        assert!(wrong.is_empty(), "named {name:?}: {wrong:#?}");
    }
}

/// The states in which the chat has the message twice or not at all, where the server names it `name`.
fn not_once(name: Option<&str>) -> Vec<String> {
    let first = json!({"chat": CHAT, "key": 1, "n": 1, "rev": 1, "kind": "message", "ts": 1000,
        "state": "read", "source": "u1/0", "message": {"id": "c.1", "topic": CHAT, "from": "owner",
        "ts": 1000, "kind": "text", "text": "Go", "format": "plain"}});
    let log = [
        vec![first.clone()],
        vec![first.clone(), sent("waiting", None, 11)],
        vec![first.clone(), sent("given", None, 21)],
        vec![
            first.clone(),
            sent("given", None, 21),
            tool(5, 2, 31),
            tool(6, 3, 32),
        ],
        vec![
            first,
            sent("read", Some(4), 41),
            tool(5, 2, 31),
            tool(6, 3, 32),
            tool(7, 5, 42),
        ],
    ];
    let entry = json!({"id": "9000003", "topic": "t1", "from": "owner", "ts": 9000, "kind": "text",
        "text": "And this?", "format": "plain", "history": true, "same": ["x1"]});
    let events = [
        event(2, "message", json!({"message": live(None, None)})),
        event(3, "edit", json!({"message": live(None, name)})),
        event(4, "edit", json!({"message": live(Some("waiting"), name)})),
        event(5, "edit", json!({"message": turn(1)})),
        event(6, "edit", json!({"message": turn(2)})),
        event(7, "messages", json!({"messages": [entry]})),
        event(8, "edit", json!({"message": live(Some("read"), name)})),
        event(9, "edit", json!({"message": turn(3)})),
    ];
    let mut wrong = Vec::new();
    // Every way the two streams can interleave: which of the 12 steps are the log's.
    for order in 0u32..1 << 12 {
        if order.count_ones() != 4 {
            continue;
        }
        let mut chat = Chat::new();
        chat.apply(
            &json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {},
            "groups": [], "topics": [{"id": "t1", "title": "t", "state": "running", "group": "g",
            "master": false, "manager": false, "read": "0", "created_ms": 1, "muted": false,
            "kept": false, "ephemeral": false, "reload_pending": false,
            "log": {"worker": "w", "chat": CHAT}}], "messages": [turn(0)], "lines": [],
            "root_read": "0", "queues": []}),
        );
        let mut book = LogBook::default();
        book.connected();
        book.open("w", CHAT);
        read(&mut book, &log, 0);
        chat.draw_logged("t1", &mut book, 1_000);
        let (mut heard, mut rows) = (0, 0);
        for step in 0..12 {
            if order >> step & 1 == 1 {
                rows += 1;
                book.told(Some("w"));
                read(&mut book, &log, rows);
            } else {
                chat.apply(&events[heard]);
                heard += 1;
            }
            chat.draw_logged("t1", &mut book, 1_000 + step as i64);
            let shown = chat.drawn("t1").iter().filter(|m| m.text == "And this?");
            let ids: Vec<_> = shown.map(|m| m.id.clone()).collect();
            if ids.len() != 1 {
                wrong.push(format!("heard {heard}, rows {rows}: {ids:?}"));
            }
        }
    }
    wrong.sort();
    wrong.dedup();
    wrong
}
