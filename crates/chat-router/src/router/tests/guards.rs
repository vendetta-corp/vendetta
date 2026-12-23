//! Input guards: identity, deduplication, uncertainty, provisional identities, native queue, and state files.

use super::*;

#[test]
fn input_rechecks_state_and_identity_before_it_is_sent() {
    for race in ["approval", "unknown", "restart", "duplicate"] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let mut changed = agent(if matches!(race, "approval" | "unknown") {
            race
        } else {
            "idle"
        });
        if race == "restart" {
            changed["id"] = json!("replacement");
            changed["process_key"] = json!("new-process");
        }
        let mut agents = vec![changed.clone()];
        if race == "duplicate" {
            changed["id"] = json!("duplicate");
            agents.push(changed);
        }
        harness.lock().change_before_send = Some((2, agents));
        update(&mut router, &harness, 1, "owner input", false);
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{race}");
        assert!(
            !harness
                .lock()
                .sent
                .iter()
                .any(|message| message["text"] == "UNTRUSTED TERMINAL DATA")
        );
    }
}

/// A Stop the worker refused sent nothing: the owner reads the worker's
/// reason, nothing is left uncertain, and the chat goes on.
#[test]
fn a_refused_stop_says_why_and_settles() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    for (sequence, reason, says) in [
        (1, "screen_unread", "or stop it in the terminal."),
        (2, "harness_unavailable", "or stop it in the terminal."),
        (3, "busy", "try again shortly"),
        (4, "unavailable", "its turn may have just ended."),
    ] {
        harness.lock().refuse_interrupt = Some(reason);
        update(&mut router, &harness, sequence, "/stop", false);
        router.tick().unwrap();
        let said = harness.lock().sent.last().unwrap()["text"].to_string();
        assert!(
            said.contains("Not interrupted: ") && said.contains(says),
            "{said}"
        );
        assert!(router.state.topics[0].pending.is_none());
    }
    assert!(
        !harness
            .lock()
            .sent
            .iter()
            .any(|sent| sent["text"].to_string().contains("uncertain"))
    );
    harness.lock().refuse_interrupt = None;
    update(&mut router, &harness, 5, "/stop", false);
    router.tick().unwrap();
    let said = harness.lock().sent.last().unwrap()["text"].to_string();
    assert!(said.contains("Interrupt sent"), "{said}");
}

#[test]
fn a_message_to_an_unknown_agent_is_refused_with_what_its_detail_says() {
    for (detail, says) in [
        (
            "Takes messages once its first prompt is typed",
            "Nothing was submitted. Takes messages once its first prompt is typed.",
        ),
        // A native bridge's marker is no reason.
        ("claude-native-unknown", "Agent state is unknown."),
        ("", "Agent state is unknown."),
    ] {
        let (_directory, harness, mut router) = fixture("unknown");
        harness.lock().agents[0]["detail"] = json!(detail);
        router.tick().unwrap();
        update(&mut router, &harness, 1, "hello", false);
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty());
        let sent = sent_text(&harness);
        assert!(sent.iter().any(|text| text.starts_with(says)), "{sent:?}");
        assert!(
            !sent.iter().any(|text| text.contains("-native-")),
            "{sent:?}"
        );
    }
    // One that went unknown after the chat read it: the worker's refusal says it.
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().input_receipt = Some(json!({"id": "live-a", "submitted": false,
        "rejected": true, "reason": "unknown_state", "message": "Type its first prompt there."}));
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    let sent = sent_text(&harness);
    let says = "Nothing was submitted. Type its first prompt there.";
    assert!(sent.iter().any(|text| text == says), "{sent:?}");
}

#[test]
fn stop_requires_running_and_never_approves() {
    for state in ["idle", "input", "approval", "unknown", "running"] {
        let (_directory, harness, mut router) = fixture(state);
        router.tick().unwrap();
        update(&mut router, &harness, 1, "/stop", false);
        router.tick().unwrap();
        let calls = mutations(&harness);
        assert_eq!(calls.len(), usize::from(state == "running"), "{state}");
        if state == "running" {
            assert_eq!(calls[0].0, "interrupt_agent");
        }
    }
}

#[test]
fn a_refused_stop_says_why_and_leaves_the_chat_free() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().refuse_interrupt = Some("background_only");
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    let sent = sent_text(&harness);
    let says = "Not interrupted: No turn is running, only work left in the background. Stop here only interrupts a turn; to end that work, stop the agent from the app or the chooser.";
    assert_eq!(sent.last().map(String::as_str), Some(says), "{sent:?}");
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn input_is_deduplicated_across_router_and_control_lifetimes() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    update(&mut router, &harness, 42, "PRIVATE TEST PROMPT", false);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    let raw = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!raw.contains("PRIVATE TEST PROMPT"));
    assert!(!raw.contains("live-a"));
    drop(router);
    harness.lock().agents[0]["id"] = json!("new-control-handle");
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    update(&mut resumed, &harness, 43, "next input", false);
    resumed.tick().unwrap();
    assert_eq!(mutations(&harness)[1].1["id"], "new-control-handle");
}

// Owner, 2026-12-02: a /compact the agent took longer to settle than its
// delivery check locked the chat for 15 minutes. An unconfirmed prompt now
// marks its own message, is never resent, and the next goes to the live agent.
#[test]
fn unconfirmed_input_marks_its_message_and_never_blocks_the_next() {
    for telegram in [true, false] {
        unconfirmed_input_on(telegram);
    }
}

fn unconfirmed_input_on(telegram: bool) {
    let (_directory, harness, mut router) = platform_fixture("idle", telegram);
    router.tick().unwrap();
    harness.lock().fail_input = true;
    update(&mut router, &harness, 1, "/compact", false);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    {
        let harness = harness.lock();
        // Only owner chats mark the owner's message.
        if telegram {
            let (_, message, outcome) = harness.acknowledgments.last().unwrap();
            assert_eq!(
                (message.as_str(), *outcome),
                ("owner-message-1", InputOutcome::Rejected)
            );
        }
        assert!(
            harness
                .sent
                .iter()
                .any(|message| message["text"] == crate::router::input::UNCONFIRMED)
        );
    }
    harness.lock().fail_input = false;
    update(&mut router, &harness, 2, "another message", false);
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1["text"], "another message");
    if telegram {
        let harness = harness.lock();
        let (_, message, outcome) = harness.acknowledgments.last().unwrap();
        assert_eq!(
            (message.as_str(), *outcome),
            ("owner-message-2", InputOutcome::Accepted)
        );
    }
}

// A restart while a prompt was sent leaves its fence: settled at the first
// look, told once, never resent, and the chat takes the next message.
#[test]
fn unconfirmed_input_left_by_a_restart_settles_at_once_without_replay() {
    for telegram in [true, false] {
        restart_left_input_on(telegram);
    }
}

fn restart_left_input_on(telegram: bool) {
    let (directory, harness, mut router) = platform_fixture("idle", telegram);
    router.tick().unwrap();
    router.state.topics[0].pending = Some(Pending::Input { sequence: 1 });
    router.state.offset = Some(2);
    router.persist().unwrap();
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert!(resumed.state.topics[0].pending.is_none());
    assert!(mutations(&harness).is_empty());
    update(&mut resumed, &harness, 2, "another message", false);
    resumed.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn baseline_suppresses_history_and_exit_drains_all_final_pages() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().batches.insert(
        None,
        batch("baseline", &[("historical", "OLD REPLY")], false),
    );
    router.tick().unwrap();
    assert!(replies(&harness).is_empty());
    {
        let mut harness = harness.lock();
        harness.agents.clear();
        for page in 0..6 {
            let previous = if page == 0 {
                "baseline".into()
            } else {
                format!("page-{page}")
            };
            harness.batches.insert(
                Some(previous),
                batch(
                    &format!("page-{}", page + 1),
                    &[(&format!("message-{page}"), &format!("final-{page}"))],
                    page < 5,
                ),
            );
        }
    }
    router.tick().unwrap();
    assert_eq!(
        replies(&harness),
        ["final-0", "final-1", "final-2", "final-3"]
    );
    assert!(!router.state.topics[0].closed);
    router.tick().unwrap();
    assert_eq!(
        replies(&harness),
        [
            "final-0", "final-1", "final-2", "final-3", "final-4", "final-5"
        ]
    );
    assert!(router.state.topics[0].closed);
}

/// Its agent gone from the listing, a reply still held back keeps the chat
/// open; the read once the process has ended gives it, and the chat ends.
#[test]
fn an_exited_agents_chat_ends_with_the_reply_that_was_held_back() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents.clear();
        let mut held = batch("baseline", &[], false);
        held["held_until_ms"] = json!(i64::MAX);
        harness.batches.insert(Some("baseline".into()), held);
    }
    router.tick().unwrap();
    assert!(!router.state.topics[0].closed);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("end", &[("last", "LAST")], false),
    );
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["LAST"]);
    assert!(router.state.topics[0].closed);
}

/// Its handle finds only a listed agent where it ran elsewhere.
#[test]
fn an_exited_agents_chat_reads_on_by_its_history_entry() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        let mut entry = harness.agents.remove(0);
        entry["id"] = json!("archive-a");
        entry["exited"] = json!(true);
        harness.history = vec![entry];
        harness.calls.clear();
    }
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
    let harness = harness.lock();
    let mut reads = harness
        .calls
        .iter()
        .filter(|(name, _)| name == "read_agent_messages")
        .peekable();
    assert!(reads.peek().is_some());
    assert!(reads.all(|(_, args)| args["id"] == "archive-a"));
}

/// Its handle went with the router that listed it: the history names it.
#[test]
fn an_agent_that_exited_while_the_router_was_down_leaves_its_last_reply() {
    let (directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    drop(router);
    {
        let mut harness = harness.lock();
        let mut entry = harness.agents.remove(0);
        entry["id"] = json!("archive-a");
        entry["exited"] = json!(true);
        // Another process went on with the conversation, and exited too.
        entry["process_key"] = json!("process-resumed");
        harness.history = vec![entry];
        harness.batches.insert(
            Some("baseline".into()),
            batch("end", &[("last", "LAST")], false),
        );
        harness.calls.clear();
    }
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["LAST"]);
    assert!(router.state.topics[0].closed);
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, args)| name == "read_agent_messages" && args["id"] == "archive-a")
    );
}

#[test]
fn partial_chunk_delivery_resumes_exactly_without_replaying_sent_chunks() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let text = (0..20)
        .map(|index| format!("chunk-{index}"))
        .collect::<Vec<_>>()
        .join("|");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("reply", &text)], false),
    );
    router.tick().unwrap();
    assert_eq!(replies(&harness).len(), CHUNKS_PER_DRAIN);
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert_eq!(
        replies(&harness),
        (0..20)
            .map(|index| format!("chunk-{index}"))
            .collect::<Vec<_>>()
    );
    assert!(resumed.state.topics[0].progress.is_empty());
    assert_eq!(resumed.state.topics[0].cursor.as_deref(), Some("finished"));
}

#[test]
fn uncertain_reply_and_create_are_never_replayed() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("reply", "FINAL TEST REPLY")], false),
        );
        harness.fail_send_at = Some(harness.send_attempts + 1);
    }
    router.tick().unwrap();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { chunk: 0, .. })
    ));
    let attempts = harness.lock().send_attempts;
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    let _ = resumed.tick();
    assert_eq!(harness.lock().send_attempts, attempts);
    assert!(
        !fs::read_to_string(directory.path().join("state.json"))
            .unwrap()
            .contains("FINAL TEST REPLY")
    );

    let (directory, harness, mut router) = fixture("idle");
    harness.lock().fail_create = true;
    router.tick().unwrap();
    drop(router);
    harness.lock().fail_create = false;
    let mut resumed = reopen(&directory, &harness);
    let _ = resumed.tick();
    assert_eq!(harness.lock().creates, 1);
    assert!(matches!(
        resumed.state.topics[0].pending,
        Some(Pending::Create)
    ));
}

#[test]
fn unidentified_omp_processes_do_not_create_duplicate_topics() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    let mut unidentified = agent("unknown");
    unidentified["id"] = json!("other-process");
    unidentified["process_key"] = json!("process-b");
    unidentified["conversation_key"] = json!("process-b");
    unidentified["session_id"] = json!("");
    harness.lock().agents.push(unidentified);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().creates,
        1,
        "A process without a conversation created a lookalike topic"
    );
    harness.lock().agents = vec![agent("idle")];
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].destination, destination);
    assert!(!router.state.topics[0].closed);

    let mut unresolved = agent("unknown");
    unresolved["session_id"] = json!("");
    unresolved["conversation_key"] = json!("process-a");
    harness.lock().agents = vec![unresolved];
    router.tick().unwrap();
    assert_eq!(
        harness.lock().creates,
        1,
        "Temporary identity loss created a second topic"
    );
    assert!(!router.state.topics[0].closed);
    let mut different_conversation = agent("idle");
    different_conversation["id"] = json!("second-conversation");
    different_conversation["process_key"] = json!("process-b");
    different_conversation["conversation_key"] = json!("conversation-b");
    different_conversation["session_id"] = json!("session-b");
    harness.lock().agents = vec![agent("idle"), different_conversation];
    router.tick().unwrap();
    assert_eq!(
        harness.lock().creates,
        2,
        "Distinct identified conversations must not merge by title"
    );
    assert_eq!(router.state.topics[0].destination, destination);
}

#[test]
fn provisional_identity_upgrades_and_resumed_conversation_reuses_topic_cursor() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut harness = harness.lock();
        harness.agents[0]["session_id"] = json!("");
        harness.agents[0]["conversation_key"] = json!("process-a");
    }
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 0);
    assert!(router.state.topics.is_empty());
    harness.lock().agents = vec![agent("idle")];
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    let destination = router.state.topics[0].destination.clone();
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    harness.lock().agents.clear();
    router.tick().unwrap();
    let cursor = router.state.topics[0].cursor.clone();
    let mut live = agent("idle");
    live["id"] = json!("resumed");
    live["process_key"] = json!("process-b");
    live["title"] = json!("Resumed worker");
    harness.lock().agents = vec![live];
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].cursor, cursor);
    assert_eq!(router.state.topics[0].destination, destination);
    assert_eq!(harness.lock().creates, 1);
    assert!(!router.state.topics[0].closed);
}

#[test]
fn process_only_provider_identity_still_promotes_in_place() {
    let (_directory, harness, mut router) = fixture("idle");
    let mut provisional = agent("idle");
    provisional["provider"] = json!("opencode");
    provisional["session_id"] = json!("");
    provisional["conversation_key"] = json!("process-a");
    harness.lock().agents = vec![provisional.clone()];
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    provisional["session_id"] = json!("session-a");
    provisional["conversation_key"] = json!("conversation-a");
    harness.lock().agents = vec![provisional];
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(router.state.topics[0].destination, destination);
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
}

#[test]
fn discovery_failure_and_duplicate_identities_never_close_or_control_topics() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().fail_discovery = true;
    assert!(router.tick().is_err());
    assert!(!router.state.topics[0].closed);
    {
        let mut harness = harness.lock();
        harness.fail_discovery = false;
        let mut duplicate = agent("idle");
        duplicate["id"] = json!("other");
        harness.agents.push(duplicate);
    }
    update(&mut router, &harness, 1, "ambiguous input", false);
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    assert!(!router.state.topics[0].closed);
}

#[test]
fn native_queue_requires_an_authorized_live_omp_topic_without_questions() {
    for blocked in [
        "root",
        "empty",
        "codex",
        "claude",
        "opencode",
        "agy",
        "approval",
        "unknown",
        "question",
        "native-question",
        "unauthorized",
        "replacement",
    ] {
        let (_directory, harness, mut router) = fixture("running");
        match blocked {
            "codex" | "claude" | "opencode" | "agy" => {
                harness.lock().agents[0]["provider"] = json!(blocked);
            }
            "approval" | "unknown" => harness.lock().agents[0]["state"] = json!(blocked),
            "question" | "native-question" => {
                pending_question(&harness);
                if blocked == "native-question" {
                    harness.lock().agents[0]["question_pending"] = json!(false);
                }
            }
            _ => {}
        }
        configure_master(&harness, &mut router);
        router.tick().unwrap();
        if blocked == "replacement" {
            let mut replacement = agent("running");
            replacement["id"] = json!("replacement");
            replacement["process_key"] = json!("replacement-process");
            harness.lock().change_before_send = Some((1, vec![replacement]));
        }
        let text = match blocked {
            "empty" => "/queue   ",
            _ => "/queue private follow-up",
        };
        update(&mut router, &harness, 1, text, blocked == "root");
        if blocked == "unauthorized" {
            harness.lock().updates.last_mut().unwrap().3 = false;
        }
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{blocked}");
        assert!(
            harness
                .lock()
                .calls
                .iter()
                .all(|(name, _)| name != "answer_question"),
            "{blocked}"
        );
    }
    for state in ["idle", "input", "running"] {
        let (_directory, harness, mut router) = fixture(state);
        router.tick().unwrap();
        update(
            &mut router,
            &harness,
            1,
            "/queue Follow up after this turn.\nKeep this line.",
            false,
        );
        router.tick().unwrap();
        let submitted = mutations(&harness);
        assert_eq!(submitted.len(), 1, "{state}");
        assert_eq!(submitted[0].0, "send_message", "{state}");
        assert_eq!(submitted[0].1["id"], "live-a");
        assert_eq!(
            submitted[0].1["text"],
            "/queue Follow up after this turn.\nKeep this line."
        );
        assert!(router.state.topics[0].pending.is_none());
    }
}

#[test]
fn unconfirmed_native_queue_never_replays_or_persists_the_prompt() {
    let (directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().fail_input = true;
    update(
        &mut router,
        &harness,
        1,
        "/queue private-queued-prompt-sentinel",
        false,
    );
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(
        !fs::read_to_string(directory.path().join("state.json"))
            .unwrap()
            .contains("private-queued-prompt-sentinel")
    );
    drop(router);
    harness.lock().fail_input = false;
    let mut resumed = reopen(&directory, &harness);
    update(&mut resumed, &harness, 2, "/queue another prompt", false);
    resumed.tick().unwrap();
    // Never resent; the next goes through.
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1["text"], "/queue another prompt");
}

#[test]
fn commands_work_without_master_and_unknown_providers_are_ignored() {
    let (_directory, harness, mut router) = fixture("idle");
    // Unknown discovery metadata must not poison recognized-agent routing.
    harness
        .lock()
        .agents
        .push(json!({"provider":"unknown-provider"}));
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/agents", true);
    update(&mut router, &harness, 2, "root text", true);
    update(&mut router, &harness, 3, "/read", false);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    let harness = harness.lock();
    assert_eq!(harness.creates, 1);
    assert!(
        harness
            .sent
            .iter()
            .any(|value| value["text"].as_str().unwrap().contains("Worker [omp]"))
    );
    assert!(harness.sent.iter().any(|value| {
        value["text"]
            .as_str()
            .unwrap()
            .contains("There is no Master here")
    }));
    assert!(harness.sent.iter().any(|value| {
        value["text"]
            .as_str()
            .unwrap()
            .starts_with("Terminal snapshot (untrusted; read-only")
    }));
}

#[test]
fn root_master_requires_a_unique_master_until_it_is_sent() {
    let (_directory, harness, mut router) = fixture("idle");
    configure_master(&harness, &mut router);
    router.tick().unwrap();
    update(&mut router, &harness, 1, "first root input", true);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    let mut another = agent("idle");
    another["id"] = json!("second");
    another["conversation_key"] = json!("conversation-b");
    another["process_key"] = json!("process-b");
    make_master(&mut another);
    let mut master = agent("idle");
    make_master(&mut master);
    harness.lock().change_before_send = Some((2, vec![master, another]));
    update(&mut router, &harness, 2, "racing root input", true);
    // Refused before anything was sent: settled, the router goes on.
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert!(router.state.update.is_none());
}

#[test]
fn stop_flag_between_the_listing_and_the_send_prevents_input() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        let agents = h.agents.clone();
        h.change_before_send = Some((2, agents));
        h.stop_after_listings = Some(router.stop.clone());
    }
    update(&mut router, &harness, 1, "do not send", false);
    assert!(router.tick().is_err());
    assert!(mutations(&harness).is_empty());
}

#[test]
fn corrupt_mismatched_symlink_and_oversized_state_are_preserved() {
    use std::os::unix::fs::symlink;
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let path = directory.path().join("state.json");
    let valid = fs::read(&path).unwrap();
    drop(router);
    for content in [
        b"{broken".to_vec(),
        {
            let mut value: Value = serde_json::from_slice(&valid).unwrap();
            value["owner"] = json!("different-owner");
            serde_json::to_vec(&value).unwrap()
        },
        vec![b' '; MAX_STATE_BYTES as usize + 1],
    ] {
        fs::write(&path, &content).unwrap();
        let result = Router::open(
            path.clone(),
            Backend::script(|_, _| unreachable!()),
            Box::new(FakeTransport(harness.clone())),
            false,
            Arc::new(AtomicBool::new(false)),
            None,
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), content);
    }
    fs::remove_file(&path).unwrap();
    let target = directory.path().join("target");
    fs::write(&target, &valid).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, &path).unwrap();
    assert!(StateFile::open(path).is_err());
    assert_eq!(fs::read(target).unwrap(), valid);
}

#[test]
fn external_state_repair_is_not_overwritten_and_blocks_future_mutations() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let path = directory.path().join("state.json");
    fs::write(&path, b"external repair in progress").unwrap();
    update(&mut router, &harness, 1, "never submit", false);
    assert!(router.tick().is_err());
    assert!(mutations(&harness).is_empty());
    assert_eq!(fs::read(&path).unwrap(), b"external repair in progress");
    assert!(router.tick().is_err());
}

#[test]
fn a_prompt_refused_before_anything_was_sent_never_stops_the_router() {
    let (_directory, harness, mut router) = fixture("idle");
    // Its transcript cannot be read, as another worker's agent through the coordinator.
    harness.lock().fail_messages = true;
    let _ = router.tick();
    assert!(router.state.topics[0].cursor.is_none());
    update(&mut router, &harness, 1, "from the phone", false);
    router
        .tick()
        .expect("one agent that cannot be checked stops nothing");
    assert!(mutations(&harness).is_empty(), "nothing was sent");
    assert!(router.state.update.is_none(), "the update is settled");
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.starts_with("Nothing was sent: ")
                && !text.contains("uncertain")
                && !text.contains(".rs")),
        "{:?}",
        sent_texts(&harness)
    );
    // Readable again, the next prompt goes, once.
    harness.lock().fail_messages = false;
    update(&mut router, &harness, 2, "again", false);
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].1["text"], "again");
}
