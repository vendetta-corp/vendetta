//! /delete, /stop, local deletions from the chooser, orphan chats, and their confirmations.

use super::*;

#[test]
fn delete_no_cancels_and_duplicate_callbacks_do_not_mutate() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    let click = delete_click(&router, false);
    router.handle(&click).unwrap();
    assert_eq!(harness.lock().cleared_keyboards.len(), 1);
    assert!(
        harness.lock().edits.last().unwrap().2["text"]
            .as_str()
            .unwrap()
            .contains("cancelled")
    );
    assert!(harness.lock().lifecycle.is_empty());
    let mut replay = click;
    replay.callback.as_mut().unwrap().data = "x:1:yes".into();
    router.handle(&replay).unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    assert_eq!(harness.lock().agents[0]["id"], "live-a");
}

#[test]
fn delete_rejects_wrong_destination_message_owner_and_restart() {
    let (directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    let valid = delete_click(&router, true);
    for kind in ["owner", "topic", "message", "token"] {
        let mut invalid = valid.clone();
        match kind {
            "owner" => invalid.authorized = false,
            "topic" => invalid.destination.thread = Some("other".into()),
            "message" => invalid.callback.as_mut().unwrap().message_id = "other".into(),
            _ => invalid.callback.as_mut().unwrap().data = "x:0:yes".into(),
        }
        router.handle(&invalid).unwrap();
    }
    assert!(harness.lock().lifecycle.is_empty());
    assert!(harness.lock().cleared_keyboards.is_empty());
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.handle(&valid).unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    assert!(harness.lock().cleared_keyboards.is_empty());
}

#[test]
fn delete_needs_acknowledged_resolved_controls_before_shutdown() {
    for failure in ["ack", "keyboard", "edit"] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        update(&mut router, &harness, 1, "/delete", false);
        router.tick().unwrap();
        let click = delete_click(&router, true);
        if failure == "ack" {
            harness.lock().fail_callback = true;
        } else if failure == "keyboard" {
            harness.lock().fail_edit = true;
        } else {
            harness.lock().fail_edit_only = true;
        }
        assert!(router.handle(&click).is_err());
        assert!(harness.lock().lifecycle.is_empty());
        harness.lock().fail_callback = false;
        harness.lock().fail_edit = false;
        harness.lock().fail_edit_only = false;
        router.handle(&click).unwrap();
        assert!(harness.lock().lifecycle.is_empty());
    }
}

#[test]
fn old_delete_confirmation_cannot_shutdown_replacement_or_ambiguous_agent() {
    for change in [
        "process",
        "conversation",
        "duplicate",
        "approval",
        "question",
        "native-question",
        "missing",
    ] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        update(&mut router, &harness, 1, "/delete", false);
        router.tick().unwrap();
        let click = delete_click(&router, true);
        {
            let mut h = harness.lock();
            match change {
                "process" => h.agents[0]["process_key"] = json!("replacement"),
                "conversation" => {
                    h.agents[0]["conversation_key"] = json!("process-a");
                    h.agents[0]["session_id"] = json!("");
                }
                "duplicate" => {
                    let copy = h.agents[0].clone();
                    h.agents.push(copy);
                }
                "approval" => h.agents[0]["state"] = json!("approval"),
                "missing" => h.agents.clear(),
                _ => h.agents[0]["question_pending"] = json!(true),
            }
        }
        if change == "native-question" {
            pending_question(&harness);
            harness.lock().agents[0]["question_pending"] = json!(false);
        }
        // Refused with its reason, not as an outcome nobody knows.
        router.handle(&click).unwrap();
        let said = sent_text(&harness);
        let why = said.last().unwrap();
        assert!(
            [
                "so it was not ended",
                "so none was ended",
                "so this chat was kept"
            ]
            .iter()
            .any(|kept| why.contains(kept)),
            "{change} {why}"
        );
        assert!(harness.lock().lifecycle.is_empty(), "{change}");
        assert!(router.state.topics[0].pending.is_none());
    }
}

#[test]
fn telegram_stop_terminates_once_and_preserves_archived_topic() {
    for state in ["idle", "input", "running"] {
        let (_directory, harness, mut router) = platform_fixture(state, true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone();
        update(&mut router, &harness, 1, "/stop", false);
        router.tick().unwrap();
        assert_eq!(harness.lock().lifecycle, ["terminated"]);
        assert!(harness.lock().deleted_topics.is_empty());
        assert!(router.state.topics[0].closed);
        assert!(!router.state.topics[0].deleted);
        assert_eq!(router.state.topics[0].destination, destination);
        update(&mut router, &harness, 2, "/stop", false);
        router.tick().unwrap();
        assert_eq!(harness.lock().lifecycle, ["terminated"]);
    }
}

#[test]
fn stop_says_why_the_agents_turn_goes_on() {
    for why in [None, Some("Its turn may go on.")] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        harness.lock().close_continues = why.map(str::to_owned);
        update(&mut router, &harness, 1, "/stop", false);
        router.tick().unwrap();
        let sent = sent_text(&harness);
        let said = sent
            .iter()
            .find(|text| text.starts_with("Agent exit confirmed."))
            .unwrap_or_else(|| panic!("{sent:?}"));
        match why {
            Some(why) => assert!(said.ends_with(&format!("restore it. {why}")), "{said}"),
            None => assert!(said.ends_with("restore it."), "{said}"),
        }
    }
}

#[test]
fn stop_says_an_agent_is_still_stopping_and_why_its_turn_goes_on() {
    for why in [None, Some("Its turn may go on.")] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        harness.lock().agents[0]["kept"] = json!(true);
        router.tick().unwrap();
        harness.lock().close_stopping = true;
        harness.lock().close_continues = why.map(str::to_owned);
        update(&mut router, &harness, 1, "/stop", false);
        router.tick().unwrap();
        let sent = sent_text(&harness);
        let said = sent
            .iter()
            .find(|text| text.contains("is still stopping"))
            .unwrap_or_else(|| panic!("{sent:?}"));
        match why {
            Some(why) => assert!(
                said.ends_with(&format!("once it has exited. {why}")),
                "{said}"
            ),
            None => assert!(said.ends_with("once it has exited."), "{said}"),
        }
        assert!(
            !sent
                .iter()
                .any(|text| text.contains("could not be completed")),
            "{sent:?}"
        );
        // Its exit is not confirmed: the topic waits, and nothing signals it again.
        // That it is kept is for a deletion alone to say.
        assert!(matches!(
            router.state.topics[0].pending,
            Some(Pending::Terminate { kept: false, .. })
        ));
        update(&mut router, &harness, 2, "/stop", false);
        let _ = router.tick();
        let closes = harness.lock().calls.clone();
        let closes = closes.iter().filter(|(name, _)| name == "close_agent");
        assert_eq!(closes.count(), 1);
    }
}

#[test]
fn telegram_stop_blocks_approval_questions_and_uncertain_retry() {
    for blocked in [
        "approval",
        "unknown",
        "question",
        "native-question",
        "rejected",
        "uncertain",
    ] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        match blocked {
            "approval" | "unknown" => harness.lock().agents[0]["state"] = json!(blocked),
            "question" => harness.lock().agents[0]["question_pending"] = json!(true),
            "native-question" => {
                pending_question(&harness);
                harness.lock().agents[0]["question_pending"] = json!(false);
            }
            "rejected" => harness.lock().reject_close = true,
            _ => harness.lock().fail_close = true,
        }
        update(&mut router, &harness, 1, "/stop", false);
        let _ = router.tick();
        assert!(harness.lock().lifecycle.is_empty());
        assert!(harness.lock().deleted_topics.is_empty());
        if blocked == "uncertain" {
            drop(router);
            let mut router = reopen(&directory, &harness);
            update(&mut router, &harness, 2, "/stop", false);
            let _ = router.tick();
            assert_eq!(
                harness
                    .lock()
                    .calls
                    .iter()
                    .filter(|(name, _)| name == "close_agent")
                    .count(),
                1
            );
            assert!(matches!(
                router.state.topics[0].pending,
                Some(Pending::Terminate { .. })
            ));
        }
    }
}

#[test]
fn telegram_stop_allows_prompt_to_resume_exact_saved_conversation() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.history[0]["id"] = json!("archive-a");
        h.history[0]["cwd"] = json!("/owned");
        let mut resumed = agent("idle");
        resumed["id"] = json!("resumed");
        resumed["process_key"] = json!("process-resumed");
        h.resumed_agents = Some(vec![resumed]);
    }
    update(&mut router, &harness, 2, "continue saved work", false);
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness), [json!({"id":"archive-a"})]);
    assert!(harness.lock().calls.iter().any(|(name, args)| {
        name == "send_message" && args == &json!({"id":"resumed","text":"continue saved work"})
    }));
    assert_eq!(router.state.topics[0].destination, destination);
    assert!(harness.lock().deleted_topics.is_empty());
    assert_eq!(harness.lock().creates, 1);
}

#[test]
fn local_prepared_recovery_requires_exit_and_retains_history_tombstone() {
    for exited in [false, true] {
        let directory = crate::router::harness::state_directory();
        let notifications = directory.path().join("notifications");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&notifications)
            .unwrap();
        let harness = Arc::new(Mutex::new(Harness {
            telegram: true,
            agents: vec![agent("idle")],
            ..Harness::default()
        }));
        let mut router = open(
            notifications.join("state.json"),
            harness.clone(),
            false,
            Arc::new(AtomicBool::new(false)),
        );
        router.tick().unwrap();
        local_request(&mut router, &harness, DeletionState::Prepared);
        if exited {
            harness.lock().agents.clear();
        }
        router.tick().unwrap();
        let state = harness.lock().deletions[0].state;
        assert_eq!(
            state,
            if exited {
                DeletionState::Deleted
            } else {
                DeletionState::Prepared
            }
        );
        assert_eq!(harness.lock().deleted_topics.len(), usize::from(exited));
        assert!(
            harness
                .lock()
                .calls
                .iter()
                .all(|(name, _)| name != "close_agent")
        );
    }
}

#[test]
fn local_deletion_survives_worker_downtime_and_only_removes_selected_topic() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    let mut other = agent("running");
    other["id"] = json!("live-b");
    other["conversation_key"] = json!("conversation-b");
    other["process_key"] = json!("process-b");
    other["session_id"] = json!("session-b");
    harness.lock().agents.push(other.clone());
    router.tick().unwrap();
    let selected = router.state.topics[0].destination.clone().unwrap();
    let request = local_request(&mut router, &harness, DeletionState::Ready);
    harness.lock().agents = vec![other];
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().deleted_topics, [selected]);
    assert!(router.state.topics[0].deleted);
    assert!(!router.state.topics[1].deleted);
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Deleted);
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .all(|(name, _)| name != "close_agent")
    );
    let mut late = agent("running");
    late["conversation_key"] = json!(request.conversation_key);
    late["process_key"] = json!(request.process_key);
    harness.lock().agents.push(late);
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 2);
    assert_eq!(harness.lock().deleted_topics.len(), 1);
}

#[test]
fn local_uncertain_topic_deletion_never_replays_after_restart() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    local_request(&mut router, &harness, DeletionState::Ready);
    harness.lock().agents.clear();
    harness.lock().fail_delete = true;
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Uncertain);
    drop(router);
    harness.lock().fail_delete = false;
    let mut router = reopen(&directory, &harness);
    let _ = router.tick();
    assert_eq!(harness.lock().deleted_topics.len(), 1);
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .all(|(name, _)| name != "close_agent")
    );
}

#[test]
fn local_delete_rejects_replacement_or_changed_destination_without_dispatch() {
    for replacement in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        local_request(&mut router, &harness, DeletionState::Ready);
        if replacement {
            harness.lock().agents[0]["process_key"] = json!("replacement");
        } else {
            harness.lock().agents.clear();
            router.state.topics[0].destination.as_mut().unwrap().thread =
                Some("replacement".into());
            router.persist().unwrap();
        }
        router.tick().unwrap();
        assert!(harness.lock().deleted_topics.is_empty());
        assert!(
            harness
                .lock()
                .calls
                .iter()
                .all(|(name, _)| name != "close_agent")
        );
        assert_eq!(harness.lock().deletions[0].state, DeletionState::Blocked);
    }
}

#[test]
fn a_deletion_blocked_by_a_listing_of_its_exited_process_deletes_its_chat_once_it_catches_up() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let selected = router.state.topics[0].destination.clone().unwrap();
    // The worker deleted the conversation, but its listing still shows the process.
    let request = local_request(&mut router, &harness, DeletionState::Ready);
    harness
        .lock()
        .history
        .retain(|entry| entry["process_key"] != request.process_key.as_str());
    router.tick().unwrap();
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Blocked);
    assert!(harness.lock().deleted_topics.is_empty());
    harness.lock().agents.clear();
    router.tick().unwrap();
    assert_eq!(harness.lock().deleted_topics, [selected]);
    assert!(router.state.topics[0].deleted);
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Deleted);
}

#[test]
fn a_blocked_deletion_the_worker_never_carried_out_keeps_its_chat() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let request = local_request(&mut router, &harness, DeletionState::Blocked);
    let mut entry = harness.lock().agents[0].clone();
    entry["exited"] = json!(true);
    entry["conversation_key"] = json!(request.conversation_key);
    entry["process_key"] = json!(request.process_key);
    harness.lock().history.push(entry);
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(harness.lock().deleted_topics.is_empty());
    assert!(!router.state.topics[0].deleted);
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Blocked);
}

/// A chat whose agent, history, and project are gone, as one made before
/// removing a project ended its chats.
fn orphan(harness: &Arc<Mutex<Harness>>, router: &mut Router) {
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history.clear();
    }
    router.state.topics[0].closed = true;
    router.persist().unwrap();
}

#[test]
fn an_orphan_chat_whose_process_the_core_proves_gone_is_deleted() {
    let (_directory, harness, mut router) = fixture("idle");
    orphan(&harness, &mut router);
    harness.lock().gone = (true, true);
    let destination = router.state.topics[0].destination.clone().unwrap();
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    // Nothing to stop: its chat goes, through the confirmed path.
    assert!(!harness.lock().lifecycle.contains(&"terminated"));
    assert_eq!(harness.lock().deleted_topics, [destination]);
    assert!(router.state.topics[0].deleted);
}

#[test]
fn an_orphan_chat_whose_process_is_not_proven_gone_is_kept() {
    let (_directory, harness, mut router) = fixture("idle");
    orphan(&harness, &mut router);
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    let said = sent_text(&harness);
    assert!(
        said.last()
            .unwrap()
            .contains("nothing confirms that it exited"),
        "{said:?}"
    );
    assert!(harness.lock().deleted_topics.is_empty());
    assert!(!router.state.topics[0].deleted);
}

#[test]
fn a_prompt_to_an_orphan_chat_says_plainly_it_cannot_continue() {
    let (_directory, harness, mut router) = fixture("idle");
    orphan(&harness, &mut router);
    harness.lock().gone = (true, true);
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    let texts = sent_texts(&harness);
    assert_eq!(
        texts,
        [
            "Nothing was submitted and this prompt will not be replayed. This conversation's project was removed; delete it or start a new chat"
        ]
    );
    // Without a project removed, the same plain way out.
    harness.lock().gone = (false, false);
    update(&mut router, &harness, 2, "again", false);
    router.tick().unwrap();
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("its saved conversation is gone"))
    );
}

#[test]
fn a_chat_that_cannot_continue_says_why_before_anything_is_sent() {
    let (_directory, harness, mut router) = fixture("idle");
    let ended =
        |harness: &Arc<Mutex<Harness>>| harness.lock().chats.clone().unwrap()[0].ended.clone();
    router.tick().unwrap();
    assert_eq!(ended(&harness), None);
    // Its agent exited, its history keeps it: it can continue.
    prepare_dead_resume(&harness);
    router.tick().unwrap();
    assert_eq!(ended(&harness), None);
    // Its history gone too: the reason shows once read again, before any send.
    harness.lock().history.clear();
    router.chats.ended.clear();
    router.tick().unwrap();
    assert!(
        ended(&harness)
            .unwrap()
            .contains("its saved conversation is gone"),
    );
    assert!(sent_texts(&harness).is_empty());
}

#[test]
fn a_prompt_to_another_workers_chat_out_of_reach_waits_and_is_never_told_to_delete_it() {
    let (_directory, harness, mut router) = fixture("idle");
    orphan(&harness, &mut router);
    router.state.topics[0].conversation_key =
        vendetta_protocol::worker_key("00112233aabbccdd", "vendetta:conversation:v1/3:omp/3:abc")
            .unwrap();
    router.persist().unwrap();
    (router.passing_wait, router.retry_after) = (Duration::ZERO, Duration::ZERO);
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    let why = |router: &Router| {
        let held = router.held_prompts.values().next().unwrap();
        held.wait.why.clone().unwrap()
    };
    assert!(why(&router).contains("this one has no link to the coordinator now"));
    // Linked, unable to tell whether that worker is: it may be down, never "delete it".
    harness.lock().linked = true;
    router.tick().unwrap();
    assert!(why(&router).contains("it may be down"));
    // Where the coordinator answers: that worker, by name, is not linked.
    let b =
        |state| Some(json!({"workers": [{"id": "00112233aabbccdd", "name": "b", "state": state}]}));
    harness.lock().workers = b("unreachable");
    router.tick().unwrap();
    assert!(why(&router).contains("runs on worker b, which can't be reached now"));
    let texts = sent_texts(&harness);
    assert!(
        texts.iter().all(|text| text.contains("goes once it can")),
        "{texts:?}"
    );
    // That worker linked, its listings lack it: gone.
    harness.lock().workers = b("linked");
    router.tick().unwrap();
    assert!(router.held_prompts.is_empty());
    assert!(
        sent_texts(&harness)
            .last()
            .unwrap()
            .contains("its saved conversation is gone")
    );
}

#[test]
fn delete_deletes_the_conversation_as_the_chooser_does_once_its_exit_is_in_the_history() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let topic = &router.state.topics[0];
    let exited = json!({"id": "history-1", "conversation_key": topic.conversation_key,
            "process_key": topic.process_key, "provider": topic.provider, "exited": true});
    harness.lock().history = vec![exited];
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    let click = delete_click(&router, true);
    router.handle(&click).unwrap();
    // Stopped first; then its history entry goes, and the topic with the
    // deletion request that brings, never deleted here on its own.
    assert_eq!(
        harness.lock().lifecycle,
        ["terminated", "conversation deleted"]
    );
    assert!(harness.lock().deleted_topics.is_empty());
    assert!(harness.lock().history.is_empty());
    let calls: Vec<String> = harness
        .lock()
        .calls
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let at = |name: &str| calls.iter().position(|call| call == name).unwrap();
    assert!(at("close_agent") < at("plan_history_deletion"));
    assert!(at("plan_history_deletion") < at("delete_history"));
}

/// As after `/clear`: the history entry names the process, which runs another conversation.
#[test]
fn deleting_a_chat_its_process_went_on_from_takes_only_the_chat() {
    let (_directory, harness, mut router) = fixture("idle");
    orphan(&harness, &mut router);
    let topic = &router.state.topics[0];
    let destination = topic.destination.clone().unwrap();
    let left = json!({"id": "history-1", "conversation_key": topic.conversation_key,
            "process_key": topic.process_key, "provider": topic.provider, "exited": true});
    harness.lock().recorded = vec![topic.conversation_key.clone()];
    harness.lock().history = vec![left];
    harness.lock().gone = (true, true);
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    let harness = harness.lock();
    assert_eq!(harness.deleted_topics, [destination]);
    let planned = |(name, _): &(String, Value)| name == "plan_history_deletion";
    assert!(!harness.calls.iter().any(planned));
    assert_eq!(harness.lifecycle, ["deleted"], "the chat's own deletion");
}

/// Another worker's conversation is deleted by that worker, which then has its
/// chats deleted. The chat goes alone only where that worker has no record of
/// it, stays, told why, where nothing was deleted, and is never deleted, nor the
/// request repeated, while nobody knows.
#[test]
fn delete_deletes_another_workers_conversation_on_its_worker() {
    let nothing = |why| {
        Some(format!(
            "The agent has stopped, but nothing was deleted: {why}. Send /delete again"
        ))
    };
    // The reply, what the chat is told, and whether the router deletes the chat.
    let cases = [
        (None, None, false),
        (
            Some(Ok(
                json!({"deleted": false, "rejected": true, "reason": "It has an owner."}),
            )),
            nothing("It has an owner"),
            false,
        ),
        (
            Some(Err(
                "worker_unreachable: b is not linked to the coordinator now",
            )),
            nothing("b is not linked to the coordinator now"),
            false,
        ),
        (Some(Err("unknown_agent: Unknown agent")), None, true),
        (Some(Ok(json!({"deleted": false}))), None, false),
        (Some(Ok(json!({}))), None, false),
        (Some(Err("worker_uncertain: b's link ended")), None, false),
        // It went off once the agent had stopped.
        (
            Some(Ok(
                json!({"deleted": false, "reason": "Its computer is off",
                "deletion": {"asked_ms": 1, "state": "waits", "computer": "beta"}}),
            )),
            Some("Will be deleted when beta is back. Until then /undelete takes it back.".into()),
            false,
        ),
    ];
    for (reply, told, chat_goes) in cases {
        let what = format!("{reply:?}");
        let deletes_there = reply.is_none();
        let uncertain = told.is_none() && !chat_goes && !deletes_there;
        let (_directory, harness, mut router) = fixture("running");
        let wrapped = |key: &str| vendetta_protocol::worker_key("00112233aabbccdd", key).unwrap();
        let key = wrapped("vendetta:conversation:v1/3:omp/3:abc");
        let process = wrapped(&vendetta_protocol::process_key("boot", "omp", 7, "11"));
        harness.lock().agents[0]["conversation_key"] = json!(key);
        harness.lock().agents[0]["process_key"] = json!(process);
        router.tick().unwrap();
        harness.lock().delete_agent_reply = reply;
        harness.lock().history = vec![json!({"id": "history-1", "conversation_key": key,
            "process_key": process, "provider": "omp", "exited": true})];
        update(&mut router, &harness, 1, "/delete", false);
        router.tick().unwrap();
        let clicked = router.handle(&delete_click(&router, true));
        assert_eq!(clicked.is_err(), uncertain, "{what}: {clicked:?}");
        if let Err(error) = clicked {
            assert!(
                error.to_string().contains("outcome is uncertain"),
                "{what}: {error:#}"
            );
        }
        let _ = router.tick();
        let deletes: Vec<_> = harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name.contains("delet"))
            .map(|(name, args)| (name.clone(), args["agent"].clone()))
            .filter(|(name, _)| !["deletions_list", "waiting_deletions"].contains(&name.as_str()))
            .collect();
        assert_eq!(deletes, [("delete_agent".to_owned(), json!(key))], "{what}");
        assert_eq!(
            harness.lock().deleted_topics.len(),
            usize::from(chat_goes),
            "{what}"
        );
        assert_eq!(harness.lock().history.is_empty(), deletes_there, "{what}");
        let said = sent_texts(&harness);
        match &told {
            Some(told) => assert!(
                said.iter().any(|text| text.contains(told)),
                "{what}: {said:?}"
            ),
            None => assert!(
                !said.iter().any(|text| text.contains("nothing was deleted")),
                "{what}: {said:?}"
            ),
        }
        if !uncertain {
            assert!(router.state.topics[0].pending.is_none(), "{what}");
        }
    }
}

/// Another Delete ends right as this one plans: its request takes the chat, once,
/// and nobody is told that nothing was deleted.
#[test]
fn a_delete_that_another_one_was_faster_than_says_nothing_untrue() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let topic = &router.state.topics[0];
    harness.lock().history = vec![json!({"id": "history-1", "exited": true,
        "conversation_key": topic.conversation_key, "process_key": topic.process_key,
        "provider": topic.provider})];
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    let click = delete_click(&router, true);
    local_request(&mut router, &harness, DeletionState::Ready);
    harness.lock().history_taken = true;
    router.handle(&click).unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(harness.lock().deleted_topics.is_empty());
    router.tick().unwrap();
    assert_eq!(harness.lock().deleted_topics.len(), 1);
    assert_eq!(harness.lock().lifecycle, ["terminated", "deleted"]);
    let said = sent_texts(&harness);
    assert!(
        !said.iter().any(|text| text.contains("nothing was deleted")),
        "{said:?}"
    );
}

/// The history still shows the agent running once the wait for its exit is over:
/// one kept since the owner asked stays, any other chat goes alone.
#[test]
fn a_chat_kept_meanwhile_stays_though_its_exit_was_not_seen() {
    for kept in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let topic = &router.state.topics[0];
        harness.lock().history = vec![json!({"id": "history-1", "exited": false,
            "conversation_key": topic.conversation_key, "process_key": topic.process_key,
            "provider": topic.provider, "kept": kept})];
        update(&mut router, &harness, 1, "/delete", false);
        router.tick().unwrap();
        router.handle(&delete_click(&router, true)).unwrap();
        assert_eq!(harness.lock().deleted_topics.len(), usize::from(!kept));
        assert_eq!(router.state.topics[0].deleted, !kept);
        assert!(router.state.topics[0].pending.is_none());
        let said = sent_texts(&harness);
        let told = said
            .iter()
            .any(|text| text.contains("nothing was deleted: It is kept"));
        assert_eq!(told, kept, "{said:?}");
    }
}

/// Its worker went away between the stop and the deletion.
#[test]
fn delete_says_the_agent_stopped_when_its_worker_then_goes() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().history_refused_once_stopped =
        Some("worker_unreachable: b is not linked to the coordinator now");
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().lifecycle, ["terminated"]);
    assert!(harness.lock().deleted_topics.is_empty());
    assert!(router.state.topics[0].pending.is_none());
    let said = sent_texts(&harness);
    let told: Vec<_> = said
        .iter()
        .filter(|text| text.contains("deleted"))
        .collect();
    assert_eq!(
        told.last().unwrap().as_str(),
        "The agent has stopped, but nothing was deleted: b is not linked to the coordinator now. Send /delete again to delete it."
    );
    assert!(
        !said.iter().any(|text| text.contains("Nothing was sent")),
        "{said:?}"
    );
}

#[test]
fn delete_terminates_before_removing_topic_and_stays_deleted_until_resumed() {
    let (directory, harness, mut router) = fixture("running");
    // The worker cannot plan its conversation's deletion: its topic goes alone,
    // as no mark set since could keep it.
    harness.lock().refuse_history_plan = true;
    harness.lock().agents[0]["kept"] = json!(true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    let click = delete_click(&router, true);
    router.handle(&click).unwrap();
    router.handle(&click).unwrap();
    assert_eq!(harness.lock().lifecycle, ["terminated", "deleted"]);
    assert_eq!(
        harness.lock().deleted_topics,
        std::slice::from_ref(&destination)
    );
    assert!(harness.lock().agents.is_empty());
    drop(router);
    // Even rediscovery of this conversation must not recreate the topic.
    harness.lock().agents = vec![agent("idle")];
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    update(&mut router, &harness, 2, "/help", false);
    let sent = harness.lock().send_attempts;
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(harness.lock().lifecycle, ["terminated", "deleted"]);
    assert_eq!(harness.lock().send_attempts, sent);
    // Another process of the conversation, not proven a replacement of
    // the deleted one, gets nothing either.
    harness.lock().agents[0]["process_key"] = json!("process-resumed");
    harness.lock().agents[0]["id"] = json!("live-resumed");
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    assert!(router.state.topics[0].deleted);
    // Once the core proves the deleted process exited and this one holds the
    // conversation, the resumed conversation gets a new topic in its place.
    harness
        .lock()
        .replaced
        .push(("process-a".into(), "process-resumed".into()));
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 2);
    assert_eq!(router.state.topics.len(), 1);
    let topic = &router.state.topics[0];
    assert!(!topic.deleted && !topic.closed && topic.pending.is_none());
    assert_eq!(topic.process_key, "process-resumed");
    assert_ne!(topic.destination.as_ref(), Some(&destination));
    assert_eq!(harness.lock().deleted_topics, [destination]);
}

#[test]
fn deletion_does_not_replay_uncertain_termination_or_topic_removal() {
    for fail_close in [true, false] {
        let (directory, harness, mut router) = fixture("running");
        harness.lock().agents[0]["kept"] = json!(true);
        router.tick().unwrap();
        harness.lock().fail_close = fail_close;
        harness.lock().fail_delete = !fail_close;
        harness.lock().refuse_history_plan = true;
        update(&mut router, &harness, 1, "/delete", false);
        router.tick().unwrap();
        assert!(router.handle(&delete_click(&router, true)).is_err());
        assert_eq!(
            harness.lock().deleted_topics.len(),
            usize::from(!fail_close)
        );
        drop(router);
        let mut router = reopen(&directory, &harness);
        let _ = router.tick();
        update(&mut router, &harness, 2, "/delete", false);
        let _ = router.tick();
        assert_eq!(
            harness
                .lock()
                .calls
                .iter()
                .filter(|(name, _)| name == "close_agent")
                .count(),
            1
        );
        assert_eq!(
            harness.lock().deleted_topics.len(),
            usize::from(!fail_close)
        );
        assert!(router.state.topics[0].pending.is_some());
    }
}

#[test]
fn deleting_old_topic_never_terminates_a_different_conversation() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let old_destination = router.state.topics[0].destination.clone().unwrap();
    let mut replacement = agent("running");
    replacement["id"] = json!("replacement");
    replacement["session_id"] = json!("different-session");
    replacement["conversation_key"] = json!("different-conversation");
    harness.lock().agents = vec![replacement];
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    assert_eq!(harness.lock().lifecycle, ["deleted"]);
    assert_eq!(harness.lock().deleted_topics, [old_destination]);
    assert_eq!(harness.lock().agents[0]["id"], "replacement");
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "close_agent")
    );
}

#[test]
fn root_unauthorized_and_rejected_deletions_preserve_process_and_topic() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    configure_master(&harness, &mut router);
    update(&mut router, &harness, 1, "/delete", true);
    router.tick().unwrap();
    update(&mut router, &harness, 2, "/delete", false);
    harness.lock().updates.last_mut().unwrap().3 = false;
    router.tick().unwrap();
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .all(|(name, _)| name != "close_agent")
    );
    harness.lock().reject_close = true;
    update(&mut router, &harness, 3, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    assert!(harness.lock().deleted_topics.is_empty());
    assert_eq!(harness.lock().agents[0]["id"], "live-a");
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn a_conversation_deleted_from_the_chooser_gets_a_new_topic_once_resumed() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    // An auto-delete or the chooser deleted it: its topic is gone, and the
    // request stays on record while its outcome is uncertain.
    local_request(&mut router, &harness, DeletionState::Uncertain);
    // It had been stopped for inactivity before it was deleted.
    let place = router.state.topics[0].destination.clone().unwrap();
    router.state.idle_stops.push(
        serde_json::from_value(
            json!({"conversation_key": "conversation-a", "process_key": "process-a",
            "provider": router.state.topics[0].provider, "destination": place, "phase": "exited"}),
        )
        .unwrap(),
    );
    router.state.topics[0].deleted = true;
    router.state.topics[0].closed = true;
    let mut resumed = agent("running");
    resumed["process_key"] = json!("process-resumed");
    resumed["id"] = json!("live-resumed");
    harness.lock().agents = vec![resumed];
    harness
        .lock()
        .replaced
        .push(("process-a".into(), "process-resumed".into()));
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    // Once deleted, with its process gone, the resumed conversation is shown again.
    harness.lock().deletions[0].state = DeletionState::Deleted;
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 2);
    let topic = router
        .state
        .topics
        .iter()
        .find(|topic| !topic.deleted)
        .unwrap();
    assert_eq!(topic.process_key, "process-resumed");
    // The stop went with the deleted topic, so the state still loads.
    router.state.validate(&*router.transport).unwrap();
}

/// A worker's app and its coordinator's share the platform and account and
/// read one journal: each deletes only the chats its own service named, and
/// leaves the other's request as it was, never Blocked.
#[test]
fn a_request_another_service_named_is_left_to_it() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let mut request = local_request(&mut router, &harness, DeletionState::Ready);
    request.topics[0].service = format!("coordinator-{}", router.service);
    harness.lock().deletions = vec![request.clone()];
    harness.lock().agents.clear();
    router.tick().unwrap();
    assert!(harness.lock().deleted_topics.is_empty());
    assert!(!router.state.topics[0].deleted);
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Ready);
    // Its own service's: deleted.
    router.configure_service(request.topics[0].service.clone());
    harness.lock().deletions[0].state = DeletionState::Ready;
    router.deletions_settled(false);
    router.tick().unwrap();
    assert_eq!(harness.lock().deleted_topics.len(), 1);
    assert!(router.state.topics[0].deleted);
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Deleted);
}
