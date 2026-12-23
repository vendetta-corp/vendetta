//! Turn TTL, busy-agent queuing, and refusal retry tests.

use super::*;
use std::path::Path;
use vendetta_protocol::now_ms;

#[test]
fn active_turn_survives_turn_reply_ttl_while_busy_and_expires_once_idle() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = tmp.path().join("ctrl.sock");
    let ctrl_state = Arc::new(Mutex::new(MockControlState {
        agents: vec![sample_agent("running", false)],
        messages: vec![json!({"id": "m-long", "text": "long-running reply", "schedule_run": null})],
        ..Default::default()
    }));
    start_mock_control(&sock, ctrl_state);
    let feed = Client::connect(&sock, PLUGIN).unwrap();

    let bot_state = Arc::new(Mutex::new(MockBotState::default()));
    let api_base = start_mock_bot_api(bot_state);
    let token = format!("999:{}", "x".repeat(35));
    let stop = Arc::new(AtomicBool::new(false));
    let bot = BotClient::for_test(&token, &api_base, stop).unwrap();
    let heartbeat = Heartbeat::new("tg-group-ttl-test", Duration::from_secs(60));

    let binding: GroupBinding = serde_json::from_value(json!({
        "chat_id": -1001,
        "title": "^backend-api$"
    }))
    .unwrap();
    let bindings = vec![&binding];
    let agent_running: AgentInfo = serde_json::from_value(sample_agent("running", false)).unwrap();
    let agent_approval: AgentInfo =
        serde_json::from_value(sample_agent("approval", false)).unwrap();
    let agent_question: AgentInfo = serde_json::from_value(sample_agent("input", true)).unwrap();
    let agent_idle: AgentInfo = serde_json::from_value(sample_agent("input", false)).unwrap();

    let resolved_running = resolve_all_bindings(&bindings, &[agent_running], &[]);
    let resolved_approval = resolve_all_bindings(&bindings, &[agent_approval], &[]);
    let resolved_question = resolve_all_bindings(&bindings, &[agent_question], &[]);
    let resolved_idle = resolve_all_bindings(&bindings, &[agent_idle], &[]);

    let t0 = Instant::now();
    let mut active_turns = HashMap::new();
    active_turns.insert(
        "conv-1".to_owned(),
        GroupTurn {
            chat_id: -1001,
            thread_id: Some(77),
            reply_to_message_id: Some(11),
            idle_since: None,
            last_typing_at: None,
            submitted: true,
            seen_busy: false,
            replied: false,
            started_ms: now_ms(),
            prompt_hashes: Vec::new(),
            prompt_before: None,
            listed: Listed::default(),
            deferred: None,
        },
    );

    // Well past TURN_REPLY_TTL from started_at while State::Running -> turn stays active.
    let t1 = t0 + TURN_REPLY_TTL + Duration::from_secs(120);
    refresh_typing_at(
        &bot,
        &resolved_running,
        &mut active_turns,
        TYPING_INTERVAL,
        FINISHING_TURN_GRACE,
        t1,
    );
    assert!(active_turns.contains_key("conv-1"));
    assert_eq!(active_turns["conv-1"].idle_since, None);

    // Also stays active while waiting on State::Approval and question_pending.
    let t2 = t1 + TURN_REPLY_TTL + Duration::from_secs(120);
    refresh_typing_at(
        &bot,
        &resolved_approval,
        &mut active_turns,
        TYPING_INTERVAL,
        FINISHING_TURN_GRACE,
        t2,
    );
    assert!(active_turns.contains_key("conv-1"));
    assert_eq!(active_turns["conv-1"].idle_since, None);

    let t3 = t2 + TURN_REPLY_TTL + Duration::from_secs(120);
    refresh_typing_at(
        &bot,
        &resolved_question,
        &mut active_turns,
        TYPING_INTERVAL,
        FINISHING_TURN_GRACE,
        t3,
    );
    assert!(active_turns.contains_key("conv-1"));
    assert_eq!(active_turns["conv-1"].idle_since, None);

    // Completing the long-running turn still delivers the reply to the group.
    let mut cursors = HashMap::from([("conv-1".to_owned(), "0".to_owned())]);
    let mut outbound_queue = VecDeque::new();
    deliver_for_conversation(
        &feed,
        &mut crate::runtime::delivery::DeliveryState {
            outbound_queue: &mut outbound_queue,
            cursors: &mut cursors,
            active_turns: &mut active_turns,
        },
        crate::runtime::delivery::ConversationTarget {
            key: "conv-1",
            agent_id: "ag-1",
            agent_cwd: Path::new("/tmp"),
            is_sandboxed: false,
            is_busy_or_waiting: false,
            is_conflicted: false,
        },
        &heartbeat,
    );
    assert_eq!(outbound_queue.len(), 1);
    match &outbound_queue[0].payload {
        OutboundPayload::Chunk(chunk) => assert_eq!(chunk.text, "long-running reply"),
        _ => panic!("expected Chunk payload"),
    }
    assert_eq!(outbound_queue[0].thread_id, Some(77));
    assert_eq!(outbound_queue[0].reply_to_message_id, Some(11));
    assert!(!active_turns.contains_key("conv-1"));

    // A submitted turn that has not been seen busy uses TURN_REPLY_TTL while idle.
    active_turns.insert(
        "conv-1".to_owned(),
        GroupTurn {
            chat_id: -1001,
            thread_id: None,
            reply_to_message_id: Some(12),
            idle_since: None,
            last_typing_at: None,
            submitted: true,
            seen_busy: false,
            replied: false,
            started_ms: now_ms(),
            prompt_hashes: Vec::new(),
            prompt_before: None,
            listed: Listed::default(),
            deferred: None,
        },
    );
    refresh_typing_at(
        &bot,
        &resolved_idle,
        &mut active_turns,
        TYPING_INTERVAL,
        FINISHING_TURN_GRACE,
        t3,
    );
    assert_eq!(active_turns["conv-1"].idle_since, Some(t3));

    let t4 = t3 + TURN_REPLY_TTL - Duration::from_secs(5);
    refresh_typing_at(
        &bot,
        &resolved_idle,
        &mut active_turns,
        TYPING_INTERVAL,
        FINISHING_TURN_GRACE,
        t4,
    );
    assert!(active_turns.contains_key("conv-1"));

    refresh_typing_at(
        &bot,
        &resolved_idle,
        &mut active_turns,
        TYPING_INTERVAL,
        FINISHING_TURN_GRACE,
        t3 + TURN_REPLY_TTL,
    );
    assert!(!active_turns.contains_key("conv-1"));

    // Once seen busy after Submitted, returning to idle keeps the turn for FINISHING_TURN_GRACE
    // so late transcripts arriving after State::Input are still delivered, then retires it.
    active_turns.insert(
        "conv-1".to_owned(),
        GroupTurn {
            chat_id: -1001,
            thread_id: None,
            reply_to_message_id: Some(13),
            idle_since: None,
            last_typing_at: None,
            submitted: true,
            seen_busy: false,
            replied: false,
            started_ms: now_ms(),
            prompt_hashes: Vec::new(),
            prompt_before: None,
            listed: Listed::default(),
            deferred: None,
        },
    );
    refresh_typing_at(
        &bot,
        &resolved_running,
        &mut active_turns,
        TYPING_INTERVAL,
        FINISHING_TURN_GRACE,
        t4,
    );
    assert!(active_turns["conv-1"].seen_busy);
    assert_eq!(active_turns["conv-1"].idle_since, None);

    let t5 = t4 + Duration::from_secs(1);
    refresh_typing_at(
        &bot,
        &resolved_idle,
        &mut active_turns,
        TYPING_INTERVAL,
        FINISHING_TURN_GRACE,
        t5,
    );
    assert!(active_turns.contains_key("conv-1"));
    assert_eq!(active_turns["conv-1"].idle_since, Some(t5));

    refresh_typing_at(
        &bot,
        &resolved_idle,
        &mut active_turns,
        TYPING_INTERVAL,
        FINISHING_TURN_GRACE,
        t5 + FINISHING_TURN_GRACE,
    );
    assert!(!active_turns.contains_key("conv-1"));
}

#[test]
fn empty_group_turn_retires_after_grace_and_does_not_leak_subsequent_owner_reply() {
    let harness = TestHarness::start_with_config(
        MockControlState {
            agents: vec![sample_agent("input", false)],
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
            finishing_turn_grace: Duration::from_millis(80),
            ..Default::default()
        },
    );

    let deadline = Instant::now() + Duration::from_secs(3);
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
    seen_running(&harness, 1);
    harness.ctrl_state.lock().agents = vec![sample_agent("input", false)];
    harness.emit_event(2, Event::Agents);
    // The owner reply comes once the loop has retired the empty turn: until then, a message
    // is a late reply to the group, however long ago the agent went idle.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && harness.persisted_turns() != 0 {
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(harness.persisted_turns(), 0, "empty group turn must retire");

    // Next, owner sends a private prompt and agent replies; it must NOT leak to the group,
    // and a follow-up group prompt must NOT be blocked as busy.
    {
        let mut c = harness.ctrl_state.lock();
        c.messages.push(json!({
            "id": "m-owner",
            "text": "private owner answer",
            "schedule_run": null
        }));
    }
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + Duration::from_secs(3);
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
    let deadline = Instant::now() + Duration::from_secs(3);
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

    let deadline = Instant::now() + Duration::from_secs(3);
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
    let deadline = Instant::now() + Duration::from_secs(3);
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
    let deadline = Instant::now() + Duration::from_secs(3);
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
    let deadline = Instant::now() + Duration::from_secs(3);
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
            .is_some_and(|t| t.contains("refused") && t.contains("busy"))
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
    let deadline = Instant::now() + Duration::from_secs(3);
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

    let deadline = Instant::now() + Duration::from_secs(3);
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

/// A worker whose transcript, history and prompts each may be unreadable.
#[derive(Default)]
struct Reads {
    messages: Option<Value>,
    history: Option<Value>,
    prompts: Vec<Value>,
}

impl WorkerClient for Reads {
    fn subscribe(&self, _: &[Topic]) -> Result<()> {
        unreachable!()
    }
    fn call(&self, _: &str, _: Value) -> Result<Value> {
        unreachable!()
    }
    fn call_timeout(&self, method: &str, _: Value, _: Duration) -> Result<Value> {
        let answer = match method {
            "read_agent_messages" => self.messages.clone(),
            "read_agent_history" => self.history.clone(),
            "prompts" => Some(json!({"prompts": self.prompts})),
            _ => unreachable!("{method}"),
        };
        answer.context("Exact transcript is temporarily unavailable")
    }
    fn next_event(&self, _: Duration) -> Result<Option<Event>> {
        unreachable!()
    }
    fn drain_events(&self) -> Result<Vec<Event>> {
        unreachable!()
    }
    fn closed(&self) -> bool {
        false
    }
}

fn read(messages: &[Value], reset: bool) -> Option<Value> {
    Some(json!({
        "id": "a", "cursor": "next", "messages": messages, "supported": true,
        "has_more": false, "reset": reset, "untrusted": true, "local_root": null
    }))
}

/// A turn of an hour's work whose replies wait since `waited` ago, if they do, read again:
/// how many were sent, and the turn unless that ended it.
fn read_again(feed: &Reads, waited: Option<Duration>, busy: bool) -> (usize, Option<GroupTurn>) {
    let since = waited.map(|waited| Instant::now().checked_sub(waited).unwrap());
    let turn = GroupTurn {
        chat_id: -1001,
        thread_id: None,
        reply_to_message_id: Some(11),
        idle_since: None,
        last_typing_at: None,
        submitted: true,
        seen_busy: true,
        replied: false,
        started_ms: now_ms() - 3_600_000,
        prompt_hashes: vec!["ours".into()],
        prompt_before: None,
        listed: Listed {
            id: Some("1-5".into()),
            before: None,
        },
        deferred: since.map(|since| Deferred {
            since,
            tried: since,
        }),
    };
    let mut turns = HashMap::from([("conv-1".to_owned(), turn)]);
    let mut cursors = HashMap::from([("conv-1".to_owned(), "at".to_owned())]);
    let mut sent = VecDeque::new();
    deliver_for_conversation(
        feed,
        &mut delivery::DeliveryState {
            outbound_queue: &mut sent,
            cursors: &mut cursors,
            active_turns: &mut turns,
        },
        delivery::ConversationTarget {
            key: "conv-1",
            agent_id: "a",
            agent_cwd: Path::new("/tmp"),
            is_sandboxed: false,
            is_busy_or_waiting: busy,
            is_conflicted: false,
        },
        &Heartbeat::new("tg-group-read-test", Duration::from_secs(60)),
    );
    let turn = turns.remove("conv-1");
    // Held replies are still unread; a turn that ended leaves none for the next.
    let held = turn.as_ref().is_some_and(|turn| turn.deferred.is_some());
    assert_eq!(cursors["conv-1"], if held { "at" } else { "next" });
    (sent.len(), turn)
}

#[test]
fn an_unreadable_history_holds_replies_from_its_first_failure_and_then_posts_them() {
    let reply = |text: &str| json!({"id": text, "text": text, "schedule_run": null});
    let mut feed = Reads {
        messages: read(&[reply("one"), reply(""), reply("two")], false),
        ..Reads::default()
    };
    // However long the turn has run, the wait counts from the first failure.
    let (sent, turn) = read_again(&feed, None, false);
    assert_eq!(sent, 0);
    let first = turn.unwrap().deferred.unwrap();
    assert_eq!(first.since, first.tried);
    let almost = TURN_REPLY_TTL - Duration::from_secs(30);
    let (sent, turn) = read_again(&feed, Some(almost), false);
    assert_eq!(sent, 0);
    let again = turn.unwrap().deferred.unwrap();
    assert!(again.tried - again.since >= almost);
    // At its end every reply with its text is posted, and only a turn that is done ends.
    let (sent, turn) = read_again(&feed, Some(TURN_REPLY_TTL), false);
    assert_eq!((sent, turn.is_none()), (2, true));
    let (sent, turn) = read_again(&feed, Some(TURN_REPLY_TTL), true);
    assert!(sent == 2 && turn.unwrap().deferred.is_none());
    // Not where the worker took another prompt since: they may answer that one.
    let mut theirs = listed(&[], "something else", "owner");
    theirs["prompt"] = json!("1-6");
    feed.prompts = vec![theirs];
    let (sent, turn) = read_again(&feed, Some(TURN_REPLY_TTL), false);
    assert_eq!((sent, turn.is_none()), (0, true));
}

#[test]
fn a_turn_whose_transcript_cannot_be_read_waits_and_one_with_nothing_held_does_not() {
    let (_, turn) = read_again(&Reads::default(), None, false);
    assert!(turn.unwrap().deferred.is_some());
    // Tried just now, so not again before the retry interval.
    let waited = Duration::from_secs(100);
    let (_, turn) = read_again(&Reads::default(), Some(waited), false);
    let deferred = turn.unwrap().deferred.unwrap();
    assert!(deferred.tried - deferred.since >= waited);
    // Its transcript was replaced: what was held is gone.
    let reset = Reads {
        messages: read(&[], true),
        ..Reads::default()
    };
    let (_, turn) = read_again(&reset, Some(waited), false);
    assert!(turn.unwrap().deferred.is_none());
}
