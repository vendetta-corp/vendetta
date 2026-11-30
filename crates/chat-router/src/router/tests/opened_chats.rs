//! A chat the platform opened for an agent before it started: held while its
//! launch has no receipt, then bound there, never a second chat, its replies
//! counted from the agent's process start.

use super::*;

#[test]
fn an_opened_chat_holds_then_binds_its_agent_without_creating_another() {
    let (_directory, harness, mut router) = fixture("idle");
    harness
        .lock()
        .opened
        .insert("process-a".into(), crate::Opened::Hold);
    router.tick().unwrap();
    assert!(router.state.topics.is_empty(), "held while the launch runs");
    assert_eq!(harness.lock().creates, 0);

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
    let bound: Vec<_> = router
        .state
        .topics
        .iter()
        .filter(|topic| !topic.deleted)
        .collect();
    assert_eq!(bound.len(), 1);
    assert_eq!(bound[0].conversation_key, "conversation-b");
    assert_eq!(bound[0].destination.as_ref(), Some(&opened));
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
