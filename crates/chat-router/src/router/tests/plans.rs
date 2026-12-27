//! Progress: each list compared with the last one shown, the strip, the card, the
//! updates, `/progress`, and replies to items.

use super::*;

#[test]
fn uncertain_progress_retires_without_replay_once_its_turn_is_over() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    router.state.topics[0].running = Some(RunningMessage {
        process_key: "process-a".into(),
        turn_id: Some("turn-1".into()),
        message_id: Some("progress-1".into()),
        additional_message_ids: Vec::new(),
        uncertain: true,
    });
    router.persist().unwrap();
    // Progress goes out as tracked sends and edits; approval notices are plain sends.
    let before = {
        let h = harness.lock();
        (h.tracked.len(), h.edits.len())
    };
    // While the turn runs or waits for approval, the receipt stays uncertain,
    // nothing is replayed without new progress, and the platform stays available.
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("approval");
    let _ = router.tick();
    assert!(router.state.topics[0].running.as_ref().unwrap().uncertain);
    harness.lock().agents[0]["state"] = json!("idle");
    let _ = router.tick();
    assert!(router.state.topics[0].running.is_none());
    router.tick().unwrap();
    let h = harness.lock();
    assert_eq!((h.tracked.len(), h.edits.len()), before);
}

#[test]
fn running_page_receipts_are_additive_bounded_and_unique() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let legacy = json!({
        "process_key":"process-a", "turn_id":"turn-1",
        "message_id":"primary", "uncertain":false
    });
    let running: RunningMessage = serde_json::from_value(legacy.clone()).unwrap();
    assert!(running.additional_message_ids.is_empty());
    router.state.topics[0].running = Some(running);
    assert!(
        router
            .state
            .validate(&FakeTransport(harness.clone()))
            .is_ok()
    );
    for extra in [
        vec!["primary".to_owned()],
        vec!["duplicate".to_owned(), "duplicate".to_owned()],
        vec![String::new()],
        vec!["x".repeat(257)],
    ] {
        router.state.topics[0]
            .running
            .as_mut()
            .unwrap()
            .additional_message_ids = extra;
        assert!(
            router
                .state
                .validate(&FakeTransport(harness.clone()))
                .is_err()
        );
    }
    let running = router.state.topics[0].running.as_mut().unwrap();
    running.additional_message_ids = (1..300).map(|i| format!("page-{i}")).collect();
    assert!(
        router
            .state
            .validate(&FakeTransport(harness.clone()))
            .is_ok()
    );
    let running = router.state.topics[0].running.as_mut().unwrap();
    running.message_id = None;
    running.uncertain = true;
    assert!(router.state.validate(&FakeTransport(harness)).is_err());
}

#[test]
fn todo_read_revalidates_process_and_session_before_exposing_plan() {
    for field in ["id", "process_key", "session_id"] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let original: Agent = serde_json::from_value(agent("idle")).unwrap();
        let mut replacement = agent("idle");
        replacement[field] = json!("replacement");
        harness.lock().todos = Some(todo_plan("Wrong identity", "pending"));
        harness.lock().after_todos = Some(vec![replacement]);
        assert!(router.read_todos(&original).is_err(), "{field}");
        assert!(!harness.lock().sent.iter().any(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains("Wrong identity"))
        }));
    }
}

fn items(items: &[(&str, &str)]) -> Value {
    json!({"phases":[{"name":"Plan","items":items
        .iter()
        .map(|(text, status)| json!({"text":text,"status":status}))
        .collect::<Vec<_>>()}]})
}

fn strip(harness: &Arc<Mutex<Harness>>) -> Value {
    harness.lock().strips.last().unwrap().1.clone()
}

fn texts(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .sent
        .iter()
        .filter_map(|payload| payload["text"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn a_new_plan_posts_its_card_and_changes_post_or_edit_one_update() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    assert!(harness.lock().strips.is_empty());
    harness.lock().todos = Some(items(&[("Fix login", "pending"), ("Review", "pending")]));
    router.tick().unwrap();
    assert_eq!(
        texts(&harness).last().unwrap(),
        "**Progress 0/2**\n\n○ Fix login\n○ Review"
    );
    assert!(harness.lock().sent_quiet.last().unwrap());
    let card = strip(&harness);
    let plan = card["id"].as_str().unwrap().to_owned();
    assert_eq!(card["phases"][0]["items"][1]["id"], "2");
    assert_eq!(card["summary"]["next"]["text"], "Fix login");

    // A status change posts one silent update.
    harness.lock().todos = Some(items(&[("Fix login", "done"), ("Review", "in_progress")]));
    router.tick().unwrap();
    assert_eq!(
        texts(&harness).last().unwrap(),
        "Progress 1/2 · ✓ Fix login · ▶ Review"
    );
    assert!(harness.lock().sent_quiet.last().unwrap());
    let update = harness.lock().tracked.last().unwrap().1.clone();
    let now = strip(&harness);
    assert_eq!(now["id"], plan.as_str());
    assert!(now["rev"].as_u64() > card["rev"].as_u64());
    assert_eq!(now["summary"]["now"]["id"], "2");

    // While it is the newest message, the next change edits it, counted from
    // the list before it: an item added, one removed.
    harness.lock().todos = Some(items(&[
        ("Fix login", "done"),
        ("Review", "in_progress"),
        ("Docs", "pending"),
    ]));
    router.tick().unwrap();
    {
        let h = harness.lock();
        let (_, id, payload) = h.edits.last().unwrap();
        assert_eq!(id, &update);
        assert_eq!(
            payload["text"],
            "Progress 1/3 · ✓ Fix login · ▶ Review · + Docs"
        );
    }
    assert_eq!(strip(&harness)["phases"][0]["items"][2]["id"], "3");

    // Once something else posts, the next change posts a new update.
    harness.lock().posted_since = true;
    harness.lock().todos = Some(items(&[("Fix login", "done"), ("Review", "done")]));
    router.tick().unwrap();
    assert_eq!(
        texts(&harness).last().unwrap(),
        "Progress 2/2 · ✓ Review · − Docs"
    );
    harness.lock().posted_since = false;

    // Reordering changes the strip alone.
    let sends = harness.lock().send_attempts;
    harness.lock().todos = Some(items(&[("Review", "done"), ("Fix login", "done")]));
    router.tick().unwrap();
    assert_eq!(harness.lock().send_attempts, sends);
    assert_eq!(strip(&harness)["phases"][0]["items"][0]["id"], "2");

    // A list mostly new is a new plan: a new card and id.
    harness.lock().todos = Some(items(&[
        ("Ship", "pending"),
        ("Announce", "pending"),
        ("Review", "done"),
    ]));
    router.tick().unwrap();
    assert!(
        texts(&harness)
            .last()
            .unwrap()
            .starts_with("**Progress 1/3**")
    );
    assert_ne!(strip(&harness)["id"], plan.as_str());

    // Cleared: the strip goes, nothing posts.
    let sends = harness.lock().send_attempts;
    harness.lock().todos = Some(Value::Null);
    router.tick().unwrap();
    assert_eq!(strip(&harness), Value::Null);
    assert_eq!(harness.lock().send_attempts, sends);
    let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!state.contains("Fix login"));
}

#[test]
fn a_list_already_there_at_startup_shows_on_the_strip_without_a_card() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().todos = Some(items(&[("Fix login", "in_progress")]));
    router.tick().unwrap();
    assert_eq!(strip(&harness)["summary"]["now"]["text"], "Fix login");
    assert!(!texts(&harness).iter().any(|text| text.contains("Progress")));
    // A new process of the chat drops it, then shows its own list as new.
    {
        let mut h = harness.lock();
        h.agents[0]["process_key"] = json!("process-b");
        h.agents[0]["id"] = json!("live-b");
    }
    router.tick().unwrap();
    let strips = harness.lock().strips.clone();
    assert_eq!(strips[strips.len() - 2].1, Value::Null);
    assert!(
        texts(&harness)
            .last()
            .unwrap()
            .starts_with("**Progress 0/1**")
    );
}

#[test]
fn a_card_posted_mid_turn_ends_the_turns_progress_message() {
    let (_directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "Looking");
    router.tick().unwrap();
    let first = router.state.topics[0]
        .running
        .as_ref()
        .unwrap()
        .message_id
        .clone();
    assert!(first.is_some());
    harness.lock().todos = Some(items(&[("Fix login", "pending")]));
    commentary(&harness, "turn-1", "Fixing");
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let running = router.state.topics[0].running.as_ref().unwrap();
    assert_ne!(running.message_id, first, "later responses continue below");
    let sent = texts(&harness);
    let card = sent
        .iter()
        .position(|text| text.starts_with("**Progress"))
        .unwrap();
    assert_eq!(sent[card + 1], "Fixing");
}

#[test]
fn what_goes_on_below_a_card_keeps_its_source_and_time() {
    let (_directory, harness, mut router) = fixture("running");
    let said = |text: &str, pieces: Value| {
        commentary(&harness, "turn-1", "");
        let mut harness = harness.lock();
        let last = harness.commentary.back_mut().unwrap();
        last["text"] = json!(text);
        last["pieces"] = pieces;
    };
    let text = "\n\n\u{2029}\u{FDD0}Looking";
    let piece = json!({"at": text.len() - 7, "source": "record", "ts_ms": 5});
    said(text, json!([piece]));
    router.tick().unwrap();
    harness.lock().todos = Some(items(&[("Fix login", "pending")]));
    // A tool line says no time.
    said("\n\n⏺ Bash(ls)", json!([]));
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let live = router.live_text.values().next().unwrap();
    let (thinking, piece, words) = vendetta_protocol::response_of(&live.text);
    let piece = piece.unwrap();
    assert_eq!((thinking, words.trim()), (true, "⏺ Bash(ls)"));
    assert_eq!((piece.source.as_str(), piece.ts_ms), ("record", 5));
}

#[test]
fn progress_command_sends_the_card_or_says_why_not() {
    let (_directory, harness, mut router) = fixture("idle");
    router.configure_progress(vendetta_protocol::ProgressContent {
        commentary: false,
        reasoning: false,
        tool_calls: false,
        separate_responses: false,
        edits: false,
    });
    harness.lock().supported_todos = Some(true);
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/progress", false);
    router.tick().unwrap();
    assert_eq!(texts(&harness).last().unwrap(), "No Progress yet.");
    harness.lock().todos = Some(items(&[("Fix login", "done"), ("Review", "pending")]));
    update(&mut router, &harness, 2, "/progress", false);
    router.tick().unwrap();
    assert_eq!(
        texts(&harness).last().unwrap(),
        "**Progress 1/2**\n\n✓ Fix login\n○ Review"
    );
    assert!(mutations(&harness).is_empty());
    harness.lock().supported_todos = Some(false);
    update(&mut router, &harness, 3, "/progress", false);
    router.tick().unwrap();
    assert_eq!(
        texts(&harness).last().unwrap(),
        "This agent keeps no Progress."
    );
}

#[test]
fn a_reply_to_an_item_quotes_it_in_the_prompt() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    update.text = Some("Did you also cover the expired-token case?".into());
    update.reply_item = Some(crate::router::progress::ProgressReply {
        text: "Fix login".into(),
        status: crate::app_wire::PlanStatus::Done,
        phase: None,
    });
    harness.lock().rich_updates.push(update);
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness),
        [(
            "send_message".to_owned(),
            json!({"id": "live-a", "text": "Replied-to item of your Progress, now done (quoted context):\n\"Fix login\"\n\nCurrent message:\nDid you also cover the expired-token case?"})
        )]
    );
}

#[test]
fn a_quoted_item_stays_on_its_line() {
    let ends: String = crate::app_wire::LINE_BREAKS.iter().collect();
    let quote = crate::router::progress::ProgressReply {
        text: format!("Fix{ends}login"),
        status: crate::app_wire::PlanStatus::Done,
        phase: Some(format!("Plan{ends}one")),
    }
    .quote();
    let lines: Vec<&str> = quote.split(crate::app_wire::LINE_BREAKS).collect();
    assert_eq!(lines.len(), 2, "{quote:?}");
    assert_eq!(
        serde_json::from_str::<String>(lines[1]).unwrap(),
        format!("Fix{ends}login")
    );
}

#[test]
fn an_invalid_list_leaves_the_plan_shown() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().todos = Some(items(&[("Valid", "blocked")]));
    router.tick().unwrap();
    let shown = strip(&harness);
    for invalid in [
        items(&[("Invalid", "invented")]),
        items(&[(&"x".repeat(65536), "pending")]),
        json!({"phases":[{"name":"Too many","items":vec![
                json!({"text":"task","status":"pending"});257]}]}),
    ] {
        harness.lock().todos = Some(invalid);
        router.tick().unwrap();
        assert_eq!(strip(&harness), shown);
    }
}

#[test]
fn a_card_links_an_items_change_where_the_web_client_opens_it() {
    let (_directory, harness, mut router) = fixture("idle");
    router.configure_web_links(vendetta_protocol::WebClient::new(
        "wss://vendetta.example:8443/v1",
        None,
    ));
    router.tick().unwrap();
    harness.lock().todos = Some(json!({"phases":[{"name":"Plan","items":[
        {"text":"Fix login","status":"done","change":"vendetta://page/diff/change-ab12cd34"},
        {"text":"Review","status":"pending"}]}]}));
    router.tick().unwrap();
    assert_eq!(
        texts(&harness).last().unwrap(),
        "**Progress 1/2**\n\n✓ Fix login [changes](<https://vendetta.example:8443/#/p/diff/change-ab12cd34>)\n○ Review"
    );
}
