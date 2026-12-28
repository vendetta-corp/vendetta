//! Generates `fixtures/app/*.json`: server frame sequences with the state a
//! client must reach after applying them. The web and iOS kit tests replay
//! them, so both clients merge the same way. `UPDATE_WIRE=1` rewrites them.
//!
//! A state lists topics by ID (`id`, `title`, `state`, `read`), each chat's
//! messages in order (`id`, `from`, `text`, `history`, owner `delivery`, and
//! `receipt` where the server gave one), the
//! queued item IDs per chat, and unread counts; the root chat's key is "".
//! A fixture may also list, beside `expect`, `progress`: for chosen messages
//! by chat and ID, the `rev` and `responses` they end with; and `requests`:
//! the `get_message` requests (`{topic, id}`) the client sends while applying
//! the frames, in order (none when absent); `questions`: for chosen
//! messages by chat and ID, the question card they end with;
//! `approvals`: likewise, the approval card; and `secrets`: the secret
//! request card.
use super::*;
use crate::app_wire::{self as wire, Features, Group, Message, Queue, QueueItem, Snapshot};
use std::path::Path;
use vendetta_chat_router::router::harness::mutations;
use vendetta_chat_router::testing::*;

mod cards;
mod media;
mod progress_plan;

fn topic(id: &str, name: &str, group: Option<&str>, read: u64) -> wire::Topic {
    let (state, name) = parse_name(name);
    let project = group.map(|_| "vendetta");
    wire::Topic {
        log: None,
        shared_log: None,
        id: id.into(),
        title: wire::clean_title(name, project),
        state,
        group: group.map(str::to_owned),
        master: name == "Master",
        manager: false,
        team_updates: None,
        managers: Vec::new(),
        read: read.to_string(),
        created_ms: 1_700_000_000_000,
        avatar: None,
        tools: Vec::new(),
        subagents: Vec::new(),
        pins: Vec::new(),
        muted: false,
        kept: false,
        ephemeral: false,
        reload_pending: false,
        stale_ms: None,
        stopping_ms: None,
        stale_build: None,
        deletion: None,
        history: None,
        ended: None,
        deletes_ms: None,
        sandbox: None,
        worker: None,
        checkout: None,
        declared: None,
        shared: None,
        shares: Vec::new(),
        start: None,
        conversation: None,
        fleet_key: None,
        limit_resets_ms: None,
        background: None,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        provider: None,
        snoozed_until_ms: None,
        settled: None,
        git: None,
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
    crate::app_wire::derive(&mut message);
    message
}

fn history(mut message: Message) -> Message {
    message.history = true;
    message
}

/// Transcript text between steps, as the server sends it back.
#[cfg_attr(not(test), allow(dead_code))]
fn response(id: &str, topic: Option<&str>, text: &str) -> Message {
    let mut message = message(id, topic, Sender::Agent, "");
    message.format = TextFormat::Progress;
    message.responses = vec![text.into()];
    crate::app_wire::derive(&mut message);
    history(message)
}

fn groups() -> Vec<Group> {
    vec![Group {
        id: "g1".into(),
        name: "vendetta".into(),
        shared_by: None,
        shared_state: None,
        sandbox: None,
        project_id: None,
    }]
}

/// The list the server computes over these chats.
fn list_of(topics: &[wire::Topic]) -> wire::ChatList {
    super::list::topics_list(topics, &groups())
}

fn snapshot(epoch: &str, seq: u64, topics: Vec<wire::Topic>, messages: Vec<Message>) -> Value {
    let groups = groups();
    let list = list_of(&topics);
    wire::frame(
        "snapshot",
        &Snapshot {
            lines: Vec::new(),
            epoch: epoch.into(),
            seq,
            device: "d1".into(),
            features: Features::default(),
            harnesses: Vec::new(),
            groups,
            topics,
            messages,
            root_read: "0".into(),
            queues: Vec::new(),
            progress: Vec::new(),
            older: Vec::new(),
            joined: Vec::new(),
            waiting: Vec::new(),
            workers: Vec::new(),
            self_worker: None,
            coordinator_web: None,
            list,
            pinned: Default::default(),
        },
    )
}

fn event(seq: u64, mut value: Value) -> Value {
    value["seq"] = json!(seq);
    value
}

fn sync() -> Value {
    let master = topic("t0", "✓ Master", None, 0);
    let fixing = topic("t1", "▶ vendetta / ✳ Fix it", Some("g1"), 0);
    let review = topic("t2", "✓ vendetta / \u{f121} Review", Some("g1"), 0);
    let resuming = topic("t3", "◌ vendetta / Resumed", Some("g1"), 0);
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
                message("103", None, Sender::Agent, "Vendetta is ready"),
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
                        unconfirmed: None,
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
                "": [{"id": "103", "from": "agent", "text": "Vendetta is ready", "history": false}],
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
    let chat = topic("t1", "✓ vendetta / Fix it", Some("g1"), 0);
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

/// The plugin restarted while messages waited: the router still follows one,
/// which its snapshot lists by ID, learns of another later, and forgot two.
fn receipts_restart() -> Value {
    let chat = topic("t1", "▶ vendetta / Fix it", Some("g1"), 0);
    let owner = |id: &str, text: &str| {
        let mut message = message(id, Some("t1"), Sender::Owner, text);
        message.outcome = Some(wire::Outcome::Accepted);
        message.receipt = Some(wire::Receipt::Waiting);
        message.cancellable = true;
        message
    };
    let waiting = |id: &str| wire::MessageReceipt {
        topic: Some("t1".into()),
        id: id.into(),
        receipt: Some(wire::Receipt::Waiting),
        cancellable: true,
        reason: Some("Waiting: the agent's computer doesn't answer".into()),
    };
    let mut restarted = snapshot("b", 1, vec![chat.clone()], Vec::new());
    restarted["waiting"] = json!([waiting("401")]);
    let frames = vec![
        snapshot(
            "a",
            5,
            vec![chat],
            vec![
                owner("401", "still held"),
                owner("402", "heard of later"),
                owner("403", "forgotten"),
                owner("404", "read since"),
            ],
        ),
        restarted,
        event(2, wire::frame("receipt", &waiting("402"))),
        event(
            3,
            wire::frame(
                "receipt",
                &wire::MessageReceipt {
                    receipt: Some(wire::Receipt::Read),
                    cancellable: false,
                    reason: None,
                    ..waiting("404")
                },
            ),
        ),
    ];
    json!({
        "description": "Waiting owner prompts over a restart, which forgets the messages: one the snapshot still lists by ID (`waiting`), one a `receipt` event brings back, one nobody knows, which waits no longer and is not read, and one read since.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "running", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "401", "from": "owner", "text": "still held", "history": false, "delivery": "accepted", "receipt": "waiting"},
                    {"id": "402", "from": "owner", "text": "heard of later", "history": false, "delivery": "accepted", "receipt": "waiting"},
                    {"id": "403", "from": "owner", "text": "forgotten", "history": false, "delivery": "accepted"},
                    {"id": "404", "from": "owner", "text": "read since", "history": false, "delivery": "accepted", "receipt": "read"},
                ],
            },
            "queues": {},
            "unread": {"t1": 0},
        },
    })
}

fn history_matching() -> Value {
    let chat = topic("t1", "✓ vendetta / Fix it", Some("g1"), 0);
    let mut voice = message("201", Some("t1"), Sender::Owner, "");
    voice.kind = Kind::Voice;
    voice.transcript = Some("check the logs".into());
    voice.outcome = Some(wire::Outcome::Accepted);
    crate::app_wire::derive(&mut voice);
    let mut progress = message("202", Some("t1"), Sender::Agent, "");
    progress.format = TextFormat::Progress;
    progress.responses = vec!["First look".into(), "Then a fix".into()];
    crate::app_wire::derive(&mut progress);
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
            "unread": {"t1": 2},
        },
    })
}

fn backfill() -> Value {
    let chat = topic("t1", "▶ vendetta / Fix it", Some("g1"), 0);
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

fn timers() -> Value {
    let chat = topic("t1", "✓ vendetta / Coach", Some("g1"), 0);
    let timer = |state| {
        let mut message = message("401", Some("t1"), Sender::Agent, "Start set 4");
        message.timer = Some(wire::Timer {
            id: "7".into(),
            ends_ms: 90_000,
            state,
        });
        message
    };
    let mut rung = timer(wire::TimerState::Done);
    rung.alert = Some(wire::AlertSound::Bell);
    let frames = vec![
        snapshot("a", 1, vec![chat], vec![]),
        // Counting down: news at once, as the apps show it, so unread from the start.
        event(
            2,
            json!({"type": "message", "message": timer(wire::TimerState::Running)}),
        ),
        event(
            3,
            json!({"type": "message", "message": message("402", Some("t1"), Sender::Agent, "Logged set 3")}),
        ),
        event(4, json!({"type": "edit", "message": rung})),
    ];
    json!({
        "description": "A timer is unread from the moment it starts, as the server's badge counts it, and ringing does not count it twice.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Coach", "state": "idle", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "401", "from": "agent", "text": "Start set 4", "history": false},
                    {"id": "402", "from": "agent", "text": "Logged set 3", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 2},
        },
    })
}

/// A muted member's chat (#365): what it gets arrives quiet, so it never counts
/// unread; an approval it waits on is not quiet, and counts.
fn muted() -> Value {
    let mut chat = topic("t1", "▶ vendetta / Member", Some("g1"), 0);
    chat.muted = true;
    let quiet = |id: &str, text: &str| {
        let mut message = message(id, Some("t1"), Sender::Agent, text);
        message.quiet = true;
        message
    };
    let mut approval = message("502", Some("t1"), Sender::Agent, "Approval needed.");
    approval.approval = Some(wire::Approval {
        tool: "Bash".into(),
        title: Some("List the call sites".into()),
        code: None,
        path: None,
        old: None,
        new: None,
        args: None,
        partial: false,
        plan: false,
        reason: None,
        agent: None,
        terminal: false,
        decision: None,
        answerable: Some(wire::Answerable::NOW),
    });
    let frames = vec![
        snapshot("a", 1, vec![chat], vec![]),
        event(
            2,
            json!({"type": "message", "message": quiet("501", "Done with the parser.")}),
        ),
        event(3, json!({"type": "message", "message": approval})),
        event(
            4,
            json!({"type": "message", "message": quiet("503", "Which branch?")}),
        ),
    ];
    json!({
        "description": "A muted agent's chat still shows what it gets, but only an approval it waits on counts as unread.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Member", "state": "running", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "501", "from": "agent", "text": "Done with the parser.", "history": false},
                    {"id": "502", "from": "agent", "text": "Approval needed.", "history": false},
                    {"id": "503", "from": "agent", "text": "Which branch?", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 1},
        },
    })
}

fn timers_running() -> Value {
    let mut fixture = timers();
    let frames = fixture["frames"].as_array_mut().unwrap();
    frames.pop();
    fixture["description"] =
        json!("A timer still counting down is already unread, with the reply beside it.");
    fixture["expect"]["unread"] = json!({"t1": 2});
    fixture
}

fn catch_up() -> Value {
    let chat = topic("t1", "▶ vendetta / Fix it", Some("g1"), 0);
    let mut ready = chat.clone();
    ready.state = TopicState::Idle;
    let progress = |responses: &[&str]| {
        let mut message = message("102", Some("t1"), Sender::Agent, "");
        message.format = TextFormat::Progress;
        message.responses = responses.iter().map(|text| text.to_string()).collect();
        crate::app_wire::derive(&mut message);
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
            vec![chat.clone()],
            vec![message("101", Some("t1"), Sender::Owner, "fix it")],
        ),
        wire::frame(
            "welcome",
            &wire::Welcome {
                epoch: "a".into(),
                seq: 17,
                device: "d1".into(),
                features: Features::default(),
                harnesses: Vec::new(),
                workers: Vec::new(),
                self_worker: None,
                coordinator_web: None,
                list: list_of(std::slice::from_ref(&chat)),
            },
        ),
        batch(&missed, 17, &HashMap::new()),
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

#[test]
fn client_fixtures_are_current() {
    let root = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let directory = root.join("fixtures/app");
    // The iPhone app's tests carry copies of some.
    let copies = root.join("ios/App/Tests/Fixtures/app");
    let update = std::env::var_os("UPDATE_WIRE").is_some();
    for (name, fixture) in [
        ("sync", sync()),
        ("history", history_matching()),
        ("backfill", backfill()),
        ("timers", timers()),
        ("timers-running", timers_running()),
        ("muted", muted()),
        ("media", media::media_without_lone()),
        ("media-history", media::media_history()),
        ("media-voice", media::media_voice()),
        ("media-subtitles", media::media_subtitles()),
        ("catch-up", catch_up()),
        ("receipts", receipts()),
        ("receipts-restart", receipts_restart()),
        ("progress", cards::progress()),
        ("progress-catch-up", cards::progress_catch_up()),
        ("progress-plan", progress_plan::progress_plan()),
        ("question", cards::question()),
        ("approval", cards::approval()),
        ("secrets", cards::secrets()),
    ] {
        let file = format!("{name}.json");
        let expected = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
        let copy = Some(copies.join(&file)).filter(|copy| copy.exists());
        for path in std::iter::once(directory.join(&file)).chain(copy) {
            if update {
                fs::create_dir_all(&directory).unwrap();
                fs::write(&path, &expected).unwrap();
            } else {
                let current = fs::read_to_string(&path).unwrap_or_default();
                assert!(
                    current == expected,
                    "{} is stale; run UPDATE_WIRE=1 cargo test -p vendetta-app fixtures",
                    path.display()
                );
            }
        }
    }
}
