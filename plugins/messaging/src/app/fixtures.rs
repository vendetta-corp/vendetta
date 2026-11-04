//! Generates `fixtures/app/*.json`: server frame sequences with the state a
//! client must reach after applying them. The web and iOS kit tests replay
//! them, so both clients merge the same way. `UPDATE_WIRE=1` rewrites them.
//!
//! A state lists topics by ID (`id`, `title`, `state`, `read`), each chat's
//! messages in order (`id`, `from`, `text`, `history`, owner `delivery`, and
//! `receipt` where the server gave one), the
//! queued item IDs per chat, and unread counts; the root chat's key is "".
use super::*;
use crate::app_wire::{self as wire, Features, Group, Message, Queue, QueueItem, Snapshot};
use std::path::Path;

fn topic(id: &str, name: &str, group: Option<&str>, read: u64) -> wire::Topic {
    let (state, name) = parse_name(name);
    let project = group.map(|_| "muxscope");
    wire::Topic {
        id: id.into(),
        title: wire::clean_title(name, project),
        state,
        group: group.map(str::to_owned),
        master: name == "Master",
        manager: false,
        managed_by: None,
        read: read.to_string(),
        created_ms: 1_700_000_000_000,
        avatar: None,
        tools: Vec::new(),
        pins: Vec::new(),
        muted: false,
        kept: false,
        deletes_ms: None,
    }
}

fn message(id: &str, topic: Option<&str>, from: Sender, text: &str) -> Message {
    let mut message = Message::new(
        id.into(),
        topic.map(str::to_owned),
        from,
        1_700_000_000_000 + id.parse::<i64>().unwrap_or(0),
        Kind::Text,
        text.into(),
    );
    if from == Sender::Agent {
        message.format = TextFormat::Markdown;
    }
    message.derive();
    message
}

fn history(mut message: Message) -> Message {
    message.history = true;
    message
}

/// Transcript text between steps, as the server sends it back.
fn response(id: &str, topic: Option<&str>, text: &str) -> Message {
    let mut message = message(id, topic, Sender::Agent, "");
    message.format = TextFormat::Progress;
    message.responses = vec![text.into()];
    message.derive();
    history(message)
}

fn snapshot(epoch: &str, seq: u64, topics: Vec<wire::Topic>, messages: Vec<Message>) -> Value {
    wire::frame(
        "snapshot",
        &Snapshot {
            epoch: epoch.into(),
            seq,
            device: "d1".into(),
            features: Features::default(),
            groups: vec![Group {
                id: "g1".into(),
                name: "muxscope".into(),
            }],
            topics,
            messages,
            root_read: "0".into(),
            queues: Vec::new(),
        },
    )
}

fn event(seq: u64, mut value: Value) -> Value {
    value["seq"] = json!(seq);
    value
}

fn sync() -> Value {
    let master = topic("t0", "✓ Master", None, 0);
    let fixing = topic("t1", "▶ muxscope / ✳ Fix it", Some("g1"), 0);
    let review = topic("t2", "✓ muxscope / \u{f121} Review", Some("g1"), 0);
    let resuming = topic("t3", "◌ muxscope / Resumed", Some("g1"), 0);
    let mut renamed = fixing.clone();
    renamed.state = TopicState::Idle;
    let mut edited = message("102", Some("t1"), Sender::Agent, "Looking **again**");
    edited.edited = Some(1_700_000_000_500);
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![master, fixing, review, resuming],
            vec![
                message("101", Some("t1"), Sender::Owner, "hello"),
                message("102", Some("t1"), Sender::Agent, "Looking"),
                message("103", None, Sender::Agent, "Muxscope is ready"),
                message("110", Some("t2"), Sender::Agent, "Reviewed"),
            ],
        ),
        event(11, json!({"type": "topic", "topic": renamed})),
        event(
            12,
            json!({"type": "message", "message": message("104", Some("t1"), Sender::Agent, "Found it")}),
        ),
        event(13, json!({"type": "edit", "message": edited})),
        event(14, json!({"type": "delivered", "id": "101"})),
        event(
            15,
            json!({"type": "outcome", "topic": "t1", "id": "101", "outcome": "accepted"}),
        ),
        event(16, json!({"type": "read", "topic": "t1", "upto": "102"})),
        event(17, json!({"type": "topic_deleted", "topic": "t2"})),
        event(
            18,
            wire::frame(
                "queue",
                &Queue {
                    topic: "t1".into(),
                    items: vec![QueueItem {
                        id: "q1".into(),
                        text: "after this".into(),
                    }],
                    sending: None,
                    paused: false,
                },
            ),
        ),
        // A replayed event is already applied.
        event(
            12,
            json!({"type": "message", "message": message("105", Some("t1"), Sender::Agent, "Replayed")}),
        ),
    ];
    json!({
        "description": "A snapshot with a starting agent, then renames, new and edited messages, delivery, outcomes, read markers, deletion, and a queue; replays are ignored.",
        "frames": frames,
        "expect": {
            "topics": [
                {"id": "t0", "title": "Master", "state": "idle", "read": 0},
                {"id": "t1", "title": "Fix it", "state": "idle", "read": 102},
                {"id": "t3", "title": "Resumed", "state": "starting", "read": 0},
            ],
            "messages": {
                "": [{"id": "103", "from": "agent", "text": "Muxscope is ready", "history": false}],
                "t1": [
                    {"id": "101", "from": "owner", "text": "hello", "history": false, "delivery": "accepted"},
                    {"id": "102", "from": "agent", "text": "Looking **again**", "history": false},
                    {"id": "104", "from": "agent", "text": "Found it", "history": false},
                ],
            },
            "queues": {"t1": ["q1"]},
            "unread": {"t0": 0, "t1": 1, "t3": 0},
        },
    })
}

/// An owner prompt's receipt follows each `edit`: waiting, then read or
/// dropped; an edit without one clears it, as when the worker forgot it.
fn receipts() -> Value {
    let chat = topic("t1", "✓ muxscope / Fix it", Some("g1"), 0);
    let owner = |id: &str, text: &str, receipt: Option<wire::Receipt>| {
        let mut message = message(id, Some("t1"), Sender::Owner, text);
        message.outcome = Some(wire::Outcome::Accepted);
        message.receipt = receipt;
        message
    };
    let frames = vec![
        snapshot(
            "a",
            3,
            vec![chat],
            vec![
                owner("301", "read this", Some(wire::Receipt::Waiting)),
                owner("302", "and this", Some(wire::Receipt::Waiting)),
                owner("303", "untracked", None),
                owner("304", "forgotten", Some(wire::Receipt::Waiting)),
            ],
        ),
        event(
            4,
            json!({"type": "edit", "message": owner("301", "read this", Some(wire::Receipt::Read))}),
        ),
        event(
            5,
            json!({"type": "edit", "message": owner("302", "and this", Some(wire::Receipt::Dropped))}),
        ),
        event(
            6,
            json!({"type": "edit", "message": owner("304", "forgotten", None)}),
        ),
    ];
    json!({
        "description": "Owner prompts' receipts: one read, one dropped, one untracked, one the server forgot.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "idle", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "301", "from": "owner", "text": "read this", "history": false, "delivery": "accepted", "receipt": "read"},
                    {"id": "302", "from": "owner", "text": "and this", "history": false, "delivery": "accepted", "receipt": "dropped"},
                    {"id": "303", "from": "owner", "text": "untracked", "history": false, "delivery": "accepted"},
                    {"id": "304", "from": "owner", "text": "forgotten", "history": false, "delivery": "accepted"},
                ],
            },
            "queues": {},
            "unread": {"t1": 0},
        },
    })
}

fn history_matching() -> Value {
    let chat = topic("t1", "✓ muxscope / Fix it", Some("g1"), 0);
    let mut voice = message("201", Some("t1"), Sender::Owner, "");
    voice.kind = Kind::Voice;
    voice.transcript = Some("check the logs".into());
    voice.outcome = Some(wire::Outcome::Accepted);
    voice.derive();
    let mut progress = message("202", Some("t1"), Sender::Agent, "");
    progress.format = TextFormat::Progress;
    progress.responses = vec!["First look".into(), "Then a fix".into()];
    progress.derive();
    let frames = vec![
        snapshot(
            "a",
            3,
            vec![chat.clone()],
            vec![
                voice,
                progress,
                message("203", Some("t1"), Sender::Agent, "Done"),
            ],
        ),
        // The plugin restarted: transcript history repeats what the chat already has.
        snapshot(
            "b",
            5,
            vec![chat],
            vec![
                history(message("150", Some("t1"), Sender::Agent, "Earlier answer")),
                history(message("151", Some("t1"), Sender::Owner, "check the logs")),
                response("152", Some("t1"), "First look"),
                response("153", Some("t1"), "Then a fix"),
                history(message("154", Some("t1"), Sender::Agent, "Done")),
            ],
        ),
        // A live copy of a history message replaces it.
        event(
            6,
            json!({"type": "message", "message": message("204", Some("t1"), Sender::Agent, "Earlier answer")}),
        ),
    ];
    json!({
        "description": "After a restart, transcript history that repeats live messages (a voice note's transcript, each response of a running turn, a final reply) is dropped, and a later live copy replaces a history message.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "idle", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "201", "from": "owner", "text": "", "history": false, "delivery": "accepted"},
                    {"id": "202", "from": "agent", "text": "", "history": false},
                    {"id": "203", "from": "agent", "text": "Done", "history": false},
                    {"id": "204", "from": "agent", "text": "Earlier answer", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 3},
        },
    })
}

fn backfill() -> Value {
    let chat = topic("t1", "▶ muxscope / Fix it", Some("g1"), 0);
    let frames = vec![
        snapshot("a", 1, vec![chat], vec![]),
        // A revived conversation's transcript arrives as one batch.
        event(
            2,
            json!({"type": "messages", "messages": [
                history(message("301", Some("t1"), Sender::Owner, "Fix it")),
                history(message("302", Some("t1"), Sender::Agent, "Fixed")),
            ]}),
        ),
        event(
            3,
            json!({"type": "message", "message": message("303", Some("t1"), Sender::Agent, "Back again")}),
        ),
    ];
    json!({
        "description": "A revived chat's history arrives as one `messages` batch, in order before later live messages, and never counts as unread.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "running", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "301", "from": "owner", "text": "Fix it", "history": true},
                    {"id": "302", "from": "agent", "text": "Fixed", "history": true},
                    {"id": "303", "from": "agent", "text": "Back again", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 1},
        },
    })
}

fn catch_up() -> Value {
    let chat = topic("t1", "▶ muxscope / Fix it", Some("g1"), 0);
    let mut ready = chat.clone();
    ready.state = TopicState::Idle;
    let progress = |responses: &[&str]| {
        let mut message = message("102", Some("t1"), Sender::Agent, "");
        message.format = TextFormat::Progress;
        message.responses = responses.iter().map(|text| text.to_string()).collect();
        message.derive();
        message
    };
    let missed: Vec<Arc<String>> = [
        event(11, json!({"type": "message", "message": progress(&["Looking"])})),
        event(12, json!({"type": "delivered", "id": "101"})),
        event(13, json!({"type": "edit", "message": progress(&["Looking", "Found it"])})),
        event(14, json!({"type": "topic", "topic": ready})),
        event(
            15,
            json!({"type": "message", "message": message("103", Some("t1"), Sender::Agent, "Fixing")}),
        ),
        event(16, json!({"type": "read", "topic": "t1", "upto": "103"})),
        event(
            17,
            json!({"type": "edit", "message": message("103", Some("t1"), Sender::Agent, "Fixed")}),
        ),
    ]
    .iter()
    .map(|event| Arc::new(event.to_string()))
    .collect();
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![chat],
            vec![message("101", Some("t1"), Sender::Owner, "fix it")],
        ),
        wire::frame(
            "welcome",
            &wire::Welcome {
                epoch: "a".into(),
                seq: 17,
                device: "d1".into(),
                features: Features::default(),
            },
        ),
        batch(&missed, 17),
        // The batch covers everything up to its own `seq`.
        event(
            17,
            json!({"type": "message", "message": message("104", Some("t1"), Sender::Agent, "Replayed")}),
        ),
    ];
    json!({
        "description": "Missed events arrive after the welcome as one `events` batch holding each message's and topic's latest copy in its first place; the client applies them in one pass and takes the batch's `seq`.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "idle", "read": 103}],
            "messages": {
                "t1": [
                    {"id": "101", "from": "owner", "text": "fix it", "history": false, "delivery": "delivered"},
                    {"id": "102", "from": "agent", "text": "", "history": false},
                    {"id": "103", "from": "agent", "text": "Fixed", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 0},
        },
    })
}

/// What clients read aloud from a message, as the server's own narration
/// derives it: `fixtures/speakable.json` holds `[{text, spoken}]`.
fn speakable() -> Value {
    let cases = [
        "Done, and **the bug** is fixed in `app.rs`.",
        "# Done\n\nI fixed **the bug** in `app.rs`; see [the PR](https://x.dev/1) or https://x.dev/2\n\n> thinking\n\n```\ncode\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nAll green",
        "Steps:\n\n1. Read the logs\n2. Fix the *race*\n   in the scheduler\n- [x] tests pass\n- [ ] ship it",
        "## Summary\nThe cache is warm!\nNext I check the deploy?",
        "⏺ Read(src/app.rs)\n⏺ Edit(src/app.rs)",
        "Found it.\n⏺ Bash(cargo test)",
        "First look\u{2029}Then a fix",
        "Visit <https://example.com/a> and ~~old~~ new text\n\n---\n\n***Bold italic*** wins",
        "~~~rust\nfn main() {}\n~~~\nAfter the fence",
        "Path snake_case_name stays; a\\*star\\* escaped.",
        "![diagram](https://x.dev/d.png) shows it",
        "",
    ];
    json!(
        cases
            .iter()
            .map(|text| json!({"text": text, "spoken": crate::narration::speakable(text)}))
            .collect::<Vec<_>>()
    )
}

#[test]
fn client_fixtures_are_current() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/app");
    let update = std::env::var_os("UPDATE_WIRE").is_some();
    for (name, fixture) in [
        ("sync", sync()),
        ("history", history_matching()),
        ("backfill", backfill()),
        ("catch-up", catch_up()),
        ("receipts", receipts()),
        ("../speakable", speakable()),
    ] {
        let path = directory.join(format!("{name}.json"));
        let expected = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
        if update {
            fs::create_dir_all(&directory).unwrap();
            fs::write(&path, &expected).unwrap();
        } else {
            let current = fs::read_to_string(&path).unwrap_or_default();
            assert!(
                current == expected,
                "{} is stale; run UPDATE_WIRE=1 cargo test -p muxscope-messaging fixtures",
                path.display()
            );
        }
    }
}
