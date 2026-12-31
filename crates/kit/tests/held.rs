//! The owner's messages that wait on the device while their server is away.
use serde_json::{Value, json};
use vendetta_app_wire as wire;
use vendetta_kit::chat::{Chat, Effect, MAX_MESSAGES};
use vendetta_kit::models::{Delivery, Message};

const NOW: i64 = 1_800_000_000_000;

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
    chat.go("a", NOW);
    assert_eq!(of(&chat, "a").receipt, None);
    assert!(!of(&chat, "a").cancellable);
    assert_eq!(
        of(&chat, "b").reason.as_deref(),
        Some("It goes after the ones before it.")
    );
    chat.went_to("a", NOW);
    chat.apply(&json!({"type": "sent", "client_id": "a", "id": "20000"}));
    assert_eq!(of(&chat, "a").id, "20000");
    assert!(!held(&chat).contains(&"a".to_owned()));
}

#[test]
fn a_message_kept_through_a_restart_goes_as_it_was_written() {
    let mut chat = online();
    write(&mut chat, "a", "t1", 10);
    // Its photo was going up as the app ended.
    chat.go("a", NOW);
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
    // Written, and nothing heard since: it goes again.
    chat.went_to("a", NOW);
    let later = restarted(&chat);
    assert_eq!(held(&later), ["a"]);
    assert_eq!(later.ago("a", NOW + 5), Some(5));
    let a = of(&later, "a");
    assert!(a.delivery == Some(Delivery::Sending) && !a.is_held());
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
    chat.go("a", NOW);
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
    chat.go("b", NOW);
    chat.went_to("b", NOW);
    chat.apply(&json!({"type": "send_failed", "client_id": "b", "message": "Unknown topic"}));
    let b = of(&chat, "b");
    assert_eq!(b.delivery, Some(Delivery::Failed));
    assert_eq!(b.error.as_deref(), Some("Unknown topic"));
    assert!(
        held(&chat).is_empty() && !chat.hold("b"),
        "a refused one waits for the owner"
    );
}

/// A server that judges a message by its `ago_ms`, or one from before that.
fn at(judges: bool) -> Chat {
    let mut chat = online();
    let features = json!({"send_age": judges, "personal_hub": false, "narration": false,
        "narration_rewrite": false, "voice_max_seconds": 300});
    chat.apply(&json!({"type": "features", "seq": 2, "features": features}));
    assert_eq!(chat.state.features.send_age, judges);
    chat
}

/// Writes `a` to the server, and hears that it has it as message 20000.
fn answered(chat: &mut Chat) {
    write(chat, "a", "t1", 10);
    assert!(chat.go("a", NOW));
    chat.went_to("a", NOW);
    chat.apply(&json!({"type": "sent", "client_id": "a", "id": "20000"}));
}

#[test]
fn a_message_goes_at_each_connection_until_its_outcome() {
    for ends in [
        json!({"type": "outcome", "topic": "t1", "id": "20000", "outcome": "accepted", "seq": 9}),
        json!({"type": "receipt", "topic": "t1", "id": "20000", "receipt": "cancelled", "seq": 9}),
        json!({"type": "sent", "client_id": "a", "id": "20000", "outcome": "accepted"}),
    ] {
        let mut chat = at(true);
        answered(&mut chat);
        assert!(held(&chat).is_empty(), "once a connection");
        for _ in 0..2 {
            chat.fail_unconfirmed_except(&[]);
            assert_eq!(held(&chat), ["a"]);
            assert!(
                !of(&chat, "a").is_held(),
                "the server has it: no Cancel here"
            );
            assert!(chat.go("a", NOW + 1));
            chat.went_to("a", NOW + 1);
            chat.apply(&json!({"type": "sent", "client_id": "a", "id": "20000"}));
        }
        assert_eq!(chat.ago("a", NOW + 9), Some(9), "since it first went");
        chat.apply(&ends);
        assert!(!chat.keeps("a"), "{ends}");
        chat.fail_unconfirmed_except(&[]);
        assert!(held(&chat).is_empty());
        assert_eq!(chat.list("t1").len(), 1);
    }
}

#[test]
fn the_servers_copy_of_a_message_is_kept_like_it() {
    let mut chat = at(true);
    write(&mut chat, "a", "t1", 10);
    chat.go("a", NOW);
    chat.went_to("a", NOW);
    let copy = |id: &str, outcome: Value| {
        json!({"type": "message", "seq": id.parse::<u64>().unwrap(), "message": {"id": id, "topic": "t1", "from": "owner", "ts": 10,
            "kind": "text", "text": "a", "format": "plain", "client_id": "a", "outcome": outcome}})
    };
    chat.apply(&copy("20000", Value::Null));
    let mut later = restarted(&chat);
    assert_eq!(held(&later), ["a"]);
    // Lost there, it ran as another message: still one here.
    later.go("a", NOW);
    later.went_to("a", NOW);
    later.apply(&copy("20001", json!("accepted")));
    assert!(!later.keeps("a"));
    assert_eq!(later.list("t1").len(), 1);
    assert_eq!(of(&later, "a").id, "20001");
}

#[test]
fn a_message_the_server_says_it_lost_goes_on_the_same_connection() {
    for judges in [true, false] {
        let mut chat = at(judges);
        answered(&mut chat);
        let lost =
            json!({"type": "lost", "sends": [{"client_id": "a", "id": "20000", "topic": "t1"}]});
        chat.apply(&lost);
        assert_eq!(held(&chat), ["a"]);
        assert_eq!(of(&chat, "a").delivery, Some(Delivery::Sending));
        // One whose files are gone says so.
        chat.fail_local("a", "Its file is gone");
        assert_eq!(of(&chat, "a").delivery, Some(Delivery::Failed));
    }
}

/// As after the owner stopped it, or from an earlier version: nothing here says it still goes.
#[test]
fn a_lost_message_this_device_does_not_keep_shows_as_not_sent() {
    let mut chat = online();
    let copy = json!({"id": "20000", "topic": "t1", "from": "owner", "ts": 9, "kind": "text",
                      "format": "plain", "text": "old", "client_id": "a"});
    chat.apply(&json!({"type": "message", "seq": 90, "message": copy}));
    assert!(!chat.keeps("a"));
    chat.apply(
        &json!({"type": "lost", "sends": [{"client_id": "a", "id": "20000", "topic": "t1"}]}),
    );
    assert!(held(&chat).is_empty());
    let message = of(&chat, "a");
    assert_eq!(message.delivery, Some(Delivery::Failed));
    assert_eq!(message.error.as_deref(), Some("Not sent"));
    assert!(!message.may_run_twice() && message.offers_send_again());
}

/// A page's send is kept once written; before that, only the page can send it again.
#[test]
fn a_pages_send_goes_again_with_its_page_or_not_at_all() {
    let mut chat = online();
    chat.add_outgoing(
        "a",
        &json!({"topic": "t1", "ts": 1, "text": "done", "page": "Plan"}),
    );
    assert_eq!(of(&chat, "a").page.as_deref(), Some("Plan"));
    chat.fail_local("a", "Offline. Not sent.");
    assert!(!of(&chat, "a").offers_send_again());
    assert!(!chat.again("a", "a", NOW) && held(&chat).is_empty());

    chat.add_outgoing(
        "b",
        &json!({"topic": "t1", "ts": 2, "text": "done", "page": "Plan"}),
    );
    chat.keep_send(
        "b",
        &json!({"type": "send", "client_id": "b", "topic": "t1", "text": "done", "page": "p1"}),
    );
    chat.went_to("b", NOW);
    chat.fail_local("b", "Not confirmed");
    assert!(of(&chat, "b").offers_send_again());
    assert!(chat.again("b", "b", NOW));
    let kept: Value = serde_json::from_str(of(&chat, "b").unsent.as_deref().unwrap()).unwrap();
    assert_eq!(kept["page"], "p1");
}

#[test]
fn one_that_may_have_arrived_waits_for_the_owner_and_then_goes_as_new() {
    let mut chat = at(true);
    write(&mut chat, "a", "t1", 10);
    chat.go("a", NOW);
    chat.went_to("a", NOW);
    chat.fail_unconfirmed_except(&[]);
    chat.go("a", NOW);
    chat.apply(&json!({"type": "send_failed", "client_id": "a", "unsure": true, "message": "It may have arrived."}));
    let a = of(&chat, "a");
    assert_eq!(a.error.as_deref(), Some("Not confirmed"));
    assert!(a.may_run_twice() && a.offers_send_again());
    let mut chat = restarted(&chat);
    assert!(held(&chat).is_empty());
    assert!(chat.again("a", "a", NOW));
    assert_eq!(held(&chat), ["a"]);
    assert_eq!(chat.held()[0].frame["mentions"][0]["id"], "x");
    assert_eq!(
        chat.ago("a", NOW),
        None,
        "the owner's word, not the clock's"
    );
}

#[test]
fn a_server_that_cant_judge_a_message_gets_it_within_a_day_as_the_same_device() {
    let hour = 60 * 60 * 1000;
    for (later, device, goes) in [
        (22 * hour, "d1", true),
        (24 * hour, "d1", false),
        (-hour, "d1", false),
        (hour, "d2", false),
    ] {
        for judges in [true, false] {
            let mut chat = at(judges);
            write(&mut chat, "a", "t1", 10);
            chat.go("a", NOW);
            chat.went_to("a", NOW);
            chat.fail_unconfirmed_except(&[]);
            chat.state.device = Some(device.into());
            assert_eq!(
                chat.go("a", NOW + later),
                goes || judges,
                "{later} {device}"
            );
            let failed = of(&chat, "a").delivery == Some(Delivery::Failed);
            assert_eq!(failed, !(goes || judges));
            if failed {
                // As the owner sends it again it goes, and may run twice.
                assert!(of(&chat, "a").may_run_twice());
                assert!(chat.again("a", "a", NOW + later) && chat.go("a", NOW + later));
            }
        }
    }
    // What it took is not asked again: it says itself what it lost.
    let mut chat = at(false);
    answered(&mut chat);
    chat.fail_unconfirmed_except(&[]);
    assert!(held(&chat).is_empty());
}

/// Writes `a` at this connection, which ends with no answer.
fn broke(chat: &mut Chat) {
    assert_eq!(held(chat), ["a"]);
    assert!(chat.go("a", NOW));
    chat.went_to("a", NOW);
    chat.fail_unconfirmed_except(&[]);
}

#[test]
fn a_message_that_ends_each_connection_goes_three_times_and_then_waits_for_the_owner() {
    let mut chat = at(true);
    write(&mut chat, "a", "t1", 10);
    broke(&mut chat);
    broke(&mut chat);
    // Any answer begins the count anew.
    chat.go("a", NOW);
    chat.went_to("a", NOW);
    chat.apply(&json!({"type": "sent", "client_id": "a", "id": "20000"}));
    chat.apply(&json!({"type": "lost", "sends": [{"client_id": "a"}]}));
    broke(&mut chat);
    broke(&mut chat);
    write(&mut chat, "b", "t1", 11);
    // Also over the app's end.
    let mut chat = restarted(&chat);
    assert!(chat.go("a", NOW));
    chat.went_to("a", NOW);
    assert_eq!(chat.fail_unconfirmed_except(&[]), ["a"]);
    let a = of(&chat, "a");
    assert_eq!(
        (a.delivery, a.error.as_deref()),
        (Some(Delivery::Failed), Some("Not confirmed"))
    );
    assert!(!a.may_run_twice(), "its server knows when it first went");
    assert_eq!(held(&chat), ["b"], "those behind it go");
    // The owner's word gives it as many again.
    assert!(chat.again("a", "a", NOW + 5));
    assert_eq!(chat.ago("a", NOW + 5), Some(5));
    chat.discard("b");
    broke(&mut chat);
    assert_eq!(held(&chat), ["a"]);
}

#[test]
fn one_the_server_took_is_not_said_to_be_unconfirmed_when_it_forgot_it() {
    for outcome in ["queued", "delivered"] {
        let mut chat = at(true);
        answered(&mut chat);
        if outcome == "delivered" {
            chat.apply(&json!({"type": "delivered", "topic": "t1", "id": "20000", "seq": 9}));
        }
        let was = of(&chat, "a").delivery;
        chat.fail_unconfirmed_except(&[]);
        assert!(chat.go("a", NOW));
        chat.went_to("a", NOW);
        chat.apply(&json!({"type": "send_failed", "client_id": "a", "unsure": true, "message": "It may have arrived."}));
        let a = of(&chat, "a");
        assert_eq!((a.delivery, a.error.as_deref()), (was, None), "{outcome}");
        assert!(held(&chat).is_empty() && chat.keeps("a"));
    }
}

#[test]
fn a_written_message_whose_chat_is_gone_shows_and_goes_elsewhere_only_as_the_owner_says() {
    for taken in [false, true] {
        let mut chat = at(true);
        if taken {
            answered(&mut chat);
        } else {
            write(&mut chat, "a", "t1", 10);
            chat.go("a", NOW);
            chat.went_to("a", NOW);
        }
        chat.fail_unconfirmed_except(&[]);
        chat.apply(&snapshot(&[("t2", "two")], json!([])));
        assert_eq!(chat.unplaced().len(), 1, "taken: {taken}");
        let mut discarded = chat.copied();
        discarded.discard("a");
        assert!(discarded.unplaced().is_empty() && discarded.find_send("a").is_none());
        chat.place("a", "t2", "b");
        assert!(chat.unplaced().is_empty() && held(&chat).is_empty());
        let b = of(&chat, "b");
        assert_eq!(b.error.as_deref(), Some("Not confirmed"));
        assert!(b.may_run_twice() && b.receipt.is_none());
        assert!(chat.again("b", "b", NOW));
        assert_eq!(chat.held()[0].frame["topic"], "t2");
    }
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
    chat.went_to("went", NOW);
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
    // It went since, as the chat knows.
    chat.went_to("a", NOW);
    let went = chat.save_send("a");
    let mut later = restarted(&chat);
    later.load_send("a", unsent.as_deref());
    assert_eq!(later.ago("a", NOW), Some(0));
    // Or as only the later copy knows.
    let mut later = restarted(&before);
    later.load_send("a", unsent.as_deref());
    later.load_send("a", went.as_deref());
    later.fail_unconfirmed_except(&[]);
    assert_eq!(held(&later), ["a"]);
    assert_eq!(later.ago("a", NOW), Some(0));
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
    chat.went_to("a", NOW);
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

/// The chat t1 as a group's, while its keeper is away or there.
fn group_topic(away: bool) -> Value {
    json!({"id": "t1", "title": "t1", "state": "idle", "fleet_key": "one", "master": false,
        "manager": false, "read": "0", "created_ms": 1, "muted": false, "kept": false,
        "ephemeral": false, "reload_pending": false,
        "group_chat": {"members": [], "asks": [], "away": away}})
}

fn group_is(chat: &mut Chat, seq: u64, away: bool) {
    let topic = group_topic(away);
    chat.apply(&json!({"type": "topic", "seq": seq, "topic": topic}));
    let group = chat.state.topics["t1"].group_chat.as_ref();
    assert_eq!(group.map(|group| group.away), Some(away));
}

#[test]
fn what_is_written_to_a_group_waits_while_who_keeps_it_is_away() {
    let mut chat = online();
    group_is(&mut chat, 2, true);
    write(&mut chat, "a", "t1", 10);
    write(&mut chat, "b", "t1", 11);
    write(&mut chat, "c", "t2", 12);
    assert_eq!(held(&chat), ["c"], "another chat's goes");
    let mut chat = restarted(&chat);
    group_is(&mut chat, 2, true);
    assert!(held(&chat).iter().all(|id| id == "c"));
    group_is(&mut chat, 3, false);
    let ids = held(&chat);
    let group: Vec<_> = ids.iter().filter(|id| *id != "c").collect();
    assert_eq!(group, ["a", "b"], "in the order written, once each");
}

#[test]
fn a_message_the_group_could_not_take_waits_again_and_says_why() {
    let mut chat = online();
    group_is(&mut chat, 2, false);
    write(&mut chat, "a", "t1", 10);
    assert_eq!(held(&chat), ["a"]);
    group_is(&mut chat, 3, true);
    let refused = json!({"type": "send_failed", "client_id": "a", "reason": "starting",
        "message": "The group can't be reached"});
    chat.apply(&refused);
    let a = of(&chat, "a");
    assert!(a.is_held() && a.error.is_none(), "{a:?}");
    assert!(
        a.reason
            .as_deref()
            .unwrap()
            .contains("The group can't be reached")
    );
    assert!(held(&chat).is_empty());
    group_is(&mut chat, 5, false);
    assert_eq!(held(&chat), ["a"]);
}

/// The server refuses `id` as nobody who keeps the group was reached; what goes again after a rest.
fn refused_as_away(chat: &mut Chat, id: &str) -> Vec<String> {
    let frame = json!({"type": "send_failed", "client_id": id, "reason": "starting",
        "message": "The group can't be reached"});
    let effects = chat.apply(&frame).into_iter();
    effects
        .filter_map(|effect| match effect {
            Effect::SendAgain { topic, after_ms } => {
                assert!((1_000..=5_000).contains(&after_ms), "{after_ms}");
                Some(topic)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_message_refused_by_a_group_that_never_looked_away_goes_again_after_a_rest() {
    let mut chat = online();
    group_is(&mut chat, 2, false);
    write(&mut chat, "a", "t1", 10);
    write(&mut chat, "b", "t1", 11);
    chat.go("a", NOW);
    chat.go("b", NOW);
    assert_eq!(refused_as_away(&mut chat, "a"), ["t1"]);
    assert_eq!(refused_as_away(&mut chat, "b"), ["t1"]);
    assert_eq!(held(&chat), ["a", "b"], "in the order written");
}

#[test]
fn a_message_refused_only_after_its_group_is_back_goes_again_after_a_rest() {
    let mut chat = online();
    group_is(&mut chat, 2, false);
    write(&mut chat, "a", "t1", 10);
    chat.go("a", NOW);
    group_is(&mut chat, 3, true);
    group_is(&mut chat, 4, false);
    assert!(held(&chat).is_empty(), "it is still on its way");
    assert_eq!(refused_as_away(&mut chat, "a"), ["t1"]);
    assert_eq!(held(&chat), ["a"]);
    // One heard to be away again waits for it to be back.
    chat.go("a", NOW);
    group_is(&mut chat, 5, true);
    assert!(refused_as_away(&mut chat, "a").is_empty());
    assert!(held(&chat).is_empty());
}
