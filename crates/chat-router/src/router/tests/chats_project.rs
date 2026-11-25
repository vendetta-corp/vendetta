//! Chats: the Master and the owner's chats share one project; only the
//! worker's `master` flag makes an agent the Master.

use super::*;

fn chat_agent() -> Value {
    let mut chat = project_agent(vendetta_protocol::CHATS, "chat");
    chat["title"] = json!("Notes");
    chat["cwd"] = json!(vendetta_protocol::chats_directory().join("2026-11-25-notes"));
    chat
}

#[test]
fn a_chat_in_chats_is_an_ordinary_topic_never_the_master() {
    let (_directory, harness, mut router) = fixture("idle");
    configure_master(&harness, &mut router);
    harness.lock().agents.push(chat_agent());
    router.tick().unwrap();
    let names: Vec<_> = router
        .state
        .topics
        .iter()
        .map(|topic| (topic.conversation_key.as_str(), topic.name.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("conversation-a", "✓ Master"),
            ("conversation-chat", "✓ Chats / Notes")
        ]
    );
    update(&mut router, &harness, 1, "for the Master", true);
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness),
        [(
            "send_message".into(),
            json!({"id":"live-a","text":"for the Master"})
        )]
    );
    // With the Master gone, the chat left in Chats never takes its place.
    harness
        .lock()
        .agents
        .retain(|agent| agent["id"] != "live-a");
    update(&mut router, &harness, 2, "still for the Master", true);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    let agents = router.discover().unwrap();
    assert!(router.master(&agents).is_none());
}

#[test]
fn a_chat_in_chats_is_stopped_for_inactivity_as_any_agent_but_the_master_never() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    harness.lock().idle_eligible = true;
    router.configure_idle_timeout(super::super::super::IdleTimeoutSettings {
        enabled: true,
        timeout_secs: 10,
    });
    configure_master(&harness, &mut router);
    harness.lock().agents.push(chat_agent());
    router.tick().unwrap();
    let agents = router.discover().unwrap();
    assert!(router.idle_agent_reason(&agents[0]).contains("Master"));
    assert!(!router.idle_agent_reason(&agents[1]).contains("Master"));
}
