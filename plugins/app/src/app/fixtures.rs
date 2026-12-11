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

#[path = "fixtures/progress_plan.rs"]
mod progress_plan;

fn topic(id: &str, name: &str, group: Option<&str>, read: u64) -> wire::Topic {
    let (state, name) = parse_name(name);
    let project = group.map(|_| "vendetta");
    wire::Topic {
        id: id.into(),
        title: wire::clean_title(name, project),
        state,
        group: group.map(str::to_owned),
        master: name == "Master",
        manager: false,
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
fn response(id: &str, topic: Option<&str>, text: &str) -> Message {
    let mut message = message(id, topic, Sender::Agent, "");
    message.format = TextFormat::Progress;
    message.responses = vec![text.into()];
    crate::app_wire::derive(&mut message);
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
            harnesses: Vec::new(),
            groups: vec![Group {
                id: "g1".into(),
                name: "vendetta".into(),
                shared_by: None,
                sandbox: None,
                project_id: None,
            }],
            topics,
            messages,
            root_read: "0".into(),
            queues: Vec::new(),
            progress: Vec::new(),
            older: Vec::new(),
            workers: Vec::new(),
            self_worker: None,
            home: Vec::new(),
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
            "unread": {"t1": 3},
        },
    })
}

/// A video's narration and on-screen text tracks.
fn tracks() -> Vec<wire::Subtitle> {
    vec![
        wire::Subtitle {
            id: "m-44444444444444444444444444444444".into(),
            file_name: "intro.narration.srt".into(),
            role: wire::SubtitleRole::Narration,
            label: "Narration".into(),
            language: None,
            cues: 3,
        },
        wire::Subtitle {
            id: "m-55555555555555555555555555555555".into(),
            file_name: "intro.onscreen.vtt".into(),
            role: wire::SubtitleRole::Onscreen,
            label: "On-screen text".into(),
            language: Some("en".into()),
            cues: 2,
        },
    ]
}

/// A marked send suggesting changes to a video's narration and on-screen
/// text: a change, a removal, a new cue, an on-screen change, and a note
/// spoken on a cue; live, then its transcript, then its history copy, which
/// the live message stands for.
fn media_subtitles() -> Value {
    use crate::app_wire::CueEdit;
    use vendetta_media::subtitles::Cue;
    let chat = topic("t1", "✓ vendetta / Fix it", Some("g1"), 0);
    let video = wire::BlobRef {
        id: "m-22222222222222222222222222222222".into(),
        mime: "video/mp4".into(),
        size: 5972,
        width: Some(160),
        height: Some(90),
        file_name: Some("intro.mp4".into()),
        duration: None,
        subtitles: tracks(),
        duration_ms: Some(12_480),
        frame_rate: Some(29.97),
    };
    let [narration, onscreen] = &tracks()[..] else {
        unreachable!()
    };
    let cue = |start_ms, end_ms, text: &str| Cue {
        start_ms,
        end_ms,
        text: text.into(),
    };
    let track = |subtitle: &wire::Subtitle, cues: Vec<Cue>| crate::marks::Track {
        id: subtitle.id.clone(),
        video: video.id.clone(),
        file_name: subtitle.file_name.clone(),
        role: subtitle.role,
        label: subtitle.label.clone(),
        cues,
        sent_from: format!("/w/{}", subtitle.file_name),
        pinned: format!(
            "/state/media/{}.vtt {}",
            subtitle.id[2..].repeat(2),
            crate::marks::TRACK_COPY
        ),
    };
    let narration_track = track(
        narration,
        vec![
            cue(0, 2500, "Hey."),
            cue(3000, 5400, "Scroll the comments on any post."),
            cue(8200, 10_900, "Most people never drove one."),
        ],
    );
    let onscreen_track = track(
        onscreen,
        vec![cue(0, 2500, "50% OFF"), cue(11_000, 12_400, "Link in bio")],
    );
    let mark = |number, subtitle: &wire::Subtitle, cue: u32, edit, times: (u32, u32)| wire::Mark {
        number,
        blob: video.id.clone(),
        note: String::new(),
        at_ms: None,
        start_ms: Some(times.0),
        end_ms: Some(times.1),
        rect: None,
        stroke: None,
        track: Some(subtitle.id.clone()),
        cue: Some(cue),
        cue_edit: edit,
        suggest: None,
    };
    let marks = vec![
        wire::Mark {
            suggest: Some("Most never drove one.".into()),
            ..mark(1, narration, 3, Some(CueEdit::Change), (8200, 10_900))
        },
        wire::Mark {
            note: "too much".into(),
            ..mark(2, narration, 1, Some(CueEdit::Remove), (0, 2500))
        },
        wire::Mark {
            at_ms: Some(11_500),
            start_ms: None,
            end_ms: None,
            suggest: Some("Link in bio.".into()),
            ..mark(3, narration, 3, Some(CueEdit::Add), (0, 0))
        },
        wire::Mark {
            suggest: Some("40% OFF".into()),
            ..mark(4, onscreen, 1, Some(CueEdit::Change), (0, 2500))
        },
        mark(5, narration, 2, None, (3000, 5400)),
    ];
    let block = crate::marks::render(
        &marks,
        &[crate::marks::Item {
            id: video.id.clone(),
            media: crate::marks::Media {
                kind: crate::marks::MediaKind::Video,
                width: 160,
                height: 90,
                duration_ms: Some(12_480),
            },
            name: "intro.mp4".into(),
            sent_from: "/w/intro.mp4".into(),
            pinned: format!("/state/media/{}.mp4 (what the owner saw)", "2".repeat(64)),
            tracks: vec![narration_track, onscreen_track],
        }],
        &[],
        &crate::marks::Voice {
            message: false,
            notes: [(5, "different footage under this line".to_owned())].into(),
        },
    );
    let mut live = message("600", Some("t1"), Sender::Owner, "Tighten the script");
    live.reply_to = Some("550".into());
    live.marks = marks.clone();
    live.marked = vec![video.clone()];
    live.spoken = vec![wire::Spoken {
        mark: Some(5),
        blob: Some(wire::BlobRef {
            id: "b600v0".into(),
            mime: "audio/mp4".into(),
            size: 4096,
            width: None,
            height: None,
            file_name: None,
            duration: Some(2),
            subtitles: Vec::new(),
            duration_ms: None,
            frame_rate: None,
        }),
        transcript: None,
    }];
    let mut heard = live.clone();
    heard.spoken[0].transcript = Some("different footage under this line".into());
    heard.same.push(crate::marks::key(&block));
    heard.outcome = Some(wire::Outcome::Accepted);
    let mut copy = history(message(
        "601",
        Some("t1"),
        Sender::Owner,
        "Tighten the script",
    ));
    copy.marks = marks;
    copy.marked = vec![video];
    copy.spoken = vec![wire::Spoken {
        mark: Some(5),
        blob: None,
        transcript: Some("different footage under this line".into()),
    }];
    copy.same.push(crate::marks::key(&block));
    let frames = vec![
        snapshot("a", 1, vec![chat], vec![]),
        event(2, json!({"type": "message", "message": live})),
        event(3, json!({"type": "edit", "message": heard})),
        event(4, json!({"type": "messages", "messages": [copy]})),
    ];
    json!({
        "description": "A marked send suggesting changes to a video's narration and on-screen text tracks: a changed cue, a removed one, a new one, an on-screen change, and a spoken note on a cue. Its `marked` video lists the tracks the marks name; an edit brings the transcript and the marks key, and its history copy is dropped for the live message.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "idle", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "600", "from": "owner", "text": "Tighten the script", "history": false, "delivery": "accepted"},
                ],
            },
            "queues": {},
            "unread": {"t1": 0},
        },
    })
}

/// A final reply's photo, video, and audio file: live as their own messages
/// after its text, in history as blobs on the reply, keyed alike; and a spoken
/// reply, which is no file.
fn media_reply() -> Value {
    let chat = topic("t1", "✓ vendetta / Fix it", Some("g1"), 0);
    let anchor = "0123456789abcdef";
    let photo = wire::BlobRef {
        id: "m-11111111111111111111111111111111".into(),
        mime: "image/png".into(),
        size: 2048,
        width: Some(640),
        height: Some(480),
        file_name: Some("plot.png".into()),
        duration: None,
        subtitles: Vec::new(),
        duration_ms: None,
        frame_rate: None,
    };
    let video = wire::BlobRef {
        id: "m-22222222222222222222222222222222".into(),
        mime: "video/mp4".into(),
        size: 4096,
        width: Some(1920),
        height: Some(1080),
        file_name: Some("intro.mp4".into()),
        duration: None,
        // Its narration and on-screen text, linked beside it.
        subtitles: tracks(),
        duration_ms: Some(12_480),
        frame_rate: Some(30.0),
    };
    let sample = wire::BlobRef {
        id: "m-33333333333333333333333333333333".into(),
        mime: "audio/wav".into(),
        size: 4044,
        width: None,
        height: None,
        file_name: Some("whoosh-1.wav".into()),
        duration: None,
        subtitles: Vec::new(),
        duration_ms: Some(250),
        frame_rate: None,
    };
    let attached = |id: &str, kind: Kind, blob: &wire::BlobRef| {
        // An audio file shows its link's text when that says more than its name.
        let label = if kind == Kind::Audio { "soft" } else { "" };
        let mut message = message(id, Some("t1"), Sender::Agent, label);
        message.kind = kind;
        message.format = TextFormat::Plain;
        message.same = vec![wire::media_key(anchor, &blob.id)];
        message.blobs = vec![blob.clone()];
        crate::app_wire::derive(&mut message);
        message
    };
    let reply = |id: &str, text: &str, blobs: &[&wire::BlobRef]| {
        let mut message = message(id, Some("t1"), Sender::Agent, text);
        message.anchor = Some(anchor.into());
        for blob in blobs {
            message.same.push(wire::media_key(anchor, &blob.id));
            message.blobs.push((*blob).clone());
        }
        crate::app_wire::derive(&mut message);
        message
    };
    let text = "New intro ![plot](/w/plot.png) [intro](/w/intro.mp4) [soft](/w/whoosh-1.wav)";
    // The reply read aloud: an in-memory blob, fetched.
    let mut speech = message("405", Some("t1"), Sender::Agent, "");
    speech.kind = Kind::Speech;
    speech.format = TextFormat::Plain;
    speech.blobs = vec![wire::BlobRef {
        id: "b405".into(),
        mime: "audio/wav".into(),
        size: 32_044,
        width: None,
        height: None,
        file_name: Some("reply.wav".into()),
        duration: None,
        subtitles: Vec::new(),
        duration_ms: None,
        frame_rate: None,
    }];
    crate::app_wire::derive(&mut speech);
    let frames = vec![
        snapshot(
            "a",
            3,
            vec![chat.clone()],
            vec![
                reply("401", text, &[]),
                attached("402", Kind::Image, &photo),
                attached("403", Kind::Video, &video),
                attached("404", Kind::Audio, &sample),
                speech.clone(),
            ],
        ),
        // After a restart the transcript's copy of the reply carries both as
        // blobs: it shares keys with the live text, photo, and video, so it
        // is dropped and nothing shows twice.
        snapshot(
            "b",
            4,
            vec![chat],
            vec![history(reply("350", text, &[&photo, &video, &sample]))],
        ),
    ];
    // A chat that holds only the history copy keeps it, with both.
    let lone = vec![
        snapshot(
            "a",
            1,
            vec![topic("t1", "✓ vendetta / Fix it", Some("g1"), 0)],
            vec![],
        ),
        event(
            2,
            json!({"type": "messages", "messages": [history(reply("350", text, &[&photo, &video, &sample]))]}),
        ),
    ];
    json!({
        "description": "A final reply's photos, videos, and audio files come live as `image`, `video`, and `audio` messages after its text (an audio message's text is its link's text), and in its history copy as `blobs` on the reply; every one carries a media key (`r…`) of the reply's anchor and its blob, so a history copy of a reply the chat holds live is dropped, and one it does not hold stays whole. A `speech` message is the reply read aloud, fetched with `blob`. `lone` is a second sequence: only the history copy.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "idle", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "401", "from": "agent", "text": text, "history": false},
                    {"id": "402", "from": "agent", "text": "", "history": false},
                    {"id": "403", "from": "agent", "text": "", "history": false},
                    {"id": "404", "from": "agent", "text": "soft", "history": false},
                    {"id": "405", "from": "agent", "text": "", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 5},
        },
        "lone": lone,
    })
}

fn media_without_lone() -> Value {
    let mut fixture = media_reply();
    fixture.as_object_mut().unwrap().remove("lone");
    fixture["description"] = json!(
        "A final reply's photos, videos, and audio files come live as `image`, `video`, and `audio` messages after its text (an audio message's text is its link's text), and in its history copy as `blobs` on the reply; each carries a media key (`r…`) over the reply's anchor and its blob. After a restart the history copy shares keys with the live text, photo, video, and audio, so it is dropped: nothing shows twice, nothing is lost. A `speech` message is the reply read aloud, fetched with `blob`."
    );
    fixture
}

/// The same reply's history copy alone.
fn media_history() -> Value {
    let fixture = media_reply();
    json!({
        "description": "A chat that holds no live copy of a reply keeps its history copy, which carries the reply's photo, video, and audio file as `blobs`.",
        "frames": fixture["lone"],
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "idle", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "350", "from": "agent", "text": "New intro ![plot](/w/plot.png) [intro](/w/intro.mp4) [soft](/w/whoosh-1.wav)", "history": true},
                ],
            },
            "queues": {},
            "unread": {"t1": 0},
        },
    })
}

/// A marked send with typed text, a spoken note on a video frame, and a typed
/// note on an audio file's segment: live, then its transcript, then its
/// history copy, which the live message stands for.
fn media_voice() -> Value {
    let chat = topic("t1", "✓ vendetta / Fix it", Some("g1"), 0);
    let video = wire::BlobRef {
        id: "m-22222222222222222222222222222222".into(),
        mime: "video/mp4".into(),
        size: 5972,
        width: Some(160),
        height: Some(90),
        file_name: Some("intro.mp4".into()),
        duration: None,
        subtitles: Vec::new(),
        duration_ms: Some(1000),
        frame_rate: Some(10.0),
    };
    let mark = wire::Mark {
        number: 1,
        blob: video.id.clone(),
        note: String::new(),
        at_ms: Some(500),
        start_ms: None,
        end_ms: None,
        rect: None,
        track: None,
        cue: None,
        cue_edit: None,
        suggest: None,
        stroke: None,
    };
    let sample = wire::BlobRef {
        id: "m-33333333333333333333333333333333".into(),
        mime: "audio/mpeg".into(),
        size: 864,
        width: None,
        height: None,
        file_name: Some("whoosh-2.mp3".into()),
        duration: None,
        subtitles: Vec::new(),
        duration_ms: Some(432),
        frame_rate: None,
    };
    let tail = wire::Mark {
        number: 2,
        blob: sample.id.clone(),
        note: "fade the tail".into(),
        at_ms: None,
        start_ms: Some(200),
        end_ms: Some(432),
        rect: None,
        track: None,
        cue: None,
        cue_edit: None,
        suggest: None,
        stroke: None,
    };
    let clip = |id: &str| wire::BlobRef {
        id: id.into(),
        mime: "audio/mp4".into(),
        size: 4096,
        width: None,
        height: None,
        file_name: None,
        duration: Some(2),
        subtitles: Vec::new(),
        duration_ms: None,
        frame_rate: None,
    };
    let marks = vec![mark.clone(), tail];
    let block = crate::marks::render(
        &marks,
        &[
            crate::marks::Item {
                id: video.id.clone(),
                media: crate::marks::Media {
                    kind: crate::marks::MediaKind::Video,
                    width: 160,
                    height: 90,
                    duration_ms: Some(1000),
                },
                name: "intro.mp4".into(),
                sent_from: "/w/intro.mp4".into(),
                pinned: format!("/state/media/{}.mp4 (what the owner saw)", "2".repeat(64)),
                tracks: Vec::new(),
            },
            crate::marks::Item {
                id: sample.id.clone(),
                media: crate::marks::Media {
                    kind: crate::marks::MediaKind::Audio,
                    width: 0,
                    height: 0,
                    duration_ms: Some(432),
                },
                name: "whoosh-2.mp3".into(),
                sent_from: "/w/whoosh-2.mp3".into(),
                pinned: format!("/state/media/{}.mp3 (what the owner heard)", "3".repeat(64)),
                tracks: Vec::new(),
            },
        ],
        &[],
        &crate::marks::Voice {
            message: false,
            notes: [(1, "slow this down".to_owned())].into(),
        },
    );
    let mut live = message("500", Some("t1"), Sender::Owner, "Fix the intro");
    live.reply_to = Some("450".into());
    live.marks = marks.clone();
    live.marked = vec![video.clone(), sample.clone()];
    live.spoken = vec![wire::Spoken {
        mark: Some(1),
        blob: Some(clip("b500v0")),
        transcript: None,
    }];
    let mut heard = live.clone();
    heard.spoken[0].transcript = Some("slow this down".into());
    heard.same.push(crate::marks::key(&block));
    heard.outcome = Some(wire::Outcome::Accepted);
    let mut copy = history(message("501", Some("t1"), Sender::Owner, "Fix the intro"));
    copy.marks = marks;
    copy.marked = vec![video, sample];
    copy.spoken = vec![wire::Spoken {
        mark: Some(1),
        blob: None,
        transcript: Some("slow this down".into()),
    }];
    copy.same.push(crate::marks::key(&block));
    let frames = vec![
        snapshot("a", 1, vec![chat], vec![]),
        event(2, json!({"type": "message", "message": live})),
        event(3, json!({"type": "edit", "message": heard})),
        event(4, json!({"type": "messages", "messages": [copy]})),
    ];
    json!({
        "description": "A marked send with a spoken note on a video frame and a typed note on an audio file's segment: its clip plays live, an edit brings the transcript and the marks key, and its history copy, which carries the transcript without audio, is dropped for the live message.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "idle", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "500", "from": "owner", "text": "Fix the intro", "history": false, "delivery": "accepted"},
                ],
            },
            "queues": {},
            "unread": {"t1": 0},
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
    let frames = vec![
        snapshot("a", 1, vec![chat], vec![]),
        event(
            2,
            json!({"type": "message", "message": quiet("501", "Done with the parser.")}),
        ),
        event(
            3,
            json!({"type": "message", "message": message("502", Some("t1"), Sender::Agent, "Approval needed.")}),
        ),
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
                harnesses: Vec::new(),
                workers: Vec::new(),
                self_worker: None,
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

/// A running turn as the server sends it at revision `rev`.
fn turn(rev: u64, responses: &[&str]) -> Message {
    let mut message = message("102", Some("t1"), Sender::Agent, "");
    message.format = TextFormat::Progress;
    message.responses = responses.iter().map(|text| text.to_string()).collect();
    message.rev = rev;
    crate::app_wire::derive(&mut message);
    message
}

/// The `progress` event that takes `before` to `after`, replacing the
/// responses from `from` on.
fn delta(seq: u64, before: &Message, after: &Message, from: usize) -> Value {
    let delta = wire::ProgressDelta {
        topic: after.topic.clone(),
        id: after.id.clone(),
        base: before.rev,
        rev: after.rev,
        from: from as u32,
        responses: after.responses[from..].to_vec(),
        same: after.same[from..].to_vec(),
        thinking: after.thinking.clone(),
        links: after.links.clone(),
        refs: after.refs.clone(),
        edited: 1_700_000_001_000 + seq as i64,
    };
    event(seq, wire::frame("progress", &delta))
}

/// A running turn's progress events: appending, replacing the newest
/// response, a missed event the client recovers with
/// `get_message` while it holds the next one back, then the final reply.
fn progress() -> Value {
    let chat = topic("t1", "▶ vendetta / Fix it", Some("g1"), 0);
    let revisions = [
        turn(1, &["Looking"]),
        turn(2, &["Looking", "Found it"]),
        turn(3, &["Looking", "Found it in app.rs"]),
        turn(4, &["Looking", "Found it in app.rs", "Fixing"]),
        turn(5, &["Looking", "Found it in app.rs", "Fixing", "Testing"]),
        turn(
            6,
            &[
                "Looking",
                "Found it in app.rs",
                "Fixing",
                "Testing",
                "Passed",
            ],
        ),
        turn(
            7,
            &[
                "Looking",
                "Found it in app.rs",
                "Fixing",
                "Testing",
                "Passed",
                "Done",
            ],
        ),
    ];
    let mut copy = revisions[5].clone();
    copy.edited = Some(1_700_000_001_016);
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![chat],
            vec![
                message("101", Some("t1"), Sender::Owner, "fix it"),
                revisions[0].clone(),
            ],
        ),
        delta(11, &revisions[0], &revisions[1], 1),
        delta(12, &revisions[1], &revisions[2], 1),
        delta(13, &revisions[2], &revisions[3], 2),
        // The event from 4 to 5 never reached this client: the next one does
        // not apply, and the client asks for the message.
        delta(15, &revisions[4], &revisions[5], 4),
        // Held back while the copy is on its way, then applied to it.
        delta(16, &revisions[5], &revisions[6], 5),
        wire::frame(
            "message_copy",
            &wire::MessageCopy {
                topic: Some("t1".into()),
                id: "102".into(),
                message: Some(copy),
            },
        ),
    ];
    json!({
        "description": "A running turn's `progress` events append responses and replace the newest; one that does not apply to the held revision makes the client send `get_message`, hold later events for that message, and apply them to the `message_copy` the server answers with.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "running", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "101", "from": "owner", "text": "fix it", "history": false, "delivery": "queued"},
                    {"id": "102", "from": "agent", "text": "", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 1},
        },
        "progress": {"t1": {"102": {"rev": 7, "responses": revisions[6].responses}}},
        "requests": [{"topic": "t1", "id": "102"}],
    })
}

/// A device that missed `progress` events gets the message whole in the
/// batch after its welcome; later events apply to that copy.
fn progress_catch_up() -> Value {
    let chat = topic("t1", "▶ vendetta / Fix it", Some("g1"), 0);
    let first = turn(1, &["Looking"]);
    let caught = turn(4, &["Looking", "Found it", "Fixing"]);
    let next = turn(5, &["Looking", "Found it", "Fixing", "Testing"]);
    let found = turn(2, &["Looking", "Found it"]);
    let fixing = turn(3, &["Looking", "Found it", "Fixing"]);
    // The server's log holds the deltas; its batch carries the hub's copy.
    let missed: Vec<Arc<String>> = [
        delta(12, &first, &found, 1),
        delta(13, &found, &fixing, 2),
        delta(14, &fixing, &caught, 3),
    ]
    .iter()
    .map(|event| Arc::new(event.to_string()))
    .collect();
    let copies = HashMap::from([(
        "message \"102\"".to_owned(),
        Some(json!({"type": "edit", "message": caught})),
    )]);
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![chat],
            vec![message("101", Some("t1"), Sender::Owner, "fix it"), first],
        ),
        wire::frame(
            "welcome",
            &wire::Welcome {
                epoch: "a".into(),
                seq: 14,
                device: "d1".into(),
                features: Features::default(),
                harnesses: Vec::new(),
                workers: Vec::new(),
                self_worker: None,
            },
        ),
        batch(&missed, 14, &copies),
        delta(15, &caught, &next, 3),
    ];
    json!({
        "description": "Missed `progress` events come back as one full `edit` of the message in the batch after the welcome, never as deltas to chain; the next `progress` event applies to that copy.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Fix it", "state": "running", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "101", "from": "owner", "text": "fix it", "history": false, "delivery": "queued"},
                    {"id": "102", "from": "agent", "text": "", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 1},
        },
        "progress": {"t1": {"102": {"rev": 5, "responses": next.responses}}},
    })
}

/// A two-question menu as Claude's AskUserQuestion asks it, each option
/// described, as the router shows it: one card whose page turns in place.
fn question() -> Value {
    let native: vendetta_protocol::Question = serde_json::from_value(json!({
        "id": "0123456789abcdef0123456789abcdef",
        "questions": [
            {"id": "0", "header": "Events", "question": "Who hears about it?", "custom": true,
                "options": [{"label": "Every manager (Recommended)", "description": "Each gets it."},
                            {"label": "One lead manager", "description": "The first one gets it."}]},
            {"id": "1", "header": "Display", "question": "Where is it shown?", "custom": true,
                "options": [{"label": "Under each manager", "description": "In every team."},
                            {"label": "Under one", "description": "Listed once."}]},
        ],
    }))
    .unwrap();
    let mut draft = crate::questions::Draft::new(native, "claude").unwrap();
    let menu = |draft: &crate::questions::Draft| {
        let card = draft.card().unwrap();
        let mut message = message("201", Some("t1"), Sender::Agent, &draft.render().unwrap().0);
        message.format = TextFormat::Question;
        message.buttons = card
            .options
            .iter()
            .map(|option| {
                vec![wire::Button {
                    text: option.number.to_string(),
                    data: option.data.clone(),
                    role: None,
                }]
            })
            .chain(std::iter::once(card.actions.clone()))
            .collect();
        message.question = Some(card);
        crate::app_wire::derive(&mut message);
        message
    };
    let first = menu(&draft);
    let pick = first.question.as_ref().unwrap().options[0].data.clone();
    draft.callback(&pick).unwrap();
    let second = menu(&draft);
    let mut asking = topic("t1", "? vendetta / Plugins", Some("g1"), 0);
    asking.state = TopicState::Question;
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![topic("t1", "▶ vendetta / Plugins", Some("g1"), 0)],
            Vec::new(),
        ),
        event(11, json!({"type": "topic", "topic": asking})),
        event(12, json!({"type": "message", "message": first})),
        event(13, json!({"type": "edit", "message": second})),
    ];
    json!({
        "description": "A two-question menu arrives as one card with each option's description, and its page turns in place; `questions` holds the card each message must end with.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Plugins", "state": "question", "read": 0}],
            "messages": {
                "t1": [{"id": "201", "from": "agent", "text": second.text, "history": false}],
            },
            "queues": {},
            "unread": {"t1": 1},
        },
        "questions": {"t1": {"201": second.question}},
    })
}

/// Permission dialogs in a row as the app transport shows them: one
/// answered in place, one closed in the terminal, one still open.
fn approval() -> Value {
    let card = |id: &str, approval: wire::Approval| {
        let mut message = message(id, Some("t1"), Sender::Agent, "Approval needed");
        message.format = TextFormat::Plain;
        message.buttons = vec![vec![
            wire::Button {
                text: "Allow once".into(),
                data: format!("a:{id}:allow"),
                role: None,
            },
            wire::Button {
                text: "Deny".into(),
                data: format!("a:{id}:deny"),
                role: Some(wire::ButtonRole::Cancel),
            },
        ]];
        message.approval = Some(approval);
        crate::app_wire::derive(&mut message);
        message
    };
    let bash = wire::Approval {
        tool: "Bash".into(),
        title: Some("List the call sites".into()),
        code: Some("rg -n 'call\\(' src |\n  sort".into()),
        path: None,
        old: None,
        new: None,
        reason: Some("This requires explicit approval.".into()),
        decision: None,
        answerable: Some(wire::Answerable::NOW),
    };
    let edit = wire::Approval {
        tool: "Edit".into(),
        title: None,
        code: None,
        path: Some("/src/a.rs".into()),
        old: Some("let a = 1;".into()),
        new: Some("let a = 2;".into()),
        reason: None,
        decision: None,
        answerable: Some(wire::Answerable::NOW),
    };
    let first = card("301", bash.clone());
    let mut allowed = first.clone();
    allowed.buttons.clear();
    allowed.approval.as_mut().unwrap().decision = Some(wire::ApprovalDecision::Allowed);
    allowed.rev = 2;
    let second = card("302", edit.clone());
    let third = card("303", bash);
    let mut asking = topic("t1", "⚠ vendetta / Survey", Some("g1"), 0);
    asking.state = TopicState::Approval;
    let exited = wire::Answerable::message(wire::UnanswerableReason::Exited);
    let mut closed = second.approval.clone().unwrap();
    closed.decision = Some(wire::ApprovalDecision::Closed);
    closed.answerable = Some(exited.clone());
    let frames = vec![
        snapshot(
            "a",
            10,
            vec![topic("t1", "▶ vendetta / Survey", Some("g1"), 0)],
            Vec::new(),
        ),
        event(11, json!({"type": "topic", "topic": asking})),
        event(12, json!({"type": "message", "message": first})),
        event(13, json!({"type": "edit", "message": allowed})),
        event(14, json!({"type": "message", "message": second})),
        event(
            15,
            json!({"type": "buttons_cleared", "topic": "t1", "id": "302", "answerable": exited}),
        ),
        event(16, json!({"type": "message", "message": third})),
    ];
    json!({
        "description": "Approvals in a row: one answered in place by an edit, one closed by `buttons_cleared` when its agent exited, which a message still answers, one open; `approvals` holds the card each must end with.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Survey", "state": "approval", "read": 0}],
            "messages": {
                "t1": [
                    {"id": "301", "from": "agent", "text": "Approval needed", "history": false},
                    {"id": "302", "from": "agent", "text": "Approval needed", "history": false},
                    {"id": "303", "from": "agent", "text": "Approval needed", "history": false},
                ],
            },
            "queues": {},
            "unread": {"t1": 3},
        },
        "approvals": {"t1": {
            "301": allowed.approval,
            "302": closed,
            "303": third.approval,
        }},
    })
}

/// Secret request cards as the app transport shows them: a read allowed in
/// place, a save allowed into the vault the owner picked, one closed by
/// `buttons_cleared`, and one that expired. A settled card drops its command.
fn secrets() -> Value {
    let button = |text: &str, data: &str| wire::Button {
        text: text.into(),
        data: data.into(),
        role: wire::button_role(text, data),
    };
    let choice = |scope, label: &str, data: String| wire::SecretChoice {
        scope,
        label: label.into(),
        data,
    };
    let requester = wire::SecretRequester {
        name: "Release".into(),
        provider: Some("claude".into()),
        project: Some("vendetta".into()),
        sandbox: None,
        person: None,
    };
    let card = |id: &str, text: &str, secret: wire::SecretCard| {
        let mut message = message(id, Some("t1"), Sender::Agent, text);
        message.format = TextFormat::Plain;
        message.buttons = vec![
            secret
                .choices
                .iter()
                .map(|c| button(&c.label, &c.data))
                .collect(),
            vec![button("Deny", &secret.deny)],
        ];
        message.secret = Some(secret);
        message
    };
    let settle = |open: &Message, line: &str, decision: wire::SecretDecision, rev: u64| {
        let mut settled = open.clone();
        settled.buttons.clear();
        let text: Vec<&str> = open
            .text
            .lines()
            .filter(|line| !line.starts_with("Command") && !line.starts_with("Expires"))
            .collect();
        settled.text = format!("{}\n{line}", text.join("\n"));
        let secret = settled.secret.as_mut().unwrap();
        secret.command = None;
        secret.decision = Some(decision);
        settled.rev = rev;
        settled
    };
    let read = |id: &str, token: &str, request: &str| {
        let choices = vec![
            choice(
                wire::SecretScope::Session,
                "This session",
                format!("k:{token}:session"),
            ),
            choice(wire::SecretScope::Once, "Once", format!("k:{token}:once")),
            choice(
                wire::SecretScope::Project,
                "Project, 8 h",
                format!("k:{token}:project"),
            ),
            choice(
                wire::SecretScope::Always,
                "Always",
                format!("k:{token}:always"),
            ),
        ];
        card(
            id,
            "Agent “Release” (claude, vendetta) asks for a secret\nGitHub PAT · password · Agents · Proton Pass\nReason, in the agent's words: publish v1.2\nCommand, in the agent's words: gh release create v1.2\nExpires in 10 minutes.",
            wire::SecretCard {
                request: request.into(),
                access: wire::SecretAccess::Read,
                requester: requester.clone(),
                items: vec![wire::SecretItem {
                    reference: "pass://Agents/GitHub PAT/password".into(),
                    provider: "Proton Pass".into(),
                    vault: "Agents".into(),
                    title: "GitHub PAT".into(),
                    kind: "login".into(),
                    field: "password".into(),
                }],
                save: None,
                ask: None,
                confirm: None,
                reason: Some("publish v1.2".into()),
                command: Some("gh release create v1.2".into()),
                expires_ms: 1_700_000_600_000,
                choices,
                deny: format!("k:{token}:deny"),
                decision: None,
            },
        )
    };
    let first = read("401", "t401", "r1");
    let allowed = settle(
        &first,
        "Allowed for this session.",
        wire::SecretDecision {
            state: wire::SecretState::Allowed,
            scope: Some(wire::SecretScope::Session),
            vault: None,
        },
        2,
    );
    let save = card(
        "402",
        "Agent “Release” (claude, vendetta) asks to save a secret\nCloudflare deploy · password · to Agents · Proton Pass\nReason, in the agent's words: keep the deploy token\nExpires in 10 minutes.",
        wire::SecretCard {
            request: "r2".into(),
            access: wire::SecretAccess::Save,
            requester: requester.clone(),
            items: Vec::new(),
            save: Some(wire::SecretSave {
                provider: "Proton Pass".into(),
                title: "Cloudflare deploy".into(),
                fields: vec!["password".into()],
                vault: "v1".into(),
                vaults: vec![
                    wire::SecretVault {
                        id: "v1".into(),
                        name: "Agents".into(),
                    },
                    wire::SecretVault {
                        id: "v2".into(),
                        name: "Work".into(),
                    },
                ],
            }),
            ask: None,
            confirm: None,
            reason: Some("keep the deploy token".into()),
            command: None,
            expires_ms: 1_700_000_600_000,
            choices: vec![
                choice(
                    wire::SecretScope::Session,
                    "This session",
                    "k:t402:session".into(),
                ),
                choice(wire::SecretScope::Once, "Once", "k:t402:once".into()),
                choice(
                    wire::SecretScope::Project,
                    "Project, 8 h",
                    "k:t402:project".into(),
                ),
            ],
            deny: "k:t402:deny".into(),
            decision: None,
        },
    );
    let saved = settle(
        &save,
        "Allowed once, saved to Work.",
        wire::SecretDecision {
            state: wire::SecretState::Allowed,
            scope: Some(wire::SecretScope::Once),
            vault: Some("Work".into()),
        },
        2,
    );
    let third = read("403", "t403", "r3");
    let mut closed = third.secret.clone().unwrap();
    closed.decision = Some(wire::SecretDecision {
        state: wire::SecretState::Closed,
        scope: None,
        vault: None,
    });
    let fourth = read("404", "t404", "r4");
    let expired = settle(
        &fourth,
        "Expired undecided.",
        wire::SecretDecision {
            state: wire::SecretState::Expired,
            scope: None,
            vault: None,
        },
        3,
    );
    let frames = vec![
        snapshot(
            "s",
            20,
            vec![topic("t1", "▶ vendetta / Release", Some("g1"), 0)],
            Vec::new(),
        ),
        event(21, json!({"type": "message", "message": first})),
        event(22, json!({"type": "edit", "message": allowed})),
        event(23, json!({"type": "message", "message": save})),
        event(24, json!({"type": "edit", "message": saved})),
        event(25, json!({"type": "message", "message": third})),
        event(
            26,
            json!({"type": "buttons_cleared", "topic": "t1", "id": "403"}),
        ),
        event(27, json!({"type": "message", "message": fourth})),
        event(28, json!({"type": "edit", "message": expired})),
    ];
    let line = |message: &Message| json!({"id": message.id, "from": "agent", "text": message.text, "history": false});
    json!({
        "description": "Secret request cards: a read allowed in place by an edit, a save allowed into the vault the owner picked, one closed by `buttons_cleared`, one expired; a settled card drops its command; `secrets` holds the card each must end with.",
        "frames": frames,
        "expect": {
            "topics": [{"id": "t1", "title": "Release", "state": "running", "read": 0}],
            "messages": {"t1": [line(&allowed), line(&saved), line(&third), line(&expired)]},
            "queues": {},
            "unread": {"t1": 4},
        },
        "secrets": {"t1": {
            "401": allowed.secret,
            "402": saved.secret,
            "403": closed,
            "404": expired.secret,
        }},
    })
}

#[test]
fn client_fixtures_are_current() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/app");
    let update = std::env::var_os("UPDATE_WIRE").is_some();
    for (name, fixture) in [
        ("sync", sync()),
        ("history", history_matching()),
        ("backfill", backfill()),
        ("timers", timers()),
        ("timers-running", timers_running()),
        ("muted", muted()),
        ("media", media_without_lone()),
        ("media-history", media_history()),
        ("media-voice", media_voice()),
        ("media-subtitles", media_subtitles()),
        ("catch-up", catch_up()),
        ("receipts", receipts()),
        ("progress", progress()),
        ("progress-catch-up", progress_catch_up()),
        ("progress-plan", progress_plan::progress_plan()),
        ("question", question()),
        ("approval", approval()),
        ("secrets", secrets()),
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
                "{} is stale; run UPDATE_WIRE=1 cargo test -p vendetta-app fixtures",
                path.display()
            );
        }
    }
}
