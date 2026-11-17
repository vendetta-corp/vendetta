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

    // Bound now: later answers change nothing.
    harness.lock().opened.clear();
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(harness.lock().creates, 0);
}
