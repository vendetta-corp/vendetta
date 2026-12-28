//! Media, subtitle tracks, and voice-marked send client fixtures (`fixtures/app/media*.json`).

use super::*;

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
/// spoken on a cue; live, then its transcript.
pub(super) fn media_subtitles() -> Value {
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
    live.marks = marks;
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
    let frames = vec![
        snapshot("a", 1, vec![chat], vec![]),
        event(2, json!({"type": "message", "message": live})),
        event(3, json!({"type": "edit", "message": heard})),
    ];
    json!({
        "description": "A marked send suggesting changes to a video's narration and on-screen text tracks: a changed cue, a removed one, a new one, an on-screen change, and a spoken note on a cue. Its `marked` video lists the tracks the marks name; an edit brings the transcript and the marks key.",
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
    let frames = vec![snapshot(
        "a",
        3,
        vec![chat],
        vec![
            reply("401", text, &[]),
            attached("402", Kind::Image, &photo),
            attached("403", Kind::Video, &video),
            attached("404", Kind::Audio, &sample),
            speech,
        ],
    )];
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
            json!({"type": "message", "message": history(reply("350", text, &[&photo, &video, &sample]))}),
        ),
    ];
    json!({
        "description": "A final reply's photos, videos, and audio files come live as `image`, `video`, and `audio` messages after its text (an audio message's text is its link's text), and in a history copy as `blobs` on the reply; every one carries a media key (`r…`) of the reply's anchor and its blob. A `speech` message is the reply read aloud, fetched with `blob`. `lone` is a second sequence: only the history copy.",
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

pub(super) fn media_without_lone() -> Value {
    let mut fixture = media_reply();
    fixture.as_object_mut().unwrap().remove("lone");
    fixture["description"] = json!(
        "A final reply's photos, videos, and audio files come live as `image`, `video`, and `audio` messages after its text (an audio message's text is its link's text), and in a history copy as `blobs` on the reply; each carries a media key (`r…`) over the reply's anchor and its blob. A `speech` message is the reply read aloud, fetched with `blob`."
    );
    fixture
}

/// The same reply's history copy alone.
pub(super) fn media_history() -> Value {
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
/// note on an audio file's segment: live, then its transcript.
pub(super) fn media_voice() -> Value {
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
    live.marks = marks;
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
    let frames = vec![
        snapshot("a", 1, vec![chat], vec![]),
        event(2, json!({"type": "message", "message": live})),
        event(3, json!({"type": "edit", "message": heard})),
    ];
    json!({
        "description": "A marked send with a spoken note on a video frame and a typed note on an audio file's segment: its clip plays live, and an edit brings the transcript and the marks key.",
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
