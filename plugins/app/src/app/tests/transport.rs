//! What the router delivers: rendering, edits, buttons, history, and timers.
use super::*;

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
            &rendered(
                json!({"text":"> thinking\n\n\u{2029}See https://a.dev/x\n\n\u{2029}Done",
                "format":"progress"}),
            ),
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
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: destination.thread.clone(),
            text: Some("hi".into()),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .is_err()
    );
    assert!(app.delete_topic(&destination).is_err());
}

#[test]
fn a_turns_rows_show_as_it_did_live() {
    let (_directory, _hub, mut app) = hub();
    let destination = topic(&mut app);
    let entry = |owner: bool, response: bool, text: &str, key: u64| crate::HistoryEntry {
        source: None,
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
    let messages = app
        .drawn(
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
    let messages: Vec<Value> = (messages.iter())
        .map(|message| serde_json::to_value(message).unwrap())
        .collect();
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
        None,
        None,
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
    let references = "Ask @Helper\n\nVendetta references:\n- @Helper: Vendetta agent in project vendetta (claude), conversation_key k1";
    assert_eq!(
        shown(&format!("{references}\n\n{photo}")).as_deref(),
        Some(references)
    );
    let reply = "Replied-to voice message (transcribed, quoted context):\n\"call me\"\n\nCurrent message:\nDone?";
    assert_eq!(shown(reply).as_deref(), Some("Done?"));
    let quoted = "Replied-to message from the agent (quoted context):\n\"Fixed\\nit\"\n\nCurrent message:\nWhy?";
    assert_eq!(shown(quoted).as_deref(), Some("Why?"));
    // A file sent without a caption shows as its card alone, with or
    // without the wrapper's final newline.
    let document = vendetta_media::document_entry(
        "Current document",
        Some("report.pdf"),
        Some("application/pdf"),
        None,
        Path::new("/tmp/report.pdf"),
    )
    .unwrap();
    let wrapped = vendetta_media::with_documents(&[document], "");
    assert_eq!(shown(&wrapped), None);
    assert_eq!(shown(wrapped.trim_end()), None);
    let album = format!("{}\n\n{photo}", wrapped.trim_end());
    assert_eq!(shown(&album), None);
    let captioned = vendetta_media::with_documents(&["x".to_owned()], "Read this");
    assert_eq!(shown(&captioned).as_deref(), Some("Read this"));
    let album = "Album member 1 caption (quoted): \"First\"\nAlbum member 2 caption (quoted): \"\"\n\nAlbum member 2 replied-to message from the user (quoted context): \"Earlier\"\n";
    assert_eq!(shown(album).as_deref(), Some("First"));
    assert_eq!(shown("Plain\n\nprompt").as_deref(), Some("Plain\n\nprompt"));
    // Text sent from a page shows as written, with the page's title.
    let page = page_prompt(
        "Arms \"+\" core",
        "/pages/2026-10-29-arms (v2).html",
        "EZ curl 32.5x12\nDone",
    );
    assert_eq!(
        page.lines().next(),
        Some(
            r#"Sent from the Vendetta page "Arms \"+\" core" (/pages/2026-10-29-arms (v2).html):"#
        )
    );
    assert_eq!(
        owner_text(&page),
        Some((
            "EZ curl 32.5x12\nDone".to_owned(),
            Some("Arms \"+\" core".to_owned())
        ))
    );
    let ends: String = wire::LINE_BREAKS.iter().collect();
    let title = format!("a{ends}b");
    let named = page_prompt(&title, &format!("/pages{ends}/a.html"), "x");
    assert_eq!(named.split(wire::LINE_BREAKS).count(), 2, "{named:?}");
    assert_eq!(owner_text(&named), Some(("x".to_owned(), Some(title))));
    let replied = format!(
        "Replied-to message from the agent (quoted context):\n\"Log it\"\n\nCurrent message:\n{page}"
    );
    assert_eq!(
        owner_text(&replied).unwrap().1.as_deref(),
        Some("Arms \"+\" core")
    );
    assert_eq!(
        shown("Sent from the Vendetta page nowhere\nhi").as_deref(),
        Some("Sent from the Vendetta page nowhere\nhi")
    );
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
        None,
        None,
    )
    .unwrap();
    assert!(
        app.timer_started(
            Some(&destination),
            41,
            "Again",
            1_800_000_090_000,
            wire::AlertSound::Bell,
            None,
            None,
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
        None,
        None,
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
fn a_send_held_back_by_the_state_is_refused_for_later_never_left_hanging() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = {
        let hub = hub.clone();
        std::thread::spawn(move || {
            let _state = hub.lock();
            held_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        })
    };
    held_rx.recv().unwrap();
    let error = app
        .send_tracked(&destination, &rendered(json!({"text":"final answer"})))
        .unwrap_err();
    let refused = error
        .downcast_ref::<crate::Refused>()
        .expect("a send that never started is refused, so the router sends it later");
    assert_eq!(refused.retry_after, Some(SEND_RETRY));
    release_tx.send(()).unwrap();
    holder.join().unwrap();
    assert!(
        hub.lock().snapshot_json()["messages"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    app.send_tracked(&destination, &rendered(json!({"text":"final answer"})))
        .unwrap();
    let snapshot = hub.lock().snapshot_json();
    let messages = snapshot["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["text"], "final answer");
}

#[test]
fn live_edits_ride_the_running_message_and_move_by_delta() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let mark = '\u{FDD1}';
    let text = format!("\u{2029}Fixing\n\n⏺ Edit(a.rs){mark}kone{mark}");
    let edit = |status: &str, files: Value| json!([{"key":"kone","status":status,"files":files}]);
    let files = json!([{"path":"a.rs","added":1,"removed":0,"lines":["+x"]}]);
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":text,"format":"progress",
                "edits":edit("pending", files.clone()),
                "edits_link":"vendetta://page/diff/work-9"})),
        )
        .unwrap();
    // A turn that has only edited pushes nothing.
    assert!(receiver.try_recv().is_err());
    let message = hub.lock().message_json(&topic, &id).unwrap();
    assert_eq!(message["edits"][0]["status"], "pending");
    assert_eq!(message["edits_link"], "vendetta://page/diff/work-9");
    let (epoch, seq) = {
        let state = hub.lock();
        (state.epoch.clone(), state.seq)
    };
    app.edit(
        &destination,
        &id,
        &rendered(json!({"text":text,"format":"progress",
            "edits":edit("applied", files),
            "edits_link":"vendetta://page/diff/work-9"})),
    )
    .unwrap();
    let events = hub.lock().events_after(&epoch, seq).unwrap();
    let last: Value = serde_json::from_str(events.last().unwrap()).unwrap();
    assert_eq!(last["type"], "progress");
    // Only its status moved: no files again, and the unchanged link is not repeated.
    assert_eq!(last["edits"], json!([{"key":"kone","status":"applied"}]));
    assert!(last.get("edits_link").is_none());
}

#[test]
fn a_turn_that_only_edits_still_splits_into_responses() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let mark = '\u{FDD1}';
    let text = format!("\n\n⏺ Edit(a.rs){mark}kone{mark}");
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":text,"format":"progress",
                "edits":[{"key":"kone","status":"pending",
                    "files":[{"path":"a.rs","added":1,"removed":0,"lines":["+x"]}]}]})),
        )
        .unwrap();
    let message = hub.lock().message_json(&topic, &id).unwrap();
    assert_eq!(message["text"], "");
    assert_eq!(message["responses"].as_array().unwrap().len(), 1);
}

#[test]
fn a_settled_approval_offers_nothing_for_good_and_takes_no_words() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let card = json!({"text": "Bash asks", "format": "plain",
        "approval": {"tool": "Bash"},
        "always": {"says": "every Bash call", "data": "x:1:always"}, "deny_words": true,
        "reply_markup": {"inline_keyboard": [[{"text": "Allow", "callback_data": "x:1:yes"}]]}});
    for settles in [true, false] {
        let id = app
            .send_tracked(&destination, &rendered(card.clone()))
            .unwrap();
        let shown = hub.lock().message_json(&topic, &id).unwrap();
        assert_eq!(shown["always"]["says"], "every Bash call");
        assert_eq!(shown["deny_words"], true);
        if settles {
            app.settle_approval(&destination, &id, wire::ApprovalDecision::Allowed, None)
        } else {
            app.clear_keyboard(&destination, &id)
        }
        .unwrap();
        let shown = hub.lock().message_json(&topic, &id).unwrap();
        assert!(shown.get("always").is_none_or(Value::is_null), "{shown}");
        assert_ne!(shown["deny_words"], true, "{shown}");
    }
}

#[test]
fn a_groups_alert_opens_its_chat_and_adds_no_message() {
    let (_directory, hub, mut app) = hub();
    let (sender, pushed) = std::sync::mpsc::sync_channel(4);
    let group = json!({"id": "00000000000000a1", "title": "Shop", "created_ms": 1,
        "members": [], "asks": []});
    let topic = {
        let mut state = hub.lock();
        state.push = vec![sender];
        state
            .groups_listed(groups::Listed::owners(Vec::new()))
            .unwrap();
        let group = serde_json::from_value(group).unwrap();
        state.group_made(group).unwrap()
    };
    let notice = json!({"target": {"kind": "group", "name": "00000000000000a1"}});
    let notice: crate::app_wire::Notice = serde_json::from_value(notice).unwrap();
    let sound = crate::app_wire::AlertSound::Bell;
    app.alert(None, 7, "Ada: Looked", sound, None, Some(&notice))
        .unwrap();
    let alert = pushed.try_recv().unwrap();
    assert_eq!(alert.topic.as_deref(), Some(&*topic));
    assert_eq!((alert.title.as_str(), alert.sound), ("Shop", Some(sound)));
    let text = hub.lock().snapshot_text("d", Default::default());
    assert!(!text.contains("Looked"));
}
