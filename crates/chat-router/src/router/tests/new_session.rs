//! /new: resetting a worker's or the Master's conversation in place.

use super::*;

fn reset_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    configure_master(&harness, &mut router);
    {
        let mut h = harness.lock();
        h.agents[0]["process_key"] = json!(vendetta_protocol::process_key(
            "owned-socket",
            "omp",
            123,
            "456"
        ));
        h.agents[0]["tmux_session_id"] = json!("$1");
        h.agents[0]["window"] = json!("@1");
        h.agents[0]["pane"] = json!("%1");
        h.reset_state_path = Some(directory.path().join("state.json"));
    }
    router.tick().unwrap();
    (directory, harness, router)
}

fn reset_agent(harness: &Arc<Mutex<Harness>>) -> Value {
    let mut next = harness.lock().agents[0].clone();
    next["id"] = json!("live-new");
    next["conversation_key"] = json!("conversation-new");
    next["session_id"] = json!("session-new");
    next
}

#[test]
fn claude_reset_commands_are_local_only_without_mutation_or_pending_intent() {
    for master in [false, true] {
        for text in ["/new", "/clear", "/new argument", "/clear argument"] {
            let (_directory, harness, mut router) = platform_fixture("idle", true);
            harness.lock().agents[0]["provider"] = json!("claude");
            if master {
                configure_master(&harness, &mut router);
            }
            router.tick().unwrap();
            let destination = router.state.topics[0].destination.clone();
            let conversation = router.state.topics[0].conversation_key.clone();
            update(&mut router, &harness, 1, text, master);
            router.tick().unwrap();
            assert!(router.state.topics[0].pending.is_none());
            assert_eq!(router.state.topics[0].destination, destination);
            assert_eq!(router.state.topics[0].conversation_key, conversation);
            assert!(mutations(&harness).is_empty());
            assert_eq!(harness.lock().acknowledgments.len(), 1);
            assert_eq!(harness.lock().acknowledgments[0].2, InputOutcome::Rejected);
        }
    }
}

#[test]
fn master_reset_keeps_destination_and_followup_uses_new_session_after_restart() {
    for root in [false, true] {
        let (directory, harness, mut router) = reset_fixture();
        let destination = router.state.topics[0].destination.clone();
        let process = router.state.topics[0].process_key.clone();
        let next = reset_agent(&harness);
        harness.lock().after_reset = Some(vec![next]);
        update(&mut router, &harness, 1, "/new", root);
        router.tick().unwrap();
        let reset_destination = if root {
            super::super::tests::destination(None)
        } else {
            destination.clone().unwrap()
        };
        assert_eq!(
            harness.lock().acknowledgments,
            [(
                reset_destination,
                "owner-message-1".into(),
                InputOutcome::Accepted
            )]
        );
        assert!(matches!(
            router.state.topics[0].pending,
            Some(Pending::ConversationReset { .. })
        ));
        drop(router);
        let mut router = open(
            directory.path().join("state.json"),
            harness.clone(),
            true,
            Arc::new(AtomicBool::new(false)),
        );
        let _ = router.tick();
        assert_eq!(harness.lock().acknowledgments.len(), 1);
        assert_eq!(router.state.topics.len(), 1);
        assert_eq!(router.state.topics[0].destination, destination);
        assert_eq!(router.state.topics[0].process_key, process);
        assert_eq!(router.state.topics[0].conversation_key, "conversation-new");
        assert!(router.state.topics[0].pending.is_none());
        assert_eq!(router.state.offset, Some(2));
        update(&mut router, &harness, 2, "follow-up", false);
        router.tick().unwrap();
        let calls = mutations(&harness);
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0].1,
            json!({"id":"live-a","text":"/new","require_idle":true})
        );
        assert_eq!(calls[1].1["id"], "live-new");
        assert_eq!(calls[1].1["text"], "follow-up");
        assert_eq!(harness.lock().creates, 1);
        assert!(resume_calls(&harness).is_empty());
    }
}

#[test]
fn worker_reset_keeps_destination_and_followup_uses_new_session_after_restart() {
    let (directory, harness, mut router) = reset_fixture();
    // A chat in Chats beside the Master's place: reset as any agent is.
    harness.lock().agents[0]["master"] = json!(false);
    let destination = router.state.topics[0].destination.clone();
    let process = router.state.topics[0].process_key.clone();
    let next = reset_agent(&harness);
    harness.lock().after_reset = Some(vec![next]);
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    drop(router);
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        true,
        Arc::new(AtomicBool::new(false)),
    );
    // The pending checkpoint holds its own topic; messaging stays available.
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].destination, destination);
    assert_eq!(router.state.topics[0].process_key, process);
    assert_eq!(router.state.topics[0].conversation_key, "conversation-new");
    update(&mut router, &harness, 2, "worker follow-up", false);
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1["id"], "live-new");
    assert_eq!(calls[1].1["text"], "worker follow-up");
    assert_eq!(harness.lock().creates, 1);
    assert!(resume_calls(&harness).is_empty());
}

/// A link made before the old conversation had its session is not the new
/// one's, though the chat goes on as it.
#[test]
fn a_reset_chat_leaves_the_early_keys_of_the_conversation_it_was() {
    let (_directory, harness, mut router) = reset_fixture();
    {
        let mut h = harness.lock();
        h.agents[0]["master"] = json!(false);
        h.agents[0]["early_keys"] = json!(["early"]);
    }
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].early_keys, ["early"]);
    let mut next = reset_agent(&harness);
    next.as_object_mut().unwrap().remove("early_keys");
    harness.lock().after_reset = Some(vec![next]);
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].conversation_key, "conversation-new");
    assert_eq!(router.state.topics[0].early_keys, [""; 0]);
}

/// The reset topic reads the new conversation: an answer of the old one still
/// held back would never show.
#[test]
fn a_reset_waits_for_the_last_answer() {
    let (_directory, harness, mut router) = reset_fixture();
    let next = reset_agent(&harness);
    let cursor = router.state.topics[0].cursor.clone();
    {
        let mut h = harness.lock();
        h.after_reset = Some(vec![next]);
        // It checks the state a first request leaves.
        h.reset_state_path = None;
        let mut held = batch(cursor.as_deref().unwrap(), &[], false);
        held["held_until_ms"] = json!(i64::MAX);
        h.batches.insert(cursor.clone(), held);
    }
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(harness.lock().acknowledgments[0].2, InputOutcome::Rejected);
    harness
        .lock()
        .batches
        .insert(cursor, batch("end", &[("last", "LAST")], false));
    update(&mut router, &harness, 2, "/new", false);
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["LAST"]);
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn worker_reset_uncertainty_blocks_replay_not_other_workers_in_the_project() {
    let (directory, harness, mut router) = reset_fixture();
    router.has_master = false;
    harness.lock().agents[0]["master"] = json!(false);
    harness.lock().fail_input = true;
    update(&mut router, &harness, 1, "/new", false);
    assert!(router.tick().is_err());
    drop(router);
    harness.lock().fail_input = false;
    let mut router = reopen(&directory, &harness);
    let mut other = reset_agent(&harness);
    other["process_key"] = json!("other-process");
    other["pane"] = json!("%2");
    harness.lock().agents.push(other);
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 2);
    for (sequence, text) in [(2, "/new"), (3, "follow-up")] {
        update(&mut router, &harness, sequence, text, false);
        let _ = router.tick();
    }
    assert_eq!(mutations(&harness).len(), 1);
    assert!(resume_calls(&harness).is_empty());
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    assert!(router.state.topics[0].pending.is_some());
}

#[test]
fn master_reset_uncertain_submission_never_replays_or_restores_previous_session() {
    let (directory, harness, mut router) = reset_fixture();
    harness.lock().fail_input = true;
    update(&mut router, &harness, 1, "/new", false);
    assert!(router.tick().is_err());
    drop(router);
    harness.lock().fail_input = false;
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        true,
        Arc::new(AtomicBool::new(false)),
    );
    for (sequence, text, root) in [
        (2, "/new", false),
        (3, "follow-up", false),
        (4, "root", true),
    ] {
        update(&mut router, &harness, sequence, text, root);
        let _ = router.tick();
    }
    let next = reset_agent(&harness);
    harness.lock().agents.clear();
    update(&mut router, &harness, 5, "do not resume", false);
    let _ = router.tick();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::ConversationReset { sequence: 1, .. })
    ));
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().creates, 1);
    assert!(resume_calls(&harness).is_empty());
    harness.lock().agents = vec![next];
    let _ = router.tick();
    assert_eq!(router.state.topics[0].conversation_key, "conversation-new");
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(
        harness
            .lock()
            .acknowledgments
            .iter()
            .map(|(_, id, outcome)| (id.as_str(), *outcome))
            .collect::<Vec<_>>(),
        [
            ("owner-message-2", InputOutcome::Rejected),
            ("owner-message-3", InputOutcome::Rejected),
            ("owner-message-4", InputOutcome::Rejected),
            ("owner-message-5", InputOutcome::Rejected),
        ]
    );
}

#[test]
fn conversation_reset_rejects_unsafe_requests_and_unknown_process_identity() {
    for (guard, master) in [
        "running",
        "approval",
        "unknown",
        "question",
        "process",
        "placement",
        "arguments",
        "reply",
        "unauthorized",
        "ambiguous",
    ]
    .into_iter()
    .flat_map(|guard| [true, false].map(|master| (guard, master)))
    {
        let (_directory, harness, mut router) = reset_fixture();
        if !master {
            router.has_master = false;
            harness.lock().agents[0]["master"] = json!(false);
        }
        let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        incoming.text = Some("/new".into());
        match guard {
            "running" | "approval" | "unknown" => harness.lock().agents[0]["state"] = json!(guard),
            "question" => harness.lock().agents[0]["question_pending"] = json!(true),
            "process" => {
                harness.lock().agents[0]["process_key"] = json!("unknown-process");
                router.state.topics[0].process_key = "unknown-process".into();
            }
            "placement" => harness.lock().agents[0]["pane"] = json!(""),
            "arguments" => incoming.text = Some("/new argument".into()),
            "reply" => incoming.reply_to = Some("old-question".into()),
            "unauthorized" => incoming.authorized = false,
            "ambiguous" => {
                let second = if master {
                    let mut second = reset_agent(&harness);
                    second["process_key"] = json!("another-process");
                    second
                } else {
                    harness.lock().agents[0].clone()
                };
                harness.lock().agents.push(second);
            }
            _ => unreachable!(),
        }
        router.state.offset = Some(2);
        let _ = router.handle(&incoming);
        assert!(mutations(&harness).is_empty(), "{guard}");
        assert!(router.state.topics[0].pending.is_none(), "{guard}");
    }
}

#[test]
fn conversation_reset_identity_loss_replacement_and_conflicts_cannot_create_topic() {
    for (guard, master) in [
        "missing",
        "unknown-session",
        "replacement",
        "placement",
        "provider",
        "duplicate",
        "bound",
        "local-delete",
    ]
    .into_iter()
    .flat_map(|guard| [true, false].map(|master| (guard, master)))
    {
        let (_directory, harness, mut router) = reset_fixture();
        if !master {
            harness.lock().agents[0]["master"] = json!(false);
        }
        let mut next = reset_agent(&harness);
        if guard == "bound" {
            let mut bound = next.clone();
            bound["project"] = json!("worker");
            bound["master"] = json!(false);
            bound["process_key"] = json!("other-process");
            router
                .adopt(&serde_json::from_value(bound).unwrap(), false)
                .unwrap();
        }
        update(&mut router, &harness, 1, "/new", false);
        router.tick().unwrap();
        match guard {
            "missing" => harness.lock().agents.clear(),
            "unknown-session" => {
                next["session_id"] = json!("");
                next["conversation_key"] = next["process_key"].clone();
                harness.lock().agents = vec![next];
            }
            "replacement" => {
                next["process_key"] = json!(vendetta_protocol::process_key(
                    "owned-socket",
                    "omp",
                    124,
                    "457"
                ));
                harness.lock().agents = vec![next];
            }
            "placement" => {
                next["pane"] = json!("%2");
                harness.lock().agents = vec![next];
            }
            "provider" => {
                next["provider"] = json!("codex");
                harness.lock().agents = vec![next];
            }
            "duplicate" => harness.lock().agents = vec![next.clone(), next],
            "local-delete" => {
                router.local_deletions.insert("conversation-a".into());
                assert!(
                    router
                        .reset_candidate(0, &[serde_json::from_value(next).unwrap()])
                        .is_none()
                );
                continue;
            }
            "bound" => harness.lock().agents = vec![next],
            _ => unreachable!(),
        }
        let creates = harness.lock().creates;
        let _ = router.tick();
        assert_eq!(
            router.state.topics[0].conversation_key, "conversation-a",
            "{guard}"
        );
        assert!(
            matches!(
                router.state.topics[0].pending,
                Some(Pending::ConversationReset { .. })
            ),
            "{guard}"
        );
        assert_eq!(harness.lock().creates, creates, "{guard}");
        assert_eq!(mutations(&harness).len(), 1, "{guard}");
    }
}

#[test]
fn master_reset_baseline_race_pins_candidate_and_keeps_old_binding() {
    let (directory, harness, mut router) = reset_fixture();
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    let next = reset_agent(&harness);
    let mut raced = next.clone();
    raced["id"] = json!("racing-handle");
    raced["conversation_key"] = json!("third-conversation");
    raced["session_id"] = json!("third-session");
    harness.lock().agents = vec![next];
    harness.lock().after_baseline = Some(vec![raced]);
    assert!(router.tick().is_err());
    drop(router);
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        true,
        Arc::new(AtomicBool::new(false)),
    );
    let _ = router.tick();
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    assert!(matches!(&router.state.topics[0].pending,
            Some(Pending::ConversationReset { candidate: Some(key), .. }) if key == "conversation-new"));
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn master_reset_explicit_rejection_unblocks_without_changing_identity() {
    let (_directory, harness, mut router) = reset_fixture();
    harness.lock().reject_input = true;
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().acknowledgments,
        [(
            router.state.topics[0].destination.clone().unwrap(),
            "owner-message-1".into(),
            InputOutcome::Rejected,
        )]
    );
    let why = vendetta_protocol::InputBlockReason::Unavailable.message();
    assert!(
        sent_texts(&harness).contains(&format!("The conversation was not reset. {why}")),
        "{:?}",
        sent_texts(&harness)
    );
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    harness.lock().reject_input = false;
    update(&mut router, &harness, 2, "ordinary prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness)[1].1["id"], "live-a");
    assert_eq!(harness.lock().creates, 1);
}

#[test]
fn other_provider_new_remains_literal_and_creation_is_not_blocked_by_master_reset() {
    let (_directory, harness, mut router) = reset_fixture();
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    let mut worker = agent("idle");
    worker["provider"] = json!("codex");
    worker["id"] = json!("worker");
    worker["project"] = json!("unrelated");
    worker["conversation_key"] = json!("worker-conversation");
    worker["process_key"] = json!("worker-process");
    harness.lock().agents.push(worker);
    let _ = router.tick();
    let worker = router
        .state
        .topics
        .iter()
        .find(|topic| topic.conversation_key == "worker-conversation")
        .unwrap();
    let mut incoming = rich_update(2, worker.destination.clone().unwrap());
    incoming.text = Some("/new argument".into());
    router.state.offset = Some(3);
    router.handle(&incoming).unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1["id"], "worker");
    assert_eq!(calls[1].1["text"], "/new argument");
    assert!(calls[1].1.get("require_idle").is_none());
    assert_eq!(harness.lock().creates, 2);
}

#[test]
fn master_reset_retains_owner_cursor_but_invalidates_old_controls_and_delivery_state() {
    let (_directory, harness, mut router) = reset_fixture();
    let destination = router.state.topics[0].destination.clone().unwrap();
    router
        .record_history(&HistoryCursor {
            destination: destination.clone(),
            message_id: 42,
        })
        .unwrap();
    router.confirm_delete(0, 0).unwrap();
    let stale_delete = delete_click(&router, true);
    {
        let topic = &mut router.state.topics[0];
        topic.latest_reply = Some("old-final".into());
        topic.running = Some(RunningMessage {
            process_key: topic.process_key.clone(),
            turn_id: Some("old-turn".into()),
            message_id: Some("old-running".into()),
            additional_message_ids: Vec::new(),
            uncertain: false,
        });
        topic.control = Some(StatusControl {
            process_key: topic.process_key.clone(),
            token: "a".repeat(32),
        });
        topic.progress.push(Progress {
            message_id: "old-final".into(),
            chunks: 1,
            total_chunks: 2,
            fingerprint: "a".repeat(64),
            listed: 0,
            footer: String::new(),
        });
        topic.question_menus.push("old-question".into());
    }
    let next = reset_agent(&harness);
    let mut incoming = rich_update(1, destination.clone());
    incoming.text = Some("/new".into());
    router.state.offset = Some(2);
    router.handle(&incoming).unwrap();
    harness.lock().agents = vec![next];
    let agents = router.discover().unwrap();
    router.complete_conversation_reset(0, &agents).unwrap();
    let topic = &router.state.topics[0];
    assert_eq!(topic.destination.as_ref(), Some(&destination));
    assert!(topic.progress.is_empty());
    assert!(topic.running.is_none());
    assert!(topic.control.is_none());
    assert!(topic.latest_reply.is_none());
    assert_eq!(topic.question_menus, ["old-question"]);
    assert_eq!(router.state.history[0].message_id, 42);
    router.handle(&stale_delete).unwrap();
    let mut stale_reply = rich_update(3, destination);
    stale_reply.text = Some("old answer".into());
    stale_reply.reply_to = Some("old-question".into());
    router.handle(&stale_reply).unwrap();
    assert!(harness.lock().deleted_topics.is_empty());
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(router.state.topics[0].conversation_key, "conversation-new");
}

#[test]
fn master_reset_checkpoint_rejects_unbounded_or_unpinned_authority() {
    let (_directory, harness, mut router) = reset_fixture();
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    router.state.validate(&*router.transport).unwrap();
    let original = serde_json::to_value(&router.state).unwrap();
    for (field, value) in [
        ("sequence", json!(-1)),
        ("sequence", json!(2)),
        ("project", json!("")),
        ("project", json!("p".repeat(8193))),
        ("session", json!("")),
        ("window", json!("w".repeat(257))),
        ("pane", json!("\n")),
        ("candidate", json!("conversation-a")),
        ("candidate", json!("c".repeat(8193))),
    ] {
        let mut changed = original.clone();
        changed["topics"][0]["pending"][field] = value;
        let state: State = serde_json::from_value(changed).unwrap();
        assert!(state.validate(&*router.transport).is_err(), "{field}");
    }
    for process in [
        "unknown",
        "vendetta:process:v1/1:s/3:omp/1:0/1:1",
        "vendetta:process:v1/1:s/3:omp/1:1/0:",
    ] {
        let mut changed = original.clone();
        changed["topics"][0]["process_key"] = json!(process);
        let state: State = serde_json::from_value(changed).unwrap();
        assert!(state.validate(&*router.transport).is_err(), "{process}");
    }
}

#[test]
fn master_reset_requires_durable_intent_before_any_submission() {
    let (directory, harness, mut router) = reset_fixture();
    let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    incoming.text = Some("/new".into());
    router.state.offset = Some(2);
    let path = directory.path().join("state.json");
    fs::write(&path, b"external repair in progress").unwrap();
    assert!(router.handle(&incoming).is_err());
    assert!(mutations(&harness).is_empty());
    assert_eq!(fs::read(&path).unwrap(), b"external repair in progress");
    assert!(router.active().is_err());
}

#[test]
fn master_reset_failed_handoff_commit_disables_routing_without_overwriting_external_state() {
    let (directory, harness, mut router) = reset_fixture();
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    let next = reset_agent(&harness);
    harness.lock().agents = vec![next];
    let path = directory.path().join("state.json");
    harness.lock().break_store_on_baseline = Some(path.clone());
    let agents = router.discover().unwrap();
    assert!(router.complete_conversation_reset(0, &agents).is_err());
    assert!(router.active().is_err());
    let mut incoming = rich_update(2, router.state.topics[0].destination.clone().unwrap());
    incoming.text = Some("must not submit".into());
    assert!(router.handle(&incoming).is_err());
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(fs::read(&path).unwrap(), b"external repair in progress");
}
