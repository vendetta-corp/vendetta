//! What the message log's rows draw beside their words: the files a message carried, what a
//! question asks.

use super::*;
use vendetta_protocol::rpc::{chat_log::LogRow, conversation::GivenRow};

fn row(kind: &str, text: &str, data: Value) -> LogRow {
    LogRow {
        chat: "log-chat".into(),
        key: 4,
        kind: kind.into(),
        text: text.into(),
        data: Some(data),
        ..LogRow::default()
    }
}

/// The owner sends `kind` in `topic`, and it becomes the row `source`; its blob.
fn send(hub: &Arc<Hub>, topic: &Option<String>, kind: AttachmentKind, source: &str) -> String {
    let (mime, bytes) = match kind {
        AttachmentKind::Voice => ("audio/wav", b"RIFF-a-recording".to_vec()),
        _ => ("image/png", png(2, 3)),
    };
    let id = hub
        .submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: source.into(),
            device: None,
            topic: topic.clone(),
            text: None,
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: vec![Attachment {
                kind,
                mime: mime.into(),
                bytes,
                file_name: None,
                duration: matches!(kind, AttachmentKind::Voice).then_some(3),
                marks: Vec::new(),
                video: None,
            }],
            marks: Vec::new(),
        })
        .unwrap();
    let given = GivenRow {
        source: source.into(),
        ts_ms: 5,
    };
    let mut state = hub.lock();
    state.input_row(topic, &id, Some(&given));
    hub.note_sent(&state, topic, &id);
    let message = state.message_json(topic, &id).unwrap();
    message["blobs"][0]["id"].as_str().unwrap().to_owned()
}

#[test]
fn a_row_shows_the_photo_and_the_voice_the_owner_sent_after_a_restart_too() {
    let (directory, hub, mut app) = hub();
    let topic = topic(&mut app).thread;
    let photo = send(&hub, &topic, AttachmentKind::Photo, "photo");
    let voice = send(&hub, &topic, AttachmentKind::Voice, "voice");
    drop((app, hub));
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    let draw = |source: &str, text: &str, files: Value| {
        let row = LogRow {
            request: Some(source.into()),
            files: serde_json::from_value(files).unwrap(),
            ..row("message", text, json!({}))
        };
        hub.log_message(&hub.lock(), &topic, &row).unwrap()
    };
    let shown = draw("photo", "", json!([]));
    assert_eq!((shown.kind, &*shown.blobs[0].id), (Kind::Image, &*photo));
    assert!(shown.blobs[0].size > 0);
    assert_eq!(
        shown.topic.as_deref(),
        Some("log-chat"),
        "in its log's chat"
    );
    // Pictures its harness stored are files of the row: not twice.
    let stored = json!([{"hash": "h", "size": 3, "media_type": "image/png"}]);
    assert!(draw("photo", "", stored).blobs.is_empty());

    let shown = draw("voice", "What it said", json!([]));
    assert_eq!((shown.kind, &*shown.blobs[0].id), (Kind::Voice, &*voice));
    assert_eq!(shown.blobs[0].duration, Some(3));
    assert_eq!(shown.transcript.as_deref(), Some("What it said"));
    assert!(shown.text.is_empty());
    // A copy removed since still says what it was.
    hub.media().remove(&voice);
    let shown = draw("voice", "What it said", json!([]));
    assert_eq!((&*shown.blobs[0].id, shown.blobs[0].size), (&*voice, 0));
    assert_eq!(shown.blobs[0].duration, Some(3));
    assert!(hub.media().was_removed(&voice));
    // One of somebody else's row has none.
    let other = draw("other", "Words", json!([]));
    assert_eq!((other.kind, other.blobs.len()), (Kind::Text, 0));
}

/// Where no bridge named the send, the row's name is all the two share.
#[test]
fn a_row_no_request_names_shows_what_all_its_messages_carried() {
    let (_directory, hub, mut app) = hub();
    let topic = topic(&mut app).thread;
    let draw = |source: &str| {
        let row = LogRow {
            source: Some(source.into()),
            ..row("message", "Look here", json!({}))
        };
        let shown = hub.log_message(&hub.lock(), &topic, &row).unwrap();
        let blobs = shown.blobs.iter().map(|blob| blob.id.clone());
        (
            shown.kind,
            shown.text,
            shown.transcript,
            blobs.collect::<Vec<_>>(),
        )
    };
    let voice = send(&hub, &topic, AttachmentKind::Voice, "alone");
    let said = Some("Look here".to_owned());
    assert_eq!(
        draw("alone"),
        (Kind::Voice, String::new(), said, vec![voice])
    );

    let voice = send(&hub, &topic, AttachmentKind::Voice, "both");
    let photo = send(&hub, &topic, AttachmentKind::Photo, "both");
    let both = (Kind::Text, "Look here".to_owned(), None, vec![voice, photo]);
    assert_eq!(draw("both"), both);
    // Noted again, one at a time, nothing is lost or there twice.
    let state = hub.lock();
    let own = state.messages[&topic].iter();
    let ids: Vec<String> = own.map(|message| message.id.clone()).collect();
    for id in &ids {
        hub.note_sent(&state, &topic, id);
    }
    drop(state);
    assert_eq!(draw("both"), both);
}

#[test]
fn a_reply_s_row_has_its_files_and_one_that_was_not_kept_none() {
    let (_directory, hub, mut app) = hub();
    let topic = topic(&mut app).thread;
    let text = "Here they are";
    let anchor = vendetta_protocol::reference::reply_anchor(text);
    let mut ids = Vec::new();
    for (index, width) in [2, 3].into_iter().enumerate() {
        let image = vendetta_media::Image::from_bytes(png(width, 3)).unwrap();
        let mut media = hub.media();
        let id = (media.pin_image(&image, None, topic.as_deref(), false)).unwrap();
        let path = PathBuf::from(format!("/work/{index}.png"));
        (media.record_export(topic.as_deref(), &anchor, &path, &id)).unwrap();
        ids.push(id);
        // The root chat gave the same words with the same.
        (media.record_export(None, &anchor, &path, ids.last().unwrap())).unwrap();
    }
    let draw = |topic: &Option<String>, text: &str| {
        let row = row("reply", text, json!({}));
        let shown = hub.log_message(&hub.lock(), topic, &row).unwrap();
        shown
            .blobs
            .into_iter()
            .map(|blob| blob.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(draw(&topic, text), ids);
    assert!(draw(&topic, "Another reply").is_empty());
    assert!(draw(&None, text).is_empty(), "no app chat of it");
}

/// They are kept as each was copied, a converted video after what the reply names later.
#[test]
fn a_reply_s_row_has_its_files_in_the_order_the_reply_names_them() {
    let (_directory, hub, mut app) = hub();
    let topic = topic(&mut app).thread;
    let text = "![first](/work/first.png), ![second](out/second.png) and ![third](/work/third.png)";
    let anchor = vendetta_protocol::reference::reply_anchor(text);
    for (name, width) in [("third", 4), ("other", 5), ("out/second", 3), ("first", 2)] {
        let image = vendetta_media::Image::from_bytes(png(width, 3)).unwrap();
        let mut media = hub.media();
        let id = (media.pin_image(&image, None, topic.as_deref(), false)).unwrap();
        let path = PathBuf::from(format!("/work/{name}.png"));
        (media.record_export(topic.as_deref(), &anchor, &path, &id)).unwrap();
    }
    let row = row("reply", text, json!({}));
    let shown = hub.log_message(&hub.lock(), &topic, &row).unwrap();
    let widths: Vec<_> = shown.blobs.iter().map(|blob| blob.width).collect();
    assert_eq!(widths, [Some(2), Some(3), Some(4), Some(5)]);
}

#[test]
fn a_question_draws_what_it_asks_and_a_tool_call_nothing() {
    let (_directory, hub, _app) = hub();
    let draw = |kind, data| hub.log_message(&hub.lock(), &None, &row(kind, "Ask", data));
    let asked = json!({"asked": "**Which color?**\n\n- Red"});
    for kind in ["question", "approval"] {
        let shown = draw(kind, asked.clone()).unwrap();
        assert_eq!(shown.text, "**Which color?**\n\n- Red");
        assert_eq!(
            (shown.from, shown.format),
            (Sender::Agent, TextFormat::Markdown)
        );
        assert!(shown.anchor.is_none(), "no link names it as a reply");
    }
    assert!(draw("question", json!({})).is_none());
    assert!(draw("tool", asked).is_none());
}

#[test]
fn spoken_notes_of_marks_have_their_recordings() {
    let (_directory, hub, mut app) = hub();
    let topic = topic(&mut app).thread;
    let mark: wire::Mark = serde_json::from_value(json!({
        "number": 1, "blob": "m-3f2a9c0d4b1e8f7a6c5d4e3f2a1b0c9d", "at_ms": 1}))
    .unwrap();
    let item = crate::marks::Item {
        id: mark.blob.clone(),
        media: crate::marks::Media {
            kind: crate::marks::MediaKind::Video,
            width: 2,
            height: 2,
            duration_ms: Some(10),
        },
        name: "a.mp4".into(),
        sent_from: "/owned/a.mp4".into(),
        pinned: format!("kept by Vendetta ({})", mark.blob),
        tracks: Vec::new(),
    };
    let voice = crate::marks::Voice {
        message: false,
        notes: [(1, "Shorter".to_owned())].into(),
    };
    let block = crate::marks::render(std::slice::from_ref(&mark), &[item], &[], &voice);
    let id = (hub.media())
        .pin_clip(b"RIFF-a-note", "audio/wav", None, Some(2), topic.as_deref())
        .unwrap();
    let mut message = wire::Message::new(
        "1".into(),
        topic.clone(),
        Sender::Owner,
        1,
        Kind::Text,
        String::new(),
    );
    message.spoken.push(wire::Spoken {
        mark: Some(1),
        blob: hub.media().blob_ref(&id),
        transcript: None,
    });
    hub.media()
        .record_sent("marked", &message, message.kind)
        .unwrap();
    let row = LogRow {
        request: Some("marked".into()),
        ..row("message", &format!("Look\n\n{block}"), json!({}))
    };
    let shown = hub.log_message(&hub.lock(), &topic, &row).unwrap();
    assert_eq!(
        (shown.kind, &*shown.text, shown.marks.len()),
        (Kind::Text, "Look", 1)
    );
    let spoken = &shown.spoken[0];
    assert_eq!(spoken.transcript.as_deref(), Some("Shorter"));
    assert_eq!(spoken.blob.as_ref().map(|blob| &*blob.id), Some(&*id));
}
