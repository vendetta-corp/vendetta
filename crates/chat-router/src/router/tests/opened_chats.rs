//! A chat the platform opened for an agent before it started: its agent is bound
//! there, never a second chat, its replies counted from the agent's process start.

use super::*;

#[test]
fn an_opened_chat_binds_its_agent_without_creating_another() {
    let (_directory, harness, mut router) = fixture("idle");
    let opened = destination(Some("t7"));
    harness
        .lock()
        .opened
        .insert("process-a".into(), crate::Opened::Bind(opened.clone()));
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    let topic = &router.state.topics[0];
    assert_eq!(topic.destination.as_ref(), Some(&opened));
    assert_eq!(topic.conversation_key, "conversation-a");
    assert!(topic.pending.is_none());
    assert_eq!(harness.lock().creates, 0, "no second chat");
    // The platform named the chat before the agent had a title or state: the
    // router renames it once bound, even when the agent's name never changes again.
    let renamed = harness.lock().renamed.clone();
    assert_eq!(renamed.len(), 1, "renamed once bound: {renamed:?}");
    assert_eq!(topic.name, renamed[0]);

    // Bound now: later answers change nothing.
    harness.lock().opened.clear();
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(harness.lock().creates, 0);
}

#[test]
fn an_opened_chat_binds_again_after_its_old_topic_was_deleted() {
    let (_directory, harness, mut router) = fixture("idle");
    let opened = destination(Some("t7"));
    harness
        .lock()
        .opened
        .insert("process-a".into(), crate::Opened::Bind(opened.clone()));
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].destination.as_ref(), Some(&opened));
    // Its conversation was deleted; the platform kept the chat for Retry.
    router.state.topics[0].deleted = true;
    let mut retried = agent("idle");
    retried["process_key"] = json!("process-b");
    retried["conversation_key"] = json!("conversation-b");
    retried["session_id"] = json!("session-b");
    retried["pane"] = json!("%2");
    {
        let mut harness = harness.lock();
        harness.agents = vec![retried];
        harness.opened.clear();
        harness
            .opened
            .insert("process-b".into(), crate::Opened::Bind(opened.clone()));
    }
    router.tick().unwrap();
    assert_released(&router, 0);
    let topic = &router.state.topics[1];
    assert!(!topic.deleted);
    assert_eq!(topic.conversation_key, "conversation-b");
    assert_eq!(topic.destination.as_ref(), Some(&opened));
    assert_eq!(harness.lock().creates, 0);
}

/// Topic `index` gave its chat up and stays as a deleted record.
fn assert_released(router: &Router, index: usize) {
    assert_eq!(router.state.topics.len(), 2, "the old record stays");
    let topic = &router.state.topics[index];
    assert_eq!(topic.conversation_key, "conversation-a");
    assert!(topic.deleted);
    assert_eq!(topic.destination, None);
}

/// An agent a Retry starts, listed in place of the first one of its chat.
fn retried(harness: &Arc<Mutex<Harness>>, opened: &crate::Destination) {
    let mut retried = agent("idle");
    retried["process_key"] = json!("process-b");
    retried["conversation_key"] = json!("conversation-b");
    retried["session_id"] = json!("session-b");
    retried["pane"] = json!("%2");
    let mut harness = harness.lock();
    harness.agents = vec![retried];
    harness.opened.clear();
    harness
        .opened
        .insert("process-b".into(), crate::Opened::Bind(opened.clone()));
}

#[test]
fn a_retried_agent_takes_over_its_chat_from_one_that_exited() {
    let (directory, harness, mut router) = fixture("idle");
    let opened = destination(Some("t7"));
    harness
        .lock()
        .opened
        .insert("process-a".into(), crate::Opened::Bind(opened.clone()));
    router.tick().unwrap();
    retried(&harness, &opened);
    harness
        .lock()
        .replaced
        .push(("process-a".into(), "process-b".into()));
    router.tick().unwrap();
    assert_released(&router, 0);
    assert_eq!(router.state.topics[1].conversation_key, "conversation-b");
    assert_eq!(router.state.topics[1].destination.as_ref(), Some(&opened));
    assert_eq!(harness.lock().creates, 0, "no second chat");
    // It takes the chat's input, after a restart too.
    drop(router);
    let mut router = reopen(&directory, &harness);
    assert_eq!(router.state.topics.len(), 2);
    harness
        .lock()
        .updates
        .push((1, "Go on".into(), opened.clone(), true));
    router.tick().unwrap();
    let sent: Vec<_> = mutations(&harness)
        .into_iter()
        .filter(|(name, _)| name == "send_message")
        .map(|(_, args)| args["text"].clone())
        .collect();
    assert_eq!(sent, ["Go on"]);
}

#[test]
fn a_chat_whose_agent_still_runs_is_not_taken_over() {
    let (_directory, harness, mut router) = fixture("idle");
    let opened = destination(Some("t7"));
    harness
        .lock()
        .opened
        .insert("process-a".into(), crate::Opened::Bind(opened.clone()));
    router.tick().unwrap();
    retried(&harness, &opened);
    // Its bind is refused, which the tick records and goes on from.
    let _ = router.tick();
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    assert_eq!(harness.lock().creates, 0);
}

#[test]
fn an_opened_chat_gets_the_first_reply_written_before_it_was_bound() {
    let (_directory, harness, mut router) = fixture("idle");
    let opened = destination(Some("t7"));
    {
        let mut harness = harness.lock();
        harness
            .opened
            .insert("process-a".into(), crate::Opened::Bind(opened.clone()));
        // Its first reply is written already: at the transcript's end it is
        // behind the baseline, and from the process's start it is ahead.
        harness
            .batches
            .insert(None, batch("end", &[("first", "First reply")], false));
        harness.batches.insert(
            Some("since-start".into()),
            batch("after-first", &[("first", "First reply")], false),
        );
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].destination.as_ref(), Some(&opened));
    assert_eq!(replies(&harness), ["First reply"]);
    assert_eq!(
        router.state.topics[0].cursor.as_deref(),
        Some("after-first")
    );
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["First reply"], "delivered once");
}

#[test]
fn an_opened_codex_chat_gets_the_first_reply_written_before_it_was_bound() {
    let (_directory, harness, mut router) = fixture("idle");
    let opened = destination(Some("t7"));
    {
        let mut harness = harness.lock();
        harness.agents[0]["provider"] = json!("codex");
        harness
            .opened
            .insert("process-a".into(), crate::Opened::Bind(opened.clone()));
        harness
            .batches
            .insert(None, batch("end", &[("first", "First reply")], false));
        harness.batches.insert(
            Some("since-start".into()),
            batch("after-first", &[("first", "First reply")], false),
        );
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["First reply"]);
}

#[test]
fn an_opened_chat_of_a_harness_reading_no_time_baselines_at_the_end() {
    let (_directory, harness, mut router) = fixture("idle");
    let opened = destination(Some("t7"));
    // Transcripts, but no `reads_since_start`.
    let harnesses = super::harness::fixture_harnesses()
        .iter()
        .cloned()
        .map(|mut info| {
            info.capabilities
                .retain(|capability| *capability != Capability::ReadsSinceStart);
            info
        })
        .collect();
    router.configure_harnesses(vendetta_protocol::Harnesses::new(harnesses));
    {
        let mut harness = harness.lock();
        harness.agents[0]["provider"] = json!("codex");
        harness
            .opened
            .insert("process-a".into(), crate::Opened::Bind(opened.clone()));
        harness
            .batches
            .insert(None, batch("end", &[("first", "First reply")], false));
        harness.batches.insert(
            Some("since-start".into()),
            batch("after-first", &[("first", "First reply")], false),
        );
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(replies(&harness).is_empty(), "read from the end");
}

#[test]
fn a_chat_the_router_made_baselines_at_the_end() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().batches.insert(
        Some("since-start".into()),
        batch("after-first", &[("first", "First reply")], false),
    );
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(
        replies(&harness).is_empty(),
        "an agent the router only found replays nothing"
    );
}

#[test]
fn a_chat_held_from_before_a_reset_state_is_bound_again_and_replays_nothing() {
    let (_directory, harness, mut router) = fixture("idle");
    let held = destination(Some("t3"));
    {
        let mut harness = harness.lock();
        harness
            .opened
            .insert("process-a".into(), crate::Opened::Adopt(held.clone()));
        harness.batches.insert(
            None,
            batch("end", &[("old", "Shown before the reset")], false),
        );
        harness.batches.insert(
            Some("since-start".into()),
            batch("after-old", &[("old", "Shown before the reset")], false),
        );
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].destination.as_ref(), Some(&held));
    assert_eq!(harness.lock().creates, 0, "no second chat");
    assert!(
        replies(&harness).is_empty(),
        "its old replies stay as the chat shows them"
    );
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("end"));
}

#[test]
fn a_record_that_gave_its_chat_up_keeps_receipts_naming_it() {
    let (_directory, harness, mut router) = fixture("idle");
    let opened = destination(Some("t7"));
    harness
        .lock()
        .opened
        .insert("process-a".into(), crate::Opened::Bind(opened.clone()));
    router.tick().unwrap();
    let receipt = json!({
        "pending": serde_json::to_value(Pending::Input { sequence: 0 }).unwrap(),
        "provider": router.state.topics[0].provider,
        "conversation_key": "conversation-a",
        "process_key": "process-a",
        "destination": opened,
        "consumed_offset": null,
        "retired_at_ms": 1,
        "disposition": "without_replay",
    });
    let topic = &mut router.state.topics[0];
    topic
        .retired_operations
        .push(serde_json::from_value(receipt).unwrap());
    topic.deleted = true;
    topic.destination = None;
    // Only the owner's own chats keep receipts.
    router.state.platform = "app".into();
    crate::router::recovery::validate_receipt(&router.state, &router.state.topics[0]).unwrap();
    router.state.topics[0].deleted = false;
    assert!(
        crate::router::recovery::validate_receipt(&router.state, &router.state.topics[0]).is_err(),
        "a live topic's receipts name its own chat"
    );
    // Resumed into another chat, its receipts follow it there.
    router.state.platform = "fake messaging".into();
    router.state.topics[0].deleted = true;
    let mut resumed = agent("idle");
    resumed["process_key"] = json!("process-c");
    {
        let mut harness = harness.lock();
        harness.agents = vec![resumed];
        harness.opened.clear();
        harness.opened.insert(
            "process-c".into(),
            crate::Opened::Bind(destination(Some("t9"))),
        );
        harness
            .replaced
            .push(("process-a".into(), "process-c".into()));
    }
    router.tick().unwrap();
    router.state.platform = "app".into();
    let topic = &router.state.topics[0];
    assert_eq!(topic.destination, Some(destination(Some("t9"))));
    assert_eq!(topic.retired_operations.len(), 1);
    crate::router::recovery::validate_receipt(&router.state, topic).unwrap();
}

/// What an agent started carries its chat's id: it gets a chat of its own while the agent the
/// chat was opened for runs, and that chat only once it is gone.
#[test]
fn an_agents_child_never_takes_its_chat() {
    for gone in [false, true] {
        let (_directory, harness, mut router) = fixture("idle");
        let opened = destination(Some("t7"));
        {
            let mut harness = harness.lock();
            harness.gone.0 = gone;
            harness.opened.insert(
                "process-a".into(),
                crate::Opened::BindAfter {
                    destination: opened.clone(),
                    started: "process-parent".into(),
                },
            );
        }
        router.tick().unwrap();
        assert_eq!(router.state.topics.len(), 1);
        let bound = router.state.topics[0].destination.as_ref();
        assert_eq!(bound == Some(&opened), gone);
        assert_eq!(harness.lock().creates, usize::from(!gone));
    }
}

/// An agent listed before the launch that may have begun it answered gets no chat of its own: it is
/// bound where that launch's was opened, or given one when it is another's.
#[test]
fn an_agent_whose_launch_may_be_unanswered_waits_for_its_chat() {
    for its_own in [true, false] {
        let (_directory, harness, mut router) = fixture("idle");
        let says = |opened| {
            let mut harness = harness.lock();
            harness.opened.insert("process-a".into(), opened);
        };
        says(crate::Opened::Unsure);
        router.tick().unwrap();
        router.tick().unwrap();
        assert!(router.state.topics.is_empty());
        assert_eq!(harness.lock().creates, 0);
        let opened = destination(Some("t7"));
        says(match its_own {
            true => crate::Opened::Bind(opened.clone()),
            false => crate::Opened::None,
        });
        router.tick().unwrap();
        assert_eq!(router.state.topics.len(), 1);
        let bound = router.state.topics[0].destination.as_ref();
        assert_eq!(bound == Some(&opened), its_own);
        assert_eq!(harness.lock().creates, usize::from(!its_own));
    }
}
