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
            client_id: "c".into(),
            topic: topic.clone(),
            text: Some("answer".into()),
            reply_to: Some(target),
            attachments: Vec::new(),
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
            client_id: "c".into(),
            topic: None,
            text: Some("answer".into()),
            reply_to: Some(prompt),
            attachments: Vec::new(),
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
            client_id: "c".into(),
            topic: topic.clone(),
            text: text.map(str::to_owned),
            reply_to: Some(reply_to.into()),
            attachments: Vec::new(),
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
            client_id: "c".into(),
            topic: topic.clone(),
            text: Some("Opening a chat is slow".into()),
            reply_to: None,
            attachments: Vec::new(),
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
        batch(&events, 10),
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
        .mark_read(destination.thread.as_deref(), first.parse().unwrap())
        .unwrap();
    assert_eq!(hub.lock().unread(), 1);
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
            client_id: "c".into(),
            topic: destination.thread.clone(),
            text: Some("hi".into()),
            reply_to: None,
            attachments: Vec::new(),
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
    };
    let id = hub
        .submit(OwnerInput {
            client_id: "c".into(),
            topic: destination.thread.clone(),
            text: Some("two files".into()),
            reply_to: None,
            attachments: vec![document("a.txt"), document("b.txt")],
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
    };
    app.show_history(
        &destination,
        &[
            entry(true, false, "Fix it", 1),
            crate::HistoryEntry {
                thinking: true,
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
fn thinking_responses_are_marked_and_never_pushed() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = Some(sender);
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
    assert_eq!(
        receiver.try_recv().unwrap().body,
        "Looking now\n\n⏺ Bash(ls)"
    );
    // Thinking alone is shown in the chat but pushes nothing.
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"\u{2029}\u{FDD0}Only thinking\u{2029}","format":"progress"})),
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
fn history_shows_owner_prompts_as_written() {
    let album = "Album member 1 caption (quoted): \"Add these in a new XDealer Todo\"\nAlbum member 2 caption (quoted): \"\"\n\n\nMessaging photo delivered as a private local image file (not a native attachment): \"/tmp/a.jpg\"\nRead it with your image/file tool. The file expires after 24 hours; native provider permissions still apply.\n\nMessaging photo delivered as a private local image file (not a native attachment): \"/tmp/b.jpg\"\nRead it with your image/file tool. The file expires after 24 hours; native provider permissions still apply.";
    assert_eq!(
        owner_text(album).as_deref(),
        Some("Add these in a new XDealer Todo")
    );
    let photo = "Messaging photo delivered as a private local image file (not a native attachment): \"/tmp/a.jpg\"\nRead it with your image/file tool. The file expires after 24 hours; native provider permissions still apply.";
    assert_eq!(
        owner_text(photo),
        None,
        "a photo alone is already shown as the photo"
    );
    let captioned = format!("What is this?\n\n{photo}");
    assert_eq!(owner_text(&captioned).as_deref(), Some("What is this?"));
    let reply = "Replied-to voice message (transcribed, quoted context):\n\"call me\"\n\nCurrent message:\nDone?";
    assert_eq!(owner_text(reply).as_deref(), Some("Done?"));
    let quoted = "Replied-to message from the agent (quoted context):\n\"Fixed\\nit\"\n\nCurrent message:\nWhy?";
    assert_eq!(owner_text(quoted).as_deref(), Some("Why?"));
    let album = "Album member 1 caption (quoted): \"First\"\nAlbum member 2 caption (quoted): \"\"\n\nAlbum member 2 replied-to message from the user (quoted context): \"Earlier\"\n";
    assert_eq!(owner_text(album).as_deref(), Some("First"));
    assert_eq!(
        owner_text("Plain\n\nprompt").as_deref(),
        Some("Plain\n\nprompt")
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
        let (_, event) = state.events.back().unwrap();
        let event: Value = serde_json::from_str(event).unwrap();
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
