//! A conversation a live process left, as Claude's /resume right after a start:
//! one never saved gives up its chat, so the app lists no second one.

use super::*;

/// The same process as `agent`, now showing conversation `name`.
fn showing(name: &str) -> Value {
    let mut agent = agent("idle");
    agent["conversation_key"] = json!(format!("conversation-{name}"));
    agent["session_id"] = json!(format!("session-{name}"));
    agent
}

fn open_chats(router: &Router) -> Vec<(&str, &Destination)> {
    router
        .state
        .topics
        .iter()
        .filter(|topic| !topic.deleted && !topic.superseded)
        .map(|topic| {
            let destination = topic.destination.as_ref().unwrap();
            (topic.conversation_key.as_str(), destination)
        })
        .collect()
}

/// The chat of `conversation-old` from an earlier process, then one for the
/// conversation a new process starts with; the harness leaves that one for the
/// old, `saved` or not.
fn resumed_after_a_start(saved: bool) -> (TempDir, Arc<Mutex<Harness>>, Router, Destination) {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().agents = vec![showing("old")];
    router.tick().unwrap();
    let mut started = showing("new");
    started["process_key"] = json!("process-b");
    harness.lock().agents = vec![started];
    router.tick().unwrap();
    let new = router.state.topics[1].destination.clone().unwrap();
    let mut resumed = showing("old");
    resumed["process_key"] = json!("process-b");
    {
        let mut harness = harness.lock();
        harness.agents = vec![resumed];
        if !saved {
            harness.unsaved.insert("conversation-new".into());
        }
    }
    router.tick().unwrap();
    (directory, harness, router, new)
}

#[test]
fn a_resumed_conversation_leaves_no_chat_of_the_one_never_saved() {
    let (directory, harness, mut router, new) = resumed_after_a_start(false);
    assert_eq!(harness.lock().deleted_topics, vec![new]);
    let chats = open_chats(&router);
    assert_eq!(chats.len(), 1, "{chats:?}");
    assert_eq!(chats[0].0, "conversation-old");
    // It stays gone, after a restart too.
    router.tick().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(open_chats(&router).len(), 1);
    assert_eq!(harness.lock().creates, 2);
    assert_eq!(harness.lock().deleted_topics.len(), 1);
}

#[test]
fn a_saved_conversation_its_process_left_keeps_its_chat() {
    let (_directory, harness, mut router, _) = resumed_after_a_start(true);
    router.tick().unwrap();
    assert!(harness.lock().deleted_topics.is_empty());
    assert_eq!(open_chats(&router).len(), 2);
    let asked = harness
        .lock()
        .calls
        .iter()
        .filter(|(method, _)| method == "conversation_unsaved")
        .count();
    assert_eq!(asked, 1, "a saved conversation is asked about once");
}

#[test]
fn a_conversation_with_no_chat_takes_the_one_never_saved() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents = vec![showing("new")];
    router.tick().unwrap();
    let chat = router.state.topics[0].destination.clone().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents = vec![showing("old")];
        harness.unsaved.insert("conversation-new".into());
    }
    router.tick().unwrap();
    assert_eq!(open_chats(&router), vec![("conversation-old", &chat)]);
    assert_eq!(harness.lock().creates, 1);
    assert!(harness.lock().deleted_topics.is_empty());
}

/// How often the worker was asked whether a conversation was saved.
fn asked(harness: &Arc<Mutex<Harness>>) -> usize {
    let harness = harness.lock();
    let calls = harness.calls.iter();
    calls
        .filter(|(method, _)| method == "conversation_unsaved")
        .count()
}

#[test]
fn a_chat_with_a_reply_is_never_given_up() {
    for held in [false, true] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().agents = vec![showing("new")];
        router.tick().unwrap();
        if held {
            let chat = router.state.topics[0].destination.clone().unwrap();
            router
                .record_held_input("conversation-new", &chat, 1)
                .unwrap();
        } else {
            router.state.topics[0].latest_reply = Some("9".into());
        }
        {
            let mut harness = harness.lock();
            harness.agents = vec![showing("old")];
            harness.unsaved.insert("conversation-new".into());
        }
        router.tick().unwrap();
        assert!(harness.lock().deleted_topics.is_empty(), "held: {held}");
        assert_eq!(open_chats(&router).len(), 2, "held: {held}");
        assert_eq!(asked(&harness), 0, "held: {held}");
    }
}

#[test]
fn a_worker_that_cannot_answer_is_not_asked_on_every_pass() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().unsaved_unknown = true;
    harness.lock().agents = vec![showing("new")];
    router.tick().unwrap();
    harness.lock().agents = vec![showing("old")];
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(harness.lock().deleted_topics.is_empty());
    assert_eq!(asked(&harness), 1);
}

#[test]
fn a_conversation_given_up_gets_a_chat_when_listed_again() {
    let (directory, harness, mut router, new) = resumed_after_a_start(false);
    let mut back = showing("new");
    back["process_key"] = json!("process-b");
    {
        let mut harness = harness.lock();
        harness.agents = vec![back];
        harness.unsaved.clear();
    }
    router.tick().unwrap();
    let chats = open_chats(&router);
    assert!(
        chats
            .iter()
            .any(|(key, chat)| *key == "conversation-new" && **chat != new),
        "{chats:?}"
    );
    drop(router);
    assert_eq!(open_chats(&reopen(&directory, &harness)).len(), 2);
}

/// Claude's /resume right after a start: the chat goes on as the conversation
/// resumed, and a link made before the start had its session, which was the
/// first conversation's, opens nothing rather than the second.
#[test]
fn a_chat_that_goes_on_as_the_resumed_conversation_leaves_the_firsts_early_keys() {
    use vendetta_protocol::reference::{conversation_hash, link};
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    let text = format!("[a]({})", link(&conversation_hash("early"), None));
    let mut started = showing("new");
    started["early_keys"] = json!(["early"]);
    harness.lock().agents = vec![started];
    router.tick().unwrap();
    assert_ne!(router.outbound_references(&text), "a");
    {
        let mut harness = harness.lock();
        harness.agents = vec![showing("old")];
        harness.unsaved.insert("conversation-new".into());
    }
    router.tick().unwrap();
    router.tick().unwrap();
    let chats = open_chats(&router);
    assert_eq!(chats.len(), 1, "{chats:?}");
    assert_eq!(chats[0].0, "conversation-old");
    assert_eq!(router.outbound_references(&text), "a");
}

/// A chat made before its agent had a session goes on as the conversation the
/// agent shows, which a link by its process key names only if it was the first.
#[test]
fn a_chat_from_before_the_session_opens_by_its_process_key_only_for_the_first() {
    use vendetta_protocol::reference::{conversation_hash, link};
    let process = vendetta_protocol::process_key("boot", "opencode", 7, "11");
    let text = format!("[a]({})", link(&conversation_hash(&process), None));
    for first in [true, false] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().status_enabled = true;
        let listed = |mut agent: Value| {
            // One that gets its chat before it has a session.
            agent["provider"] = json!("opencode");
            agent["process_key"] = json!(process);
            agent
        };
        let mut unnamed = listed(agent("idle"));
        unnamed["session_id"] = json!("");
        unnamed["conversation_key"] = json!(process);
        // Listed again without a session, its key names nothing meanwhile.
        unnamed["process_key_spent"] = json!(first);
        harness.lock().agents = vec![unnamed];
        router.tick().unwrap();
        assert_eq!(router.outbound_references(&text) == "a", first);
        let mut named = listed(showing("a"));
        if first {
            named["early_keys"] = json!([process]);
        } else {
            // Keys its chat still holds are not the next conversation's.
            router.state.topics[0].early_keys = vec![process.clone()];
        }
        harness.lock().agents = vec![named];
        router.tick().unwrap();
        let chats = open_chats(&router);
        assert_eq!(chats.len(), 1, "{chats:?}");
        assert_eq!(chats[0].0, "conversation-a");
        assert!(!router.state.topics[0].process_key_spent);
        assert_eq!(router.outbound_references(&text) != "a", first);
    }
}

/// Moved to another computer, by whose id its key begins there, an agent keeps its chat.
#[test]
fn the_chat_of_a_moved_agent_goes_on_as_the_one_it_is_there() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    let here = vendetta_protocol::conversation_key("", "claude", 0, "", "old");
    let there = vendetta_protocol::worker_key("00112233aabbccdd", &here).unwrap();
    let at = |key: &str, process: u32, early: Value| {
        let mut agent = showing("old");
        agent["conversation_key"] = json!(key);
        agent["process_key"] = json!(vendetta_protocol::process_key(
            "boot", "claude", process, "11"
        ));
        agent["early_keys"] = early;
        agent
    };
    harness.lock().agents = vec![at(&here, 7, json!([]))];
    router.tick().unwrap();
    let chat = |router: &Router| {
        let chats = open_chats(router);
        assert_eq!(chats.len(), 1, "{chats:?}");
        (chats[0].0.to_owned(), chats[0].1.clone())
    };
    let before = chat(&router);
    assert_eq!(before.0, here);
    harness.lock().agents = vec![at(&there, 8, json!([here]))];
    router.tick().unwrap();
    router.tick().unwrap();
    let after = chat(&router);
    assert_eq!(after.0, there);
    assert_eq!(after.1, before.1);
}
