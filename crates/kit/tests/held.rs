//! The owner's messages that wait on the device while their server is away.
use serde_json::{Value, json};
use vendetta_app_wire as wire;
use vendetta_kit::chat::{Chat, MAX_MESSAGES};
use vendetta_kit::models::{Delivery, Message};

fn snapshot(topics: &[(&str, &str)], messages: Value) -> Value {
    let topics: Vec<Value> = (topics.iter())
        .map(|(id, key)| {
            json!({"id": id, "title": id, "state": "idle", "fleet_key": key,
            "master": false, "manager": false, "read": "0", "created_ms": 1, "muted": false,
            "kept": false, "ephemeral": false, "reload_pending": false})
        })
        .collect();
    json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d1", "features": {},
        "groups": [], "root_read": "0", "queues": [], "older": [], "topics": topics, "messages": messages,
        "waiting": []})
}

fn online() -> Chat {
    let mut chat = Chat::new();
    chat.apply(&snapshot(&[("t1", "one"), ("t2", "two")], json!([])));
    chat
}

/// Writes a message as an app does, with the server away.
fn write(chat: &mut Chat, id: &str, topic: &str, ts: i64) {
    chat.add_outgoing(id, &json!({"topic": topic, "ts": ts, "text": id}));
    let mentions = json!([{"kind": "task", "id": "x"}]);
    chat.keep_send(
        id,
        &json!({"type": "send", "client_id": id, "topic": topic, "text": id,
        "mentions": mentions, "attachments": [{"data": "AAAA"}]}),
    );
    assert!(chat.hold(id));
}

fn of<'a>(chat: &'a Chat, id: &str) -> &'a Message {
    chat.find_send(id).expect("the message is kept")
}

fn held(chat: &Chat) -> Vec<String> {
    chat.held().into_iter().map(|h| h.client_id).collect()
}

/// As the app ends and starts again.
fn restarted(chat: &Chat) -> Chat {
    let mut later = Chat::new();
    assert!(later.load_meta(&chat.save_meta()));
    for topic in ["t1", "t2"] {
        later.load_chat(topic, &chat.save_chat(topic));
    }
    later.fail_unconfirmed_except(&[]);
    later
}

#[test]
fn a_message_waits_with_its_reason_and_goes_once_in_the_order_written() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    write(&mut chat, "b", "t1", 10);
    write(&mut chat, "c", "t2", 11);
    let a = of(&chat, "a");
    assert_eq!(a.receipt, Some(wire::Receipt::Waiting));
    assert!(a.is_held() && a.cancellable && a.error.is_none());
    assert!(a.reason.as_deref().unwrap().contains("can't be reached"));
    let ids = held(&chat);
    assert_eq!(
        ids.iter().filter(|id| *id != "c").collect::<Vec<_>>(),
        ["a", "b"]
    );
    // The server is back: it goes, the next one of its chat waits for it, and says so.
    chat.apply(&snapshot(&[("t1", "one"), ("t2", "two")], json!([])));
    assert_eq!(held(&chat).len(), 3, "a snapshot settles none of them");
    chat.go("a");
    assert_eq!(of(&chat, "a").receipt, None);
    assert!(!of(&chat, "a").cancellable);
    assert_eq!(
        of(&chat, "b").reason.as_deref(),
        Some("It goes after the ones before it.")
    );
    chat.went_to("a");
    chat.apply(&json!({"type": "sent", "client_id": "a", "id": "20000"}));
    assert_eq!(of(&chat, "a").id, "20000");
    assert!(!held(&chat).contains(&"a".to_owned()));
}

#[test]
fn a_message_kept_through_a_restart_goes_as_it_was_written() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    // Its photo was going up as the app ended.
    chat.go("a");
    let later = restarted(&chat);
    let [one] = &later.held()[..] else {
        panic!("one waits")
    };
    assert_eq!(one.topic.as_deref(), Some("t1"));
    assert_eq!(one.frame["mentions"][0]["id"], "x");
    assert!(
        one.frame.get("attachments").is_none(),
        "its bytes are the app's"
    );
    // Written, and nothing heard since: only that is not confirmed.
    chat.went_to("a");
    let later = restarted(&chat);
    assert!(later.held().is_empty());
    assert_eq!(of(&later, "a").delivery, Some(Delivery::Failed));
}

#[test]
fn a_message_written_behind_waiting_ones_waits_its_turn() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    for (id, topic, waits) in [("b", "t1", true), ("c", "t2", false)] {
        chat.add_outgoing(id, &json!({"topic": topic, "ts": 11, "text": id}));
        chat.keep_send(
            id,
            &json!({"type": "send", "client_id": id, "topic": topic}),
        );
        assert_eq!(chat.hold_behind(id), waits);
    }
    // One that goes again keeps its place before those written after it.
    chat.go("a");
    chat.add_outgoing("a", &json!({"topic": "t1", "ts": 99, "text": "a"}));
    assert!(!chat.hold_behind("a"));
    assert!(chat.hold("a"));
    assert_eq!(held(&chat), ["a", "b"]);
}

#[test]
fn a_waiting_message_is_taken_back_and_a_refused_one_fails() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    write(&mut chat, "b", "t1", 11);
    chat.discard("a");
    assert!(chat.find_send("a").is_none());
    chat.go("b");
    chat.went_to("b");
    chat.apply(&json!({"type": "send_failed", "client_id": "b", "message": "Unknown topic"}));
    let b = of(&chat, "b");
    assert_eq!(b.delivery, Some(Delivery::Failed));
    assert_eq!(b.error.as_deref(), Some("Unknown topic"));
    assert!(
        held(&chat).is_empty() && !chat.hold("b"),
        "a refused one waits for the owner"
    );
}

#[test]
fn one_written_before_and_never_answered_does_not_wait() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    chat.went_to("a");
    chat.fail_unconfirmed_except(&[]);
    // Send again, offline: the first may have run.
    chat.discard("a");
    chat.add_outgoing("a", &json!({"topic": "t1", "ts": 12, "text": "a"}));
    chat.keep_send(
        "a",
        &json!({"type": "send", "client_id": "a", "topic": "t1"}),
    );
    assert!(!chat.hold("a"));
}

#[test]
fn a_message_whose_chat_is_not_listed_waits_in_sight_until_it_is() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    chat.apply(&snapshot(&[("t2", "two")], json!([])));
    assert!(held(&chat).is_empty());
    let chat = restarted(&chat);
    assert_eq!(chat.unplaced().len(), 1);
    // Its chat is back, under another ID.
    let mut back = chat.copied();
    back.apply(&snapshot(&[("t2", "two"), ("t9", "one")], json!([])));
    let [one] = &back.held()[..] else {
        panic!("it goes")
    };
    assert_eq!(one.frame["topic"], "t9");
    // Or the owner puts it in another.
    let mut placed = chat;
    placed.place("a", "t2", "b");
    let one = &placed.held()[0];
    assert_eq!(
        (&one.frame["topic"], &one.frame["client_id"]),
        (&json!("t2"), &json!("b"))
    );
    assert!(placed.unplaced().is_empty());
}

#[test]
fn a_waiting_message_outlives_all_its_chat_got_meanwhile() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    let said: Vec<Value> = (0..MAX_MESSAGES + 5)
        .map(|n| {
            json!({"id": (20_000 + n).to_string(), "topic": "t1", "from": "agent",
            "ts": 20, "kind": "text", "text": "Said", "format": "plain"})
        })
        .collect();
    chat.apply(&snapshot(&[("t1", "one"), ("t2", "two")], json!(said)));
    assert_eq!(held(&chat), ["a"]);
}

#[test]
fn a_chat_deleted_by_an_event_leaves_what_the_server_never_confirmed() {
    let mut chat = online();
    write(&mut chat, "waits", "t1", 10);
    chat.add_outgoing("went", &json!({"topic": "t1", "ts": 11, "text": "went"}));
    chat.went_to("went");
    let deleted =
        json!({"type": "events", "events": [{"type": "topic_deleted", "seq": 2, "topic": "t1"}]});
    chat.apply(&deleted);
    assert!(held(&chat).is_empty(), "no chat to go to");
    let unplaced = chat.unplaced();
    assert_eq!(unplaced.len(), 1);
    assert_eq!(
        (unplaced[0].chat.as_str(), unplaced[0].message.text.as_str()),
        ("t1", "waits")
    );
    chat.fail_local("went", "Unknown topic");
    assert_eq!(chat.unplaced().len(), 2);
    // Listed again, it has them back.
    chat.apply(&snapshot(&[("t9", "one")], json!([])));
    assert_eq!(held(&chat), ["waits"]);
}

#[test]
fn a_message_saved_as_it_changed_is_there_once_whatever_its_chat_was_saved_with() {
    let before = online();
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    let unsent = chat.save_send("a");
    // The app ended before its chat was saved: it waits, and goes.
    let mut later = restarted(&before);
    later.load_send("a", unsent.as_deref());
    assert_eq!(held(&later), ["a"]);
    // Saved with its chat too: still one.
    let mut later = restarted(&chat);
    later.load_send("a", unsent.as_deref());
    assert_eq!(held(&later), ["a"]);
    // It went since, as the chat knows: it doesn't go again by itself.
    chat.went_to("a");
    let went = chat.save_send("a");
    let mut later = restarted(&chat);
    later.load_send("a", unsent.as_deref());
    assert!(held(&later).is_empty());
    // Or as only the later copy knows.
    let mut later = restarted(&before);
    later.load_send("a", unsent.as_deref());
    later.load_send("a", went.as_deref());
    later.fail_unconfirmed_except(&[]);
    assert!(held(&later).is_empty());
    assert_eq!(of(&later, "a").delivery, Some(Delivery::Failed));
}

#[test]
fn a_message_saved_before_its_chat_got_a_new_id_waits_in_the_chat_it_is_in() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    let before = chat.save_send("a");
    chat.apply(&snapshot(&[("t8", "one"), ("t2", "two")], json!([])));
    assert_eq!(of(&chat, "a").topic.as_deref(), Some("t8"));
    let mut later = Chat::new();
    assert!(later.load_meta(&chat.save_meta()));
    later.load_chat("t8", &chat.save_chat("t8"));
    later.load_send("a", before.as_deref());
    later.fail_unconfirmed_except(&[]);
    let held = later.held();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].topic.as_deref(), Some("t8"));
    assert_eq!(held[0].frame["topic"], "t8");
}

#[test]
fn a_refusal_is_kept_though_its_chat_was_saved_as_the_message_went() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    chat.went_to("a");
    let mut later = restarted(&chat);
    chat.apply(&json!({"type": "send_failed", "client_id": "a", "message": "Refused"}));
    later.load_send("a", chat.save_send("a").as_deref());
    later.fail_unconfirmed_except(&[]);
    assert_eq!(of(&later, "a").error.as_deref(), Some("Refused"));
    assert!(!of(&later, "a").may_run_twice());
}

#[test]
fn a_message_cancelled_stays_so_though_its_chat_was_saved_with_it() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    let mut later = restarted(&chat);
    chat.discard("a");
    assert_eq!(chat.save_send("a"), None);
    later.load_send("a", None);
    assert!(later.find_send("a").is_none());
}

#[test]
fn the_state_is_saved_current_to_what_the_copy_beside_it_has() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    let state = chat.meta_at("e0".into(), 0);
    assert_eq!((state.epoch.as_str(), state.seq), ("e0", 0));
    assert!(state.messages.is_empty());
    assert_eq!(held(&chat), ["a"]);
}
