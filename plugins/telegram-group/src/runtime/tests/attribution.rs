//! Transcript reply attribution, prompt copy, and finishing-grace tests.

use super::*;

#[test]
fn a_turn_starting_in_the_grace_ends_the_group_turn_and_its_replies_stay_out() {
    let harness = quiet_group_turn_in_grace(Vec::new());

    // Hold the loop in a read during the grace, and write the agent list's change and the
    // transcript's before that read's answer: the loop takes them in one batch.
    let (held_tx, held) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    harness.ctrl_state.lock().hold_next_read = Some((held_tx, release_rx));
    held.recv_timeout(WAIT).unwrap();
    {
        let mut c = harness.ctrl_state.lock();
        c.agents = vec![sample_agent("running", false)];
        owner_sends(&mut c, "another prompt", Some("answer to another prompt"));
    }
    harness.emit_event(3, Event::Agents);
    harness.emit_event(
        4,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    release.send(()).unwrap();

    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && harness.persisted_turns() != 0
        && harness.bot_state.lock().sent_messages.is_empty()
    {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    let ended = harness.persisted_turns() == 0;
    harness.finish();

    assert!(sent.is_empty(), "{sent:?}");
    assert!(ended, "the group turn must end");
}

#[test]
fn replies_after_a_later_prompt_stay_out_of_the_group_though_its_turn_was_never_seen() {
    let harness = quiet_group_turn_in_grace(Vec::new());

    // The agent wrote the group's late reply, then took another prompt and answered it,
    // all while it listed idle.
    let reply = |text: &str| {
        json!({
            "owner": false,
            "text": text,
            "ts_ms": 0,
            "key": 100,
            "anchor": vendetta_protocol::reference::reply_anchor(text)
        })
    };
    {
        let mut c = harness.ctrl_state.lock();
        let transcript = c.transcript.as_mut().unwrap();
        transcript.push(reply("late group reply"));
        transcript.push(json!({"owner": true, "text": "another prompt", "ts_ms": 0, "key": 101}));
        transcript.push(reply("answer to another prompt"));
        c.messages
            .push(json!({"id": "m1", "text": "late group reply", "schedule_run": null}));
        c.messages
            .push(json!({"id": "m2", "text": "answer to another prompt", "schedule_run": null}));
    }
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.persisted_turns() != 0 {
        thread::sleep(Duration::from_millis(15));
    }
    let ended = harness.persisted_turns() == 0;
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    let texts: Vec<_> = sent.iter().map(|m| m["text"].clone()).collect();
    assert_eq!(texts, vec![json!("late group reply")]);
    assert!(ended, "the group turn must end");
}

#[test]
fn a_later_prompt_with_the_group_prompts_words_still_ends_the_group_turn() {
    let harness = quiet_group_turn_in_grace(Vec::new());
    {
        let mut c = harness.ctrl_state.lock();
        let same = c.prompts.last().unwrap()["text"].clone();
        let transcript = c.transcript.as_mut().unwrap();
        transcript.push(json!({
            "owner": true,
            "text": same,
            "ts_ms": vendetta_protocol::now_ms(),
            "key": 101
        }));
        transcript.push(history_reply("answer to another prompt"));
        c.messages
            .push(json!({"id": "m2", "text": "answer to another prompt", "schedule_run": null}));
    }
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.persisted_turns() != 0 {
        thread::sleep(Duration::from_millis(15));
    }
    let ended = harness.persisted_turns() == 0;
    let sent = harness.bot_state.lock().sent_messages.clone();
    let limits = harness.ctrl_state.lock().history_limits.clone();
    harness.finish();

    assert!(sent.is_empty(), "{sent:?}");
    assert!(ended, "the group turn must end");
    assert_eq!(limits.first(), Some(&json!(8)));
}

#[test]
fn replies_wait_out_an_unreadable_transcript_and_then_reach_the_group() {
    let harness = quiet_group_turn_in_grace(Vec::new());
    harness.ctrl_state.lock().history_errors = 2;
    assert_eq!(late_reply_sent(harness), vec![json!("late group reply")]);
}

#[test]
fn a_group_prompt_with_a_line_the_worker_quotes_is_still_the_groups() {
    let harness = quiet_group_turn_in_grace_with(
        MockControlState {
            transcript: Some(Vec::new()),
            ..Default::default()
        },
        "@grp_bot quiet task\nVendetta is down: why?\nVendetta sign-in: again?",
        Duration::from_millis(20),
    );
    {
        let c = harness.ctrl_state.lock();
        let shown = &c.transcript.as_ref().unwrap()[0]["text"];
        assert_ne!(
            shown, &c.prompts[0]["text"],
            "the transcript must show it quoted"
        );
    }
    assert_eq!(late_reply_sent(harness), vec![json!("late group reply")]);
}

#[test]
fn a_reply_to_an_earlier_prompt_read_with_the_groups_stays_out_of_the_group() {
    earlier_reply_stays_out(vec![json!({
        "id": "m-other",
        "text": "answer to another prompt",
        "schedule_run": null
    })]);
}

#[test]
fn an_earlier_reply_read_in_pieces_stays_out_of_the_group() {
    let record = "vendetta-part:cmVjb3Jk";
    // Only its last piece names the reply.
    earlier_reply_stays_out(vec![
        json!({"id": format!("{record}:0"), "text": "answer to ", "schedule_run": null,
            "final_reference": null}),
        json!({
            "id": format!("{record}:10"),
            "text": "another prompt",
            "schedule_run": null,
            "final_reference": final_reference("r")
        }),
    ]);
}

/// The transcript holds another prompt and its answer, read in `messages`, when the
/// group's prompt goes in: the group gets only its own answer.
fn earlier_reply_stays_out(messages: Vec<Value>) {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            messages: vec![json!({"id": "m0", "text": "preexisting", "schedule_run": null})],
            transcript: Some(Vec::new()),
            append_reply_on_prompt: Some(
                json!({"id": "m-group", "text": "group answer", "schedule_run": null}),
            ),
            ..Default::default()
        },
        MockBotState::default(),
        json!({
            "token": {"env": "UNUSED"},
            "allowed_user_ids": [42],
            "groups": [{"chat_id": -1001, "title": "^backend-api$"}]
        }),
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().cursor != 1 {
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(
        harness.ctrl_state.lock().cursor,
        1,
        "the loop must baseline"
    );

    // Another prompt and its answer, not yet read when the group's prompt goes in.
    {
        let mut c = harness.ctrl_state.lock();
        let transcript = c.transcript.as_mut().unwrap();
        transcript.push(json!({
            "owner": true,
            "text": "another prompt",
            "ts_ms": vendetta_protocol::now_ms(),
            "key": 50
        }));
        let mut reply = history_reply("answer to another prompt");
        let last = as_final(messages.last().unwrap());
        reply["record"] = last["final_reference"]["record_id"].clone();
        transcript.push(reply);
        c.messages.extend(messages);
    }
    harness.bot_state.lock().updates.push(json!({
        "update_id": 1,
        "message": {
            "message_id": 14,
            "from": {"id": 42, "is_bot": false, "username": "alice"},
            "chat": {"id": -1001, "type": "supergroup"},
            "date": 1700000001,
            "text": "@grp_bot question",
            "entities": [{"type": "mention", "offset": 0, "length": 8}]
        }
    }));
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !harness
            .bot_state
            .lock()
            .sent_messages
            .iter()
            .any(|m| m["text"] == "group answer")
    {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    let texts: Vec<_> = sent.iter().map(|m| m["text"].clone()).collect();
    assert_eq!(texts, vec![json!("group answer")]);
}

#[test]
fn a_command_taken_after_the_groups_prompt_ends_its_turn_before_the_transcript_shows_it() {
    let harness = quiet_group_turn_in_grace(Vec::new());
    let reads_before = {
        let mut c = harness.ctrl_state.lock();
        let entry = listed(&c.listing, "/review", "owner");
        c.listing.push(entry);
        // The answer is in the transcript; the command that asked for it isn't shown yet.
        c.transcript
            .as_mut()
            .unwrap()
            .push(history_reply("review findings"));
        c.messages
            .push(json!({"id": "m-review", "text": "review findings", "schedule_run": null}));
        c.history_reads_at.len()
    };
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    // It reads, and reads again, and posts nothing while it can't tell.
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && harness.ctrl_state.lock().history_reads_at.len() < reads_before + 6
    {
        thread::sleep(Duration::from_millis(15));
    }
    assert!(harness.bot_state.lock().sent_messages.is_empty());
    assert_eq!(harness.persisted_turns(), 1, "the group turn waits");

    // The transcript shows the command where the agent took it.
    {
        let mut c = harness.ctrl_state.lock();
        let transcript = c.transcript.as_mut().unwrap();
        let at = transcript.len() - 1;
        transcript.insert(
            at,
            json!({
                "owner": true,
                "text": "/review",
                "ts_ms": vendetta_protocol::now_ms(),
                "key": NEXT_KEY.fetch_add(1, Ordering::Relaxed)
            }),
        );
    }
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.persisted_turns() != 0 {
        thread::sleep(Duration::from_millis(15));
    }
    let ended = harness.persisted_turns() == 0;
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert!(sent.is_empty(), "{sent:?}");
    assert!(ended, "the group turn must end");
}

#[test]
fn the_owners_copy_of_the_groups_words_sent_just_before_it_is_not_the_groups() {
    let harness = quiet_group_turn_in_grace_with(
        MockControlState {
            transcript: Some(Vec::new()),
            owner_copy_before_prompt: Some("answer to the owner".into()),
            ..Default::default()
        },
        "@grp_bot quiet task",
        Duration::from_millis(20),
    );
    assert_eq!(late_reply_sent(harness), vec![json!("late group reply")]);
}

#[test]
fn the_owners_copy_sent_between_the_reads_before_the_groups_prompt_is_never_posted() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            transcript: Some(Vec::new()),
            owner_copy_after_first_read: Some((
                "[Telegram @alice]: quiet task".into(),
                "answer to the owner".into(),
            )),
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 70,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot quiet task",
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
    // The owner's reply is read once the group's prompt is in.
    let read = || {
        let c = harness.ctrl_state.lock();
        !c.prompts.is_empty() && c.cursor == c.messages.len() && c.history_reads_at.len() >= 2
    };
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && !read() {
        thread::sleep(Duration::from_millis(15));
    }
    {
        let c = harness.ctrl_state.lock();
        assert!(c.owner_copy_after_first_read.is_none());
        assert_eq!(c.cursor, c.messages.len(), "the owner's reply must be read");
    }
    // The loop has dealt with that read once it takes a later event.
    let calls = harness.ctrl_state.lock().list_agents_calls;
    harness.emit_event(2, Event::Agents);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().list_agents_calls == calls {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();
    assert!(sent.is_empty(), "{sent:?}");
}

/// A quiet group turn whose transcript then shows `entries` after the group's prompt, with
/// the `messages` read: whether the turn ended, and what the group was sent.
fn after_the_groups_prompt(
    harness: TestHarness,
    entries: Vec<Value>,
    messages: Vec<Value>,
) -> (bool, Vec<Value>) {
    {
        let mut c = harness.ctrl_state.lock();
        c.transcript.as_mut().unwrap().extend(entries);
        c.messages.extend(messages);
    }
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && harness.persisted_turns() != 0
        && harness.bot_state.lock().sent_messages.is_empty()
    {
        thread::sleep(Duration::from_millis(15));
    }
    let ended = harness.persisted_turns() == 0;
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();
    (ended, sent)
}

#[test]
fn input_the_history_shows_no_prompt_for_ends_the_groups_replies() {
    let harness = quiet_group_turn_in_grace(Vec::new());
    let (ended, sent) = after_the_groups_prompt(
        harness,
        vec![
            json!({
                "owner": true,
                "text": "",
                "ts_ms": vendetta_protocol::now_ms(),
                "key": NEXT_KEY.fetch_add(1, Ordering::Relaxed),
                "hidden": true
            }),
            history_reply("answer to a command"),
        ],
        vec![json!({"id": "m-cmd", "text": "answer to a command", "schedule_run": null})],
    );
    assert!(sent.is_empty(), "{sent:?}");
    assert!(ended, "the group turn must end");
}

/// The listing gains `entry` after the group's prompt, and the transcript a reply the
/// prompt that came after asked for: the group gets none of it while the transcript
/// doesn't show where that prompt went in.
fn a_later_prompt_not_yet_shown_holds_the_reply(harness: TestHarness, entry: Value) {
    let reads_before = {
        let mut c = harness.ctrl_state.lock();
        c.listing.push(entry);
        c.transcript
            .as_mut()
            .unwrap()
            .push(history_reply("answer to another prompt"));
        c.messages.push(
            json!({"id": "m-other", "text": "answer to another prompt", "schedule_run": null}),
        );
        c.history_reads_at.len()
    };
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && harness.ctrl_state.lock().history_reads_at.len() < reads_before + 6
        && harness.bot_state.lock().sent_messages.is_empty()
    {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    let turns = harness.persisted_turns();
    harness.finish();
    assert!(sent.is_empty(), "{sent:?}");
    assert_eq!(turns, 1, "the group turn waits");
}

#[test]
fn a_later_prompt_still_waiting_holds_the_reply() {
    let harness = quiet_group_turn_in_grace(Vec::new());
    let entry = {
        let c = harness.ctrl_state.lock();
        let mut entry = listed(&c.listing, "another prompt", "owner");
        entry["delivery"] = json!("waiting");
        entry
    };
    a_later_prompt_not_yet_shown_holds_the_reply(harness, entry);
}

#[test]
fn a_later_prompt_with_the_words_of_one_before_the_groups_holds_the_reply() {
    let harness = quiet_group_turn_in_grace_with(
        MockControlState {
            transcript: Some(Vec::new()),
            prompt_before_ours: Some("another prompt".into()),
            ..Default::default()
        },
        "@grp_bot quiet task",
        Duration::from_millis(20),
    );
    let entry = listed(
        &harness.ctrl_state.lock().listing,
        "another prompt",
        "owner",
    );
    a_later_prompt_not_yet_shown_holds_the_reply(harness, entry);
}

#[test]
fn an_idle_agents_turn_is_read_again_later_each_time() {
    let retry = Duration::from_millis(100);
    let harness = quiet_group_turn_in_grace_with(
        MockControlState {
            transcript: Some(Vec::new()),
            ..Default::default()
        },
        "@grp_bot quiet task",
        retry,
    );
    let ctrl = harness.ctrl_state.clone();
    let reads_before = {
        let mut c = ctrl.lock();
        c.history_errors = 2;
        c.history_reads_at.len()
    };
    assert_eq!(late_reply_sent(harness), vec![json!("late group reply")]);

    let reads = ctrl.lock().history_reads_at[reads_before..].to_vec();
    assert!(reads.len() >= 3, "{} reads", reads.len());
    let gaps = [reads[1] - reads[0], reads[2] - reads[1]];
    assert!(gaps[0] >= retry && gaps[1] >= 2 * retry, "{gaps:?}");
}

#[test]
fn a_transcript_clock_behind_the_hosts_still_shows_the_groups_prompt() {
    let lag = 60_000;
    let harness = quiet_group_turn_in_grace_with(
        MockControlState {
            transcript: Some(vec![json!({
                "owner": true,
                "text": "an earlier prompt",
                "ts_ms": vendetta_protocol::now_ms() - lag,
                "key": 50
            })]),
            transcript_clock_lag_ms: lag,
            ..Default::default()
        },
        "@grp_bot quiet task",
        Duration::from_millis(20),
    );
    assert_eq!(late_reply_sent(harness), vec![json!("late group reply")]);
}

#[test]
fn a_turn_done_at_submit_posts_what_it_wrote_between_the_reads() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            append_reply_on_prompt: Some(
                json!({"id": "m1", "text": "part one", "schedule_run": null}),
            ),
            append_after_reply_read: Some(
                json!({"id": "m2", "text": "part two", "schedule_run": null}),
            ),
            ..Default::default()
        },
        MockBotState {
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 13,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot quick",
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
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.len() < 2 {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    let texts: Vec<_> = sent.iter().map(|m| m["text"].clone()).collect();
    assert_eq!(texts, vec![json!("part one"), json!("part two")]);
}

#[test]
fn prompt_after_a_poll_error_reaches_the_agent_and_approval_stays_out_of_the_group() {
    let harness = TestHarness::start(
        MockControlState {
            agents: vec![sample_agent("input", false)],
            ..Default::default()
        },
        MockBotState {
            fail_get_updates_remaining: 1,
            updates: vec![json!({
                "update_id": 1,
                "message": {
                    "message_id": 70,
                    "from": {"id": 42, "is_bot": false, "username": "alice"},
                    "chat": {"id": -1001, "type": "supergroup"},
                    "date": 1700000001,
                    "text": "@grp_bot after the error",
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
    while Instant::now() < deadline && harness.ctrl_state.lock().prompts.is_empty() {
        thread::sleep(Duration::from_millis(15));
    }
    // The agent asks the owner for approval: the owner's own alert covers it.
    let lists_before = harness.ctrl_state.lock().list_agents_calls;
    harness.ctrl_state.lock().agents = vec![sample_agent("approval", false)];
    harness.emit_event(1, Event::Agents);
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.ctrl_state.lock().list_agents_calls == lists_before {
        thread::sleep(Duration::from_millis(15));
    }
    let prompts = harness.ctrl_state.lock().prompts.clone();
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();

    assert_eq!(prompts.len(), 1);
    assert!(sent.is_empty(), "{sent:?}");
}

#[test]
fn an_answer_read_in_pieces_reaches_the_group_whole() {
    let harness = quiet_group_turn_in_grace(Vec::new());
    {
        let mut c = harness.ctrl_state.lock();
        let mut reply = history_reply("part one, part two");
        reply["record"] = json!("r");
        c.transcript.as_mut().unwrap().push(reply);
        let piece = |at: usize, text: &str, reference: Value| {
            json!({
                "id": format!("vendetta-part:cmVjb3Jk:{at}"), "text": text,
                "schedule_run": null, "final_reference": reference
            })
        };
        c.messages.push(piece(0, "part one,", Value::Null));
        c.messages.push(piece(9, "part two", final_reference("r")));
    }
    harness.emit_event(
        3,
        Event::Transcript {
            process_key: "proc-1".into(),
        },
    );
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline && harness.bot_state.lock().sent_messages.len() < 2 {
        thread::sleep(Duration::from_millis(15));
    }
    let sent = harness.bot_state.lock().sent_messages.clone();
    harness.finish();
    let texts: Vec<_> = sent.iter().map(|m| m["text"].clone()).collect();
    assert_eq!(texts, vec![json!("part one,"), json!("part two")]);
}

/// A sandbox's and another worker's prompts name where they run before the
/// count this order is of.
#[test]
fn prompts_are_in_order_wherever_their_agent_runs() {
    let order = crate::runtime::delivery::listed_order;
    for place in ["", "shop:", "00112233aabbccdd/", "00112233aabbccdd/shop:"] {
        let at = |id: &str| order(&format!("{place}{id}"));
        assert_eq!(at("5f-9"), Some((0x5f, 9)), "{place}");
        assert!(
            at("5f-9") < at("5f-10") && at("5f-10") < at("60-1"),
            "{place}"
        );
        assert_eq!(at("kept-3"), None, "{place}");
    }
}
