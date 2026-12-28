//! The event log, snapshots, and running turns' deltas.
use super::*;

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
fn a_snapshot_leaves_out_history_the_device_already_holds() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let entry = |owner: bool, text: &str, key: u64| crate::HistoryEntry {
        source: None,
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
    let known_of = |known: &[String]| Known::new(known.iter().rev().cloned(), i64::MAX);
    let texts = |known: &[String]| -> Vec<String> {
        state
            .snapshot("d", wire::Features::default(), &known_of(known))
            .messages
            .iter()
            .map(|message| message.text.clone())
            .collect()
    };
    assert_eq!(texts(&[]), ["Fix it", "Fixed", "Live reply"]);
    // The device holds "Fixed" and "Live reply": only history it lacks comes,
    // and live messages always do.
    let held_in = |conversation: &str| -> Vec<String> {
        state
            .messages
            .values()
            .flatten()
            .filter(|message| message.text != "Fix it")
            .flat_map(|message| {
                message
                    .same
                    .iter()
                    .map(|key| wire::known_key(conversation, key))
            })
            .collect()
    };
    assert_eq!(
        texts(&held_in(destination.thread.as_deref().unwrap())),
        ["Fix it", "Live reply"]
    );
    // The same text held in another chat is not this chat's: it all comes.
    assert_eq!(
        texts(&held_in("another")),
        ["Fix it", "Fixed", "Live reply"]
    );
}

/// The entry of a prompt an app shows live is kept from it: an earlier one of the same words, on
/// a page, is another message, and comes as such.
#[test]
fn a_page_tells_apart_the_same_words_the_device_shows_live() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let entry = |text: &str, key: u64| crate::HistoryEntry {
        source: None,
        owner: true,
        text: text.into(),
        ts_ms: 1_700_000_000_000 + key as i64 * 1000,
        key,
        response: false,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    let entries = [entry("continue", 1), entry("Next", 2), entry("continue", 3)];
    app.show_history(&destination, &entries).unwrap();
    let mut state = hub.lock();
    let held: Vec<wire::Message> = state.messages.values().flatten().cloned().collect();
    let conversation = destination.thread.as_deref().unwrap();
    let key = &held[2].same[0];
    let same = |live_ms: i64, state: &mut State| {
        let listed = [
            wire::known_key(conversation, &format!("{key}@{live_ms}")),
            wire::known_key(conversation, &format!("#{}", held[1].id)),
        ];
        let request = wire::Older {
            request: "r1".into(),
            topic: destination.thread.clone(),
            before: held[1].id.clone(),
            limit: None,
        };
        let page = state.older(1, request).unwrap();
        let page = state.page_without_known(page, &Known::new(listed, i64::MAX));
        assert_eq!(page["messages"][0]["id"], held[0].id.as_str());
        page["messages"][0]["same"] != json!([])
    };
    assert!(!same(held[2].ts - 20, &mut state));
    // It is the entry of the one the device shows.
    assert!(same(held[0].ts - 20, &mut state));
}

/// A prompt sent right after a restart is first taken for the entry of the same words before it,
/// as its own is not there yet. Once that is, the other shows again on every app, one that held
/// it as it connected and one that was away.
#[test]
fn a_prompt_taken_for_the_one_before_gives_it_back() {
    let entry = |text: &str, ts_ms: i64, key: u64| crate::HistoryEntry {
        source: None,
        owner: true,
        text: text.into(),
        ts_ms,
        key,
        response: false,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    for away in [false, true] {
        let (directory, before, mut app) = hub();
        let destination = topic(&mut app);
        let now = crate::app_devices::now_ms();
        let typed = entry("continue", now - 900, 1);
        app.show_history(&destination, std::slice::from_ref(&typed))
            .unwrap();
        let mut phone = vendetta_kit::chat::Chat::new();
        phone.apply(&before.lock().snapshot_json());
        drop((app, before));

        let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
        let mut app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
        let chat = destination.thread.as_deref();
        // The device connects, and gets what it lacks from then on.
        let connect = |phone: &mut vendetta_kit::chat::Chat| {
            let known = phone.known_keys(100).into_iter();
            let known = Known::new(known, crate::app_devices::now_ms());
            let state = hub.lock();
            let snapshot = state.snapshot("d", wire::Features::default(), &known);
            phone.apply(&wire::frame("snapshot", &snapshot));
            (known, state.epoch.clone(), state.seq)
        };
        let told = |phone: &mut vendetta_kit::chat::Chat, since: &(Known, String, u64)| {
            let state = hub.lock();
            let events = state.events_after(&since.1, since.2).unwrap();
            for event in state.without_known(events, &since.0) {
                phone.apply(&serde_json::from_str(&event).unwrap());
            }
        };
        let since = connect(&mut phone);
        let id = (now * 1000).to_string();
        let of = chat.map(str::to_owned);
        let (from, text) = (Sender::Owner, "continue".into());
        let mut own = wire::Message::new(id.clone(), of.clone(), from, now, wire::Kind::Text, text);
        crate::app_wire::derive(&mut own);
        hub.lock().push_message(own);
        app.show_history(&destination, std::slice::from_ref(&typed))
            .unwrap();
        // As its agent takes it.
        hub.lock().emit_edit(&of, &id);
        told(&mut phone, &since);
        assert_eq!(phone.list(chat.unwrap()).len(), 1);
        let recorded = [typed, entry("continue", now + 40, 2)];
        app.show_history(&destination, &recorded).unwrap();
        match away {
            true => drop(connect(&mut phone)),
            false => told(&mut phone, &since),
        }
        let shown = phone.list(chat.unwrap()).iter().map(|message| message.ts);
        assert_eq!(shown.collect::<Vec<_>>(), [now - 900, now], "away {away}");
    }
}

/// The same words sent from another device right after a restart, before the history is read
/// again, are another message than the one a device shows since before it.
#[test]
fn the_same_words_said_again_after_a_restart_reach_a_device_that_shows_the_first() {
    for from in [Sender::Owner, Sender::Agent] {
        let (directory, before, mut app) = hub();
        let destination = topic(&mut app);
        let chat = destination.thread.clone().unwrap();
        let now = crate::app_devices::now_ms();
        let say = |hub: &Hub, ts: i64| {
            let (of, id) = (Some(chat.clone()), (ts * 1000).to_string());
            let text = "continue".into();
            let mut message = wire::Message::new(id, of, from, ts, wire::Kind::Text, text);
            crate::app_wire::derive(&mut message);
            hub.lock().push_message(message);
        };
        let entry = |ts_ms: i64, key: u64| crate::HistoryEntry {
            source: None,
            owner: from == Sender::Owner,
            text: "continue".into(),
            ts_ms,
            key,
            response: false,
            thinking: false,
            anchor: None,
            origin: None,
            files: Vec::new(),
        };
        say(&before, now);
        let mut phone = vendetta_kit::chat::Chat::new();
        phone.apply(&before.lock().snapshot_json());
        drop((app, before));

        let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
        let mut app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
        let shown = |phone: &vendetta_kit::chat::Chat| {
            let shown = phone.list(&chat).iter().map(|message| message.ts);
            shown.collect::<Vec<_>>()
        };
        say(&hub, now + 1000);
        let connect = |phone: &mut vendetta_kit::chat::Chat| {
            let known = Known::new(phone.known_keys(100), crate::app_devices::now_ms());
            let state = hub.lock();
            let snapshot = state.snapshot("d", wire::Features::default(), &known);
            phone.apply(&wire::frame("snapshot", &snapshot));
        };
        connect(&mut phone);
        assert_eq!(shown(&phone), [now, now + 1000], "{from:?}");
        app.show_history(&destination, &[entry(now + 40, 1), entry(now + 1040, 2)])
            .unwrap();
        connect(&mut phone);
        assert_eq!(shown(&phone), [now, now + 1000], "{from:?}: read");
    }
}

/// A device takes the owner's message for an entry of the same words it holds; the server finds
/// that it stands for another, and the first shows by itself again.
#[test]
fn an_entry_a_device_took_for_the_owners_message_shows_again() {
    for placeholder in [false, true] {
        let (_directory, hub, mut app) = hub();
        let destination = topic(&mut app);
        let chat = destination.thread.clone().unwrap();
        let now = crate::app_devices::now_ms();
        let entry = |ts_ms: i64, key: u64| crate::HistoryEntry {
            source: None,
            owner: true,
            text: "continue".into(),
            ts_ms,
            key,
            response: false,
            thinking: false,
            anchor: None,
            origin: None,
            files: Vec::new(),
        };
        let mut phone = vendetta_kit::chat::Chat::new();
        phone.apply(&hub.lock().snapshot_json());
        let (epoch, mut since) = {
            let state = hub.lock();
            (state.epoch.clone(), state.seq)
        };
        let mut told = |phone: &mut vendetta_kit::chat::Chat| {
            let state = hub.lock();
            for event in state.events_after(&epoch, since).unwrap() {
                phone.apply(&serde_json::from_str(&event).unwrap());
            }
            since = state.seq;
        };
        // The newest prompts are read first.
        let newest = entry(now + 18, 3);
        app.show_prompts(&destination, &[], std::slice::from_ref(&newest), true)
            .unwrap();
        told(&mut phone);
        assert_eq!(phone.list(&chat).len(), 1);
        if placeholder {
            phone.add_outgoing("c1", &json!({"topic": chat, "ts": now, "text": "continue"}));
        }
        let (of, id) = (Some(chat.clone()), (now * 1000).to_string());
        let (from, text) = (Sender::Owner, "continue".into());
        let mut own = wire::Message::new(id, of, from, now, wire::Kind::Text, text);
        own.client_id = placeholder.then(|| "c1".into());
        crate::app_wire::derive(&mut own);
        hub.lock().push_message(own);
        told(&mut phone);
        app.show_history(&destination, &[entry(now + 1, 1), newest])
            .unwrap();
        told(&mut phone);
        let shown = phone.list(&chat).iter().map(|message| message.ts);
        let shown: Vec<_> = shown.collect();
        assert_eq!(shown, [now, now + 18], "placeholder {placeholder}");
    }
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
    assert_eq!(app.shows_any(&destination), Some(true));
    // Chats keep their messages in memory: a restarted hub holds none of them.
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let app = App::with_hub(reopened, Arc::new(AtomicBool::new(false)));
    assert_eq!(app.shows_message(&destination, &id), Some(false));
    assert_eq!(app.shows_any(&destination), Some(false));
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
    let edits = [
        // Appended, the newest replaced, then appended twice.
        progress("\u{2029}Looking\u{2029}Found it"),
        progress("\u{2029}Looking\u{2029}Found it in app.rs"),
        progress("\u{2029}Looking\u{2029}Found it in app.rs\u{2029}Fixing"),
        progress("\u{2029}Looking\u{2029}Found it in app.rs\u{2029}Fixing\u{2029}Testing"),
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
fn a_look_at_a_terminal_is_told_and_never_kept() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let thread = destination.thread.clone();
    app.send(&destination, &rendered(json!({"text": "Done."})))
        .unwrap();
    let (epoch, seq, unread) = {
        let state = hub.lock();
        (state.epoch.clone(), state.seq, state.unread())
    };
    let topic = thread.clone().unwrap();
    hub.lock().owner_command(&topic, "c1", "/read");
    let screen = "Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n$ ls";
    app.send(&destination, &rendered(json!({"text": screen})))
        .unwrap();
    let mut state = hub.lock();
    let events = state.events_after(&epoch, seq).unwrap();
    assert_eq!(events.len(), 2, "every device hears both");
    let command = events
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .find_map(|event| event["message"].get("sources").cloned());
    assert_eq!(command, Some(json!([""])), "it says that it has no row");
    let kept: Vec<_> = state.messages[&thread].iter().map(|m| &*m.text).collect();
    assert_eq!(kept, ["Done."]);
    assert_eq!(state.unread(), unread);
    // What an interrupt marks is the agent's own last message.
    state.mark_interrupted(&thread);
    assert!(state.messages[&thread].back().unwrap().interrupted);
    drop(state);
    // A reply that only quotes a screen is a reply.
    app.send(
        &destination,
        &rendered(
            json!({"text": "Terminal snapshot (untrusted; not a parsed assistant reply):\n$"}),
        ),
    )
    .unwrap();
    assert_eq!(hub.lock().messages[&thread].len(), 2);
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
fn blobs_past_the_bound_go_least_recently_read_first_but_never_unread_input() {
    let (_directory, hub, _app) = hub();
    let mut state = hub.lock();
    let blob = |owner: bool| Blob {
        bytes: Arc::new(vec![0; MAX_BLOB_BYTES / 4]),
        mime: "text/html".into(),
        owner,
        topic: None,
        file_name: None,
        duration: None,
    };
    // The owner's document, then pages past the bound: the document stays
    // until the router reads it.
    state.add_blob("input".into(), blob(true)).unwrap();
    for n in 0..4 {
        state.add_blob(format!("page{n}"), blob(false)).unwrap();
    }
    assert!(state.blobs.contains_key("input"));
    assert!(!state.blobs.contains_key("page0"));
    // A page read just now outlasts one read longer ago.
    assert!(state.touch_blob("page1").is_some());
    state.add_blob("page4".into(), blob(false)).unwrap();
    assert!(state.blobs.contains_key("page1") && !state.blobs.contains_key("page2"));
    // Read by the router, the input goes like any other.
    assert!(state.take_blob("input").is_some());
    state.add_blob("page5".into(), blob(false)).unwrap();
    state.add_blob("page6".into(), blob(false)).unwrap();
    assert!(!state.blobs.contains_key("page3"));
    assert!(state.touch_blob("input").is_some());
    state.add_blob("page7".into(), blob(false)).unwrap();
    assert!(state.blobs.contains_key("input") && !state.blobs.contains_key("page1"));
    assert!(state.blob_bytes <= MAX_BLOB_BYTES);
    assert!(
        state
            .add_blob(
                "big".into(),
                Blob {
                    bytes: Arc::new(vec![0; MAX_BLOB + 1]),
                    ..blob(false)
                }
            )
            .is_err()
    );
}

#[test]
fn a_snapshot_carries_each_chats_newest_messages_and_older_ones_come_on_request() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    let ids: Vec<String> = (0..SNAPSHOT_MESSAGES + 30)
        .map(|n| {
            app.send_tracked(
                &destination,
                &rendered(json!({"text": format!("reply {n}")})),
            )
            .unwrap()
        })
        .collect();
    let mut state = hub.lock();
    let snapshot = state.snapshot_json();
    let shown: Vec<&str> = snapshot["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["topic"] == chat.as_str())
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        shown,
        ids[30..].iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert_eq!(snapshot["older"], json!([chat]));
    let mut older = |before: &str, limit: Option<u32>| {
        let request = wire::Older {
            request: "r1".into(),
            topic: Some(chat.clone()),
            before: before.into(),
            limit,
        };
        state.older(1, request).unwrap()
    };
    let page = older(&ids[30], Some(20));
    assert_eq!(page["type"], "older_result");
    assert_eq!(page["request"], "r1");
    let read: Vec<&str> = page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        read,
        ids[10..30].iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert_eq!(page["more"], true);
    let last = older(&ids[10], None);
    assert_eq!(last["messages"].as_array().unwrap().len(), 10);
    assert_eq!(last["more"], false);
    // A message it no longer holds still orders: what came before it is read.
    let gone = (ids[5].parse::<u64>().unwrap() + 1).to_string();
    assert_eq!(older(&gone, None)["messages"].as_array().unwrap().len(), 6);
    assert_eq!(older(&ids[0], None)["messages"], json!([]));
    // An empty `before`, from a device holding none of the chat: the newest.
    let newest = older("", Some(20));
    let read: Vec<&str> = newest["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        read,
        ids[30..].iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert_eq!(newest["more"], true);
}

#[test]
fn devices_hear_each_change_of_the_workers_and_nothing_when_none_changed() {
    let (_directory, hub, _app) = hub();
    let mut state = hub.lock();
    let worker = |state: wire::WorkerState, url: Option<&str>| wire::WorkerAddress {
        id: "8899aabbccddeeff".into(),
        name: "vm".into(),
        os: "linux".into(),
        icon: None,
        run: None,
        url: url.map(str::to_owned),
        state,
        needs_update: false,
    };
    let heard = |state: &State, from: u64| -> Vec<Value> {
        state
            .events_after(&state.epoch, from)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap())
            .filter(|event| event["type"] == "workers")
            .map(|event| event["workers"].clone())
            .collect()
    };
    let seq = state.seq;
    state.set_workers(vec![worker(wire::WorkerState::Linked, Some("wss://vm/v1"))]);
    state.set_workers(vec![worker(wire::WorkerState::Linked, Some("wss://vm/v1"))]);
    state.set_workers(vec![worker(wire::WorkerState::Unreachable, None)]);
    assert_eq!(
        heard(&state, seq),
        vec![
            json!([{"id": "8899aabbccddeeff", "name": "vm", "os": "linux", "url": "wss://vm/v1", "state": "linked"}]),
            json!([{"id": "8899aabbccddeeff", "name": "vm", "os": "linux", "state": "unreachable"}]),
        ]
    );
    assert_eq!(
        state.snapshot_json()["workers"],
        json!([{"id": "8899aabbccddeeff", "name": "vm", "os": "linux", "state": "unreachable"}])
    );
}

#[test]
fn commands_outlive_a_restart_and_one_running_then_reads_uncertain() {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    {
        let mut state = hub.lock();
        state
            .record_command(
                "phone",
                "c-1",
                ledger::Outcome::Sent {
                    outcome: None,
                    message: "7".into(),
                },
            )
            .unwrap();
        state
            .record_command(
                "phone",
                "r-1",
                ledger::Outcome::Running {
                    reply: "agents_result".into(),
                    action: "interrupt".into(),
                },
            )
            .unwrap();
    }
    drop(hub);
    let reopened = Hub::open(directory.path().to_path_buf()).unwrap();
    let state = reopened.lock();
    assert_eq!(
        state.command("phone", "c-1"),
        Some(ledger::Outcome::Sent {
            outcome: None,
            message: "7".into()
        })
    );
    assert_eq!(
        state.command("tablet", "c-1"),
        None,
        "IDs are each device's own"
    );
    let Some(ledger::Outcome::Done { reply }) = state.command("phone", "r-1") else {
        panic!("a running request reads done after a restart");
    };
    assert_eq!(
        (reply["ok"].clone(), reply["uncertain"].clone()),
        (json!(false), json!(true))
    );
}

#[test]
fn a_send_from_before_what_the_ledger_knows_may_have_arrived() {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    let hour = 60 * 60 * 1000;
    let now = crate::app_devices::now_ms();
    let sent = |state: &mut State, id: &str| {
        let outcome = ledger::Outcome::Sent {
            message: id.into(),
            outcome: None,
        };
        state.record_command("phone", id, outcome).unwrap();
    };
    {
        let mut state = hub.lock();
        let paired = now - 48 * hour;
        // No file: one it had may be gone, with what it knew.
        assert!(state.may_have_arrived(paired, 30 * hour));
        state.persisted.forgotten_ms = 0;
        sent(&mut state, "first");
        assert!(!state.may_have_arrived(paired, 30 * hour), "it forgot none");
        assert!(
            state.may_have_arrived(now - hour, 2 * hour),
            "an earlier pairing's"
        );
        // Its outcome goes with every later answer.
        state.send_ended("first", wire::Outcome::Accepted);
        sent(&mut state, "second");
        assert_eq!(
            state.command("phone", "first"),
            Some(ledger::Outcome::Sent {
                message: "first".into(),
                outcome: Some(wire::Outcome::Accepted)
            })
        );
        // A day later it goes, as do the oldest of too many.
        state.persisted.commands[0].age(25 * hour);
        sent(&mut state, "third");
        assert_eq!(state.command("phone", "first"), None);
        assert!(state.may_have_arrived(paired, 25 * hour));
        assert!(!state.may_have_arrived(paired, 24 * hour));
    }
    drop(hub);
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    assert!(
        hub.lock().may_have_arrived(0, 25 * hour),
        "a restart knows it too"
    );
}

#[test]
fn a_chats_file_put_back_knows_nothing_of_the_sends_since() {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let hour = 60 * 60 * 1000;
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    hub.lock().persisted.forgotten_ms = 0;
    hub.lock().save().unwrap();
    drop(hub);
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    assert!(!hub.lock().may_have_arrived(0, hour), "as it was left");
    drop(hub);
    let file = directory.path().join(TOPICS_FILE);
    let mut saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    saved["saved_ms"] = json!(crate::app_devices::now_ms() - 2 * hour);
    fs::write(&file, saved.to_string()).unwrap();
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    assert!(hub.lock().may_have_arrived(0, hour));
}

#[test]
fn snapshot_keeps_newest_live_messages_after_late_history_backfill() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let rendered = app.render("Live reply", Format::Plain).unwrap();
    app.send(&destination, rendered.last().unwrap()).unwrap();
    let entries: Vec<crate::HistoryEntry> = (1..=25)
        .map(|key| crate::HistoryEntry {
            source: None,
            owner: key % 2 == 1,
            text: format!("History {key}"),
            ts_ms: 1_700_000_000_000 + key as i64,
            key,
            response: false,
            thinking: false,
            anchor: None,
            origin: None,
            files: Vec::new(),
        })
        .collect();
    app.show_history(&destination, &entries).unwrap();
    let state = hub.lock();
    let texts: Vec<String> = state
        .snapshot("d", wire::Features::default(), &Known::default())
        .messages
        .into_iter()
        .map(|message| message.text)
        .collect();
    assert_eq!(texts.len(), crate::app::SNAPSHOT_MESSAGES);
    assert_eq!(texts.last().map(String::as_str), Some("Live reply"));
    assert_eq!(texts.first().map(String::as_str), Some("History 7"));
}

/// An agent that went on by itself for some turns, and then takes a prompt: that is the only one
/// among the newest entries, and lacks nothing before it where a reply before it shows.
#[test]
fn a_prompt_after_turns_of_the_agents_own_leaves_the_history_as_it_is() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    let now = crate::app_devices::now_ms();
    let entry = |owner: bool, at: u64| crate::HistoryEntry {
        source: None,
        owner,
        text: format!("Message {at}"),
        ts_ms: now - 60_000 + at as i64,
        key: at,
        response: false,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    app.show_history(&destination, &[entry(true, 0)]).unwrap();
    hub.lock().set_history_read(&chat);
    let replies: Vec<_> = (1..6).map(|at| entry(false, at)).collect();
    let prompt = [entry(true, 6)];
    // None of those replies came here: what was said before them may lack.
    let lacks = || hub.lock().histories.state(&chat).is_some();
    assert!(
        !app.show_prompts(&destination, &replies, &prompt, true)
            .unwrap()
    );
    assert!(lacks());
    hub.lock().set_history_read(&chat);
    for reply in &replies {
        app.set_record(Some(vendetta_protocol::relayed::Record {
            ts_ms: reply.ts_ms,
            key: reply.key,
            source: None,
        }));
        let text = rendered(json!({"text": reply.text, "format": "markdown"}));
        app.send_tracked(&destination, &text).unwrap();
    }
    app.set_record(None);
    let next = [entry(true, 7)];
    assert!(
        app.show_prompts(&destination, &replies, &next, true)
            .unwrap()
    );
    assert!(!lacks());
}

/// What an app got while its chat was in doubt closes no gap: many turns ended at once, the app
/// got the newest prompts, or its own, and the replies, late and thus placed after the prompts
/// recorded since, and lost its connection before the rest was read. Nor does the owner's own from
/// just before the chat was found to lack them, whether the app heard that or not.
#[test]
fn turns_that_ended_at_once_leave_no_hole_in_an_app_that_connects_again() {
    use vendetta_kit::chat::{Chat, Effect};
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Got {
        Prompts,
        Own,
        OwnBefore,
        OwnBeforeUnheard,
    }
    let now = crate::app_devices::now_ms();
    let entry = |at: u64| crate::HistoryEntry {
        source: None,
        owner: at.is_multiple_of(2),
        text: format!("Message {at}"),
        ts_ms: now - 60_000 + at as i64,
        key: at,
        response: false,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    let all: Vec<_> = (0..140).map(entry).collect();
    for got in [
        Got::Prompts,
        Got::Own,
        Got::OwnBefore,
        Got::OwnBeforeUnheard,
    ] {
        let (_directory, hub, mut app) = hub();
        let destination = topic(&mut app);
        let chat = destination.thread.clone().unwrap();
        let mut phone = Chat::new();
        let connect = |phone: &mut Chat| {
            let known = phone.known_keys(1000).into_iter();
            let known = Known::new(known, crate::app_devices::now_ms());
            let state = hub.lock();
            let snapshot = state.snapshot("d", wire::Features::default(), &known);
            let effects = phone.apply(&wire::frame("snapshot", &snapshot));
            (known, state.epoch.clone(), state.seq, effects)
        };
        let told = |phone: &mut Chat, since: &mut (Known, String, u64, Vec<Effect>)| {
            let state = hub.lock();
            let events = state.events_after(&since.1, since.2).unwrap();
            for event in state.without_known(events, &since.0) {
                let effects = phone.apply(&serde_json::from_str(&event).unwrap());
                since.3.extend(effects);
            }
            since.2 = state.seq;
        };
        app.show_history(&destination, &all[..10]).unwrap();
        hub.lock().set_history_read(&chat);
        let mut since = connect(&mut phone);
        assert_eq!(phone.list(&chat).len(), 10);
        // The turns end: the newest prompts are read, or the chat's history is to be read again.
        match got {
            Got::Prompts => {
                let newest: Vec<_> = [134, 136, 138].map(entry).into();
                assert!(!app.show_prompts(&destination, &[], &newest, true).unwrap());
            }
            Got::Own => {
                hub.lock().set_history_lacking(&chat);
            }
            Got::OwnBefore | Got::OwnBeforeUnheard => {}
        }
        let own = |id: &str| {
            let (from, text) = (Sender::Owner, "My own".into());
            let of = Some(chat.clone());
            let mut own = wire::Message::new(id.into(), of, from, now, wire::Kind::Text, text);
            own.client_id = Some("c1".into());
            crate::app_wire::derive(&mut own);
            own
        };
        let id = (now as u64 * 1000).to_string();
        if got != Got::Prompts {
            told(&mut phone, &mut since);
            phone.add_outgoing("c1", &json!({"topic": chat, "ts": now, "text": "My own"}));
            phone.apply(&json!({"type": "sent", "client_id": "c1", "id": id}));
            hub.lock().push_message(own(&id));
            told(&mut phone, &mut since);
            hub.lock().set_history_lacking(&chat);
        }
        for at in (101..140).step_by(2) {
            let reply = rendered(json!({"text": format!("Message {at}"), "format": "markdown"}));
            app.send_tracked(&destination, &reply).unwrap();
        }
        if got != Got::OwnBeforeUnheard {
            told(&mut phone, &mut since);
        }
        // Away as the rest is read.
        app.show_history(&destination, &all).unwrap();
        hub.lock().set_history_read(&chat);
        let mut asked = std::collections::VecDeque::from(connect(&mut phone).3);
        for _ in 0..20 {
            let Some(effect) = asked.pop_front() else {
                match phone.load_older(Some(&chat)) {
                    Some(before) => asked.push_back(Effect::Older {
                        topic: Some(chat.clone()),
                        before,
                    }),
                    None => break,
                }
                continue;
            };
            if let Effect::Older { topic, before } = effect {
                let request = "r".to_owned();
                let request = wire::Older {
                    request,
                    topic,
                    before,
                    limit: None,
                };
                let page = hub.lock().older(1, request).unwrap();
                asked.extend(phone.apply(&page));
            }
        }
        let shown: HashSet<&str> = phone.list(&chat).iter().map(|m| m.text.as_str()).collect();
        let lacks = all.iter().filter(|entry| !shown.contains(&*entry.text));
        let lacks: Vec<&str> = lacks.map(|entry| &*entry.text).collect();
        assert!(lacks.is_empty(), "{got:?}: lacks {lacks:?}");
    }
}

/// An app that holds all of a chat asks for nothing as it connects again, though it got nearly all
/// of it live: neither from the server it was on, nor from one that read the newest part of the
/// transcript anew.
#[test]
fn an_app_that_holds_a_chat_live_asks_for_nothing() {
    use vendetta_kit::chat::{Chat, Effect};
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let chat = destination.thread.clone().unwrap();
    let mut phone = Chat::new();
    let connect = |phone: &mut Chat| {
        let known = phone.known_keys(1000).into_iter();
        let known = Known::new(known, crate::app_devices::now_ms());
        let state = hub.lock();
        let snapshot = state.snapshot("d", wire::Features::default(), &known);
        let mut effects = phone.apply(&wire::frame("snapshot", &snapshot));
        effects.retain(|effect| matches!(effect, Effect::Older { .. }));
        (known, state.seq, effects)
    };
    let start = crate::app_devices::now_ms() - 600_000;
    let entry = |at: u64| crate::HistoryEntry {
        source: None,
        owner: at.is_multiple_of(2),
        text: format!("Message {at}"),
        ts_ms: start + at as i64 * 1000,
        key: at,
        response: false,
        thinking: false,
        anchor: None,
        origin: None,
        files: Vec::new(),
    };
    let all: Vec<_> = (0..220).map(entry).collect();
    app.show_history(&destination, &all[..10]).unwrap();
    hub.lock().set_history_read(&chat);
    hub.lock().set_history_goes_on(&chat, true);
    connect(&mut phone);
    for entry in &all[10..130] {
        let from = [Sender::Agent, Sender::Owner][usize::from(entry.owner)];
        let id = (entry.ts_ms as u64 * 1000).to_string();
        let (of, text) = (Some(chat.clone()), entry.text.clone());
        let mut live = wire::Message::new(id, of, from, entry.ts_ms, wire::Kind::Text, text);
        crate::app_wire::derive(&mut live);
        phone.apply(&json!({"type": "message", "seq": hub.lock().seq + 1, "message": live}));
        hub.lock().push_message(live);
    }
    assert_eq!(phone.list(&chat).len(), 130);
    assert!(connect(&mut phone).2.is_empty(), "from the same server");
    // Away for a while, it asks for what it lacks, a page more than that at most.
    for at in 130..220 {
        let from = [Sender::Agent, Sender::Owner][usize::from(at % 2 == 0)];
        let (at_ms, text) = (start + at * 1000, format!("Message {at}"));
        let id = (at_ms as u64 * 1000).to_string();
        let of = Some(chat.clone());
        let mut live = wire::Message::new(id, of, from, at_ms, wire::Kind::Text, text);
        crate::app_wire::derive(&mut live);
        hub.lock().push_message(live);
    }
    let (known, _, mut effects) = connect(&mut phone);
    let mut pages = 0;
    while let Some(Effect::Older { topic, before }) = effects.pop() {
        pages += 1;
        let (request, limit) = ("r".to_owned(), None);
        let request = wire::Older {
            request,
            topic,
            before,
            limit,
        };
        let mut state = hub.lock();
        let page = state.older(1, request).unwrap();
        effects = phone.apply(&state.page_without_known(page, &known));
    }
    assert_eq!((pages, phone.list(&chat).len()), (2, 220));
    // The plugin starts anew, and reads the newest part.
    {
        let mut state = hub.lock();
        state.messages.clear();
        state.copies.clear();
        state.epoch = "e2".into();
        state.set_history_lacking(&chat);
    }
    let (known, seq, asked) = connect(&mut phone);
    assert!(asked.is_empty(), "from one that read nothing yet");
    app.show_history(&destination, &all[160..]).unwrap();
    hub.lock().set_history_read(&chat);
    let state = hub.lock();
    let events = state.events_after("e2", seq).unwrap();
    for event in state.without_known(events, &known) {
        let effects = phone.apply(&serde_json::from_str(&event).unwrap());
        let asks = effects.iter().any(|e| matches!(e, Effect::Older { .. }));
        assert!(!asks, "as it is read");
    }
    drop(state);
    assert!(
        connect(&mut phone).2.is_empty(),
        "from one that read the newest"
    );
    assert_eq!(phone.list(&chat).len(), 220);
}
