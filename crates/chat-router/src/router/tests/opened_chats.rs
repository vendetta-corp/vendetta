//! A chat the platform opened for an agent before it started: held while its
//! launch has no receipt, then bound there, never a second chat.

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
