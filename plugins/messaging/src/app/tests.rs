use super::*;
use std::os::unix::fs::PermissionsExt;

fn hub() -> (tempfile::TempDir, Arc<Hub>, App) {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
    (directory, hub, app)
}

fn topic(app: &mut App) -> Destination {
    let group = app.create_group("muxscope").unwrap();
    app.create("▶ muxscope / tests", Some(&group)).unwrap()
}

fn rendered(payload: Value) -> Rendered {
    Rendered { payload }
}

#[test]
fn names_split_into_state_and_display_text() {
    assert_eq!(parse_name("⚠ p / t"), (TopicState::Approval, "p / t"));
    assert_eq!(parse_name("? Master"), (TopicState::Question, "Master"));
    assert_eq!(parse_name("■ p / t"), (TopicState::Exited, "p / t"));
    assert_eq!(
        parse_name("plain name"),
        (TopicState::Unknown, "plain name")
    );
}

#[test]
fn long_markdown_splits_on_lines_and_keeps_fences_balanced() {
    let text = format!("intro\n```rust\n{}```\nafter\n", "let x = 1;\n".repeat(50));
    let parts = chunks(&text, 120);
    assert!(parts.len() > 1);
    for part in &parts {
        assert!(part.encode_utf16().count() <= 120 + 8, "{part}");
        assert_eq!(part.matches("```").count() % 2, 0, "{part}");
    }
    assert_eq!(chunks("short", 120), vec!["short".to_owned()]);
    assert!(chunks("", 120).is_empty());
    assert!(chunks(" \n", 120).is_empty());
}

#[test]
fn topics_persist_metadata_but_not_messages() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    app.send(
        &destination,
        &rendered(json!({"text":"secret reply","format":"markdown"})),
    )
    .unwrap();
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(raw.contains("muxscope / tests") && !raw.contains("secret reply"));
    let reopened = Hub::open(directory.path().to_path_buf()).unwrap();
    let snapshot = reopened.lock().snapshot_json();
    assert_eq!(snapshot["topics"][0]["state"], "running");
    assert!(snapshot["messages"].as_array().unwrap().is_empty());
    assert_ne!(snapshot["epoch"], hub.lock().snapshot_json()["epoch"]);
}

#[test]
fn edits_after_a_restart_recreate_the_message_under_its_id() {
    let (directory, _hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"working","format":"progress"})),
        )
        .unwrap();
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let mut app = App::with_hub(reopened.clone(), Arc::new(AtomicBool::new(false)));
    app.edit(
        &destination,
        &id,
        &rendered(json!({"text":"still working","format":"progress"})),
    )
    .unwrap();
    app.clear_keyboard(&destination, &id).unwrap();
    let snapshot = reopened.lock().snapshot_json();
    let messages = snapshot["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["id"], id.as_str());
    assert_eq!(messages[0]["text"], "still working");
    assert_eq!(messages[0]["format"], "progress");
    assert_eq!(messages[0]["from"], "agent");
    let future = format!("{}", u64::MAX / 2);
    assert!(
        app.edit(&destination, &future, &rendered(json!({"text":"x"})))
            .is_err()
    );
    assert!(app.clear_keyboard(&destination, "not-an-id").is_err());
}

#[test]
fn buttons_are_normalized_and_edits_replace_them() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"pick","format":"question",
                "reply_markup":{"inline_keyboard":[[{"text":"1","callback_data":"q:a:0:pick-0:0"}]]}})),
        )
        .unwrap();
    let topic = destination.thread.clone();
    assert_eq!(
        hub.lock().message_json(&topic, &id).unwrap()["buttons"][0][0]["data"],
        "q:a:0:pick-0:0"
    );
    app.edit(
        &destination,
        &id,
        &rendered(json!({"text":"done","format":"plain"})),
    )
    .unwrap();
    let state = hub.lock();
    let message = state.message_json(&topic, &id).unwrap();
    assert_eq!(message["text"], "done");
    assert!(message.get("buttons").is_none() && message.get("edited").is_some());
}

#[test]
fn messages_carry_what_clients_show() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"> thinking\n\n\u{2029}See https://a.dev/x\n\n\u{2029}Done",
                "format":"progress","plan":{"title":"Todo","done":1,"total":2,"phases":[
                    {"name":"Fix","items":[{"text":"a","status":"done"},{"text":"b","status":"active"}]}]}})),
        )
        .unwrap();
    let message = hub.lock().message_json(&topic, &id).unwrap();
    assert_eq!(message["text"], "");
    assert_eq!(
        message["responses"],
        json!(["> thinking", "See https://a.dev/x", "Done"])
    );
    assert_eq!(message["links"], json!(["https://a.dev/x"]));
    assert_eq!(message["same"].as_array().unwrap().len(), 3);
    // Clients derive what it reads aloud when they need it.
    assert!(message.get("spoken").is_none());
    assert_eq!(message["plan"]["phases"][0]["items"][1]["status"], "active");
    assert!(message.get("footer").is_none());
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Delete it?","format":"plain","reply_markup":{"inline_keyboard":[
                [{"text":"Yes, delete","callback_data":"x:1:yes"},{"text":"No, keep","callback_data":"x:1:no"}]]}})),
        )
        .unwrap();
    let message = hub.lock().message_json(&topic, &id).unwrap();
    assert_eq!(message["buttons"][0][0]["role"], "destructive");
    assert_eq!(message["buttons"][0][1]["role"], "cancel");
    let snapshot = hub.lock().snapshot_json();
    assert_eq!(snapshot["topics"][0]["title"], "tests");
}

#[test]
fn presses_require_a_currently_offered_choice() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"pick","format":"question",
                "reply_markup":{"inline_keyboard":[[{"text":"Yes","callback_data":"x:1:yes"}]]}})),
        )
        .unwrap();
    let topic = destination.thread.clone();
    assert!(hub.press(1, topic.clone(), &id, "x:1:no").is_err());
    hub.press(1, topic.clone(), &id, "x:1:yes").unwrap();
    let update = hub.lock().incoming.pop_front().unwrap();
    let callback = update.callback.unwrap();
    assert_eq!(
        (callback.data.as_str(), callback.message_id.as_str()),
        ("x:1:yes", id.as_str())
    );
    app.clear_keyboard(&destination, &id).unwrap();
    assert!(hub.press(1, topic, &id, "x:1:yes").is_err());
    // The toast goes only to the pressing connection.
    app.answer_callback(&callback.id, "Deleted").unwrap();
    let direct = hub.lock().direct.pop().unwrap();
    assert_eq!(direct.connection, 1);
}

#[test]
fn replies_bind_only_to_prompts_and_media_in_the_same_topic() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let prompt = app.request_reply(&destination, "Type your answer").unwrap();
    let plain = app
        .send_tracked(&destination, &rendered(json!({"text":"fyi"})))
        .unwrap();
    for (target, bound) in [(prompt.clone(), true), (plain, false)] {
        hub.submit(OwnerInput {
            page_marks: None,
            client_id: "c".into(),
            topic: topic.clone(),
            text: Some("answer".into()),
            reply_to: Some(target),
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .unwrap();
        let update = hub.lock().incoming.pop_front().unwrap();
        assert_eq!(update.reply_to.is_some(), bound);
        // A prompt takes the reply as its answer; other text is only quoted.
        assert_eq!(update.reply_text.is_none(), bound);
        assert!(update.authorized && update.message_id.is_some());
    }
    assert!(
        hub.submit(OwnerInput {
            page_marks: None,
            client_id: "c".into(),
            topic: None,
            text: Some("answer".into()),
            reply_to: Some(prompt),
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .is_err()
    );
}

#[test]
fn text_replies_quote_owner_and_agent_text_and_single_responses() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let submit = |text: Option<&str>, reply_to: &str| {
        hub.submit(OwnerInput {
            page_marks: None,
            client_id: "c".into(),
            topic: topic.clone(),
            text: text.map(str::to_owned),
            reply_to: Some(reply_to.into()),
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .map(|_| hub.lock().incoming.pop_front().unwrap())
    };
    let quoted = |update: &crate::Incoming| {
        update
            .reply_text
            .as_ref()
            .map(|reply| (reply.text.clone(), reply.owner))
    };
    let owner = submit(Some("Opening a chat is slow"), "missing")
        .err()
        .unwrap();
    assert!(owner.to_string().contains("no longer available"));
    let owner = hub
        .submit(OwnerInput {
            page_marks: None,
            client_id: "c".into(),
            topic: topic.clone(),
            text: Some("Opening a chat is slow".into()),
            reply_to: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .unwrap();
    hub.lock().incoming.clear();
    let answer = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Fixed **it**","format":"markdown"})),
        )
        .unwrap();
    let progress = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"First step\u{2029}Second step","format":"progress"})),
        )
        .unwrap();
    let update = submit(Some("Did you see this?"), &owner).unwrap();
    assert_eq!(
        quoted(&update),
        Some(("Opening a chat is slow".into(), true))
    );
    assert!(update.reply_to.is_none() && update.reply_photo.is_none());
    assert_eq!(
        quoted(&submit(Some("Why?"), &answer).unwrap()),
        Some(("Fixed **it**".into(), false))
    );
    assert_eq!(
        quoted(&submit(Some("Why?"), &format!("{progress}~1")).unwrap()),
        Some(("Second step".into(), false))
    );
    // The status left once a turn's responses show alone has nothing to quote.
    assert!(
        submit(Some("Why?"), &progress)
            .unwrap()
            .reply_text
            .is_none()
    );
    for target in [
        format!("{progress}~2"),
        format!("{progress}~-1"),
        format!("{answer}~0"),
        format!("{owner}~0"),
    ] {
        let error = submit(Some("Why?"), &target).err().unwrap();
        assert!(
            error.to_string().contains("no longer available"),
            "{target}"
        );
        assert!(hub.lock().incoming.is_empty());
    }
}

#[test]
fn older_events_are_kept_deflated_and_replay_exactly() {
    let (_directory, hub, _app) = hub();
    let mut state = hub.lock();
    let (epoch, start) = (state.epoch.clone(), state.seq);
    let total = PLAIN_EVENTS * 3;
    let sent: Vec<String> = (0..total)
        .map(|n| {
            state.emit(json!({"type":"edit","text": format!("update {n} ").repeat(40)}));
            state.recorded().pop().unwrap().1.to_string()
        })
        .collect();
    assert!(
        matches!(state.events.front(), Some((_, Event::Packed { .. }))),
        "the oldest events are deflated"
    );
    assert!(matches!(state.events.back(), Some((_, Event::Plain(_)))));
    let (packed, text) = state
        .events
        .iter()
        .filter_map(|(_, event)| match event {
            Event::Packed { bytes, len } => Some((bytes.len(), *len)),
            Event::Plain(_) => None,
        })
        .fold((0, 0), |(packed, text), (bytes, len)| {
            (packed + bytes, text + len)
        });
    assert_eq!(
        state
            .events
            .iter()
            .filter(|(_, event)| matches!(event, Event::Plain(_)))
            .count(),
        PLAIN_EVENTS
    );
    assert!(packed * 4 < text, "{packed} of {text}");
    // The bounds count text as before, so a device reaches as far back.
    assert_eq!(
        state.event_bytes,
        sent.iter().map(String::len).sum::<usize>() + state.events_bytes_before(start)
    );
    for cursor in [
        start,
        start + 1,
        start + total as u64 - PLAIN_EVENTS as u64 - 1,
        state.seq - 1,
        state.seq,
    ] {
        let replayed = state.events_after(&epoch, cursor).unwrap();
        let from = usize::try_from(cursor - start).unwrap();
        assert_eq!(
            replayed
                .iter()
                .map(|text| text.as_str())
                .collect::<Vec<_>>(),
            sent[from..].iter().map(String::as_str).collect::<Vec<_>>(),
            "after {cursor}"
        );
    }
}

#[test]
fn resume_replays_missed_events_and_resyncs_otherwise() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let (epoch, seq) = {
        let state = hub.lock();
        (state.epoch.clone(), state.seq)
    };
    app.send(&destination, &rendered(json!({"text":"one"})))
        .unwrap();
    app.send(&destination, &rendered(json!({"text":"two"})))
        .unwrap();
    let state = hub.lock();
    let events = state.events_after(&epoch, seq).unwrap();
    assert_eq!(events.len(), 2);
    assert!(events[1].contains("\"two\""));
    assert!(state.events_after("other-epoch", seq).is_none());
    assert!(state.events_after(&epoch, state.seq + 1).is_none());
}

#[test]
fn a_batch_keeps_the_last_project_files_list() {
    let events: Vec<Arc<String>> = [
        json!({"type": "project_files", "seq": 1, "files": [{"folder": "/p", "state": "untrusted"}]}),
        json!({"type": "delivered", "seq": 2, "id": "4"}),
        json!({"type": "project_files", "seq": 3, "files": [{"folder": "/p", "state": "trusted"}]}),
    ]
    .iter()
    .map(|event| Arc::new(event.to_string()))
    .collect();
    assert_eq!(
        batch(&events, 3, &HashMap::new()),
        json!({"type": "events", "seq": 3, "events": [
            {"type": "project_files", "seq": 1, "files": [{"folder": "/p", "state": "trusted"}]},
            {"type": "delivered", "seq": 2, "id": "4"},
        ]})
    );
}

#[test]
fn a_batch_keeps_each_subject_once_in_its_first_place() {
    let events: Vec<Arc<String>> = [
        json!({"type": "message", "seq": 1, "message": {"id": "5", "text": "a"}}),
        json!({"type": "topic", "seq": 2, "topic": {"id": "t1", "state": "running"}}),
        json!({"type": "edit", "seq": 3, "message": {"id": "5", "text": "ab"}}),
        json!({"type": "delivered", "seq": 4, "id": "4"}),
        json!({"type": "edit", "seq": 5, "message": {"id": "6", "text": "x"}}),
        json!({"type": "edit", "seq": 6, "message": {"id": "5", "text": "abc"}}),
        json!({"type": "topic", "seq": 7, "topic": {"id": "t1", "state": "idle"}}),
        json!({"type": "read", "seq": 8, "topic": null, "upto": "4"}),
        json!({"type": "read", "seq": 9, "topic": "t1", "upto": "5"}),
        json!({"type": "read", "seq": 10, "topic": "t1", "upto": "6"}),
    ]
    .iter()
    .map(|event| Arc::new(event.to_string()))
    .collect();
    assert_eq!(
        batch(&events, 10, &HashMap::new()),
        json!({"type": "events", "seq": 10, "events": [
            {"type": "message", "seq": 1, "message": {"id": "5", "text": "abc"}},
            {"type": "topic", "seq": 2, "topic": {"id": "t1", "state": "idle"}},
            {"type": "delivered", "seq": 4, "id": "4"},
            {"type": "edit", "seq": 5, "message": {"id": "6", "text": "x"}},
            {"type": "read", "seq": 8, "topic": null, "upto": "4"},
            {"type": "read", "seq": 9, "topic": "t1", "upto": "6"},
        ]})
    );
}

#[test]
fn read_markers_sync_and_drive_unread_counts() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let first = app
        .send_tracked(&destination, &rendered(json!({"text":"one"})))
        .unwrap();
    app.send(&destination, &rendered(json!({"text":"two"})))
        .unwrap();
    assert_eq!(hub.lock().unread(), 2);
    hub.lock()
        .mark_reads(&[(destination.thread.clone(), first.parse().unwrap())])
        .unwrap();
    assert_eq!(hub.lock().unread(), 1);
}

#[test]
fn many_chats_are_marked_read_at_once() {
    let (_directory, hub, mut app) = hub();
    let one = topic(&mut app);
    let first = app
        .send_tracked(&one, &rendered(json!({"text":"one"})))
        .unwrap();
    let two = app.create("✓ omp / Second", None).unwrap();
    let second = app
        .send_tracked(&two, &rendered(json!({"text":"two"})))
        .unwrap();
    assert_eq!(hub.lock().unread(), 2);
    hub.lock()
        .mark_reads(&[
            (one.thread.clone(), first.parse().unwrap()),
            (two.thread.clone(), second.parse().unwrap()),
            (Some("gone".into()), 9),
        ])
        .unwrap();
    assert_eq!(hub.lock().unread(), 0);
}

#[test]
fn deleted_topics_reject_output_and_input() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    app.delete_topic(&destination).unwrap();
    assert!(
        app.send(&destination, &rendered(json!({"text":"late"})))
            .is_err()
    );
    assert!(
        hub.submit(OwnerInput {
            page_marks: None,
            client_id: "c".into(),
            topic: destination.thread.clone(),
            text: Some("hi".into()),
            reply_to: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .is_err()
    );
    assert!(app.delete_topic(&destination).is_err());
}

#[test]
fn uploads_are_validated_before_queueing() {
    assert!(validate_upload(AttachmentKind::Photo, "image/heic", b"not an image").is_err());
    assert!(validate_upload(AttachmentKind::Voice, "audio/mp4", b"garbage").is_err());
    assert!(validate_upload(AttachmentKind::Document, "text/plain", b"").is_err());
    validate_upload(AttachmentKind::Document, "text/plain", b"notes").unwrap();
}

#[test]
fn albums_share_a_group_and_exact_member_ids() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let document = |name: &str| Attachment {
        kind: AttachmentKind::Document,
        mime: "text/plain".into(),
        bytes: name.as_bytes().to_vec(),
        file_name: Some(name.into()),
        duration: None,
        marks: Vec::new(),
        video: None,
    };
    let id = hub
        .submit(OwnerInput {
            page_marks: None,
            client_id: "c".into(),
            topic: destination.thread.clone(),
            text: Some("two files".into()),
            reply_to: None,
            page: None,
            attachments: vec![document("a.txt"), document("b.txt")],
            marks: Vec::new(),
        })
        .unwrap();
    let state = hub.lock();
    let updates: Vec<_> = state.incoming.iter().collect();
    assert_eq!(updates.len(), 2);
    assert_eq!(updates[0].media_group_id, updates[1].media_group_id);
    assert!(updates[0].media_group_id.is_some());
    assert_eq!(updates[0].message_id.as_deref(), Some(id.as_str()));
    assert_ne!(updates[0].message_id, updates[1].message_id);
    assert!(updates[0].sequence < updates[1].sequence);
    assert_eq!(updates[0].text.as_deref(), Some("two files"));
    assert!(updates[1].text.is_none());
    assert_eq!(
        state.message_json(&destination.thread, &id).unwrap()["kind"],
        "album"
    );
}

#[test]
fn queued_messages_wait_for_each_turn_and_stop_on_refusal() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = destination.thread.clone().unwrap();
    let add = |text: &str| {
        hub.lock()
            .edit_queue(&id, "add", None, Some(text), None)
            .unwrap()
            .unwrap()
    };
    let first = add("first");
    let second = add("second");
    let third = add("third");
    // Reorder and edit before anything is sent.
    hub.lock()
        .edit_queue(&id, "move", Some(third), None, Some(1))
        .unwrap();
    hub.lock()
        .edit_queue(&id, "edit", Some(third), Some("third, edited"), None)
        .unwrap();
    let texts = |app: &mut App| -> Vec<String> {
        app.poll(None, &[], &[])
            .unwrap()
            .iter()
            .filter_map(|update| update.text.clone())
            .collect()
    };
    // The agent is still running: nothing goes.
    assert!(texts(&mut app).is_empty());
    app.rename(&destination, "✓ muxscope / tests").unwrap();
    assert_eq!(texts(&mut app), ["first"]);
    // One at a time: the next waits for the agent to run and finish again.
    let offset = hub.lock().incoming.back().unwrap().sequence + 1;
    assert!(app.poll(Some(offset), &[], &[]).unwrap().is_empty());
    app.rename(&destination, "▶ muxscope / tests").unwrap();
    assert!(app.poll(Some(offset), &[], &[]).unwrap().is_empty());
    app.rename(&destination, "✓ muxscope / tests").unwrap();
    let next = app.poll(Some(offset), &[], &[]).unwrap();
    assert_eq!(next[0].text.as_deref(), Some("third, edited"));
    // A refused queued message stops the queue until the owner resumes it.
    let message = hub
        .lock()
        .flights
        .get(&id)
        .unwrap()
        .message
        .clone()
        .unwrap();
    app.acknowledge_input(&destination, &message, InputOutcome::Rejected)
        .unwrap();
    let queue = hub.lock().queue_json(&id);
    assert_eq!(queue["paused"], true);
    assert_eq!(queue["items"][0]["id"], second.to_string());
    let offset = next[0].sequence + 1;
    assert!(app.poll(Some(offset), &[], &[]).unwrap().is_empty());
    hub.lock()
        .edit_queue(&id, "resume", None, None, None)
        .unwrap();
    assert_eq!(
        app.poll(Some(offset), &[], &[]).unwrap()[0].text.as_deref(),
        Some("second")
    );
    // Queued text never reaches persisted state.
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(!raw.contains("first") && !raw.contains("second"));
    let _ = first;
    // Removing a sent item is refused rather than guessed at.
    assert!(
        hub.lock()
            .edit_queue(&id, "remove", Some(first), None, None)
            .is_err()
    );
}

#[test]
fn a_queued_message_stops_sending_however_the_turn_ends() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = destination.thread.clone().unwrap();
    app.rename(&destination, "✓ muxscope / tests").unwrap();
    hub.lock()
        .edit_queue(&id, "add", None, Some("last"), None)
        .unwrap();
    assert_eq!(app.poll(None, &[], &[]).unwrap().len(), 1);
    assert!(hub.lock().queue_json(&id)["sending"].is_string());
    // The turn ends in a question rather than idle.
    app.rename(&destination, "▶ muxscope / tests").unwrap();
    app.rename(&destination, "? muxscope / tests").unwrap();
    assert!(hub.lock().queue_json(&id)["sending"].is_null());

    // A turn too quick to be seen running ends once the agent is not running.
    hub.lock()
        .edit_queue(&id, "add", None, Some("quick"), None)
        .unwrap();
    app.rename(&destination, "✓ muxscope / tests").unwrap();
    let offset = hub.lock().incoming.back().unwrap().sequence + 1;
    // The first poll lets go of consumed input; the next sends the queued message.
    app.poll(Some(offset), &[], &[]).unwrap();
    assert_eq!(app.poll(Some(offset), &[], &[]).unwrap().len(), 1);
    assert!(hub.lock().queue_json(&id)["sending"].is_string());
    std::thread::sleep(Duration::from_millis(80));
    let offset = hub.lock().incoming.back().unwrap().sequence + 1;
    app.poll(Some(offset), &[], &[]).unwrap();
    assert!(hub.lock().queue_json(&id)["sending"].is_null());
}

#[test]
fn replies_carry_linked_pages_from_the_pages_folder_only() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    std::fs::create_dir_all(&pages).unwrap();
    std::fs::write(
        pages.join("tcp handshake.html"),
        "<html><body>TCP</body></html>",
    )
    .unwrap();
    std::fs::write(directory.path().join("outside.html"), "<html>secret</html>").unwrap();
    std::fs::write(pages.join("notes.txt"), "text").unwrap();
    std::os::unix::fs::symlink(
        directory.path().join("outside.html"),
        pages.join("escape.html"),
    )
    .unwrap();
    let mut app = app.with_pages(pages.clone());
    let destination = topic(&mut app);
    let reply = format!(
        "Here it is: [TCP](file://{}) and [also](<{}>), not [this]({}), [that]({}), or [escape]({}).",
        pages.join("tcp%20handshake.html").display(),
        pages.join("tcp handshake.html").display(),
        directory.path().join("outside.html").display(),
        pages.join("notes.txt").display(),
        pages.join("escape.html").display(),
    );
    let rendered = app.render(&reply, Format::Markdown).unwrap();
    let linked = rendered.last().unwrap().payload["pages"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(linked.len(), 1, "{linked:?}");
    assert!(
        !rendered[0].payload.to_string().contains("<html>"),
        "only paths reach the router"
    );
    app.send(&destination, rendered.last().unwrap()).unwrap();
    let state = hub.lock();
    let message = serde_json::to_value(state.messages.values().flatten().last().unwrap()).unwrap();
    let blob = &message["blobs"][0];
    assert_eq!(blob["mime"], "text/html");
    assert_eq!(blob["file_name"], "tcp handshake");
    let stored = state.blobs.get(blob["id"].as_str().unwrap()).unwrap();
    assert_eq!(stored.bytes.as_slice(), b"<html><body>TCP</body></html>");
    assert!(!stored.owner);
    // A server that no longer holds the page reads it again from the folder,
    // until the file changes.
    let id = blob["id"].as_str().unwrap();
    let again = crate::app::stored_page(id, &pages).unwrap();
    assert_eq!(again.bytes.as_slice(), b"<html><body>TCP</body></html>");
    assert_eq!(again.file_name.as_deref(), Some("tcp handshake"));
    std::fs::write(pages.join("tcp handshake.html"), "<html>changed</html>").unwrap();
    assert!(crate::app::stored_page(id, &pages).is_none());
    assert!(crate::app::stored_page("p0011223344556677.escape", &pages).is_none());
    // Plain replies never look for pages.
    drop(state);
    assert!(
        app.render(&reply, Format::Plain).unwrap()[0]
            .payload
            .get("pages")
            .is_none()
    );
}

#[test]
fn a_snapshot_leaves_out_history_the_device_already_holds() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let entry = |owner: bool, text: &str, key: u64| crate::HistoryEntry {
        owner,
        text: text.into(),
        ts_ms: 1_700_000_000_000 + key as i64,
        key,
        response: false,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    app.show_history(
        &destination,
        &[entry(true, "Fix it", 1), entry(false, "Fixed", 2)],
    )
    .unwrap();
    let rendered = app.render("Live reply", Format::Plain).unwrap();
    app.send(&destination, rendered.last().unwrap()).unwrap();
    let state = hub.lock();
    let texts = |known: &HashSet<String>| -> Vec<String> {
        state
            .snapshot("d", wire::Features::default(), known)
            .messages
            .iter()
            .map(|message| message.text.clone())
            .collect()
    };
    assert_eq!(texts(&HashSet::new()), ["Fix it", "Fixed", "Live reply"]);
    // The device holds "Fixed" and "Live reply": only history it lacks comes,
    // and live messages always do.
    let held: HashSet<String> = state
        .messages
        .values()
        .flatten()
        .filter(|message| message.text != "Fix it")
        .flat_map(|message| message.same.clone())
        .collect();
    assert_eq!(texts(&held), ["Fix it", "Live reply"]);
}

#[test]
fn history_arrives_as_one_frame() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let (epoch, seq) = {
        let state = hub.lock();
        (state.epoch.clone(), state.seq)
    };
    let entry = |owner: bool, response: bool, text: &str, key: u64| crate::HistoryEntry {
        owner,
        text: text.into(),
        ts_ms: 1_700_000_000_000 + key as i64,
        key,
        response,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    app.show_history(
        &destination,
        &[
            entry(true, false, "Fix it", 1),
            crate::HistoryEntry {
                thinking: true,
                anchor: None,
                ..entry(false, true, "Weighing it", 2)
            },
            entry(false, true, "Looking", 3),
            entry(false, false, "Fixed", 4),
        ],
    )
    .unwrap();
    let state = hub.lock();
    let events = state.events_after(&epoch, seq).unwrap();
    assert_eq!(events.len(), 1);
    let frame: Value = serde_json::from_str(&events[0]).unwrap();
    assert_eq!(frame["type"], "messages");
    let messages = frame["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    assert!(messages.iter().all(|message| message["history"] == true));
    // Thinking and text between steps are a turn's responses; only the final
    // reply is Markdown.
    assert_eq!(messages[1]["format"], "progress");
    assert_eq!(messages[1]["responses"], json!(["Weighing it"]));
    assert_eq!(messages[1]["thinking"], json!([0]));
    assert_eq!(messages[1]["same"].as_array().unwrap().len(), 1);
    assert_eq!(messages[2]["format"], "progress");
    assert_eq!(messages[2]["responses"], json!(["Looking"]));
    assert!(messages[2].get("thinking").is_none());
    assert_eq!(messages[2]["text"], "");
    assert_eq!(messages[3]["format"], "markdown");
    assert_eq!(messages[3]["text"], "Fixed");
    let topic = App::topic_key(&destination).unwrap();
    assert_eq!(state.messages[&topic].len(), 4);
}

#[test]
fn thinking_and_tool_calls_are_marked_and_never_pushed() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({
                "text":"\u{2029}\u{FDD0}Weigh it\n\n> carefully\u{2029}\n\n\u{2029}Looking now\n\n\u{2029}\u{FDD0}Then\u{2029}\n\n⏺ Bash(ls)",
                "format":"progress"})),
        )
        .unwrap();
    let message = hub.lock().message_json(&topic, &id).unwrap();
    assert_eq!(
        message["responses"],
        json!([
            "Weigh it\n\n> carefully",
            "Looking now",
            "Then",
            "⏺ Bash(ls)"
        ])
    );
    assert_eq!(message["thinking"], json!([0, 2]));
    assert_eq!(message["same"].as_array().unwrap().len(), 4);
    // A turn's in-between responses are shown in the chat but never pushed.
    assert!(receiver.try_recv().is_err());
    // Thinking alone is shown in the chat but pushes nothing.
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"\u{2029}\u{FDD0}Only thinking\u{2029}","format":"progress"})),
    )
    .unwrap();
    assert!(receiver.try_recv().is_err());
    // Nor do tool calls alone, in responses or as a turn's plain progress.
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"\u{2029}⏺ Read(src/a.rs)\n⏺ Bash(cargo test)\u{2029}\n\n\u{2029}\u{FDD0}Hmm\u{2029}","format":"progress"})),
    )
    .unwrap();
    assert!(receiver.try_recv().is_err());
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"⏺ Edit(src/a.rs)","format":"progress"})),
    )
    .unwrap();
    assert!(receiver.try_recv().is_err());
    // An edit without thinking clears the indices.
    app.edit(
        &destination,
        &id,
        &rendered(json!({"text":"\u{2029}Plain","format":"progress"})),
    )
    .unwrap();
    let message = hub.lock().message_json(&topic, &id).unwrap();
    assert_eq!(message["responses"], json!(["Plain"]));
    assert!(message.get("thinking").is_none());
}

#[test]
fn only_a_turns_end_a_question_and_an_alert_push_never_its_in_between_responses() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    // The turn's first response and later steps: shown, never pushed.
    let id = app
        .send_tracked(
            &destination,
            &rendered(
                json!({"text":"\u{2029}By V I'll take it you mean B\u{2029}","format":"progress"}),
            ),
        )
        .unwrap();
    app.edit(
        &destination,
        &id,
        &rendered(json!({"text":"\u{2029}By V I'll take it you mean B\u{2029}\n\n\u{2029}Checking\u{2029}","format":"progress"})),
    )
    .unwrap();
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"Reading the logs","format":"progress"})),
    )
    .unwrap();
    assert!(receiver.try_recv().is_err());
    // Its final reply pushes.
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"It means B.","format":"markdown"})),
    )
    .unwrap();
    assert_eq!(receiver.try_recv().unwrap().body, "It means B.");
    // A question pushes, marked as one.
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"Which corner?","format":"question"})),
    )
    .unwrap();
    assert!(receiver.try_recv().unwrap().question);
    // An alert pushes with its sound.
    app.alert(
        Some(&destination),
        7,
        "Rest is over",
        crate::app_wire::AlertSound::Bell,
    )
    .unwrap();
    let alert = receiver.try_recv().unwrap();
    assert_eq!(
        (alert.body.as_str(), alert.sound),
        ("Rest is over", Some(crate::app_wire::AlertSound::Bell))
    );
    assert!(receiver.try_recv().is_err());
}

#[test]
fn history_shows_owner_prompts_as_written() {
    fn shown(prompt: &str) -> Option<String> {
        let (text, page) = owner_text(prompt)?;
        assert_eq!(page, None);
        Some(text)
    }
    let album = "Album member 1 caption (quoted): \"Add these in a new XDealer Todo\"\nAlbum member 2 caption (quoted): \"\"\n\n\nMessaging photo delivered as a private local image file (not a native attachment): \"/tmp/a.jpg\"\nRead it with your image/file tool. The file expires after 24 hours; native provider permissions still apply.\n\nMessaging photo delivered as a private local image file (not a native attachment): \"/tmp/b.jpg\"\nRead it with your image/file tool. The file expires after 24 hours; native provider permissions still apply.";
    assert_eq!(
        shown(album).as_deref(),
        Some("Add these in a new XDealer Todo")
    );
    let photo = "Messaging photo delivered as a private local image file (not a native attachment): \"/tmp/a.jpg\"\nRead it with your image/file tool. The file expires after 24 hours; native provider permissions still apply.";
    assert_eq!(
        shown(photo),
        None,
        "a photo alone is already shown as the photo"
    );
    let captioned = format!("What is this?\n\n{photo}");
    assert_eq!(shown(&captioned).as_deref(), Some("What is this?"));
    // The references block stays, for the apps to show its names as links;
    // the photo's delivery note does not.
    let references = "Ask @Helper\n\nMuxscope references:\n- @Helper: Muxscope agent in project muxscope (claude), conversation_key k1";
    assert_eq!(
        shown(&format!("{references}\n\n{photo}")).as_deref(),
        Some(references)
    );
    let reply = "Replied-to voice message (transcribed, quoted context):\n\"call me\"\n\nCurrent message:\nDone?";
    assert_eq!(shown(reply).as_deref(), Some("Done?"));
    let quoted = "Replied-to message from the agent (quoted context):\n\"Fixed\\nit\"\n\nCurrent message:\nWhy?";
    assert_eq!(shown(quoted).as_deref(), Some("Why?"));
    let album = "Album member 1 caption (quoted): \"First\"\nAlbum member 2 caption (quoted): \"\"\n\nAlbum member 2 replied-to message from the user (quoted context): \"Earlier\"\n";
    assert_eq!(shown(album).as_deref(), Some("First"));
    assert_eq!(shown("Plain\n\nprompt").as_deref(), Some("Plain\n\nprompt"));
    // Text sent from a page shows as written, with the page's title.
    let page = page_prompt(
        "Arms \"+\" core",
        Path::new("/pages/2026-10-29-arms (v2).html"),
        "EZ curl 32.5x12\nDone",
    );
    assert_eq!(
        page.lines().next(),
        Some(
            r#"Sent from the Muxscope page "Arms \"+\" core" (/pages/2026-10-29-arms (v2).html):"#
        )
    );
    assert_eq!(
        owner_text(&page),
        Some((
            "EZ curl 32.5x12\nDone".to_owned(),
            Some("Arms \"+\" core".to_owned())
        ))
    );
    let replied = format!(
        "Replied-to message from the agent (quoted context):\n\"Log it\"\n\nCurrent message:\n{page}"
    );
    assert_eq!(
        owner_text(&replied).unwrap().1.as_deref(),
        Some("Arms \"+\" core")
    );
    assert_eq!(
        shown("Sent from the Muxscope page nowhere\nhi").as_deref(),
        Some("Sent from the Muxscope page nowhere\nhi")
    );
}

/// A real one-pixel PNG; other dimensions are probe fixtures, never decoded.
fn png(width: u32, height: u32) -> Vec<u8> {
    use base64::Engine as _;
    let mut bytes = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
        .unwrap();
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    bytes
}

fn picture(width: u32, height: u32) -> Picture {
    Picture::Image(avatar_image("image/png", png(width, height)).unwrap())
}

#[test]
fn chat_pictures_are_an_emoji_or_a_small_image() {
    assert_eq!(avatar_emoji("  🦀 ").unwrap(), "🦀");
    assert_eq!(avatar_emoji("👩‍💻").unwrap(), "👩‍💻");
    for bad in ["", "   ", "a b", "x\u{7}", &"🦀".repeat(9)] {
        assert!(avatar_emoji(bad).is_err(), "{bad:?}");
    }
    avatar_image("image/png", png(512, 512)).unwrap();
    avatar_image("image/png", png(1024, 1024)).unwrap();
    assert!(avatar_image("image/png", png(1025, 1)).is_err());
    assert!(avatar_image("image/jpeg", png(8, 8)).is_err());
    assert!(avatar_image("image/png", b"not an image".to_vec()).is_err());
    let mut large = png(8, 8);
    large.resize(MAX_AVATAR_BYTES + 1, 0);
    assert!(avatar_image("image/png", large).is_err());
}

#[test]
fn chat_pictures_reach_devices_persist_and_their_files_follow_the_chats() {
    let (directory, hub, mut app) = hub();
    let first = topic(&mut app).thread.unwrap();
    let second = app.create("✓ Master", None).unwrap().thread.unwrap();
    let folder = directory.path().join(AVATARS);
    let last_topic = |hub: &Hub| -> Value {
        let state = hub.lock();
        let (_, event) = state.recorded().pop().unwrap();
        let event: Value = serde_json::from_str(&event).unwrap();
        assert_eq!(event["type"], "topic", "{event}");
        event["topic"].clone()
    };

    hub.lock()
        .set_avatar(&first, Some(Picture::Emoji("🦀".into())))
        .unwrap();
    assert_eq!(last_topic(&hub)["avatar"], json!({"emoji": "🦀"}));

    // An image replaces the emoji and lives in a private file named by its hash.
    hub.lock()
        .set_avatar(&first, Some(picture(64, 64)))
        .unwrap();
    let id = last_topic(&hub)["avatar"]["image"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(last_topic(&hub)["avatar"].get("emoji").is_none());
    let file = folder.join(avatar_file(&id).unwrap());
    assert_eq!(fs::read(&file).unwrap(), png(64, 64));
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let blob = hub.lock().avatar(&id).unwrap();
    assert_eq!(
        (blob.mime.as_str(), blob.bytes.as_slice()),
        ("image/png", &png(64, 64)[..])
    );

    // The Master's chat shows the same image from the same file.
    hub.lock()
        .set_avatar(&second, Some(picture(64, 64)))
        .unwrap();
    assert_eq!(last_topic(&hub)["avatar"]["image"], id);
    hub.lock()
        .set_avatar(&first, Some(Picture::Emoji("🎯".into())))
        .unwrap();
    assert!(file.exists(), "another chat still shows it");
    hub.lock().set_avatar(&second, None).unwrap();
    assert!(last_topic(&hub).get("avatar").is_none());
    assert!(!file.exists(), "no chat shows it");
    assert!(hub.lock().avatar(&id).is_none());

    // Pictures persist with their chats as references only.
    hub.lock()
        .set_avatar(&second, Some(picture(32, 32)))
        .unwrap();
    let id = last_topic(&hub)["avatar"]["image"]
        .as_str()
        .unwrap()
        .to_owned();
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(raw.contains(&id) && raw.contains("🎯"), "{raw}");
    // Stray files from an interrupted write or failed save are swept on open.
    let stray = folder.join("ab".repeat(32));
    fs::write(&stray, png(2, 2)).unwrap();
    fs::write(folder.join(".partial-1.tmp"), b"x").unwrap();
    let reopened = Hub::open(directory.path().to_path_buf()).unwrap();
    let snapshot = reopened.lock().snapshot_json();
    let avatars: HashMap<String, Value> = snapshot["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|topic| {
            (
                topic["id"].as_str().unwrap().to_owned(),
                topic["avatar"].clone(),
            )
        })
        .collect();
    assert_eq!(avatars[&first], json!({"emoji": "🎯"}));
    assert_eq!(avatars[&second], json!({"image": id}));
    assert!(reopened.lock().avatar(&id).is_some());
    assert!(!stray.exists());
    assert!(!folder.join(".partial-1.tmp").exists());

    // Deleting the chat removes the picture it alone showed.
    let mut app = App::with_hub(Arc::new(reopened), Arc::new(AtomicBool::new(false)));
    let destination = Destination {
        channel: CHANNEL.into(),
        thread: Some(second.clone()),
        group: None,
    };
    app.delete_topic(&destination).unwrap();
    assert!(!folder.join(avatar_file(&id).unwrap()).exists());
    assert!(app.hub.lock().avatar(&id).is_none());
    assert!(
        app.hub
            .lock()
            .set_avatar(&second, Some(Picture::Emoji("🦀".into())))
            .is_err()
    );
    // Lookups take only well-formed picture IDs.
    for bad in ["avatar-../app-topics.json", "avatar-ABC", "b1"] {
        assert!(app.hub.lock().avatar(bad).is_none());
    }
}

/// A page in `pages` and its current blob ID.
fn write_page(pages: &Path, name: &str, html: &str) -> String {
    fs::create_dir_all(pages).unwrap();
    let path = pages.join(format!("{name}.html"));
    fs::write(&path, html).unwrap();
    page_blob_id(&read_page(&path, pages).unwrap())
}

fn last_topic(hub: &Hub) -> Value {
    let state = hub.lock();
    let (_, event) = state.recorded().pop().unwrap();
    let event: Value = serde_json::from_str(&event).unwrap();
    assert_eq!(event["type"], "topic", "{event}");
    event["topic"].clone()
}

#[test]
fn page_titles_come_from_the_head_or_the_file_name() {
    let title = |html: &str| page_title(html.as_bytes(), "2026-10-29-arms-delts_core");
    assert_eq!(
        title("<html><head><TITLE>\n Arms &amp; Delts &#43; Core &#x2014; Thu\n</TITLE></head>"),
        "Arms & Delts + Core — Thu"
    );
    assert_eq!(
        title("<title lang=\"en\">A&nbsp;&unknown; B</title>"),
        "A &unknown; B"
    );
    assert_eq!(
        title("<head></head><body><svg><title>Tooltip</title></svg></body>"),
        "Arms delts core",
        "an SVG's title is not the page's"
    );
    assert_eq!(title("<titlebar>x</titlebar>"), "Arms delts core");
    assert_eq!(title("<title>  </title>"), "Arms delts core");
    assert_eq!(
        title(&format!("<title>{}</title>", "x".repeat(500))).len(),
        120
    );
    assert_eq!(page_title(b"", "notes"), "Notes");
    assert_eq!(page_title(b"", "2026-10-29"), "2026 10 29");
    assert_eq!(page_title(b"", "-"), "-");
}

#[test]
fn blob_ids_name_pages_inside_the_folder_only() {
    assert_eq!(
        page_name("p0011223344556677.tcp handshake"),
        Some("tcp handshake")
    );
    assert_eq!(page_name("p0011223344556677.a.b"), Some("a.b"));
    for bad in [
        "p0011223344556677.",
        "p0011223344556677..hidden",
        "p0011223344556677.a/b",
        "p001122334455667.short",
        "pGG11223344556677.hex",
        "b0011223344556677.x",
        "avatar-x",
    ] {
        assert_eq!(page_name(bad), None, "{bad}");
    }
}

#[test]
fn pinned_pages_persist_follow_their_files_and_stop_at_ten() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app.with_pages(pages.clone());
    let chat = topic(&mut app).thread.unwrap();
    let first = write_page(
        &pages,
        "2026-10-29-arms",
        "<head><title>Arms &amp; Delts</title></head>",
    );
    hub.lock().pin_page(&chat, &first).unwrap();
    let pin = json!({"page": "2026-10-29-arms", "title": "Arms & Delts", "blob": first});
    assert_eq!(last_topic(&hub)["pins"], json!([pin]));
    // Pinning again changes nothing, and still answers with the topic.
    let seq = hub.lock().seq;
    hub.lock().pin_page(&chat, &first).unwrap();
    assert_eq!(hub.lock().seq, seq + 1);
    assert_eq!(last_topic(&hub)["pins"], json!([pin]));
    assert!(
        hub.lock()
            .pin_page(&chat, "p0011223344556677.missing")
            .is_err()
    );
    assert!(hub.lock().pin_page("t1", &first).is_err());

    // Pins persist with the chat as page names.
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(raw.contains("\"pins\":[\"2026-10-29-arms\"]"), "{raw}");
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    reopened.lock().pages = pages.clone();
    assert_eq!(
        reopened.lock().snapshot_json()["topics"][0]["pins"],
        json!([pin])
    );

    // A rewritten page gets a new blob, which fetches its current content;
    // any of its blob IDs still names the page.
    std::thread::sleep(Duration::from_millis(10));
    let second = write_page(&pages, "2026-10-29-arms", "<title>Arms, logged</title>");
    assert_ne!(first, second);
    let seq = hub.lock().seq;
    app.poll(None, &[], &[]).unwrap();
    assert_eq!(hub.lock().seq, seq + 1, "a rewrite is announced once");
    assert_eq!(
        last_topic(&hub)["pins"],
        json!([{"page": "2026-10-29-arms", "title": "Arms, logged", "blob": second}])
    );
    app.poll(None, &[], &[]).unwrap();
    assert_eq!(hub.lock().seq, seq + 1);
    assert_eq!(
        stored_page(&second, &pages).unwrap().bytes.as_slice(),
        b"<title>Arms, logged</title>"
    );
    assert!(stored_page(&first, &pages).is_none());
    hub.lock().pin_page(&chat, &first).unwrap();
    assert_eq!(last_topic(&hub)["pins"].as_array().unwrap().len(), 1);

    // At most ten; a page whose file is gone drops out and makes room.
    let blobs: Vec<String> = (1..=10)
        .map(|index| write_page(&pages, &format!("page-{index}"), "<title>x</title>"))
        .collect();
    for blob in &blobs[..9] {
        hub.lock().pin_page(&chat, blob).unwrap();
    }
    let full = hub.lock().pin_page(&chat, &blobs[9]).unwrap_err();
    assert!(full.to_string().contains("at most ten"), "{full}");
    fs::remove_file(pages.join("page-3.html")).unwrap();
    app.poll(None, &[], &[]).unwrap();
    let shown: Vec<Value> = last_topic(&hub)["pins"].as_array().unwrap().clone();
    assert_eq!(shown.len(), 9);
    assert!(shown.iter().all(|pin| pin["page"] != "page-3"));
    hub.lock().pin_page(&chat, &blobs[9]).unwrap();
    let shown = last_topic(&hub)["pins"].as_array().unwrap().clone();
    assert_eq!(shown.len(), 10);
    assert_eq!(shown[0]["page"], "2026-10-29-arms");
    assert_eq!(shown[9]["page"], "page-10");

    // Unpinning by name, and deleting the chat, drop pins.
    hub.lock().unpin_page(&chat, "2026-10-29-arms").unwrap();
    assert_eq!(last_topic(&hub)["pins"][0]["page"], "page-1");
    hub.lock().unpin_page(&chat, "not-pinned").unwrap();
    let destination = hub.lock().destination(Some(&chat)).unwrap();
    app.delete_topic(&destination).unwrap();
    let raw = fs::read_to_string(directory.path().join(TOPICS_FILE)).unwrap();
    assert!(!raw.contains("page-1"), "{raw}");
    assert!(hub.lock().pin_page(&chat, &blobs[0]).is_err());
}

#[test]
fn page_state_loads_saves_and_stays_beside_its_page() {
    let directory = tempfile::tempdir().unwrap();
    let pages = directory.path().join("pages");
    let blob = write_page(&pages, "tracker", "<title>Tracker</title>");
    assert_eq!(load_page_state(&pages, &blob).unwrap(), Value::Null);
    let data = json!({"sets": [{"exercise": "EZ curl", "kg": 32.5, "reps": 12}]});
    save_page_state(&pages, &blob, &data).unwrap();
    assert_eq!(load_page_state(&pages, &blob).unwrap(), data);
    let file = pages.join("tracker.state.json");
    assert_eq!(fs::read(&file).unwrap(), serde_json::to_vec(&data).unwrap());
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // Any blob ID of the page reaches the same state, also after a rewrite.
    write_page(&pages, "tracker", "<title>Tracker v2</title>");
    assert_eq!(load_page_state(&pages, &blob).unwrap(), data);
    // The agent may write it too, as an ordinary file.
    fs::write(&file, "{\"next\": \"35x10\"}").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        load_page_state(&pages, &blob).unwrap(),
        json!({"next": "35x10"})
    );
    fs::write(&file, "{not json").unwrap();
    assert!(load_page_state(&pages, &blob).is_err());

    let large = json!({"text": "x".repeat(MAX_PAGE_STATE)});
    let error = save_page_state(&pages, &blob, &large).unwrap_err();
    assert!(error.to_string().contains("256 KiB"), "{error}");
    fs::write(&file, serde_json::to_vec(&large).unwrap()).unwrap();
    assert!(load_page_state(&pages, &blob).is_err());

    // Only pages inside the folder have state.
    fs::write(directory.path().join("outside.html"), "<title>x</title>").unwrap();
    std::os::unix::fs::symlink(
        directory.path().join("outside.html"),
        pages.join("escape.html"),
    )
    .unwrap();
    for refused in [
        "p0011223344556677.escape",
        "p0011223344556677.missing",
        "p0011223344556677../outside",
        "not-a-page",
    ] {
        assert!(load_page_state(&pages, refused).is_err(), "{refused}");
        assert!(
            save_page_state(&pages, refused, &json!(1)).is_err(),
            "{refused}"
        );
    }
    assert!(!directory.path().join("outside.state.json").exists());
    assert!(!pages.join("escape.state.json").exists());
    // A state file that is a link is never followed.
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(directory.path().join("outside.html"), &file).unwrap();
    assert!(load_page_state(&pages, &blob).is_err());
    let leftovers: Vec<_> = fs::read_dir(&pages)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty());
}

#[test]
fn pages_send_text_with_their_title_and_file() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app.with_pages(pages.clone());
    let chat = topic(&mut app).thread.unwrap();
    let blob = write_page(&pages, "2026-10-29-arms", "<title>Arms + Core</title>");
    let input = |text: Option<&str>, page: &str| OwnerInput {
        page_marks: None,
        client_id: "from-page".into(),
        topic: Some(chat.clone()),
        text: text.map(str::to_owned),
        reply_to: None,
        attachments: Vec::new(),
        page: Some(page.into()),
        marks: Vec::new(),
    };
    let id = hub.submit(input(Some("EZ curl 32.5x12"), &blob)).unwrap();
    let state = hub.lock();
    let message = state.message_json(&Some(chat.clone()), &id).unwrap();
    assert_eq!(message["page"], "Arms + Core");
    assert_eq!(message["text"], "EZ curl 32.5x12");
    assert_eq!(message["from"], "owner");
    let path = fs::canonicalize(pages.join("2026-10-29-arms.html")).unwrap();
    assert_eq!(
        state.incoming.back().unwrap().text.as_deref(),
        Some(
            format!(
                "Sent from the Muxscope page \"Arms + Core\" ({}):\nEZ curl 32.5x12",
                path.display()
            )
            .as_str()
        )
    );
    drop(state);
    assert!(hub.submit(input(None, &blob)).is_err());
    assert!(
        hub.submit(input(Some("x"), "p0011223344556677.missing"))
            .is_err()
    );
    assert!(hub.submit(input(Some("x"), "b123")).is_err());
    // An ordinary message has no page.
    let plain = hub
        .submit(OwnerInput {
            page_marks: None,
            page: None,
            ..input(Some("plain"), &blob)
        })
        .unwrap();
    assert!(
        hub.lock()
            .message_json(&Some(chat), &plain)
            .unwrap()
            .get("page")
            .is_none()
    );
}

#[test]
fn a_page_prompt_in_history_is_the_message_the_page_sent() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app.with_pages(pages.clone());
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    let blob = write_page(&pages, "tracker", "<title>Tracker</title>");
    hub.submit(OwnerInput {
        page_marks: None,
        client_id: "page".into(),
        topic: Some(chat.clone()),
        text: Some("Squat 100x5".into()),
        reply_to: None,
        attachments: Vec::new(),
        page: Some(blob),
        marks: Vec::new(),
    })
    .unwrap();
    let prompt = hub.lock().incoming.back().unwrap().text.clone().unwrap();
    let entry = crate::HistoryEntry {
        owner: true,
        text: prompt,
        ts_ms: 1_700_000_000_000,
        key: 3,
        response: false,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    app.show_history(&destination, std::slice::from_ref(&entry))
        .unwrap();
    let shown = |hub: &Hub| -> Vec<Value> {
        hub.lock().messages[&Some(chat.clone())]
            .iter()
            .map(|message| serde_json::to_value(message).unwrap())
            .collect()
    };
    assert_eq!(shown(&hub).len(), 1, "the chat already shows it");
    // A device that never saw it gets the history copy with its page.
    let (_other, fresh, mut app) = self::hub();
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    app.show_history(&destination, &[entry]).unwrap();
    let messages: Vec<Value> = fresh.lock().messages[&Some(chat)]
        .iter()
        .map(|message| serde_json::to_value(message).unwrap())
        .collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        (
            &messages[0]["text"],
            &messages[0]["page"],
            &messages[0]["from"]
        ),
        (&json!("Squat 100x5"), &json!("Tracker"), &json!("owner"))
    );
}

#[test]
fn web_links_with_exactly_the_endpoint_base_attach_pages_from_the_folder() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app
        .with_pages(pages.clone())
        .with_public_url("wss://host.ts.net:8743/v1");
    let destination = topic(&mut app);
    write_page(&pages, "tcp handshake", "<title>TCP</title>");
    write_page(&pages, "arms", "<title>Arms</title>");
    write_page(&pages, "legs", "<title>Legs</title>");
    fs::write(
        directory.path().join("outside.html"),
        "<title>secret</title>",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        directory.path().join("outside.html"),
        pages.join("escape.html"),
    )
    .unwrap();
    let reply = "See [TCP](https://host.ts.net:8743/?page=tcp%20handshake), \
        then https://host.ts.net:8743/?page=arms. Not \
        [elsewhere](https://other.ts.net:8743/?page=legs), \
        [plain http](http://host.ts.net:8743/?page=legs), \
        [up](https://host.ts.net:8743/?page=..%2Foutside), \
        [link](https://host.ts.net:8743/?page=escape), or \
        [missing](https://host.ts.net:8743/?page=gone).";
    let rendered = app.render(reply, Format::Markdown).unwrap();
    let linked: Vec<String> = serde_json::from_value(rendered[0].payload["pages"].clone()).unwrap();
    let canonical = |name: &str| {
        fs::canonicalize(pages.join(format!("{name}.html")))
            .unwrap()
            .display()
            .to_string()
    };
    assert_eq!(linked, [canonical("tcp handshake"), canonical("arms")]);
    app.send(&destination, &rendered[0]).unwrap();
    let message =
        serde_json::to_value(hub.lock().messages.values().flatten().last().unwrap()).unwrap();
    let names: Vec<&str> = message["blobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|blob| blob["file_name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["tcp handshake", "arms"]);
    // `file://` links keep working beside them.
    let file = format!(
        "[Legs](file://{}) and [Arms](https://host.ts.net:8743/?page=arms)",
        pages.join("legs.html").display()
    );
    let linked: Vec<String> = serde_json::from_value(
        app.render(&file, Format::Markdown).unwrap()[0].payload["pages"].clone(),
    )
    .unwrap();
    assert_eq!(linked, [canonical("legs"), canonical("arms")]);
    // Without a public URL a web link is only a link.
    let (_other, _hub, plain) = self::hub();
    let plain = plain.with_pages(pages.clone());
    assert!(
        plain.render(reply, Format::Markdown).unwrap()[0]
            .payload
            .get("pages")
            .is_none()
    );
}

#[test]
fn open_finds_a_page_with_the_chat_it_was_last_delivered_or_pinned_in() {
    let (directory, hub, app) = hub();
    let pages = directory.path().join("pages");
    let mut app = app.with_pages(pages.clone());
    let first = topic(&mut app);
    let second = app.create("✓ Master", None).unwrap();
    let blob = write_page(&pages, "tracker", "<title>Tracker</title>");
    let open = |hub: &Hub| hub.lock().open_page("tracker").unwrap();
    assert_eq!(
        open(&hub),
        json!({"blob": blob, "title": "Tracker", "topic": null}),
        "never delivered"
    );
    let reply = format!("[Tracker](file://{})", pages.join("tracker.html").display());
    let rendered = app.render(&reply, Format::Markdown).unwrap();
    app.send(&first, &rendered[0]).unwrap();
    assert_eq!(open(&hub)["topic"], json!(first.thread));
    hub.lock()
        .pin_page(second.thread.as_deref().unwrap(), &blob)
        .unwrap();
    assert_eq!(open(&hub)["topic"], json!(second.thread));
    // Kept across restarts.
    let reopened = Hub::open(directory.path().to_path_buf()).unwrap();
    reopened.lock().pages = pages.clone();
    assert_eq!(
        reopened.lock().open_page("tracker").unwrap()["topic"],
        json!(second.thread)
    );
    // A reply in the root chat, and a deleted chat, leave no chat.
    let root = hub.lock().destination(None).unwrap();
    app.send(&root, &rendered[0]).unwrap();
    assert_eq!(open(&hub)["topic"], Value::Null);
    hub.lock()
        .pin_page(first.thread.as_deref().unwrap(), &blob)
        .unwrap();
    app.delete_topic(&first).unwrap();
    assert_eq!(open(&hub)["topic"], Value::Null);
    // The page's current content, by name.
    let rewritten = write_page(&pages, "tracker", "<title>Tracker v2</title>");
    assert_eq!(open(&hub)["blob"], rewritten);
    assert_eq!(open(&hub)["title"], "Tracker v2");
    for refused in ["missing", "../tracker", ".hidden", ""] {
        assert!(hub.lock().open_page(refused).is_err(), "{refused}");
    }
    // Only the newest pages are remembered.
    {
        let mut state = hub.lock();
        for index in 0..MAX_PAGE_CHATS {
            state.page_seen(&format!("page-{index}"), None);
        }
        state.save().unwrap();
        assert_eq!(state.persisted.page_chats.len(), MAX_PAGE_CHATS);
        assert!(
            state
                .persisted
                .page_chats
                .iter()
                .all(|chat| chat.page != "tracker")
        );
    }
    Hub::open(directory.path().to_path_buf()).unwrap();
}

#[test]
fn timers_show_once_and_are_found_by_their_alert() {
    let (_directory, hub, mut app) = hub();
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let destination = topic(&mut app);
    let chat = destination.thread.clone();
    app.timer_started(
        Some(&destination),
        41,
        "Rest over",
        1_800_000_090_000,
        wire::AlertSound::Bell,
    )
    .unwrap();
    assert!(
        app.timer_started(
            Some(&destination),
            41,
            "Again",
            1_800_000_090_000,
            wire::AlertSound::Bell
        )
        .is_err(),
        "one message per timer"
    );
    let (topic, message, state) = hub.lock().timer(41).unwrap();
    assert_eq!((topic, state), (chat.clone(), wire::TimerState::Running));
    let snapshot = hub.lock().snapshot_json();
    let shown = snapshot["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|shown| shown["id"] == message.as_str())
        .unwrap()
        .clone();
    assert_eq!(
        shown["timer"],
        json!({"id": "41", "ends_ms": 1_800_000_090_000_i64, "state": "running"})
    );
    assert!(receiver.try_recv().is_err());
    // Quiet, but news as it starts, as the apps count it.
    assert_eq!(hub.lock().unread(), 1);
    // A deleted chat's timer starts in the root chat; unknown ones stop as nothing.
    app.timer_cancelled(None, 99).unwrap();
    app.delete_topic(&destination).unwrap();
    app.timer_started(
        Some(&destination),
        42,
        "Pomodoro",
        1_800_001_500_000,
        wire::AlertSound::Chime,
    )
    .unwrap();
    assert_eq!(hub.lock().timer(42).unwrap().0, None);
    app.timer_cancelled(Some(&destination), 42).unwrap();
    assert_eq!(hub.lock().timer(42).unwrap().2, wire::TimerState::Cancelled);
    assert!(
        receiver.try_recv().is_err(),
        "a cancelled timer never sounds"
    );
    assert_eq!(hub.lock().unread(), 0);
}

#[test]
fn a_chats_team_place_shows_on_its_topic_and_changes_reemit_it() {
    let (_directory, hub, mut app) = hub();
    let manager = topic(&mut app).thread.unwrap();
    let group = hub.lock().topic(&manager).unwrap().group.clone();
    let member = app
        .create("▶ muxscope / member", group.as_deref())
        .unwrap()
        .thread
        .unwrap();
    let mut state = hub.lock();
    let (epoch, seq) = (state.epoch.clone(), state.seq);
    state.set_teams(HashMap::from([
        (
            manager.clone(),
            Placement {
                manager: true,
                managers: Vec::new(),
            },
        ),
        (
            member.clone(),
            Placement {
                manager: false,
                managers: vec![manager.clone(), "t-missing".into()],
            },
        ),
        // A chat this hub does not have is never named as a manager.
        (
            "t-elsewhere".into(),
            Placement {
                manager: false,
                managers: vec!["t-missing".into()],
            },
        ),
    ]));
    let shown: Vec<Value> = state
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap()["topic"].clone())
        .collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    let by_id = |id: &str| {
        shown
            .iter()
            .find(|topic| topic["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(by_id(&manager)["manager"], true);
    assert!(by_id(&manager).get("managers").is_none());
    assert_eq!(by_id(&member)["manager"], false);
    assert_eq!(by_id(&member)["managers"], json!([manager]));
    let snapshot = state.snapshot_json();
    assert!(
        snapshot["topics"].as_array().unwrap().iter().any(|topic| {
            topic["id"] == member.as_str() && topic["managers"] == json!([manager])
        })
    );
    // The same places again tell no one; a release re-emits only the member.
    let seq = state.seq;
    let teams = state.teams.clone();
    state.set_teams(teams);
    assert_eq!(state.seq, seq);
    state.set_teams(HashMap::from([(
        manager.clone(),
        Placement {
            manager: true,
            managers: Vec::new(),
        },
    )]));
    let released: Vec<Value> = state
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap()["topic"].clone())
        .collect();
    assert_eq!(released.len(), 1);
    assert_eq!(released[0]["id"], member.as_str());
    assert!(released[0].get("managers").is_none());
}

#[test]
fn a_message_shows_until_the_hub_restarts() {
    let (directory, _hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Pick one","format":"markdown"})),
        )
        .unwrap();
    assert_eq!(app.shows_message(&destination, &id), Some(true));
    assert_eq!(app.shows_message(&destination, "1"), Some(false));
    // Chats keep their messages in memory: a restarted hub holds none of them.
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let app = App::with_hub(reopened, Arc::new(AtomicBool::new(false)));
    assert_eq!(app.shows_message(&destination, &id), Some(false));
}

#[test]
fn a_chat_is_muted_as_its_router_reports_and_devices_hear_each_change() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let muted_events = |state: &State, from: u64| -> Vec<bool> {
        state
            .events_after(&state.epoch, from)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap())
            .filter(|event| event["type"] == "topic")
            .map(|event| event["topic"]["muted"].as_bool().unwrap())
            .collect()
    };
    let report = |muted| {
        vec![crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: "conversation-a".to_owned(),
            muted,
            ..Default::default()
        }]
    };
    let start = state.seq;
    state.set_chats(report(false));
    assert!(muted_events(&state, start).is_empty(), "nothing changed");
    state.set_chats(report(true));
    state.set_chats(report(true));
    assert_eq!(muted_events(&state, start), [true]);
    assert!(state.wire_topic(state.topic(&chat).unwrap()).muted);
    state.set_chats(report(false));
    assert_eq!(muted_events(&state, start), [true, false]);
    // A chat the router no longer reports is not muted.
    state.set_chats(report(true));
    state.set_chats(Vec::new());
    assert_eq!(muted_events(&state, start), [true, false, true, false]);
}

#[test]
fn a_machine_agents_chat_shows_its_machine_and_devices_hear_its_state_change() {
    let (_directory, hub, mut app) = hub();
    let chat = topic(&mut app).thread.unwrap();
    let mut state = hub.lock();
    let machines = |state: &State, from: u64| -> Vec<Value> {
        state
            .events_after(&state.epoch, from)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap())
            .filter(|event| event["type"] == "topic")
            .map(|event| event["topic"]["machine"].clone())
            .collect()
    };
    let report = |machine: Option<wire::MachineState>| {
        vec![crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: "muxscope:machine:v1/9:groceries/4:abcd".to_owned(),
            machine: machine.map(|state| wire::AgentMachine {
                name: "groceries".into(),
                state,
            }),
            ..Default::default()
        }]
    };
    let start = state.seq;
    state.set_chats(report(Some(wire::MachineState::Running)));
    state.set_chats(report(Some(wire::MachineState::Running)));
    state.set_chats(report(Some(wire::MachineState::Unreachable)));
    assert_eq!(
        machines(&state, start),
        [
            json!({"name": "groceries", "state": "running"}),
            json!({"name": "groceries", "state": "unreachable"}),
        ]
    );
    state.set_chats(report(None));
    assert_eq!(machines(&state, start).last(), Some(&Value::Null));
    assert_eq!(state.wire_topic(state.topic(&chat).unwrap()).machine, None);
}

/// Applies an event to a client's copy of one message, as the kits do.
fn applied(copy: &mut Value, event: &Value) -> bool {
    match event["type"].as_str() {
        Some("message" | "edit") => *copy = event["message"].clone(),
        Some("progress") => {
            if copy["rev"].as_u64().unwrap_or(0) != event["base"].as_u64().unwrap() {
                return false;
            }
            let from = event["from"].as_u64().unwrap() as usize;
            for key in ["responses", "same"] {
                let mut list = copy[key].as_array().cloned().unwrap_or_default();
                list.truncate(from);
                list.extend(event[key].as_array().unwrap().iter().cloned());
                copy[key] = json!(list);
            }
            for key in ["thinking", "links", "refs"] {
                copy[key] = event.get(key).cloned().unwrap_or(json!([]));
            }
            if event["plan_unchanged"] != true {
                for key in ["plan", "footer"] {
                    copy[key] = event.get(key).cloned().unwrap_or(Value::Null);
                }
            }
            copy["rev"] = event["rev"].clone();
            copy["edited"] = event["edited"].clone();
        }
        _ => {}
    }
    true
}

/// A message as compared: absent lists are empty, absent options null.
fn normalized(message: &Value) -> Value {
    let mut message = message.clone();
    for key in ["responses", "same", "thinking", "links", "refs"] {
        if message.get(key).is_none_or(Value::is_null) {
            message[key] = json!([]);
        }
    }
    for key in ["plan", "footer", "rev"] {
        if message.get(key).is_none() {
            message[key] = Value::Null;
        }
    }
    message
}

#[test]
fn a_running_turn_reaches_devices_as_deltas_that_rebuild_it() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let progress = |text: &str| rendered(json!({"text": text, "format": "progress"}));
    let id = app
        .send_tracked(&destination, &progress("\u{2029}Looking"))
        .unwrap();
    let (epoch, start) = {
        let state = hub.lock();
        (state.epoch.clone(), state.seq)
    };
    let mut copy = hub.lock().message_json(&topic, &id).unwrap();
    let plan = json!({"title": "Fix it", "done": 1, "total": 2, "phases": [{"name": "Work", "items": [
        {"text": "Find it", "status": "done"}, {"text": "Fix it", "status": "active"}]}]});
    let edits = [
        // Appended, the newest replaced, a plan, then the plan unchanged.
        progress("\u{2029}Looking\u{2029}Found it"),
        progress("\u{2029}Looking\u{2029}Found it in app.rs"),
        rendered(
            json!({"text": "\u{2029}Looking\u{2029}Found it in app.rs\u{2029}Fixing",
            "format": "progress", "plan": plan}),
        ),
        rendered(
            json!({"text": "\u{2029}Looking\u{2029}Found it in app.rs\u{2029}Fixing\u{2029}Testing",
            "format": "progress", "plan": plan}),
        ),
    ];
    for edit in &edits {
        app.edit(&destination, &id, edit).unwrap();
    }
    let events: Vec<Value> = hub
        .lock()
        .events_after(&epoch, start)
        .unwrap()
        .iter()
        .map(|text| serde_json::from_str(text).unwrap())
        .collect();
    assert_eq!(events.len(), edits.len());
    for event in &events {
        assert_eq!(event["type"], "progress", "{event}");
        assert!(applied(&mut copy, event), "{event}");
    }
    assert_eq!(
        [
            events[0]["from"].clone(),
            events[1]["from"].clone(),
            events[3]["from"].clone()
        ],
        [json!(1), json!(1), json!(3)]
    );
    assert_eq!(events[2]["plan"], plan);
    assert_eq!(events[3]["plan_unchanged"], true);
    assert!(events[3].get("plan").is_none());
    // Only the new response travels.
    assert_eq!(events[3]["responses"], json!(["Testing"]));
    let held = hub.lock().message_json(&topic, &id).unwrap();
    assert_eq!(normalized(&copy), normalized(&held));
    let revs: Vec<u64> = events
        .iter()
        .map(|event| event["rev"].as_u64().unwrap())
        .collect();
    assert!(revs.windows(2).all(|pair| pair[0] < pair[1]), "{revs:?}");

    // A batch of several carries the message whole, as it is now.
    let state = hub.lock();
    let missed = state.events_after(&epoch, start).unwrap();
    let copies = state.copies(&missed, true);
    let batched = batch(&missed, state.seq, &copies);
    let events = batched["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["type"], "edit");
    assert_eq!(normalized(&events[0]["message"]), normalized(&held));
    // get_message answers with the same copy; a message it lacks, without one.
    let answer = state.message_copy(topic.clone(), &id);
    assert_eq!(answer["type"], "message_copy");
    assert_eq!(normalized(&answer["message"]), normalized(&held));
    assert!(
        state
            .message_copy(topic.clone(), "1")
            .get("message")
            .is_none()
    );
    let seq = state.seq;
    drop(state);

    // Losing a kept response, or the final reply, comes whole.
    app.edit(
        &destination,
        &id,
        &progress("\u{2029}Looked\u{2029}Found it"),
    )
    .unwrap();
    app.edit(
        &destination,
        &id,
        &rendered(json!({"text": "Done", "format": "markdown"})),
    )
    .unwrap();
    let state = hub.lock();
    let tail: Vec<Value> = state
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|text| serde_json::from_str(text).unwrap())
        .collect();
    assert_eq!(
        tail.iter()
            .map(|event| event["type"].clone())
            .collect::<Vec<_>>(),
        [json!("edit"), json!("edit")]
    );
    assert!(tail[1]["message"]["rev"].as_u64() > tail[0]["message"]["rev"].as_u64());
}

#[test]
fn a_live_batch_keeps_one_delta_per_message_and_copies_several() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let progress = |text: &str| rendered(json!({"text": text, "format": "progress"}));
    let first = app
        .send_tracked(&destination, &progress("\u{2029}One"))
        .unwrap();
    let second = app
        .send_tracked(&destination, &progress("\u{2029}Two"))
        .unwrap();
    let (epoch, start) = {
        let state = hub.lock();
        (state.epoch.clone(), state.seq)
    };
    app.edit(&destination, &first, &progress("\u{2029}One\u{2029}more"))
        .unwrap();
    app.edit(&destination, &second, &progress("\u{2029}Two\u{2029}more"))
        .unwrap();
    let types = |batched: &Value| -> Vec<Value> {
        batched["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["type"].clone())
            .collect()
    };
    let state = hub.lock();
    let events = state.events_after(&epoch, start).unwrap();
    let live = batch(&events, state.seq, &state.copies(&events, false));
    assert_eq!(types(&live), [json!("progress"), json!("progress")]);
    // After a welcome, every changed message comes whole.
    let missed = batch(&events, state.seq, &state.copies(&events, true));
    assert_eq!(types(&missed), [json!("edit"), json!("edit")]);
    drop(state);
    app.edit(
        &destination,
        &first,
        &progress("\u{2029}One\u{2029}more\u{2029}again"),
    )
    .unwrap();
    let state = hub.lock();
    let events = state.events_after(&epoch, start).unwrap();
    let live = batch(&events, state.seq, &state.copies(&events, false));
    assert_eq!(types(&live), [json!("edit"), json!("progress")]);
}

#[test]
fn reply_media_is_kept_and_its_history_copy_matches_the_live_messages() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let video = files.path().join("intro.mp4");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4"),
        &video,
    )
    .unwrap();
    let plot = files.path().join("plot.png");
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 3, 2);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[7; 6]).unwrap();
    }
    fs::write(&plot, &png).unwrap();
    let text = format!(
        "New intro ![plot]({}) [intro]({})",
        plot.display(),
        video.display()
    );
    let anchor = muxscope_protocol::reference::reply_anchor(&text);
    for part in app.render_final(&text, &anchor).unwrap() {
        app.send(&destination, &part).unwrap();
    }
    app.send_image(
        &destination,
        &muxscope_media::Image::read(&plot).unwrap(),
        None,
    )
    .unwrap();
    let pinned = app
        .pin_media(
            &destination,
            &anchor,
            muxscope_media::video::Linked::Video,
            &video,
        )
        .unwrap();
    assert!(crate::media_store::is_pinned(&pinned.id));
    assert_eq!(
        (pinned.mime.as_str(), pinned.width, pinned.height),
        ("video/mp4", Some(160), Some(90))
    );
    assert!(
        pinned
            .duration_ms
            .is_some_and(|ms| (900..=1100).contains(&ms))
    );
    app.send_media(
        &destination,
        &anchor,
        &crate::Attached {
            blob: pinned.clone(),
            label: String::new(),
            notify: true,
        },
    )
    .unwrap();
    let live: Vec<wire::Message> = hub.lock().messages.values().flatten().cloned().collect();
    let [_reply, image, shown] = live.as_slice() else {
        panic!("{live:?}")
    };
    assert_eq!((image.kind, shown.kind), (Kind::Image, Kind::Video));
    assert_eq!(shown.blobs, std::slice::from_ref(&pinned));
    assert_eq!(image.same, [wire::media_key(&anchor, &image.blobs[0].id)]);
    assert_eq!(shown.same, [wire::media_key(&anchor, &pinned.id)]);

    // The agent rewrites its file: the same reply delivered again, and its
    // history copy, show the copy first kept.
    fs::write(&video, b"rewritten").unwrap();
    assert_eq!(
        app.pin_media(
            &destination,
            &anchor,
            muxscope_media::video::Linked::Video,
            &video
        )
        .unwrap(),
        pinned
    );
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let mut app = App::with_hub(reopened.clone(), Arc::new(AtomicBool::new(false)));
    let entry = crate::HistoryEntry {
        owner: false,
        text: text.clone(),
        ts_ms: 1_700_000_000_000,
        key: 9,
        response: false,
        thinking: false,
        anchor: Some(anchor.clone()),
        origin: None,
        files: vec![plot.clone(), video.clone()],
    };
    app.show_history(&destination, std::slice::from_ref(&entry))
        .unwrap();
    let history: Vec<wire::Message> = reopened
        .lock()
        .messages
        .values()
        .flatten()
        .cloned()
        .collect();
    let [copy] = history.as_slice() else {
        panic!("{history:?}")
    };
    assert_eq!(
        copy.blobs.iter().map(|blob| &blob.id).collect::<Vec<_>>(),
        [&image.blobs[0].id, &pinned.id]
    );
    // Every live message shares a key with the copy, so a client holding
    // them drops it; the copy's blobs are exactly theirs.
    for message in &live {
        assert!(
            message.same.iter().any(|key| copy.same.contains(key)),
            "{message:?}"
        );
    }
    // Images are fetched from the store, across the restart.
    assert_eq!(&*app.blob(&image.blobs[0].id).unwrap(), &png);

    // A reply never delivered live is kept from its file as it is now.
    let other = files.path().join("again.mp4");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny-rotated.mov"),
        &other,
    )
    .unwrap();
    let fresh = crate::HistoryEntry {
        text: format!("Again [clip]({})", other.display()),
        key: 10,
        ts_ms: 1_700_000_000_500,
        anchor: Some(muxscope_protocol::reference::reply_anchor("Again")),
        files: vec![other.clone()],
        ..entry
    };
    app.show_history(&destination, &[fresh]).unwrap();
    let state = reopened.lock();
    let added = state.messages.values().flatten().last().unwrap();
    assert_eq!(added.blobs.len(), 1);
    assert_eq!(
        (
            added.blobs[0].mime.as_str(),
            added.blobs[0].width,
            added.blobs[0].height
        ),
        ("video/quicktime", Some(90), Some(160))
    );
}

#[test]
fn marks_name_media_of_the_message_they_reply_to() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic_id = hub.lock().snapshot_json()["topics"][0]["id"]
        .as_str()
        .map(str::to_owned);
    let png = |shade: u8| {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(png::ColorType::Grayscale);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[shade; 4]).unwrap();
        }
        bytes
    };
    for shade in [1, 2] {
        app.send_image(
            &destination,
            &muxscope_media::Image::from_bytes(png(shade)).unwrap(),
            None,
        )
        .unwrap();
    }
    let sent: Vec<wire::Message> = hub.lock().messages.values().flatten().cloned().collect();
    let mark = |blob: &str| wire::Mark {
        number: 1,
        blob: blob.into(),
        note: "here".into(),
        at_ms: None,
        start_ms: None,
        end_ms: None,
        rect: Some(wire::MarkRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }),
        track: None,
        cue: None,
        cue_edit: None,
        suggest: None,
        stroke: None,
    };
    let send = |reply_to: &str, blob: &str| {
        hub.submit(OwnerInput {
            page_marks: None,
            client_id: "c".into(),
            topic: topic_id.clone(),
            text: None,
            reply_to: Some(reply_to.into()),
            page: None,
            attachments: vec![Attachment {
                kind: AttachmentKind::Photo,
                mime: "image/png".into(),
                bytes: png(3),
                file_name: None,
                duration: None,
                marks: vec![1],
                video: None,
            }],
            marks: vec![mark(blob)],
        })
    };
    let (first, second) = (&sent[0], &sent[1]);
    let error = send(&first.id, &second.blobs[0].id).unwrap_err();
    assert!(error.to_string().contains("they reply to"), "{error}");
    // After a restart the reply may be gone; what the chat showed still counts.
    assert!(send("1700000000000999", &second.blobs[0].id).is_ok());
    assert!(send(&format!("{}~0", first.id), &first.blobs[0].id).is_err());
    let id = send(&first.id, &first.blobs[0].id).unwrap();
    let state = hub.lock();
    let message = state.message(&topic_id, &id).unwrap();
    assert_eq!(message.marked, first.blobs);
    assert!(message.blobs.is_empty() && message.kind == Kind::Text);
    let update = state.incoming.back().unwrap();
    assert!(
        update
            .marks
            .as_ref()
            .unwrap()
            .block()
            .starts_with("Muxscope marks: ")
    );
    assert!(update.photo.is_some() && update.reply_photo.is_none());
}

#[test]
fn an_image_the_store_cannot_keep_is_said_not_failed() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let index = directory.path().join("media/index.json");
    fs::remove_file(&index).unwrap();
    fs::create_dir(&index).unwrap();
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[5; 4]).unwrap();
    }
    // A failure before anything shows is known: the reply goes on.
    app.send_image(
        &destination,
        &muxscope_media::Image::from_bytes(bytes).unwrap(),
        None,
    )
    .unwrap();
    let state = hub.lock();
    let shown: Vec<_> = state.messages.values().flatten().collect();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].kind, Kind::Text);
    assert_eq!(
        shown[0].text,
        "Image from the reply was not attached: Muxscope could not keep a copy."
    );
}

#[test]
fn history_copies_files_within_a_budget_per_tick_and_skips_refused_ones() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let fixture =
        fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4"))
            .unwrap();
    // A "video" that is not one, the size of a real one.
    let bad = files.path().join("bad.mp4");
    fs::write(&bad, vec![7u8; fixture.len()]).unwrap();
    let mut paths = vec![bad.clone()];
    for shade in 0..5u8 {
        let path = files.path().join(format!("plot-{shade}.png"));
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(png::ColorType::Grayscale);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[shade; 4]).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        paths.push(path);
    }
    let entries: Vec<crate::HistoryEntry> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let text = format!("Reply {index} [file]({})", path.display());
            crate::HistoryEntry {
                owner: false,
                anchor: Some(muxscope_protocol::reference::reply_anchor(&text)),
                text,
                ts_ms: 1_700_000_000_000 + index as i64,
                key: index as u64,
                response: false,
                thinking: false,
                origin: None,
                files: vec![path.clone()],
            }
        })
        .collect();
    crate::Transport::new_tick(&mut app);
    let error = app.show_history(&destination, &entries).unwrap_err();
    assert!(
        error.downcast_ref::<crate::HistoryDeferred>().is_some(),
        "{error}"
    );
    assert!(
        hub.lock().messages.values().flatten().next().is_none(),
        "nothing shows yet"
    );

    // The refused file becomes a real video, unchanged in size and time:
    // it is not copied again.
    let modified = fs::metadata(&bad).unwrap().modified().unwrap();
    fs::write(&bad, &fixture).unwrap();
    fs::File::options()
        .write(true)
        .open(&bad)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    crate::Transport::new_tick(&mut app);
    app.show_history(&destination, &entries).unwrap();
    let state = hub.lock();
    let shown: Vec<&wire::Message> = state.messages.values().flatten().collect();
    assert_eq!(shown.len(), 6);
    assert!(shown[0].blobs.is_empty(), "a refused file was copied again");
    assert!(shown[1..].iter().all(|message| message.blobs.len() == 1));
}

#[test]
fn a_reply_decides_its_videos_once() {
    let (directory, _hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media");
    let first = files.path().join("intro.mp4");
    let second = files.path().join("again.mov");
    let broken = files.path().join("broken.mp4");
    fs::copy(fixtures.join("tiny.mp4"), &first).unwrap();
    fs::copy(fixtures.join("tiny-rotated.mov"), &second).unwrap();
    fs::write(&broken, b"not a video").unwrap();
    let anchor = "0123456789abcdef";
    let kept = app
        .pin_media(
            &destination,
            anchor,
            muxscope_media::video::Linked::Video,
            &first,
        )
        .unwrap();
    // Together they pass what one reply may keep.
    assert_eq!(
        app.pin_media(
            &destination,
            anchor,
            muxscope_media::video::Linked::Video,
            &second
        )
        .unwrap_err(),
        muxscope_media::video::Refusal::ReplyTooLarge
    );
    assert_eq!(
        app.pin_media(
            &destination,
            anchor,
            muxscope_media::video::Linked::Video,
            &broken
        )
        .unwrap_err(),
        muxscope_media::video::Refusal::Unsupported
    );
    // Between attempts, after a restart: the kept one is removed, the broken
    // one fixed. The reply still renders as it first did.
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    reopened.media().remove(&kept.id);
    fs::copy(fixtures.join("tiny.mp4"), &broken).unwrap();
    let mut app = App::with_hub(reopened, Arc::new(AtomicBool::new(false)));
    let again = app
        .pin_media(
            &destination,
            anchor,
            muxscope_media::video::Linked::Video,
            &first,
        )
        .unwrap();
    assert_eq!((again.id.as_str(), again.size), (kept.id.as_str(), 0));
    assert_eq!(
        app.pin_media(
            &destination,
            anchor,
            muxscope_media::video::Linked::Video,
            &broken
        )
        .unwrap_err(),
        muxscope_media::video::Refusal::Unsupported
    );
    assert_eq!(
        app.pin_media(
            &destination,
            anchor,
            muxscope_media::video::Linked::Video,
            &second
        )
        .unwrap_err(),
        muxscope_media::video::Refusal::ReplyTooLarge
    );
}

#[test]
fn spoken_text_comes_back_from_history_exactly() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    const VIDEO: &str = "m-3f2a9c0d4b1e8f7a6c5d4e3f2a1b0c9d";
    let mark = wire::Mark {
        number: 1,
        blob: VIDEO.into(),
        note: String::new(),
        at_ms: Some(1),
        start_ms: None,
        end_ms: None,
        rect: None,
        track: None,
        cue: None,
        cue_edit: None,
        suggest: None,
        stroke: None,
    };
    let item = crate::marks::Item {
        id: VIDEO.into(),
        media: crate::marks::Media {
            kind: crate::marks::MediaKind::Video,
            width: 2,
            height: 2,
            duration_ms: Some(10),
        },
        name: "a.mp4".into(),
        sent_from: "/owned/a.mp4".into(),
        pinned: format!("kept by Muxscope, not readable in your machine ({VIDEO})"),
        tracks: Vec::new(),
    };
    let block = crate::marks::render(
        std::slice::from_ref(&mark),
        &[item],
        &[],
        &crate::marks::Voice {
            message: true,
            notes: Default::default(),
        },
    );
    // What a transcript may hold that typed text would be read differently for.
    let said = [
        "first\n\n\n\nsecond",
        "earlier\n\nCurrent message:\nnow",
        "Sent from the Muxscope page \"Plan\" (/p/plan.html):\nhi",
        "say \"Muxscope marks: \" and\n\nMuxscope marks: the owner marked nothing",
        "line  \n  indented",
    ];
    let entries: Vec<crate::HistoryEntry> = said
        .iter()
        .enumerate()
        .map(|(index, said)| crate::HistoryEntry {
            owner: true,
            anchor: None,
            text: format!("{said}\n\n{block}"),
            ts_ms: 1_700_000_000_000 + index as i64,
            key: index as u64,
            response: false,
            thinking: false,
            origin: None,
            files: Vec::new(),
        })
        .collect();
    app.show_history(&destination, &entries).unwrap();
    let state = hub.lock();
    let copies: Vec<&wire::Message> = state.messages.values().flatten().collect();
    assert_eq!(copies.len(), said.len());
    for (copy, said) in copies.iter().zip(said) {
        assert_eq!(copy.text, "");
        assert_eq!(copy.spoken[0].mark, None);
        assert_eq!(copy.spoken[0].transcript.as_deref(), Some(said));
        assert_eq!(copy.marks.len(), 1, "{said}");
    }
}

#[test]
fn reply_audio_is_kept_named_labelled_and_sounds_once() {
    use muxscope_media::video::{Linked, Refusal};
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let files = tempfile::tempdir().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media");
    let copy = |from: &str, to: &str| {
        let path = files.path().join(to);
        fs::copy(fixtures.join(from), &path).unwrap();
        path
    };
    let wav = copy("tiny.wav", "whoosh-1.wav");
    let mp3 = copy("tiny.mp3", "whoosh-2.mp3");
    let alac = copy("tiny-alac.m4a", "whoosh-3.m4a");
    // An MP4 link without a video track is audio.
    let aac = copy("tiny.m4a", "whoosh-4.mp4");
    let anchor = muxscope_protocol::reference::reply_anchor("samples");
    let soft = app
        .pin_media(&destination, &anchor, Linked::Audio, &wav)
        .unwrap();
    assert!(crate::media_store::is_pinned(&soft.id));
    assert_eq!(
        (
            soft.mime.as_str(),
            soft.width,
            soft.height,
            soft.duration,
            soft.duration_ms,
            soft.file_name.as_deref()
        ),
        (
            "audio/wav",
            None,
            None,
            None,
            Some(250),
            Some("whoosh-1.wav")
        )
    );
    let named = app
        .pin_media(&destination, &anchor, Linked::Audio, &mp3)
        .unwrap();
    assert_eq!(named.mime, "audio/mpeg");
    assert_eq!(
        app.pin_media(&destination, &anchor, Linked::Audio, &alac),
        Err(Refusal::UnsupportedAudio)
    );
    assert_eq!(
        app.pin_media(&destination, &anchor, Linked::Video, &aac)
            .unwrap()
            .mime,
        "audio/mp4"
    );
    let send = |app: &mut App, blob: &wire::BlobRef, label: &str, notify: bool| {
        app.send_media(
            &destination,
            &anchor,
            &crate::Attached {
                blob: blob.clone(),
                label: label.into(),
                notify,
            },
        )
        .unwrap();
    };
    send(&mut app, &soft, "soft", true);
    send(&mut app, &named, "whoosh-2.mp3", false);
    let live: Vec<wire::Message> = hub.lock().messages.values().flatten().cloned().collect();
    let [first, second] = live.as_slice() else {
        panic!("{live:?}")
    };
    assert_eq!((first.kind, first.text.as_str()), (Kind::Audio, "soft"));
    // A link's text that only repeats the file's name adds nothing.
    assert_eq!((second.kind, second.text.as_str()), (Kind::Audio, ""));
    assert_eq!(first.same, [wire::media_key(&anchor, &soft.id)]);
    assert_eq!(receiver.try_recv().unwrap().body, "Audio whoosh-1.wav");
    assert!(receiver.try_recv().is_err());
    // Audio streams through media: fetch refuses it.
    assert!(app.blob(&soft.id).is_err());
}

#[test]
fn history_tracks_are_decided_within_the_budget_per_tick() {
    let (_directory, _hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media");
    let video = files.path().join("intro.mp4");
    fs::copy(fixtures.join("tiny.mp4"), &video).unwrap();
    let mut paths = vec![video.clone()];
    let mut text = format!("Cut [intro]({})", video.display());
    for part in ["aa", "ab", "ac", "ad", "ae", "af"] {
        let path = files.path().join(format!("intro.{part}.srt"));
        fs::copy(fixtures.join("tiny.narration.srt"), &path).unwrap();
        text.push_str(&format!(" [t]({})", path.display()));
        paths.push(path);
    }
    let anchor = muxscope_protocol::reference::reply_anchor(&text);
    let entries = vec![crate::HistoryEntry {
        owner: false,
        anchor: Some(anchor),
        text,
        ts_ms: 1_700_000_000_000,
        key: 1,
        response: false,
        thinking: false,
        origin: None,
        files: paths,
    }];
    // The video and three tracks fill the first tick; the rest wait.
    crate::Transport::new_tick(&mut app);
    let error = app.show_history(&destination, &entries).unwrap_err();
    assert!(
        error.downcast_ref::<crate::HistoryDeferred>().is_some(),
        "{error}"
    );
    assert_eq!(app.tracks.len(), 3);
    crate::Transport::new_tick(&mut app);
    app.show_history(&destination, &entries).unwrap();
    assert_eq!(app.tracks.len(), 6);
}

#[test]
fn a_track_shared_by_two_videos_takes_a_cue_mark_on_each() {
    use muxscope_media::video::Linked;
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic_id = hub.lock().snapshot_json()["topics"][0]["id"]
        .as_str()
        .map(str::to_owned);
    let files = tempfile::tempdir().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media");
    let video = fs::read(fixtures.join("tiny.mp4")).unwrap();
    // Two different videos, each with the same narration: one kept track.
    let mut shown = Vec::new();
    for (name, extra) in [("intro", &b""[..]), ("cut", &b"\0\0\0\x08free"[..])] {
        let path = files.path().join(format!("{name}.mp4"));
        fs::write(&path, [video.as_slice(), extra].concat()).unwrap();
        let track = files.path().join(format!("{name}.narration.srt"));
        fs::copy(fixtures.join("tiny.narration.srt"), &track).unwrap();
        let anchor = muxscope_protocol::reference::reply_anchor(name);
        let blob = app
            .pin_media(&destination, &anchor, Linked::Video, &path)
            .unwrap();
        let mut attached = vec![crate::Attached {
            blob,
            label: String::new(),
            notify: true,
        }];
        let notes = app.attach_tracks(
            &destination,
            &anchor,
            &[(path.clone(), Some(0))],
            &mut attached,
            &[(track, String::new())],
        );
        assert!(notes.is_empty(), "{notes:?}");
        app.send_media(&destination, &anchor, &attached[0]).unwrap();
        shown.push(attached.remove(0).blob);
    }
    let track = shown[0].subtitles[0].id.clone();
    assert_eq!(shown[1].subtitles[0].id, track, "one copy for both");
    assert_ne!(shown[0].id, shown[1].id);
    let mark = |number: u32, blob: &str| wire::Mark {
        number,
        blob: blob.into(),
        note: "slower".into(),
        at_ms: None,
        start_ms: Some(300),
        end_ms: Some(650),
        rect: None,
        stroke: None,
        track: Some(track.clone()),
        cue: Some(2),
        cue_edit: None,
        suggest: None,
    };
    let reply_to = hub
        .lock()
        .messages
        .values()
        .flatten()
        .next()
        .unwrap()
        .id
        .clone();
    let id = hub
        .submit(OwnerInput {
            page_marks: None,
            client_id: "c".into(),
            topic: topic_id.clone(),
            text: Some("Both".into()),
            reply_to: Some(reply_to),
            page: None,
            attachments: Vec::new(),
            marks: vec![mark(1, &shown[0].id), mark(2, &shown[1].id)],
        })
        .unwrap();
    let state = hub.lock();
    let message = state.message(&topic_id, &id).unwrap();
    let marked: Vec<(&str, Vec<&str>)> = message
        .marked
        .iter()
        .map(|blob| {
            (
                blob.id.as_str(),
                blob.subtitles
                    .iter()
                    .map(|track| track.id.as_str())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        marked,
        [
            (shown[0].id.as_str(), vec![track.as_str()]),
            (shown[1].id.as_str(), vec![track.as_str()])
        ]
    );
}

#[test]
fn a_shared_project_is_its_own_group_with_its_sharer_and_its_chats_say_who_shares_them() {
    let (_directory, hub, mut app) = hub();
    let project = crate::shared_project("georgi", "groceries");
    let group = app.create_group(&project).unwrap();
    let own = app.create_group("groceries").unwrap();
    let chat = app
        .create(
            &format!("✓ {} / Pantry", crate::project_label(&project)),
            Some(&group),
        )
        .unwrap()
        .thread
        .unwrap();
    let mine = app
        .create("✓ groceries / Shopping", Some(&own))
        .unwrap()
        .thread
        .unwrap();
    let mut state = hub.lock();
    let start = state.seq;
    let shared = wire::SharedFrom {
        by: "Georgi".into(),
        state: wire::PeerState::Linked,
    };
    let machine = wire::AgentMachine {
        name: "groceries".into(),
        state: wire::MachineState::Running,
    };
    let given = wire::ShareTo {
        id: "s-1".into(),
        name: "Ana".into(),
    };
    state.set_chats(vec![
        crate::app::BoundChat {
            topic: chat.clone(),
            conversation_key: "peer-key".into(),
            machine: Some(machine.clone()),
            shared: Some(shared.clone()),
            shared_key: Some("sharer-key".into()),
            ..Default::default()
        },
        crate::app::BoundChat {
            topic: mine.clone(),
            conversation_key: "own-key".into(),
            machine: Some(machine.clone()),
            shares: vec![given.clone()],
            ..Default::default()
        },
    ]);
    let topic = state.wire_topic(state.topic(&chat).unwrap());
    assert_eq!(topic.shared, Some(shared));
    assert_eq!(topic.title, "Pantry");
    assert_eq!(
        state.wire_topic(state.topic(&mine).unwrap()).shares,
        [given]
    );
    let groups: Vec<Value> = state
        .events_after(&state.epoch, start)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .filter(|event| event["type"] == "group")
        .map(|event| event["group"].clone())
        .collect();
    assert!(
        groups.contains(
            &json!({"id": group, "name": "groceries", "shared_by": "Georgi",
        "machine": {"name": "groceries", "state": "running"}})
        ),
        "{groups:?}"
    );
    assert!(
        groups.contains(&json!({"id": own, "name": "groceries",
        "machine": {"name": "groceries", "state": "running"}})),
        "{groups:?}"
    );
    // A reference link to the sharer's key opens the shared chat.
    let hash = muxscope_protocol::reference::conversation_hash("sharer-key");
    assert_eq!(state.chats.get(&hash), Some(&chat));
}

#[test]
fn an_interrupt_marks_the_chats_newest_message_once_for_every_device() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    app.send(&destination, &rendered(json!({"text":"working on it"})))
        .unwrap();
    let mut state = hub.lock();
    let (epoch, seq) = (state.epoch.clone(), state.seq);
    assert!(state.mark_interrupted(&topic));
    let newest = state.messages[&topic].back().unwrap().clone();
    assert!(newest.interrupted);
    // Every device hears it as an edit, and a snapshot keeps it.
    let events = state.events_after(&epoch, seq).unwrap();
    assert_eq!(events.len(), 1);
    let event: Value = serde_json::from_str(&events[0]).unwrap();
    assert_eq!(
        (
            event["type"].as_str(),
            event["message"]["interrupted"].as_bool()
        ),
        (Some("edit"), Some(true))
    );
    // Marked already: no second edit.
    assert!(state.mark_interrupted(&topic));
    assert_eq!(state.events_after(&epoch, seq).unwrap().len(), 1);
    // A chat with no messages has nothing to mark.
    assert!(!state.mark_interrupted(&Some("no-such-chat".into())));
}

#[test]
fn the_badge_counts_unread_as_the_apps_do_and_reads_and_answers_clear_notices() {
    let (_directory, hub, mut app) = hub();
    let (sender, receiver) = std::sync::mpsc::sync_channel(16);
    hub.lock().push = vec![sender];
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let reply = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Done.","format":"markdown"})),
        )
        .unwrap();
    let notice = receiver.try_recv().unwrap();
    // Titled as the app titles the chat, its project beneath, naming its message.
    assert_eq!(
        (
            notice.title.as_str(),
            notice.subtitle.as_deref(),
            notice.message.as_deref()
        ),
        ("tests", Some("muxscope"), Some(reply.as_str()))
    );
    assert_eq!(notice.badge, 1);
    let question = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"pick","format":"question",
                "reply_markup":{"inline_keyboard":[[{"text":"1","callback_data":"q:a:0:pick-0:0"}]]}})),
        )
        .unwrap();
    assert_eq!(receiver.try_recv().unwrap().badge, 2);
    // The root chat, history copies, and a timer yet to ring count for nothing.
    {
        let mut state = hub.lock();
        let mut root = wire::Message::new(
            "9".into(),
            None,
            Sender::Agent,
            1,
            Kind::Text,
            "root".into(),
        );
        root.alert = None;
        state.push_quiet(root);
        let mut copy = wire::Message::new(
            "10".into(),
            topic.clone(),
            Sender::Agent,
            1,
            Kind::Text,
            "old".into(),
        );
        copy.history = true;
        state.push_quiet(copy);
        assert_eq!(state.unread(), 2);
    }
    // Answered: that question's notice goes from every device, the badge stays.
    app.clear_keyboard(&destination, &question).unwrap();
    let clear = receiver.try_recv().unwrap();
    assert!(clear.is_clear());
    assert_eq!(
        clear.clear,
        [crate::apns::Cleared {
            topic: topic.clone(),
            upto: None,
            message: Some(question.clone())
        }]
    );
    assert_eq!(clear.badge, 2);
    // Read anywhere: that chat's notices go and the badge follows.
    let upto: u64 = question.parse().unwrap();
    hub.lock().mark_reads(&[(topic.clone(), upto)]).unwrap();
    let clear = receiver.try_recv().unwrap();
    assert_eq!(
        clear.clear,
        [crate::apns::Cleared {
            topic: topic.clone(),
            upto: Some(question.clone()),
            message: None
        }]
    );
    assert_eq!(clear.badge, 0);
    // A muted chat neither notifies nor counts.
    hub.lock().muted.insert(topic.clone().unwrap());
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"Quiet.","format":"markdown"})),
    )
    .unwrap();
    assert!(receiver.try_recv().is_err());
    assert_eq!(hub.lock().unread(), 0);
}
