//! Owner input: presses, replies, uploads, and albums.
use super::*;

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
    assert!(
        hub.press(1, topic.clone(), &id, "x:1:no", None, None)
            .is_err()
    );
    hub.press(1, topic.clone(), &id, "x:1:yes", None, None)
        .unwrap();
    let update = hub.lock().incoming.pop_front().unwrap();
    let callback = update.callback.unwrap();
    assert_eq!(
        (callback.data.as_str(), callback.message_id.as_str()),
        ("x:1:yes", id.as_str())
    );
    app.clear_keyboard(&destination, &id).unwrap();
    assert!(hub.press(1, topic, &id, "x:1:yes", None, None).is_err());
    // The toast goes only to the pressing connection.
    app.answer_callback(&callback.id, "Deleted").unwrap();
    let direct = hub.lock().direct.pop().unwrap();
    assert_eq!(direct.connection, 1);
    assert!(direct.payload.get("warning").is_none());
    // A press that did nothing is said as a warning.
    let topic = destination.thread.clone();
    let again = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"pick","format":"question",
                "reply_markup":{"inline_keyboard":[[{"text":"Yes","callback_data":"x:2:yes"}]]}})),
        )
        .unwrap();
    hub.press(1, topic, &again, "x:2:yes", None, None).unwrap();
    let callback = hub.lock().incoming.pop_front().unwrap().callback.unwrap();
    app.answer_callback_refusal(&callback.id, "Nothing was sent.")
        .unwrap();
    let direct = hub.lock().direct.pop().unwrap();
    assert_eq!(
        (&direct.payload["text"], &direct.payload["warning"]),
        (&json!("Nothing was sent."), &json!(true))
    );
}

#[test]
fn only_a_plans_reject_takes_words() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let mut card = |approval: serde_json::Value, yes: &str, no: &str| {
        app.send_tracked(
            &destination,
            &rendered(json!({"text":"Approval needed","approval":approval,
                "reply_markup":{"inline_keyboard":[[{"text":"Yes","callback_data":yes},
                    {"text":"No","callback_data":no}]]}})),
        )
        .unwrap()
    };
    let plan = json!({"tool":"ExitPlanMode","title":"Plan","code":"# Ship","plan":true});
    let plan = card(plan, "a:1:approve", "a:1:reject");
    let bash = card(
        json!({"tool":"Bash","code":"ls"}),
        "a:2:allow",
        "a:2:reject",
    );
    let words = |text: &str| Some(serde_json::from_value(json!(text)).unwrap());
    let press = |id: &str, data: &str, value| -> anyhow::Result<Option<String>> {
        hub.press(1, topic.clone(), id, data, None, value)?;
        let update = hub.lock().incoming.pop_front().unwrap();
        Ok(update.secret_value.map(|words| words.expose().to_owned()))
    };
    let sent = press(&plan, "a:1:reject", words("Smaller steps")).unwrap();
    assert_eq!(sent.as_deref(), Some("Smaller steps"));
    assert_eq!(press(&plan, "a:1:reject", words(" \n")).unwrap(), None);
    assert_eq!(press(&plan, "a:1:reject", None).unwrap(), None);
    assert!(press(&plan, "a:1:reject", words(&"a".repeat(4001))).is_err());
    assert!(press(&plan, "a:1:approve", words("Fine")).is_err());
    assert!(press(&bash, "a:2:reject", words("No")).is_err());
}

#[test]
fn always_allow_and_deny_words_press_through_hub() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    // Message shaped as chat-router/src/asking.rs builds it: always + deny_words beside Allow/Deny.
    let offered = app
        .send_tracked(
            &destination,
            &rendered(json!({
                "text": "Approval needed",
                "approval": {"tool": "Bash", "code": "cargo test"},
                "always": {
                    "says": "Bash(cargo test) in this project, saved in .claude/settings.local.json",
                    "data": "a:1:always"
                },
                "deny_words": true,
                "reply_markup": {"inline_keyboard": [[
                    {"text": "Allow once", "callback_data": "a:1:allow"},
                    {"text": "Deny", "callback_data": "a:1:deny"}
                ]]}
            })),
        )
        .unwrap();
    let plain = app
        .send_tracked(
            &destination,
            &rendered(json!({
                "text": "Approval needed",
                "approval": {"tool": "Bash", "code": "ls"},
                "reply_markup": {"inline_keyboard": [[
                    {"text": "Allow once", "callback_data": "a:2:allow"},
                    {"text": "Deny", "callback_data": "a:2:deny"}
                ]]}
            })),
        )
        .unwrap();
    let words = |text: &str| Some(serde_json::from_value(json!(text)).unwrap());
    let press = |id: &str, data: &str, value| -> anyhow::Result<(String, Option<String>)> {
        hub.press(1, topic.clone(), id, data, None, value)?;
        let update = hub.lock().incoming.pop_front().unwrap();
        let pressed = update.callback.unwrap().data;
        Ok((
            pressed,
            update.secret_value.map(|words| words.expose().to_owned()),
        ))
    };

    // Always allow is offered on `offered`, refused with words, and refused on `plain`.
    assert_eq!(
        press(&offered, "a:1:always", None).unwrap(),
        ("a:1:always".into(), None)
    );
    assert!(press(&offered, "a:1:always", words("nope")).is_err());
    assert!(press(&plain, "a:2:always", None).is_err());

    // Deny with deny_words accepts optional words up to 4000 chars and strips blank words.
    assert_eq!(
        press(&offered, "a:1:deny", words("Run unit tests only")).unwrap(),
        ("a:1:deny".into(), Some("Run unit tests only".into()))
    );
    assert_eq!(
        press(&offered, "a:1:deny", words(" \n")).unwrap(),
        ("a:1:deny".into(), None)
    );
    assert_eq!(
        press(&offered, "a:1:deny", None).unwrap(),
        ("a:1:deny".into(), None)
    );
    assert!(press(&offered, "a:1:deny", words(&"a".repeat(4001))).is_err());
    assert!(press(&offered, "a:1:allow", words("Fine")).is_err());

    // Plain Deny refuses words.
    assert!(press(&plain, "a:2:deny", words("No")).is_err());
}

#[test]
fn send_now_is_pressed_only_on_the_owners_waiting_message() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let mine = hub
        .submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: topic.clone(),
            text: Some("also check the logs".into()),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .unwrap();
    hub.lock().incoming.clear();
    let agent = app
        .send_tracked(&destination, &rendered(json!({"text":"working"})))
        .unwrap();
    // Not yet waiting, and never on the agent's message.
    assert!(
        hub.press(1, topic.clone(), &mine, crate::SEND_NOW, None, None)
            .is_err()
    );
    assert!(
        hub.press(1, topic.clone(), &agent, crate::SEND_NOW, None, None)
            .is_err()
    );
    app.input_delivery(&destination, &mine, Some(wire::Receipt::Waiting))
        .unwrap();
    hub.press(1, topic.clone(), &mine, crate::SEND_NOW, None, None)
        .unwrap();
    let callback = hub.lock().incoming.pop_front().unwrap().callback.unwrap();
    assert_eq!(
        (callback.data.as_str(), callback.message_id.as_str()),
        (crate::SEND_NOW, mine.as_str())
    );
    // It says what it waits for.
    let shown = |hub: &Hub| {
        let state = hub.lock();
        let message = state.message(&destination.thread, &mine).unwrap();
        (message.receipt, message.reason.clone())
    };
    let why = "Waiting: Claude is between two steps";
    assert!(app.input_waits(&destination, &mine, why).unwrap());
    assert_eq!(
        shown(&hub),
        (Some(wire::Receipt::Waiting), Some(why.into()))
    );
    // Read: it waits no more, for nothing.
    app.input_delivery(&destination, &mine, Some(wire::Receipt::Read))
        .unwrap();
    assert_eq!(shown(&hub), (Some(wire::Receipt::Read), None));
    assert!(!app.input_waits(&destination, &mine, why).unwrap());
    assert!(
        hub.press(1, topic, &mine, crate::SEND_NOW, None, None)
            .is_err()
    );
}

/// A chat keeps so many messages: one pushed out while it waits is followed on by
/// its ID, so Cancel still reaches the router and its end still reaches a device.
#[test]
fn a_waiting_message_past_what_a_chat_keeps_is_followed_by_its_id() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let mut mine = wire::Message::new(
        "7".into(),
        topic.clone(),
        Sender::Owner,
        1,
        Kind::Text,
        "also check the logs".into(),
    );
    mine.receipt = Some(wire::Receipt::Waiting);
    hub.lock().push_message(mine);
    let listed = |hub: &Hub| hub.lock().snapshot_json()["waiting"].clone();
    let waiting = |cancellable: bool| {
        let mut entry = json!({"topic": topic, "id": "7", "receipt": "waiting"});
        if cancellable {
            entry["cancellable"] = json!(true);
        }
        json!([entry])
    };
    assert_eq!(listed(&hub), waiting(false));
    for _ in 0..MAX_TOPIC_MESSAGES {
        app.send_tracked(&destination, &rendered(json!({"text":"working"})))
            .unwrap();
    }
    assert!(hub.lock().message(&topic, "7").is_none(), "pushed out");
    assert_eq!(listed(&hub), waiting(false));
    let press = |data: &str| hub.press(1, topic.clone(), "7", data, None, None);
    assert!(press(crate::CANCEL_WAITING).is_err(), "not offered yet");
    assert!(app.input_cancellable(&destination, "7").unwrap());
    assert_eq!(listed(&hub), waiting(true));
    press(crate::CANCEL_WAITING).unwrap();
    let update = hub.lock().incoming.pop_front().unwrap();
    assert_eq!(update.callback.unwrap().message_id, "7");
    app.input_delivery(&destination, "7", Some(wire::Receipt::Cancelled))
        .unwrap();
    assert_eq!(
        listed(&hub),
        json!([]),
        "always sent, for a client to go by"
    );
    let told: Value = serde_json::from_str(&hub.lock().recorded().last().unwrap().1).unwrap();
    assert_eq!(
        (&told["type"], &told["id"], &told["receipt"]),
        (&json!("receipt"), &json!("7"), &json!("cancelled"))
    );
}

#[test]
fn cancel_is_pressed_only_where_it_is_offered_and_ends_once_it_waits_no_more() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    let mine = hub
        .submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            device: None,
            client_id: "c".into(),
            topic: topic.clone(),
            text: Some("also check the logs".into()),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .unwrap();
    hub.lock().incoming.clear();
    let cancellable = |hub: &Hub| hub.lock().message(&topic, &mine).unwrap().cancellable;
    // Waiting, but nothing can keep it from the agent: no Cancel.
    app.input_delivery(&destination, &mine, Some(wire::Receipt::Waiting))
        .unwrap();
    assert!(
        hub.press(1, topic.clone(), &mine, crate::CANCEL_WAITING, None, None)
            .is_err()
    );
    assert!(app.input_cancellable(&destination, &mine).unwrap());
    assert!(cancellable(&hub));
    hub.press(1, topic.clone(), &mine, crate::CANCEL_WAITING, None, None)
        .unwrap();
    let callback = hub.lock().incoming.pop_front().unwrap().callback.unwrap();
    assert_eq!(
        (callback.data.as_str(), callback.message_id.as_str()),
        (crate::CANCEL_WAITING, mine.as_str())
    );
    // Cancelled: it waits no more, and Cancel is gone with it.
    app.input_delivery(&destination, &mine, Some(wire::Receipt::Cancelled))
        .unwrap();
    assert!(!cancellable(&hub));
    assert!(
        hub.press(1, topic.clone(), &mine, crate::CANCEL_WAITING, None, None)
            .is_err()
    );
    // Never offered on a message that does not wait.
    assert!(!app.input_cancellable(&destination, &mine).unwrap());
    // Settled, it has no wait to end.
    assert!(!app.input_delivery(&destination, &mine, None).unwrap());
}

/// After a restart the messages are gone here, and the router says anew what waits: what for is
/// told by id, to the devices that hold the message and in the next snapshot, for as long as it waits.
#[test]
fn a_message_from_before_a_restart_says_what_it_waits_for() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let why = "Waiting: the agent's computer doesn't answer";
    let held = |hub: &Hub| {
        let state = hub.lock();
        let held = state.followed(&destination.thread, "7")?;
        Some((held.receipt, held.reason.clone()))
    };
    let waiting = Some(wire::Receipt::Waiting);
    assert!(!app.input_waits(&destination, "7", why).unwrap());
    app.input_delivery(&destination, "7", waiting).unwrap();
    assert!(app.input_waits(&destination, "7", why).unwrap());
    assert_eq!(held(&hub), Some((waiting, Some(why.into()))));
    app.input_delivery(&destination, "7", None).unwrap();
    assert_eq!(held(&hub), None);
}

/// A Stop follows what was sent before it, also what the router already holds.
#[test]
fn a_stop_is_queued_behind_what_waits_in_its_chat() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic = destination.thread.clone();
    hub.submit(OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        device: None,
        client_id: "c".into(),
        topic: topic.clone(),
        text: Some("also check the logs".into()),
        reply_to: None,
        progress_item: None,
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    })
    .unwrap();
    hub.stop_waiting(1, "another");
    assert_eq!(hub.lock().incoming.len(), 1);
    hub.stop_waiting(1, topic.as_deref().unwrap());
    let state = hub.lock();
    let (sent, stop) = (&state.incoming[0], &state.incoming[1]);
    assert_eq!(stop.callback.as_ref().unwrap().data, crate::STOP_WAITING);
    assert_eq!(stop.destination, destination);
    assert!(stop.sequence > sent.sequence && stop.authorized);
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
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: topic.clone(),
            text: Some("answer".into()),
            reply_to: Some(target),
            progress_item: None,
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
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: None,
            text: Some("answer".into()),
            reply_to: Some(prompt),
            progress_item: None,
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
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: topic.clone(),
            text: text.map(str::to_owned),
            reply_to: Some(reply_to.into()),
            progress_item: None,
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
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: topic.clone(),
            text: Some("Opening a chat is slow".into()),
            reply_to: None,
            progress_item: None,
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
            &rendered(json!({"text":"First step\u{2029}Second step\n\n⏺ Bash(ls)\u{FDD1}kone\u{FDD1}","format":"progress"})),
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
        Some(("Second step\n\n⏺ Bash(ls)".into(), false))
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
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: destination.thread.clone(),
            text: Some("two files".into()),
            reply_to: None,
            progress_item: None,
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
fn a_voice_note_is_kept_with_the_chats_media_and_replays() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let clip = b"RIFF-a-recording".to_vec();
    let id = hub
        .submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: destination.thread.clone(),
            text: None,
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: vec![Attachment {
                kind: AttachmentKind::Voice,
                mime: "audio/wav".into(),
                bytes: clip.clone(),
                file_name: None,
                duration: Some(3),
                marks: Vec::new(),
                video: None,
            }],
            marks: Vec::new(),
        })
        .unwrap();
    let (blob, voice) = {
        let state = hub.lock();
        let message = state.message_json(&destination.thread, &id).unwrap();
        assert_eq!(message["kind"], "voice");
        assert_eq!(message["blobs"][0]["duration"], 3);
        assert!(state.blobs.is_empty(), "the clip is not held in memory");
        let update = state.incoming.front().unwrap();
        (
            message["blobs"][0]["id"].as_str().unwrap().to_owned(),
            update.voice.clone().unwrap(),
        )
    };
    assert!(crate::media_store::is_clip(&blob), "{blob}");
    assert_eq!(voice.id, blob);
    let media = hub.media();
    let (bytes, meta) = media.read_clip(&blob).unwrap();
    assert_eq!(bytes, clip);
    assert!(meta.owner && meta.topics == [destination.thread.clone().unwrap()]);
    let path = media.path(&blob).unwrap();
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_send_lost_in_a_restart_before_the_router_took_it_runs_again() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let send = |hub: &Hub, client: &str| {
        hub.submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: client.into(),
            device: Some("phone".into()),
            topic: destination.thread.clone(),
            text: Some("run the tests".into()),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .unwrap()
    };
    let first = send(&hub, "first");
    let second = send(&hub, "second");
    let sequence = |hub: &Hub, id: &str| {
        hub.lock()
            .incoming
            .iter()
            .find(|update| update.message_id.as_deref() == Some(id))
            .unwrap()
            .sequence
    };
    let (first_at, second_at) = (sequence(&hub, &first), sequence(&hub, &second));
    assert!(first_at < second_at);
    // Waiting for the router, a send again is answered with it.
    assert!(matches!(
        hub.lock().command("phone", "first"),
        Some(ledger::Outcome::Queued { message, .. }) if message == first
    ));
    // The router durably takes the first update, its offset now past it, and
    // the plugin stops before it hears so, with the second still in memory.
    drop(app);
    drop(hub);
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let mut app = App::with_hub(reopened.clone(), Arc::new(AtomicBool::new(false)));
    // The router's first poll since: its offset takes the one below it.
    let offset = first_at + 1;
    assert!(app.poll(Some(offset), &[], &[]).unwrap().is_empty());
    let state = reopened.lock();
    assert_eq!(
        state.command("phone", "first"),
        Some(ledger::Outcome::Sent {
            outcome: None,
            message: first.clone()
        }),
        "taken by the router before the restart: done"
    );
    assert_eq!(
        state.command("phone", "second"),
        Some(ledger::Outcome::Lost {
            message: second.clone(),
            topic: destination.thread.clone()
        }),
        "lost in the restart"
    );
    // The device that sent it hears so, to send it again; no other does.
    assert_eq!(
        state.lost_frame("phone"),
        Some(json!({"type":"lost","sends":[
            {"client_id":"second","id":second,"topic":destination.thread}]}))
    );
    assert_eq!(state.lost_frame("laptop"), None);
    assert_eq!(state.lost_sends, 1);
    // Also one that comes back days later, whatever was recorded since.
    let heard = state.lost_frame("phone");
    let mut state = state;
    state.age_commands(3 * 24 * 60 * 60 * 1000);
    let done = ledger::Outcome::Done { reply: json!({}) };
    state.record_command("laptop", "later", done).unwrap();
    assert_eq!(state.command("phone", "first"), None);
    assert_eq!(state.lost_frame("phone"), heard);
    drop(state);
    // So the same send again runs, and the agent gets it.
    let again = send(&reopened, "second");
    assert_ne!(again, second);
    assert_eq!(reopened.lock().lost_frame("phone"), None, "sent again");
    let delivered = app.poll(Some(offset), &[], &[]).unwrap();
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].message_id.as_deref(), Some(again.as_str()));
}

/// What a lost send became is known for as long as the chat holds that message.
#[test]
fn what_a_lost_send_became_is_let_go_with_its_message() {
    let (_directory, hub, mut app) = hub();
    let topic = topic(&mut app).thread;
    let message = |id: String| {
        let (kind, from) = (Kind::Text, Sender::Owner);
        wire::Message::new(id, topic.clone(), from, 1, kind, "words".into())
    };
    let mut state = hub.lock();
    state.push_message(message("2".into()));
    state.note_again("1".into(), "2");
    for id in 3..=MAX_TOPIC_MESSAGES + 1 {
        state.push_message(message(id.to_string()));
    }
    assert_eq!(state.reply_target(&topic, "1".into()), "2");
    state.push_message(message("9000000".into()));
    assert!(state.went_again.is_empty(), "past what the chat keeps");
    state.note_again("1".into(), "9000000");
    state.drop_messages(topic.as_deref().unwrap());
    assert!(state.went_again.is_empty(), "with the chat");
}

#[test]
fn a_press_on_a_card_from_before_a_restart_fails_saying_why() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let id = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Approval needed",
                "reply_markup":{"inline_keyboard":[[{"text":"Allow once","callback_data":"a:t:allow"}]]}})),
        )
        .unwrap();
    let topic = destination.thread.clone();
    drop(app);
    drop(hub);
    // Messages live in memory: a restarted plugin no longer has the card.
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let error = hub
        .press(1, topic.clone(), &id, "a:t:allow", None, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Vendetta restarted"), "{error}");
    assert!(hub.lock().incoming.is_empty());
    let cleared: Vec<Value> = hub
        .lock()
        .recorded()
        .into_iter()
        .map(|(_, event)| serde_json::from_str(&event).unwrap())
        .filter(|event: &Value| event["type"] == "buttons_cleared")
        .collect();
    assert_eq!(cleared.len(), 1);
    assert_eq!(
        (&cleared[0]["id"], &cleared[0]["answerable"]),
        (
            &json!(id),
            &json!({"by": "no_longer", "reason": "vendetta_restarted"})
        )
    );
    // A message never issued is unknown, as before.
    assert!(
        hub.press(1, topic, "999999999999999999", "a:t:allow", None, None)
            .unwrap_err()
            .to_string()
            .contains("no longer available")
    );
}

#[test]
fn a_new_router_says_anew_what_waits_among_what_the_last_one_left() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let send = |client: &str| {
        hub.submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: client.into(),
            device: None,
            topic: destination.thread.clone(),
            text: Some("synthetic".into()),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        })
        .unwrap()
    };
    let (taken, left) = (send("a"), send("b"));
    hub.lock().incoming.pop_front().unwrap();
    for message in [&taken, &left] {
        app.input_delivery(&destination, message, Some(wire::Receipt::Waiting))
            .unwrap();
    }
    app.set_inbox(Arc::new(crate::inbox::Inbox::default()));
    let state = hub.lock();
    let receipt = |id: &str| state.message(&destination.thread, id).unwrap().receipt;
    assert_eq!(receipt(&taken), Some(wire::Receipt::Waiting));
    assert_eq!(receipt(&left), None);
    assert_eq!(state.incoming.len(), 1);
}

/// Its device asks after it still, and hears it.
#[test]
fn an_outcome_after_a_restart_is_known_though_the_message_is_not() {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let mut app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
    let destination = Destination {
        channel: CHANNEL.into(),
        thread: None,
        group: None,
    };
    let outcome = ledger::Outcome::Sent {
        message: "77".into(),
        outcome: None,
    };
    hub.lock().record_command("phone", "one", outcome).unwrap();
    assert!(
        app.acknowledge_input(&destination, "77", InputOutcome::Accepted)
            .is_err(),
        "no message here has that ID"
    );
    assert_eq!(
        hub.lock().command("phone", "one"),
        Some(ledger::Outcome::Sent {
            message: "77".into(),
            outcome: Some(wire::Outcome::Accepted)
        })
    );
}
