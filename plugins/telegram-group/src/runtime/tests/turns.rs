//! Turn TTL, busy-agent queuing, and refusal retry tests.

use super::*;

#[test]
fn empty_group_turn_retires_after_its_limit_and_does_not_leak_subsequent_owner_reply() {
    let harness = TestHarness::start_with_config(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            messages: vec![json!({"id": "m0", "text": "preexisting", "schedule_run": null})],
            transcript: Some(Vec::new()),
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 60,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot run silent task",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
        PollConfig {
            poll_timeout_secs: 0,
            event_wait: Duration::from_millis(20),
            typing_interval: Duration::from_secs(60),
            turn_reply_ttl: Duration::from_millis(80),
            ..quick_retries()
        },
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 60 && r["reaction"][0]["emoji"] == "👍")
    {
        thread::sleep(Duration::from_millis(15));
    }

    // Agent runs the group turn (`Running`), then finishes (`Input`) with NO text reply.
    seen_as(&harness, 1, "running");
    harness.ctrl_state.lock().agents = vec![sample_agent("input", false)];
    harness.emit_event(2, Event::Agents);
    // Its turn ends at the limit, and the owner is told.
    let deadline = Instant::now() + WAIT;
    while harness.ctrl_state.lock().alerts.is_empty() {
        assert!(
            Instant::now() < deadline,
            "the empty group turn must retire"
        );
        thread::sleep(Duration::from_millis(15));
    }

    // Next, owner sends a private prompt and agent replies; it must NOT leak to the group,
    // and a follow-up group prompt must NOT be blocked as busy.
    {
        let mut c = harness.ctrl_state.lock();
        owner_sends(&mut c, "a private prompt", Some("private owner answer"));
    }
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().cursor < 2 {
        thread::sleep(Duration::from_millis(15));
    }

    harness.bot_state.lock().updates.push(json!({
        "update_id": 2,
        "message": {
            "message_id": 61,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000005,
            "text": "@grp_bot follow-up question",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().prompts.len() < 2 {
        thread::sleep(Duration::from_millis(15));
    }

    let prompts = harness.ctrl_state.lock().prompts.clone();
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert_eq!(prompts.len(), 2, "second group prompt must not be blocked");
    assert!(!sent.iter().any(|m| {
        m["text"]
            .as_str()
            .is_some_and(|t| t.contains("private owner answer"))
    }));
}

#[test]
fn busy_agent_holds_group_prompt_until_idle_and_prevents_owner_turn_leak() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("running", false)],
            messages: vec![json!({"id": "m0", "text": "preexisting", "schedule_run": null})],
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 50,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot interfere",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 50 && r["reaction"][0]["emoji"] == "👀")
    {
        thread::sleep(Duration::from_millis(15));
    }
    assert!(
        harness.ctrl_state.lock().prompts.is_empty(),
        "busy agent must not receive PluginPrompt"
    );

    // Owner's running turn completes and writes a reply: it must NOT leak to the group, and
    // the waiting message goes to the now idle agent.
    {
        let mut c = harness.ctrl_state.lock();
        c.agents = vec![sample_agent("input", false)];
        c.messages.push(json!({
            "id": "m-owner",
            "text": "owner-only secret reply",
            "schedule_run": null
        }));
    }
    harness.emit_event(1, Event::Agents);
    harness.emit_event(
        2,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().prompts.is_empty() {
        thread::sleep(Duration::from_millis(15));
    }

    let sent = harness.bot_state.lock().sent_messages.clone();
    let prompts = harness.ctrl_state.lock().prompts.clone();
    harness.finish();

    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0]["text"]
            .as_str()
            .is_some_and(|t| t.contains("interfere"))
    );
    assert!(sent.is_empty(), "the group is told nothing: {sent:?}");
}

#[test]
fn rejected_require_idle_prompt_clears_turn_and_prevents_owner_leak() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            reject_prompt_reason: Some("busy".into()),
            reject_every_prompt: true,
            messages: vec![json!({"id": "m0", "text": "preexisting", "schedule_run": null})],
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 60,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot race",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    // Refused each time although listed idle: it waits for a fresh list, goes again, then
    // gives up and tells the owner.
    let deadline = Instant::now() + WAIT;
    let mut lists = 0;
    while Instant::now() < deadline && harness.ctrl_state.lock().alerts.is_empty() {
        let waits = harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .filter(|r| r["message_id"] == 60 && r["reaction"][0]["emoji"] == "👀")
            .count();
        if waits > lists {
            assert_eq!(harness.ctrl_state.lock().prompts.len(), waits);
            lists = waits;
            harness.emit_event(100 + lists as u64, Event::Agents);
        }
        thread::sleep(Duration::from_millis(15));
    }

    // Owner's concurrent turn writes a reply; since PluginPrompt rejected, active_turns is clear.
    {
        let mut c = harness.ctrl_state.lock();
        c.messages.push(json!({
            "id": "m-owner",
            "text": "owner-only after race",
            "schedule_run": null
        }));
    }
    harness.emit_event(
        1,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().cursor < 2 {
        thread::sleep(Duration::from_millis(15));
    }

    let sent = harness.bot_state.lock().sent_messages.clone();
    let prompts = harness.ctrl_state.lock().prompts.clone();
    let reactions = harness.bot_state.lock().reactions.clone();
    let alerts = harness.ctrl_state.lock().alerts.clone();
    harness.finish();

    assert_eq!(prompts.len(), 1 + usize::from(MAX_REFUSALS));
    assert!(prompts.iter().all(|p| p["require_idle"] == true));
    assert!(
        reactions
            .iter()
            .any(|r| r["message_id"] == 60 && r["reaction"][0]["emoji"] == "👀")
    );
    assert_eq!(
        reactions.last().map(|r| r["reaction"][0]["emoji"].clone()),
        Some(json!("👎"))
    );
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["agent"], "conv-1");
    assert!(
        alerts[0]["text"]
            .as_str()
            .is_some_and(|t| t.contains("refused")
                && t.ends_with(vendetta_protocol::InputBlockReason::Busy.message()))
    );
    assert!(sent.is_empty(), "the group is told nothing: {sent:?}");
}

#[test]
fn prompt_refused_once_waits_and_goes_again() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            reject_prompt_reason: Some("working".into()),
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 61,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot again",
                    "entities": [{"type": "mention", "offset": 0, "length": 8}]
                }
            })],
            ..Default::default()
        },
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );

    // Refused: it waits for a fresh agent list before it goes again.
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 61 && r["reaction"][0]["emoji"] == "👀")
    {
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(harness.ctrl_state.lock().prompts.len(), 1);
    harness.emit_event(1, Event::Agents);

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .reactions
            .iter()
            .any(|r| r["message_id"] == 61 && r["reaction"][0]["emoji"] == "👍")
    {
        thread::sleep(Duration::from_millis(15));
    }
    let prompts = harness.ctrl_state.lock().prompts.clone();
    let reactions = harness.bot_state.lock().reactions.clone();
    let alerts = harness.ctrl_state.lock().alerts.clone();
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert_eq!(prompts.len(), 2);
    let emojis: Vec<_> = reactions
        .iter()
        .map(|r| r["reaction"][0]["emoji"].clone())
        .collect();
    assert_eq!(emojis, vec![json!("👀"), json!("👍")]);
    assert!(alerts.is_empty());
    assert!(sent.is_empty());
}
