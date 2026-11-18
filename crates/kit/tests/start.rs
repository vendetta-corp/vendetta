//! Replays `fixtures/kit/fast_create.json`: a new agent's chat from create's
//! reply through its start, as the engine holds it, and what `start_view`
//! shows of each start.
use serde_json::{Value, json};
use std::path::Path;
use vendetta_app_wire as wire;
use vendetta_kit::chat::Chat;
use vendetta_kit::start::start_view;

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/kit/fast_create.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn scenarios_leave_the_chat_they_name() {
    let fixture = fixture();
    let scenarios = fixture["scenarios"].as_array().unwrap();
    assert_eq!(scenarios.len(), 5);
    for scenario in scenarios {
        let name = scenario["name"].as_str().unwrap();
        let created: wire::CreatedAgent =
            serde_json::from_value(scenario["reply"]["value"].clone()).unwrap();
        if let Some(retry) = scenario.get("retry") {
            let _: wire::RetriedStart =
                serde_json::from_value(retry["reply"]["value"].clone()).unwrap();
            assert_eq!(retry["request"]["args"]["topic"], json!(created.topic));
        }
        let mut chat = Chat::new();
        for frame in scenario["frames"].as_array().unwrap() {
            if frame["type"] == "topic" {
                let _: wire::Topic = serde_json::from_value(frame["topic"].clone())
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
            }
            chat.apply(frame);
            chat.take_changes();
        }
        let topic = &chat.state.topics[&created.topic];
        let expect = &scenario["expect"];
        assert_eq!(topic.state.name(), expect["state"], "{name}");
        assert_eq!(json!(topic.start), expect["start"], "{name}");
        if let Some(first) = expect.get("first") {
            let message = chat.find(Some(&created.topic), "701").expect(name);
            assert_eq!(json!(message.receipt), first["receipt"], "{name}");
            if let Some(delivery) = first.get("delivery") {
                assert_eq!(json!(message.delivery), *delivery, "{name}");
            }
        }
    }
}

#[test]
fn views_word_each_start() {
    for case in fixture()["views"].as_array().unwrap() {
        let start: wire::Start = serde_json::from_value(case["start"].clone()).unwrap();
        let view = start_view(&start, case["now_ms"].as_i64().unwrap());
        assert_eq!(json!(view), case["view"]);
    }
}

#[test]
fn a_send_refused_while_starting_says_starting_so_the_app_queues_it() {
    use vendetta_kit::chat::Effect;
    let fixture = fixture();
    let mut chat = Chat::new();
    for frame in fixture["scenarios"][0]["frames"].as_array().unwrap() {
        chat.apply(frame);
    }
    let effects = chat.apply(&json!({"type": "send_failed", "client_id": "c1",
        "reason": "starting", "message": wire::Refusal::Starting.sentence()}));
    assert!(
        matches!(effects.as_slice(), [Effect::SendFailed { client_id, reason: Some(reason), .. }]
            if client_id == "c1" && reason == "starting"),
        "{effects:?}"
    );
    // Without a reason, none.
    let effects = chat.apply(&json!({"type": "send_failed", "client_id": "c2", "message": "No"}));
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::SendFailed { reason: None, .. }]
        ),
        "{effects:?}"
    );
}
