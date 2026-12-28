//! Replays the server-generated frame sequences in `fixtures/app` through the
//! chat engine and checks the state they must leave, as both apps do.
use serde_json::{Map, Value, json};
use std::path::Path;
use vendetta_kit::chat::{Chat, ChatReport, Effect};
use vendetta_kit::models::{Delivery, Sender};

const NOW: i64 = 1_800_000_000_000;

fn projection(chat: &Chat) -> Value {
    let state = &chat.state;
    let topics: Vec<Value> = state
        .topics
        .values()
        .map(|t| json!({"id": t.id, "title": t.title, "state": t.state.name(), "read": t.read}))
        .collect();
    let mut messages = Map::new();
    for (k, list) in &state.messages {
        let list: Vec<Value> = list
            .iter()
            .map(|m| {
                let mut object = json!({"id": m.id, "from": serde_json::to_value(m.from).unwrap(), "text": m.text, "history": m.history});
                if m.from == Sender::Owner
                    && let Some(delivery) = m.delivery
                {
                    object["delivery"] = serde_json::to_value(delivery).unwrap();
                }
                if let Some(receipt) = m.receipt {
                    object["receipt"] = serde_json::to_value(receipt).unwrap();
                }
                object
            })
            .collect();
        messages.insert(k.clone(), list.into());
    }
    let queues: Map<String, Value> = state
        .queues
        .iter()
        .map(|(k, q)| {
            (
                k.clone(),
                q.items.iter().map(|i| Value::from(i.id.clone())).collect(),
            )
        })
        .collect();
    let unread: Map<String, Value> = state
        .topics
        .keys()
        .map(|k| (k.clone(), chat.unread(Some(k)).into()))
        .collect();
    json!({"topics": topics, "messages": messages, "queues": queues, "unread": unread})
}

#[test]
fn server_fixtures_leave_the_state_ios_left() {
    let dir =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../fixtures/app");
    let mut count = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        count += 1;
        let fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let mut chat = Chat::new();
        let mut requests = Vec::new();
        for frame in fixture["frames"].as_array().unwrap() {
            for effect in chat.apply(frame) {
                if let Effect::GetMessage { topic, id } = effect {
                    requests.push(json!({"topic": topic, "id": id}));
                }
            }
            chat.take_changes();
        }
        let name = path.file_name().unwrap().to_string_lossy();
        assert_eq!(projection(&chat), fixture["expect"], "{name}");
        assert_eq!(
            Value::from(requests),
            fixture.get("requests").cloned().unwrap_or(json!([])),
            "{name}"
        );
        if let Some(chats) = fixture.get("questions").and_then(Value::as_object) {
            for (k, ids) in chats {
                for (id, expected) in ids.as_object().unwrap() {
                    let message =
                        chat.find(Some(k).filter(|k| !k.is_empty()).map(String::as_str), id);
                    assert_eq!(
                        json!(message.and_then(|m| m.question.clone())),
                        *expected,
                        "{name} {k}/{id}"
                    );
                }
            }
        }
        if let Some(chats) = fixture.get("approvals").and_then(Value::as_object) {
            for (k, ids) in chats {
                for (id, expected) in ids.as_object().unwrap() {
                    let message =
                        chat.find(Some(k).filter(|k| !k.is_empty()).map(String::as_str), id);
                    assert_eq!(
                        json!(message.and_then(|m| m.approval.clone())),
                        *expected,
                        "{name} {k}/{id}"
                    );
                }
            }
        }
        if let Some(chats) = fixture.get("secrets").and_then(Value::as_object) {
            for (k, ids) in chats {
                for (id, expected) in ids.as_object().unwrap() {
                    let message =
                        chat.find(Some(k).filter(|k| !k.is_empty()).map(String::as_str), id);
                    assert_eq!(
                        json!(message.and_then(|m| m.secret.clone())),
                        *expected,
                        "{name} {k}/{id}"
                    );
                }
            }
        }
        if let Some(chats) = fixture.get("progress").and_then(Value::as_object) {
            for (k, ids) in chats {
                for (id, expected) in ids.as_object().unwrap() {
                    let message =
                        chat.find(Some(k).filter(|k| !k.is_empty()).map(String::as_str), id);
                    assert_eq!(
                        json!(message.map(|m| m.rev)),
                        expected["rev"],
                        "{name} {k}/{id}"
                    );
                    assert_eq!(
                        json!(message.and_then(|m| m.responses.clone())),
                        expected["responses"],
                        "{name} {k}/{id}"
                    );
                }
            }
        }
    }
    assert!(count > 0);
}

#[test]
fn the_engine_words_what_its_chats_show() {
    use vendetta_kit::models::{AgentState, Message};
    let mut chat = Chat::new();
    assert_eq!(chat.row_preview(Some("t1"), AgentState::Idle), None);
    let turn = json!({
        "id": "120", "topic": "t1", "from": "agent", "ts": 1_700_001_200_000_i64, "kind": "text",
        "format": "progress", "text": "", "rev": 0,
        "responses": ["Let me look.\n⏺ Bash(ls)\nFound it.", "Weighing it", "Fixed."], "thinking": [1],
    });
    chat.upsert_all(vec![Message::from_json(turn).unwrap()]);
    assert_eq!(
        chat.row_preview(Some("t1"), AgentState::Idle).as_deref(),
        Some("Fixed.")
    );
    // A turn's responses by `id~index`: thinking reads nothing, and with tool
    // calls hidden a response reads without its tool lines.
    assert_eq!(
        chat.spoken_text(Some("t1"), "120~0", true),
        "Let me look. ⏺ Bash(ls) Found it."
    );
    assert_eq!(
        chat.spoken_text(Some("t1"), "120~0", false),
        "Let me look. Found it."
    );
    assert_eq!(chat.spoken_text(Some("t1"), "120~1", true), "");
    assert_eq!(
        chat.spoken_text(Some("t1"), "120", true),
        "Let me look. ⏺ Bash(ls) Found it. Fixed."
    );
    assert_eq!(chat.spoken_text(Some("t1"), "120~3", true), "");
    assert_eq!(
        chat.shown(Some("t1"), "120~2").map(|m| m.text).as_deref(),
        Some("Fixed.")
    );
    let thought = json!({
        "id": "121", "topic": "t1", "from": "agent", "ts": 1_700_001_300_000_i64, "kind": "text",
        "format": "progress", "text": "", "rev": 0, "responses": ["Weighing it"], "thinking": [0],
    });
    chat.upsert_all(vec![Message::from_json(thought).unwrap()]);
    assert_eq!(
        chat.row_preview(Some("t1"), AgentState::Running).as_deref(),
        Some("Thinking…")
    );
    assert_eq!(
        chat.row_preview(Some("t1"), AgentState::Idle).as_deref(),
        Some("Ready")
    );
}

#[test]
fn request_results_pass_to_the_app() {
    let mut chat = Chat::new();
    // Each result carries no chat state: the app settles its request with it.
    for kind in ["projects_result", "notes_result", "agents_result"] {
        let effects = chat.apply(&json!({"type": kind, "request": "r1", "ok": true, "value": {}}));
        assert!(matches!(effects.as_slice(), [Effect::Pass(None)]), "{kind}");
    }
}

fn message(id: u64) -> Value {
    json!({"id": id.to_string(), "topic": "t1", "from": "agent", "ts": 1_700_000_000_000_i64 + id as i64,
           "kind": "text", "format": "plain", "text": format!("m{id}")})
}

fn snapshot(epoch: &str, ids: std::ops::Range<u64>, older: bool) -> Value {
    json!({"type": "snapshot", "epoch": epoch, "seq": 1, "device": "d1", "features": {},
           "groups": [], "topics": [{"id": "t1", "title": "t", "state": "idle", "group": "g",
           "master": false, "manager": false, "read": "0", "created_ms": 1, "muted": false,
           "kept": false, "ephemeral": false, "reload_pending": false}],
           "messages": ids.map(message).collect::<Vec<_>>(), "root_read": "0", "queues": [],
           "older": if older { json!(["t1"]) } else { json!([]) }})
}

fn older(before: &str, ids: std::ops::Range<u64>, more: bool) -> Value {
    json!({"type": "older_result", "request": "r", "topic": "t1", "before": before,
           "messages": ids.map(message).collect::<Vec<_>>(), "more": more})
}

fn ids(chat: &Chat) -> Vec<u64> {
    chat.state.messages["t1"]
        .iter()
        .map(|m| m.id.parse().unwrap())
        .collect()
}

fn asks(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Older { topic, before } => {
                assert_eq!(topic.as_deref(), Some("t1"));
                Some(before.clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn an_endpoint_switch_keeps_a_chats_messages_under_its_new_id() {
    // The coordinator names the chat t1; desk, serving directly, names it t9. The
    // hello to desk listed the messages held as `known`, so desk sends none of them.
    let topic = |id: &str| {
        json!({"id": id, "title": "t", "state": "idle", "group": "g", "master": false,
               "manager": false, "read": "0", "created_ms": 1, "muted": false, "kept": false,
               "ephemeral": false, "reload_pending": false, "fleet_key": "conversation-a"})
    };
    let frame = |id: &str, messages: Vec<Value>| {
        json!({"type": "snapshot", "epoch": id, "seq": 1, "device": "d1", "features": {},
               "groups": [], "topics": [topic(id)], "messages": messages, "root_read": "0",
               "queues": [], "older": []})
    };
    let mut chat = Chat::new();
    chat.apply(&frame("t1", (100..103).map(message).collect()));
    chat.apply(&frame("t9", vec![]));
    let held: Vec<(&str, &str)> = chat.state.messages["t9"]
        .iter()
        .map(|m| (m.id.as_str(), m.topic.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(held, [("100", "t9"), ("101", "t9"), ("102", "t9")]);
    assert!(!chat.state.messages.contains_key("t1"));
    // A chat no longer listed under any id is gone, as before.
    let mut other = frame("t5", vec![]);
    other["topics"][0]["fleet_key"] = json!("conversation-b");
    chat.apply(&other);
    assert!(!chat.state.messages.contains_key("t9"));
}

#[test]
fn an_endpoint_switch_keeps_a_chats_messages_until_a_topic_names_its_key() {
    // Back on a just-started coordinator: its snapshot names the chat t1 without a
    // fleet_key yet, and leaves out the messages the hello listed as known.
    let topic = |id: &str, fleet_key: Option<&str>| {
        let mut topic = json!({"id": id, "title": "t", "state": "idle", "group": "g",
               "master": false, "manager": false, "read": "0", "created_ms": 1,
               "muted": false, "kept": false, "ephemeral": false, "reload_pending": false});
        if let Some(fleet_key) = fleet_key {
            topic["fleet_key"] = json!(fleet_key);
        }
        topic
    };
    let frame = |epoch: &str, topic: Value, messages: Vec<Value>| {
        json!({"type": "snapshot", "epoch": epoch, "seq": 1, "device": "d1", "features": {},
               "groups": [], "topics": [topic], "messages": messages, "root_read": "0",
               "queues": [], "older": []})
    };
    let mut held = Vec::new();
    for m in 100..103 {
        let mut m = message(m);
        m["topic"] = json!("t9");
        held.push(m);
    }
    let mut chat = Chat::new();
    chat.apply(&frame("desk", topic("t9", Some("conversation-a")), held));
    chat.apply(&frame("coordinator", topic("t1", None), vec![]));
    assert!(!chat.state.messages.contains_key("t9"));
    assert!(!chat.state.messages.contains_key("t1"));
    chat.take_changes();
    chat.apply(&json!({"type": "topic", "seq": 2, "topic": topic("t1", Some("conversation-a"))}));
    let carried: Vec<(&str, &str)> = chat.state.messages["t1"]
        .iter()
        .map(|m| (m.id.as_str(), m.topic.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(carried, [("100", "t1"), ("101", "t1"), ("102", "t1")]);
    assert!(chat.take_changes().messages.contains_key("t1"));
    assert!(chat.state.unclaimed.is_empty());

    // A later snapshot that names the key takes them the same way.
    let mut chat = Chat::new();
    let mut m = message(100);
    m["topic"] = json!("t9");
    chat.apply(&frame("desk", topic("t9", Some("conversation-a")), vec![m]));
    chat.apply(&frame("coordinator", topic("t1", None), vec![]));
    chat.apply(&frame(
        "coordinator2",
        topic("t1", Some("conversation-a")),
        vec![],
    ));
    assert_eq!(chat.state.messages["t1"][0].id, "100");
    assert!(chat.state.unclaimed.is_empty());
}

/// The owner's send on `desk`, unanswered as a just-started coordinator takes over: its snapshot
/// names the chat by no `fleet_key` yet, which sets the message aside.
fn set_aside() -> Chat {
    let mut desk = snapshot("desk", 100..101, false);
    desk["topics"][0]["fleet_key"] = json!("conversation-a");
    let mut chat = Chat::new();
    chat.apply(&desk);
    chat.add_outgoing("c1", &json!({"topic": "t1", "ts": 9, "text": "Deploy it"}));
    chat.went_to("c1", NOW);
    let mut coordinator = snapshot("coordinator", 0..0, false);
    coordinator["topics"][0]["id"] = json!("t2");
    chat.apply(&coordinator);
    assert!(chat.find_local("c1").is_none(), "set aside");
    chat
}

/// The coordinator names the chat's key, and it takes what was set aside.
fn claimed(mut chat: Chat) -> vendetta_kit::models::Message {
    let mut topic = snapshot("coordinator", 0..0, false)["topics"][0].take();
    topic["id"] = json!("t2");
    topic["fleet_key"] = json!("conversation-a");
    chat.apply(&json!({"type": "topic", "seq": 2, "topic": topic}));
    let message = chat.find_local("c1").expect("back in its chat").clone();
    assert_eq!(message.topic.as_deref(), Some("t2"));
    message
}

#[test]
fn a_send_set_aside_with_its_chat_comes_back_as_it_ended() {
    let failed = json!({"type": "send_failed", "client_id": "c1", "message": "Not confirmed"});
    let mut chat = set_aside();
    chat.apply(&failed);
    let message = claimed(chat);
    assert_eq!(message.delivery, Some(Delivery::Failed));
    assert_eq!(message.error.as_deref(), Some("Not confirmed"));

    let mut chat = set_aside();
    assert_eq!(chat.fail_unconfirmed_except(&[]), ["c1"]);
    assert_eq!(claimed(chat).delivery, Some(Delivery::Failed));

    let mut chat = set_aside();
    chat.apply(&json!({"type": "sent", "client_id": "c1", "id": "120"}));
    let message = claimed(chat);
    assert_eq!(message.id, "120");
    assert_eq!(message.delivery, Some(Delivery::Queued));
}

/// As an earlier version of the iPhone app left it, which moved to a worker by itself.
fn went_to_desk(chat: &mut Chat) {
    let list = chat.state.messages.get_mut("t1").unwrap();
    let message = list.iter_mut().find(|m| m.client_id.is_some()).unwrap();
    message.went_to = vec!["desk".into()];
}

#[test]
fn a_send_may_run_twice_only_where_another_server_had_it_and_nothing_confirmed_it() {
    let mut chat = Chat::new();
    chat.apply(&snapshot("a", 100..101, false));
    chat.add_outgoing("c1", &json!({"topic": "t1", "ts": 9, "text": "Deploy it"}));
    let twice = |chat: &Chat| chat.find_local("c1").unwrap().may_run_twice();
    chat.went_to("c1", NOW);
    chat.fail_unconfirmed_except(&[]);
    assert!(!twice(&chat), "its server knows its ID");
    chat.discard("c1");
    chat.add_outgoing("c1", &json!({"topic": "t1", "ts": 9, "text": "Deploy it"}));
    went_to_desk(&mut chat);
    assert!(!twice(&chat), "still on its way");
    chat.fail_unconfirmed_except(&[]);
    assert!(twice(&chat));
    // Kept with the chat, as after a relaunch.
    let mut later = Chat::new();
    assert!(later.load_meta(&chat.save_meta()) && later.load_chat("t1", &chat.save_chat("t1")));
    assert!(twice(&later));
    // Sent again while offline, it may still have run on desk.
    let again = |chat: &mut Chat| {
        chat.discard("c1");
        chat.add_outgoing("c1", &json!({"topic": "t1", "ts": 9, "text": "Deploy it"}));
        chat.fail_local("c1", "Offline. Not sent.");
        chat.find_local("c1").unwrap().error.clone().unwrap()
    };
    assert_eq!(again(&mut chat), "Not confirmed");
    assert!(twice(&chat));
    // Sent again here, which refuses it: desk's may still have run.
    let refused = json!({"type": "send_failed", "client_id": "c1", "message": "Unknown topic"});
    chat.went_to("c1", NOW);
    chat.apply(&refused);
    assert!(twice(&chat));
    assert_eq!(again(&mut chat), "Not confirmed");
    // A server's refusal ran nothing; one sent again after it never went anywhere.
    let mut here = Chat::new();
    here.apply(&snapshot("a", 100..101, false));
    here.add_outgoing("c1", &json!({"topic": "t1", "ts": 9, "text": "Deploy it"}));
    here.went_to("c1", NOW);
    here.apply(&refused);
    assert_eq!(again(&mut here), "Offline. Not sent.");
    assert!(!twice(&here));
}

/// A send waits for its link, reads as not confirmed as the app reconnects, and
/// is only then written: that is noted all the same.
#[test]
fn a_send_written_after_it_reads_not_confirmed_keeps_that_it_went() {
    let mut chat = Chat::new();
    chat.apply(&snapshot("a", 100..101, false));
    chat.add_outgoing("c1", &json!({"topic": "t1", "ts": 9, "text": "Deploy it"}));
    chat.fail_unconfirmed_except(&[]);
    chat.went_to("c1", NOW);
    chat.fail_local("c1", "Offline. Not sent.");
    let sent = chat.find_local("c1").unwrap();
    assert_eq!(sent.error.as_deref(), Some("Not confirmed"));
    assert!(!sent.may_run_twice());
}

/// The owner's messages whose chat the server doesn't list are named with it until it lists the chat
/// or the owner drops them, over a restart of the app too.
#[test]
fn messages_whose_chat_the_server_does_not_list_are_never_out_of_sight() {
    let waiting = |chat: &Chat| -> Vec<(String, String, String)> {
        let named = chat.unplaced().into_iter();
        named
            .map(|u| (u.message.client_id.unwrap(), u.chat, u.message.text))
            .collect()
    };
    let told = [("c1".to_owned(), "t".to_owned(), "Deploy it".to_owned())];
    let mut chat = set_aside();
    assert_eq!(waiting(&chat), [], "on its way: it goes again by itself");
    chat.fail_unconfirmed_except(&[]);
    assert_eq!(waiting(&chat), told);
    assert!(chat.take_changes().unplaced);

    // Kept over a restart, the message alone: the rest of its chat is the server's.
    let mut later = Chat::new();
    assert!(later.load_meta(&chat.save_meta()));
    assert_eq!(waiting(&later), told);
    assert_eq!(later.state.unclaimed["conversation-a"].len(), 1);
    // Another snapshot without the chat leaves it.
    let mut again = snapshot("coordinator2", 0..0, false);
    again["topics"][0]["id"] = json!("t2");
    later.apply(&again);
    assert_eq!(waiting(&later), told);

    let mut dropped = Chat::new();
    assert!(dropped.load_meta(&later.save_meta()));
    dropped.discard("c1");
    assert_eq!(waiting(&dropped), []);
    assert!(dropped.take_changes().unplaced);
    // Put in another chat, it waits there as it did.
    let mut placed = Chat::new();
    assert!(placed.load_meta(&later.save_meta()));
    // As a new message: under its old ID a server that ran it would only say so again.
    placed.place("c1", "t2", "c2");
    assert_eq!(waiting(&placed), []);
    assert!(placed.find_local("c1").is_none());
    let message = placed.find_local("c2").unwrap();
    assert_eq!(message.id, "local-c2");
    assert!(message.may_run_twice(), "it may have run in the other chat");
    assert_eq!(message.topic.as_deref(), Some("t2"));
    assert_eq!(message.error.as_deref(), Some("Not confirmed"));
    let message = claimed(later);
    assert_eq!(message.delivery, Some(Delivery::Failed));

    // A chat no key names can't be claimed, but its message shows.
    let mut chat = Chat::new();
    chat.apply(&snapshot("desk", 100..101, false));
    chat.add_outgoing("c1", &json!({"topic": "t1", "ts": 9, "text": "Deploy it"}));
    chat.fail_unconfirmed_except(&[]);
    chat.apply(&again);
    assert_eq!(waiting(&chat), told);
}

#[test]
fn an_endpoint_switch_reports_every_carried_message() {
    // Carried messages are appended to the new id first; a snapshot message older than
    // them then reorders that chat, and the report must still hand the app each one,
    // which it never held under that id (the web read `undefined` and blanked).
    let topic = |id: &str| {
        json!({"id": id, "title": "t", "state": "idle", "group": "g", "master": false,
               "manager": false, "read": "0", "created_ms": 1, "muted": false, "kept": false,
               "ephemeral": false, "reload_pending": false, "fleet_key": "conversation-a"})
    };
    let frame = |id: &str, messages: Vec<Value>| {
        json!({"type": "snapshot", "epoch": id, "seq": 1, "device": "d1", "features": {},
               "groups": [], "topics": [topic(id)], "messages": messages, "root_read": "0",
               "queues": [], "older": []})
    };
    let mut chat = Chat::new();
    chat.apply(&frame("t1", (100..103).map(message).collect()));
    chat.take_changes();
    let mut early = message(99);
    early["topic"] = json!("t9");
    chat.apply(&frame("t9", vec![early]));
    let changes = chat.take_changes();
    let change = &changes.messages["t9"];
    let given: Vec<&str> = match change.report(&chat.state, "t9") {
        ChatReport::Reordered { order, changed } => {
            let changed: Vec<&str> = changed.iter().map(|m| m.id.as_str()).collect();
            order
                .iter()
                .map(|m| m.id.as_str())
                .filter(|id| changed.contains(id))
                .collect()
        }
        ChatReport::InPlace { appended, .. } => appended.iter().map(|m| m.id.as_str()).collect(),
        ChatReport::Gone => vec![],
    };
    assert_eq!(given, ["99", "100", "101", "102"]);
}

#[test]
fn a_snapshot_after_a_gap_asks_for_older_pages_until_it_meets_what_was_held() {
    let mut chat = Chat::new();
    // Held from before: 100..110. The server restarted and sent 300..320.
    let mut held = snapshot("e1", 100..110, false);
    held["messages"][9]["history"] = json!(true);
    chat.apply(&held);
    let effects = chat.apply(&snapshot("e2", 300..320, true));
    assert_eq!(asks(&effects), ["300"]);
    assert!(chat.loading_older(Some("t1")));
    // While one page is on its way, scrolling asks for nothing more.
    assert_eq!(chat.load_older(Some("t1")), None);
    let effects = chat.apply(&older("300", 200..300, true));
    assert_eq!(asks(&effects), ["200"]);
    // The connection drops mid-fill; the next one goes on from 200.
    let effects = chat.apply(
        &json!({"type": "welcome", "epoch": "e2", "seq": 1, "device": "d1", "features": {}}),
    );
    assert_eq!(asks(&effects), ["200"]);
    // A page reaching what was held closes the gap; older ones stay to scroll to.
    let effects = chat.apply(&older("200", 105..200, true));
    assert!(asks(&effects).is_empty());
    assert!(!chat.loading_older(Some("t1")) && chat.has_older(Some("t1")));
    assert_eq!(ids(&chat), (100..320).collect::<Vec<_>>());
    assert!(chat.state.gaps.is_empty());
}

/// The server restarted and read the chat's history only after the app was back.
#[test]
fn history_read_after_the_snapshot_joins_what_the_chat_held() {
    let mut chat = Chat::new();
    chat.apply(&snapshot("e1", 100..110, false));
    let mut back = snapshot("e2", 0..0, false);
    back["topics"][0]["history"] = json!("retrying");
    chat.apply(&back);
    assert_eq!(ids(&chat), (100..110).collect::<Vec<_>>());
    let history = |id: u64| {
        let mut wire = message(id);
        wire["history"] = json!(true);
        wire
    };
    let newer = (110..130).map(history).collect::<Vec<_>>();
    chat.apply(&json!({"type": "messages", "seq": 2, "messages": newer}));
    let mut topic = back["topics"][0].clone();
    topic.as_object_mut().unwrap().remove("history");
    chat.apply(&json!({"type": "topic", "seq": 3, "topic": topic}));
    assert_eq!(ids(&chat), (100..130).collect::<Vec<_>>());
    assert!(chat.state.topics["t1"].history.is_none());
}

#[test]
fn a_chat_holding_no_messages_with_older_ones_asks_for_the_newest_page() {
    let mut chat = Chat::new();
    // The server holds the chat's messages but sent none of them: the device
    // listed them as known, and held them only until it restarted.
    chat.apply(&snapshot("e1", 0..0, true));
    assert!(chat.has_older(Some("t1")));
    assert_eq!(chat.load_older(Some("t1")).as_deref(), Some(""));
    assert_eq!(chat.load_older(Some("t1")), None);
    chat.apply(&older("", 350..400, true));
    assert_eq!(ids(&chat), (350..400).collect::<Vec<_>>());
    assert_eq!(chat.load_older(Some("t1")).as_deref(), Some("350"));
}

#[test]
fn a_saved_chat_that_cannot_be_read_is_asked_for_again() {
    let mut chat = Chat::new();
    // The server sent all it holds: no chat of its `older`.
    chat.apply(&snapshot("e1", 100..110, false));
    let (meta, saved) = (chat.save_meta(), chat.save_chat("t1"));
    let welcome =
        json!({"type": "welcome", "epoch": "e1", "seq": 1, "device": "d1", "features": {}});
    let load = |saved: &str| {
        let mut chat = Chat::new();
        assert!(chat.load_meta(&meta));
        (chat.load_chat("t1", saved), chat)
    };
    let (read, mut whole) = load(&saved);
    whole.apply(&welcome);
    assert!(read && !whole.has_older(Some("t1")));
    // One saved without messages has none to ask for.
    let (read, empty) = load("[]");
    assert!(!read && !empty.has_older(Some("t1")));
    // Half a file: a resumed connection sends none of what it held.
    let (read, mut lost) = load(&saved[..saved.len() / 2]);
    lost.apply(&welcome);
    assert!(!read && lost.has_older(Some("t1")));
    assert_eq!(lost.load_older(Some("t1")).as_deref(), Some(""));
    lost.apply(&older("", 100..110, false));
    assert_eq!(ids(&lost), (100..110).collect::<Vec<_>>());
    assert!(!lost.has_older(Some("t1")));
}

#[test]
fn scrolling_up_loads_older_messages_until_the_server_has_no_more() {
    let mut chat = Chat::new();
    // A first snapshot leaves no gap: nothing was held.
    let effects = chat.apply(&snapshot("e1", 380..400, true));
    assert!(asks(&effects).is_empty());
    assert!(chat.has_older(Some("t1")) && !chat.loading_older(Some("t1")));
    chat.take_changes();
    assert_eq!(chat.load_older(Some("t1")).as_deref(), Some("380"));
    // Asking changes what the chat draws above its messages.
    assert!(chat.take_changes().messages["t1"].reordered);
    assert_eq!(chat.load_older(Some("t1")), None);
    chat.apply(&older("380", 330..380, true));
    assert_eq!(ids(&chat).first(), Some(&330));
    assert_eq!(chat.load_older(Some("t1")).as_deref(), Some("330"));
    chat.apply(&older("330", 300..330, false));
    assert!(!chat.has_older(Some("t1")));
    assert_eq!(chat.load_older(Some("t1")), None);
    assert_eq!(ids(&chat), (300..400).collect::<Vec<_>>());
    // A snapshot without the chat in `older` holds nothing more to ask for.
    chat.apply(&snapshot("e2", 390..400, false));
    assert!(!chat.has_older(Some("t1")));
}

#[test]
fn a_new_connection_tells_the_chats_whose_requests_it_forgets() {
    let welcome =
        json!({"type": "welcome", "epoch": "e1", "seq": 1, "device": "d1", "features": {}});
    for connected in [welcome, snapshot("e1", 380..400, true)] {
        let mut chat = Chat::new();
        chat.apply(&snapshot("e1", 380..400, true));
        assert_eq!(chat.load_older(Some("t1")).as_deref(), Some("380"));
        chat.take_changes();
        chat.apply(&connected);
        assert!(chat.has_older(Some("t1")) && !chat.loading_older(Some("t1")));
        assert!(
            chat.take_changes().messages["t1"].reordered,
            "{}",
            connected["type"]
        );
    }
}

#[test]
fn a_stale_status_shows_while_live() {
    let mut chat = Chat::new();
    let mut frame = snapshot("e1", 0..1, false);
    frame["topics"][0]["state"] = json!("unknown");
    frame["topics"][0]["stale_ms"] = json!(1_000);
    chat.apply(&frame);
    assert_eq!(chat.state.topics["t1"].stale_ms, Some(1_000));
    let now = 1_000 + 3 * 3_600_000 + 5_000;
    assert_eq!(
        vendetta_kit::words::stale_for(1_000, now),
        "Status stale for 3h"
    );
    assert_eq!(vendetta_kit::words::stale_for(1_000, 1_500), "Status stale");
}

#[test]
fn saved_and_resumed_with_nothing_missed_a_chat_keeps_what_its_worker_last_said() {
    // A resumed connection sends only what changed after the saved cursor: the
    // saved state must hold the worker's times, or a reload shows this device's.
    let mut chat = Chat::new();
    let mut frame = snapshot("e1", 0..1, false);
    frame["topics"][0]["state"] = json!("running");
    frame["topics"][0]["background"] = json!({"jobs": 2, "since_ms": 5_000});
    chat.apply(&frame);
    let mut turn = frame.clone();
    turn["topics"][0]["id"] = json!("t2");
    turn["topics"][0]["background"] = Value::Null;
    turn["topics"][0]["turn_started_ms"] = json!(7_000);
    turn["topics"][0]["permission_mode"] = json!("acceptEdits");
    turn["topics"][0]["choice_ms"] = json!(6_000);
    turn["topics"][0]["tools"] = json!([{"name": "Bash", "detail": "make"}]);
    frame["topics"] = json!([frame["topics"][0], turn["topics"][0]]);
    chat.apply(&frame);
    let mut loaded = Chat::new();
    assert!(loaded.load_meta(&chat.save_meta()));
    loaded.apply(
        &json!({"type": "welcome", "epoch": "e1", "seq": 1, "device": "d1", "features": {}}),
    );
    let (background, turn) = (&loaded.state.topics["t1"], &loaded.state.topics["t2"]);
    assert_eq!(
        (background.background_jobs, background.background_since_ms),
        (Some(2), Some(5_000))
    );
    assert_eq!(turn.turn_started_ms, Some(7_000));
    assert_eq!(turn.permission_mode.as_deref(), Some("acceptEdits"));
    assert_eq!(background.permission_mode, None);
    assert_eq!((turn.choice_ms, background.choice_ms), (Some(6_000), None));
    assert_eq!(turn.tools.len(), 1);
}

#[test]
fn a_chat_keeps_its_checkout_and_a_group_its_project_record() {
    let mut chat = Chat::new();
    let mut frame = snapshot("e1", 0..1, false);
    frame["groups"] =
        json!([{"id": "g", "name": "shop", "project_id": "git:https://forge.test/me/shop"}]);
    frame["topics"][0]["checkout"] =
        json!({"place": "host", "path": "/p/shop-wt/fix", "name": "fix"});
    chat.apply(&frame);
    assert_eq!(
        chat.state.groups["g"].project_id.as_deref(),
        Some("git:https://forge.test/me/shop")
    );
    let checkout = chat.state.topics["t1"].checkout.clone().unwrap();
    assert_eq!(
        (checkout.place.as_str(), checkout.name.as_str()),
        ("host", "fix")
    );
    // Saved and loaded again, a resumed connection still groups the chat.
    let mut loaded = Chat::new();
    assert!(loaded.load_meta(&chat.save_meta()));
    assert_eq!(loaded.state.topics["t1"].checkout, Some(checkout));
    // A record changed: the app reads the projects again.
    let effects = chat.apply(&json!({"type": "projects", "seq": 2}));
    assert!(matches!(effects.as_slice(), [Effect::Pass(None)]));
}

#[test]
fn a_removed_group_leaves_the_listing_and_its_chats_follow_their_topic_events() {
    let mut chat = Chat::new();
    let mut frame = snapshot("e1", 0..1, false);
    frame["groups"] = json!([{"id": "g", "name": "shop"}, {"id": "g-old", "name": "shop-old"}]);
    frame["topics"][0]["group"] = json!("g-old");
    chat.apply(&frame);
    let mut moved = frame["topics"][0].clone();
    moved["group"] = json!("g");
    chat.apply(&json!({"type": "events", "seq": 3, "events": [
        {"type": "group_removed", "seq": 2, "id": "g-old"},
        {"type": "topic", "seq": 3, "topic": moved},
    ]}));
    assert_eq!(chat.state.groups.keys().collect::<Vec<_>>(), ["g"]);
    assert_eq!(chat.state.topics["t1"].group.as_deref(), Some("g"));
    // One it never had changes nothing.
    chat.apply(&json!({"type": "group_removed", "seq": 4, "id": "g-none"}));
    assert_eq!(chat.state.groups.len(), 1);
}

#[test]
fn known_keys_list_the_newest_messages_first_up_to_the_limit() {
    let mut chat = Chat::new();
    chat.apply(&json!({
        "type": "snapshot", "epoch": "e", "seq": 1,
        "topics": [{"id": "t1", "title": "A", "state": "idle", "read": "0", "created_ms": 5, "group": "g1",
            "master": false, "manager": false, "muted": false, "kept": false, "ephemeral": false, "reload_pending": false}],
        "messages": [
            {"id": "1", "topic": "t1", "from": "agent", "ts": 10, "kind": "text", "text": "old", "format": "markdown", "same": ["k1"]},
            {"id": "2", "topic": "t1", "from": "agent", "ts": 30, "kind": "text", "text": "new", "format": "markdown", "same": ["k3", "k4"]},
            {"id": "3", "from": "agent", "ts": 20, "kind": "text", "text": "root", "format": "markdown", "same": ["k2"]}
        ]
    }));
    assert_eq!(
        chat.known_keys(10),
        ["t1/k3@30", "t1/k4@30", "/k2@20", "t1/k1@10"]
    );
    assert_eq!(chat.known_keys(3), ["t1/k3@30", "t1/k4@30", "/k2@20"]);
    assert_eq!(chat.activity(&chat.state.topics["t1"]), 30);
    let client = json!({"topic": "t1", "ts": 40, "text": "hi"});
    assert!(chat.add_outgoing("c1", &client));
    assert_eq!(chat.find_local("c1").map(|m| m.text.as_str()), Some("hi"));
    assert!(chat.find_local("c2").is_none());
}

/// The server's chat list, as the snapshot, a `list` event, and `welcome`
/// carry it, is the engine's as given, reported only when it changed.
#[test]
fn the_engine_holds_the_servers_list_as_given() {
    let mut chat = Chat::new();
    let list = json!({"master": "t0", "sections": [{"id": "g", "title": "shop", "rows": [
        {"topic": "t2", "depth": 0, "band": "pinned"},
        {"topic": "t1", "depth": 1, "band": "exited", "elsewhere": true},
        {"topic": "t3", "depth": 0, "band": "live", "managed_by": "t9"},
    ]}]});
    let mut frame = snapshot("e1", 0..1, false);
    frame["list"] = list.clone();
    chat.apply(&frame);
    assert!(chat.take_changes().list);
    assert_eq!(serde_json::to_value(&chat.state.list).unwrap(), list);

    let moved = json!({"sections": [{"id": "g", "title": "shop", "rows": [
        {"topic": "t3", "depth": 0, "band": "live"},
    ]}]});
    let mut event = moved.clone();
    event["type"] = json!("list");
    event["seq"] = json!(2);
    chat.apply(&event);
    assert!(chat.take_changes().list);
    assert_eq!(serde_json::to_value(&chat.state.list).unwrap(), moved);

    // A welcome with the same list reports nothing; one with another replaces it.
    let welcome = |list: &Value| json!({"type": "welcome", "epoch": "e1", "seq": 2, "device": "d1", "features": {}, "list": list});
    chat.apply(&welcome(&moved));
    assert!(!chat.take_changes().list);
    chat.apply(&welcome(&list));
    assert!(chat.take_changes().list);
    assert_eq!(chat.state.list.master.as_deref(), Some("t0"));
}

#[test]
fn a_look_at_the_terminal_is_no_part_of_the_chat() {
    let mut chat = Chat::new();
    chat.apply(&snapshot("e1", 380..382, true));
    let look = |id: u64, from: &str, text: &str| {
        let mut wire = message(id);
        wire["from"] = json!(from);
        wire["text"] = json!(text);
        wire
    };
    // The snapshot's event was the first; the messages that come after it, and whether each rings.
    let say = |chat: &mut Chat, id: u64, from: &str, text: &str| {
        let frame = json!({"type": "message", "seq": id, "message": look(id, from, text)});
        let effects = chat.apply(&frame);
        effects.iter().any(|e| matches!(e, Effect::Incoming { .. }))
    };
    let screen = "Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n$ ls";
    assert!(!say(&mut chat, 382, "owner", "/read"));
    assert!(!say(&mut chat, 383, "agent", screen));
    assert_eq!(ids(&chat), [380, 381]);
    // What the owner or the agent says about one stays.
    assert!(!say(&mut chat, 384, "owner", "/read the docs"));
    assert!(say(&mut chat, 385, "agent", "Terminal snapshot taken."));
    assert_eq!(ids(&chat), [380, 381, 384, 385]);
    // A page of nothing but looks is passed, not asked for again.
    assert_eq!(chat.load_older(Some("t1")).as_deref(), Some("380"));
    let page = [look(330, "owner", "/read"), look(331, "agent", screen)];
    chat.apply(
        &json!({"type": "older_result", "request": "r", "topic": "t1", "before": "380",
        "messages": page, "more": true}),
    );
    assert_eq!(ids(&chat), [380, 381, 384, 385]);
    assert_eq!(chat.load_older(Some("t1")).as_deref(), Some("330"));
    chat.apply(&older("330", 300..330, false));
    assert_eq!(ids(&chat).first(), Some(&300));
    // One that carries more than its words is a message like any other.
    let mut photo = look(386, "owner", "/read");
    photo["kind"] = json!("image");
    photo["blobs"] = json!([{"id": "b", "mime": "image/png", "size": 9}]);
    let mut alert = look(387, "agent", screen);
    alert["alert"] = json!("chime");
    for wire in [photo, alert] {
        let id = wire["id"].as_str().unwrap().parse::<u64>().unwrap();
        chat.apply(&json!({"type": "message", "seq": id, "message": wire}));
        assert_eq!(ids(&chat).last(), Some(&id));
    }
}

/// What came while this device was away is asked for even where the newest messages the server
/// sends say nothing.
#[test]
fn a_gap_is_filled_from_messages_the_chat_does_not_hold() {
    let mut chat = Chat::new();
    chat.apply(&snapshot("e1", 100..103, true));
    let mut back = snapshot("e2", 200..203, true);
    for wire in back["messages"].as_array_mut().unwrap() {
        wire["text"] = json!(" ");
    }
    let effects = chat.apply(&back);
    assert_eq!(ids(&chat), [100, 101, 102]);
    assert!(
        matches!(effects.last(), Some(Effect::Older { before, .. }) if before == "200"),
        "{effects:?}"
    );
    chat.apply(&older("200", 101..200, true));
    assert_eq!(ids(&chat).len(), 100);
}

/// A snapshot of a server started as `epoch`, holding `messages` of chat t1.
fn restarted(epoch: &str, messages: &[Value]) -> Value {
    let mut frame = snapshot(epoch, 0..0, false);
    frame["messages"] = json!(messages);
    frame
}

/// What `from` said in chat t1 at `at` seconds: live, its ID by the server's clock, or as the
/// transcript has it.
fn said(from: &str, text: &str, at: u64, history: bool) -> Value {
    let id = at * 1_000_000 + if history { 500 } else { 0 };
    json!({"id": id.to_string(), "topic": "t1", "from": from, "ts": at * 1000, "kind": "text",
        "format": "plain", "text": text, "same": [text], "history": history})
}

/// The next event's number.
fn next_seq() -> u64 {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(2);
    SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn told(chat: &mut Chat, message: Value) {
    chat.apply(&json!({"type": "message", "seq": next_seq(), "message": message}));
}

/// A chat's transcript as the server read it, `more` before it.
fn caught_up(messages: &[Value], more: bool) -> Value {
    json!({"type": "messages", "seq": next_seq(), "catch_up": true, "older": more, "messages": messages})
}

fn held(chat: &Chat) -> Vec<String> {
    let list = chat.list("t1").iter();
    list.map(|m| format!("{}@{}", m.text, m.ts / 1000))
        .collect()
}

/// The same words said again are another message: each live one shows one entry alone.
#[test]
fn each_live_message_takes_the_place_of_its_own_entry_alone() {
    let mut chat = Chat::new();
    chat.apply(&snapshot("e1", 0..0, false));
    told(&mut chat, said("owner", "continue", 100, false));
    told(&mut chat, said("agent", "Done.", 131, false));
    chat.apply(&caught_up(
        &[
            said("owner", "continue", 40, true),
            said("agent", "Done.", 50, true),
            said("owner", "continue", 101, true),
            said("agent", "Done.", 130, true),
            said("owner", "continue", 160, true),
        ],
        false,
    ));
    let whole = [
        "continue@40",
        "Done.@50",
        "continue@100",
        "Done.@131",
        "continue@160",
    ];
    assert_eq!(held(&chat), whole);
    // Sent again, nothing is there twice.
    chat.apply(&caught_up(&[said("owner", "continue", 101, true)], false));
    assert_eq!(held(&chat), whole);
    // The hello names what it holds one by one, a reply's entry as shown by it.
    let known = chat.known_keys(10);
    let named = |id: &str| known.iter().any(|line| line == &format!("t1/#{id}"));
    assert!(
        named("40000500") && named("101000500+100000000") && named("130000500+"),
        "{known:?}"
    );
}

/// Its own prompt stands for the entry the server says, whichever is nearer.
#[test]
fn the_server_says_which_entry_an_owners_message_is() {
    let mut chat = Chat::new();
    chat.apply(&snapshot("e1", 0..0, false));
    let own = said("owner", "continue", 100, false);
    told(&mut chat, own.clone());
    let mut frame = caught_up(&[said("owner", "continue", 99, true)], false);
    frame["copies"] = json!({own["id"].as_str().unwrap(): "130000500"});
    chat.apply(&frame);
    assert_eq!(held(&chat), ["continue@99", "continue@100"]);
    chat.apply(&caught_up(&[said("owner", "continue", 130, true)], false));
    assert_eq!(held(&chat), ["continue@99", "continue@100"]);
}

/// Replies held without their prompts, as the connection was lost between, are inside the gap.
#[test]
fn a_gap_is_filled_around_the_replies_held_in_it() {
    let mut chat = Chat::new();
    chat.apply(&snapshot("e1", 0..0, false));
    told(&mut chat, said("owner", "first", 100, true));
    told(&mut chat, said("agent", "reply", 201, false));
    let mut back = restarted("e2", &[said("owner", "last", 300, true)]);
    back["older"] = json!(["t1"]);
    assert_eq!(asks(&chat.apply(&back)), ["300000500"]);
    let page = |before: &str, messages: &[Value], more: bool| {
        json!({"type": "older_result", "request": "r", "topic": "t1", "before": before,
            "messages": messages, "more": more})
    };
    let newer = [said("owner", "third", 250, true)];
    assert_eq!(
        asks(&chat.apply(&page("300000500", &newer, true))),
        ["250000500"]
    );
    let older = [
        said("owner", "first", 100, true),
        said("owner", "second", 200, true),
    ];
    assert!(asks(&chat.apply(&page("250000500", &older, true))).is_empty());
    let all = [
        "first@100",
        "second@200",
        "reply@201",
        "third@250",
        "last@300",
    ];
    assert_eq!(held(&chat), all);
}

/// An entry the server sends by itself is shown by no prompt, whatever a frame before said: one
/// that catches up gets the prompt as it is now before what was said of it then.
#[test]
fn an_entry_sent_by_itself_shows_beside_the_prompt_taken_for_it() {
    let mut chat = Chat::new();
    let typed = said("owner", "continue", 99, true);
    chat.apply(&restarted("e1", std::slice::from_ref(&typed)));
    let mut own = said("owner", "continue", 100, false);
    own["copy_of"] = json!("101000500");
    told(&mut chat, own.clone());
    let mut frame = caught_up(&[said("owner", "continue", 40, true)], false);
    frame["copies"] = json!({own["id"].as_str().unwrap(): typed["id"]});
    chat.apply(&frame);
    let mut again = typed;
    again["same"] = json!([]);
    chat.apply(&json!({"type": "edit", "seq": next_seq(), "message": again}));
    assert_eq!(held(&chat), ["continue@40", "continue@99", "continue@100"]);
}

/// An edit of a message from before those held brings it, and what is between is asked for: the
/// next page would begin before it.
#[test]
fn an_edit_of_a_message_from_before_those_held_leaves_no_gap() {
    let mut chat = Chat::new();
    let mut first = restarted("e1", &[said("agent", "last", 400, false)]);
    first["older"] = json!(["t1"]);
    assert!(asks(&chat.apply(&first)).is_empty());
    let late = said("owner", "late", 200, false);
    let edit = json!({"type": "edit", "seq": next_seq(), "message": late});
    assert_eq!(asks(&chat.apply(&edit)), ["400000000"]);
    let between = said("agent", "between", 300, false);
    let page = json!({"type": "older_result", "request": "r", "topic": "t1",
        "before": "400000000", "messages": [late, between], "more": true});
    assert!(asks(&chat.apply(&page)).is_empty());
    assert_eq!(held(&chat), ["late@200", "between@300", "last@400"]);
    // One it holds is only edited.
    assert!(asks(&chat.apply(&edit)).is_empty());
}

/// A chat once held whole misses what came between it and what the server reads later, however
/// much of the end came live.
#[test]
fn a_chat_held_whole_before_asks_for_what_came_between() {
    let mut chat = Chat::new();
    let mut first = restarted("e1", &[said("owner", "two", 110, true)]);
    first["older"] = json!(["t1"]);
    chat.apply(&first);
    chat.apply(&caught_up(&[said("owner", "one", 100, true)], false));
    assert!(!chat.has_older(Some("t1")));
    chat.apply(&restarted("e2", &[said("agent", "reply", 401, false)]));
    let mut read = caught_up(&[said("owner", "last", 400, true)], true);
    read["between"] = json!(true);
    assert_eq!(asks(&chat.apply(&read)), ["400000500"]);
}

/// What the owner wrote before the chat's history was read says nothing of what is before it.
#[test]
fn a_message_from_before_the_history_was_read_leaves_no_silent_gap() {
    let mut chat = Chat::new();
    let mut first = restarted("e1", &[said("owner", "one", 100, true)]);
    first["topics"][0]["history"] = json!("retrying");
    chat.apply(&first);
    told(&mut chat, said("owner", "mine", 300, false));
    // Read once the connection was lost: the app holds the newest message, not all before it.
    let mut back = restarted("e2", &[]);
    back["older"] = json!(["t1"]);
    back["joined"] = json!(["t1"]);
    assert_eq!(asks(&chat.apply(&back)), ["300000000"]);
    chat.apply(
        &json!({"type": "older_result", "request": "r", "topic": "t1",
        "before": "300000000", "more": false, "messages": [
            said("owner", "one", 100, true), said("owner", "two", 200, true)]}),
    );
    assert_eq!(held(&chat), ["one@100", "two@200", "mine@300"]);
    // Whole now, it asks for nothing more.
    back["epoch"] = json!("e3");
    assert!(asks(&chat.apply(&back)).is_empty());
}

/// Messages read while a page is on its way may be missing from it: it is asked for again.
#[test]
fn a_page_from_before_the_history_was_read_is_asked_for_again() {
    let mut chat = Chat::new();
    let mut first = restarted("e1", &[said("agent", "last", 300, false)]);
    first["older"] = json!(["t1"]);
    chat.apply(&first);
    assert_eq!(chat.load_older(Some("t1")).as_deref(), Some("300000000"));
    let mut read = caught_up(
        &[
            said("owner", "one", 100, true),
            said("owner", "next", 301, true),
        ],
        false,
    );
    read["between"] = json!(true);
    chat.apply(&read);
    assert_eq!(held(&chat), ["last@300", "next@301"]);
    let page = |messages: &[Value]| {
        json!({"type": "older_result", "request": "r", "topic": "t1", "before": "300000000",
            "messages": messages, "more": false})
    };
    let again = chat.apply(&page(&[said("agent", "two", 110, true)]));
    assert_eq!(asks(&again), ["300000000"]);
    chat.apply(&page(&[
        said("owner", "one", 100, true),
        said("agent", "two", 110, true),
    ]));
    assert_eq!(held(&chat), ["one@100", "two@110", "last@300", "next@301"]);
    assert!(!chat.loading_older(Some("t1")));
}

/// A server that has yet to read a chat's history can't say it has no older messages.
#[test]
fn an_unread_history_says_nothing_of_older_messages() {
    let mut chat = Chat::new();
    chat.apply(&snapshot("e1", 100..103, true));
    let mut back = snapshot("e2", 0..0, false);
    back["topics"][0]["history"] = json!("retrying");
    chat.apply(&back);
    assert!(chat.has_older(Some("t1")));
    chat.apply(&snapshot("e3", 0..0, false));
    assert!(!chat.has_older(Some("t1")));
}

/// The owner's message as the server that took it shows it, waiting for its agent.
fn waits(id: &str) -> Value {
    json!({"id": id, "topic": "t1", "from": "owner", "ts": 1, "kind": "text",
        "format": "plain", "text": format!("text {id}"), "outcome": "accepted",
        "receipt": "waiting", "cancellable": true, "rev": 1})
}

fn cards(chat: &Chat) -> Vec<(String, usize)> {
    let queued = chat.queued(Some("t1"), false, false);
    let card = |c: &vendetta_kit::queued::Card| (c.id.clone(), c.actions.len());
    queued.cards.iter().map(card).collect()
}

/// Issue 879: a restarted server forgot the message, so nothing would ever settle it.
#[test]
fn a_waiting_message_a_new_servers_snapshot_leaves_out_is_no_longer_queued() {
    let mut chat = Chat::new();
    chat.apply(&restarted("e1", &[waits("101"), waits("102")]));
    assert_eq!(cards(&chat).len(), 2);
    chat.take_changes();
    chat.apply(&restarted("e2", &[waits("102")]));
    assert_eq!(
        cards(&chat),
        [("102".into(), 1)],
        "one counts, as one waits"
    );
    // It stays in the chat, never as read, and the apps are told to draw it again.
    let held = chat.find(Some("t1"), "101").unwrap();
    assert_eq!((held.receipt, held.cancellable), (None, false));
    assert_eq!(held.delivery, Some(Delivery::Accepted));
    assert!(chat.take_changes().messages["t1"].updated.contains("101"));
}

#[test]
fn buttons_cleared_ends_a_messages_wait() {
    let mut chat = Chat::new();
    chat.apply(&restarted("e1", &[waits("101")]));
    chat.apply(&json!({"type": "buttons_cleared", "seq": 2, "topic": "t1", "id": "101"}));
    assert!(cards(&chat).is_empty());
    let held = chat.find(Some("t1"), "101").unwrap();
    assert_eq!((held.receipt, held.cancellable), (None, false));
}

/// A restarted server knows only the ID of a message its router still follows.
#[test]
fn a_message_the_server_follows_by_id_keeps_its_card_and_cancel() {
    let mut chat = Chat::new();
    chat.apply(&restarted("e1", &[waits("101"), waits("102")]));
    let mut again = restarted("e2", &[]);
    again["waiting"] =
        json!([{"topic": "t1", "id": "101", "receipt": "waiting", "cancellable": true}]);
    chat.apply(&again);
    assert_eq!(cards(&chat), [("101".into(), 1)]);
    // The router learns of the other a moment later, first without Cancel.
    chat.apply(
        &json!({"type": "receipt", "seq": 2, "topic": "t1", "id": "102", "receipt": "waiting"}),
    );
    assert_eq!(cards(&chat), [("101".into(), 1), ("102".into(), 0)]);
    chat.apply(
        &json!({"type": "receipt", "seq": 3, "topic": "t1", "id": "101", "receipt": "cancelled"}),
    );
    chat.apply(&json!({"type": "receipt", "seq": 4, "topic": "t1", "id": "102"}));
    assert!(cards(&chat).is_empty());
}

/// What a held message waits for comes in an edit, or by its id from a server that no longer holds
/// it; it goes with the wait, and why one was refused stays.
#[test]
fn a_held_message_shows_what_it_waits_for() {
    let reason = |chat: &Chat| chat.find(Some("t1"), "101").unwrap().reason.clone();
    let mut chat = Chat::new();
    chat.apply(&restarted("e1", &[waits("101")]));
    assert_eq!(reason(&chat), None);
    let mut edited = waits("101");
    edited["rev"] = json!(2);
    edited["reason"] = json!("between two steps");
    chat.apply(&json!({"type": "edit", "seq": 2, "topic": "t1", "message": edited}));
    assert_eq!(reason(&chat).as_deref(), Some("between two steps"));
    let mut again = restarted("e2", &[]);
    again["waiting"] =
        json!([{"topic": "t1", "id": "101", "receipt": "waiting", "reason": "away"}]);
    chat.apply(&again);
    assert_eq!(reason(&chat).as_deref(), Some("away"));
    let told = |seq: u64, receipt: &str, why: Option<&str>| json!({"type": "receipt", "seq": seq, "topic": "t1", "id": "101", "receipt": receipt, "reason": why});
    chat.apply(&told(2, "waiting", Some("still away")));
    assert_eq!(reason(&chat).as_deref(), Some("still away"));
    chat.apply(&told(3, "read", None));
    assert_eq!(reason(&chat), None);
    chat.apply(&told(4, "waiting", Some("away")));
    chat.apply(&restarted("e3", &[]));
    assert_eq!(reason(&chat), None);

    let mut refused = waits("101");
    let mut chat = Chat::new();
    refused["outcome"] = json!("rejected");
    refused["reason"] = json!("no room");
    refused["receipt"] = Value::Null;
    chat.apply(&restarted("e4", &[refused]));
    chat.apply(&told(2, "read", None));
    assert_eq!(reason(&chat).as_deref(), Some("no room"));
}

/// A server from before `waiting` says nothing of a message past those its snapshot carries:
/// that one keeps its card, and one the snapshot leaves out from among them loses it.
#[test]
fn a_server_that_lists_no_waiting_messages_settles_only_what_its_snapshot_covers() {
    let mut chat = Chat::new();
    chat.apply(&restarted("e1", &[waits("101"), waits("205")]));
    let mut old = snapshot("e1", 200..205, true);
    chat.apply(&old);
    assert_eq!(cards(&chat), [("101".into(), 1)]);
    // Listed, even with nothing in it, it speaks for the whole chat.
    old["waiting"] = json!([]);
    chat.apply(&old);
    assert!(cards(&chat).is_empty());
}

/// Another endpoint, a worker in its coordinator's place, never had the message; back on the
/// coordinator it waits again. A chat set aside meanwhile keeps no card either.
#[test]
fn a_waiting_message_waits_only_on_the_server_that_follows_it() {
    let named = |epoch: &str, id: &str, key: Option<&str>, messages: &[Value]| {
        let mut frame = restarted(epoch, messages);
        frame["topics"][0]["id"] = json!(id);
        if let Some(key) = key {
            frame["topics"][0]["fleet_key"] = json!(key);
        }
        frame
    };
    let mut chat = Chat::new();
    chat.apply(&named("coordinator", "t1", Some("a"), &[waits("101")]));
    chat.apply(&named("desk", "t9", Some("a"), &[]));
    assert!(chat.queued(Some("t9"), false, false).cards.is_empty());
    assert_eq!(chat.find(Some("t9"), "101").unwrap().receipt, None);
    chat.apply(&named("coordinator", "t1", Some("a"), &[waits("101")]));
    assert_eq!(cards(&chat).len(), 1);
    // Set aside by a server that names no key yet, then claimed.
    chat.apply(&named("new", "t5", None, &[]));
    let mut topic = named("new", "t5", Some("a"), &[])["topics"][0].clone();
    topic["title"] = json!("t");
    chat.apply(&json!({"type": "topic", "seq": 2, "topic": topic}));
    assert_eq!(chat.find(Some("t5"), "101").unwrap().receipt, None);
}

/// What came of a chat before its history was read bounds no gap, whichever way it came: the
/// messages before it are asked for down to the last one known to have its neighbours.
#[test]
fn what_came_of_an_unread_chat_bounds_no_gap() {
    let unread = |mut frame: Value| {
        frame["topics"][0]["history"] = json!("retrying");
        frame["older"] = json!(["t1"]);
        frame
    };
    let own = || said("owner", "Own", 500, false);
    let prompt = || said("owner", "Prompt", 500, true);
    type Came<'a> = &'a dyn Fn(&mut Chat);
    let ways: [(&str, Came); 4] = [
        ("snapshot", &|chat| {
            let mut frame = unread(restarted("e2", &[own()]));
            frame["joined"] = json!(["t1"]);
            chat.apply(&frame);
        }),
        ("message", &|chat| told(chat, own())),
        ("prompts", &|chat| {
            let messages = [prompt()];
            chat.apply(&json!({"type": "messages", "seq": next_seq(), "messages": messages}));
        }),
        ("sent", &|chat| {
            chat.add_outgoing("c1", &json!({"topic": "t1", "ts": 500_000, "text": "Own"}));
            chat.apply(&json!({"type": "sent", "client_id": "c1", "id": "500000000"}));
        }),
    ];
    for (way, came) in ways {
        let mut chat = Chat::new();
        chat.apply(&restarted("e1", &[said("owner", "First", 1, true)]));
        chat.apply(&unread(restarted("e2", &[])));
        came(&mut chat);
        // Away as it is read.
        let mut back = restarted("e2", &[said("agent", "Newest", 900, true)]);
        back["older"] = json!(["t1"]);
        let mut asked = asks(&chat.apply(&back));
        asked.extend(asks(&chat.apply(&json!({"type": "resynced"}))));
        asked.dedup();
        assert_eq!(asked, ["900000500"], "{way}");
        // A page that ends before the one that came early asks on, to the last known whole.
        let page = |before: &str, at: u64| {
            let messages = [said("agent", "Paged", at, true)];
            json!({"type": "older_result", "request": "r", "topic": "t1", "before": before,
                   "messages": messages, "more": true})
        };
        let on = asks(&chat.apply(&page("900000500", 400)));
        assert_eq!(on, ["400000500"], "{way}");
        assert!(asks(&chat.apply(&page("400000500", 1))).is_empty(), "{way}");
    }
}

/// An app new to a chat still unread is shown the newest of a burst of prompts with a reply: what
/// came between them, and before, is asked for once the rest is read.
#[test]
fn the_newest_prompts_of_an_unread_chat_hide_none_before_them() {
    let mut chat = Chat::new();
    let messages = [
        said("agent", "First", 1, true),
        said("owner", "Prompt 46", 546, true),
        said("owner", "Prompt 47", 547, true),
        said("agent", "Answer 3", 600, false),
    ];
    let mut frame = restarted("e1", &messages);
    frame["topics"][0]["history"] = json!("retrying");
    frame["older"] = json!(["t1"]);
    chat.apply(&frame);
    let mut back = restarted("e1", &[said("agent", "Answer 47", 900, false)]);
    back["older"] = json!(["t1"]);
    assert_eq!(asks(&chat.apply(&back)), ["900000000"]);
    let page = json!({"type": "older_result", "request": "r", "topic": "t1",
        "before": "900000000", "messages": [said("agent", "Answer 14", 514, true)], "more": true});
    assert_eq!(asks(&chat.apply(&page)), ["514000500"]);
}

/// Where the server says that a page meets what is held (`joined`), a gap ends; not one that may
/// hold several, as when an edit brought a message from before it.
#[test]
fn a_gap_ends_where_the_server_says_so_unless_it_may_hold_several() {
    let page = |before: &str, at: u64| {
        json!({"type": "older_result", "request": "r", "topic": "t1", "before": before,
            "messages": [said("agent", "Paged", at, true)], "more": true, "joined": true})
    };
    let mut back = restarted("e1", &[said("agent", "Newest", 900, true)]);
    back["older"] = json!(["t1"]);
    let start = || {
        let mut chat = Chat::new();
        chat.apply(&restarted("e1", &[said("owner", "First", 100, true)]));
        told(&mut chat, said("agent", "Live", 200, false));
        assert_eq!(asks(&chat.apply(&back)), ["900000500"]);
        chat
    };
    let mut chat = start();
    // The same one, noted again on the next connection.
    assert_eq!(asks(&chat.apply(&back)), ["900000500"]);
    assert!(asks(&chat.apply(&page("900000500", 800))).is_empty());
    assert!(chat.state.gaps.is_empty());
    let mut chat = start();
    let early = said("owner", "Edited", 50, true);
    chat.apply(&json!({"type": "edit", "seq": next_seq(), "message": early}));
    let on = asks(&chat.apply(&page("900000500", 800)));
    assert_eq!(on, ["800000500"]);
}
