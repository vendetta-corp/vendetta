//! Replays the server-generated frame sequences in `fixtures/app` through the
//! chat engine and checks the state they must leave, as both apps do.
use muxscope_kit::chat::{Chat, Effect};
use muxscope_kit::models::Sender;
use serde_json::{Map, Value, json};
use std::path::Path;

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
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/app");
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
