//! Replays `fixtures/kit/fast_create.json`: a new agent's chat from create's
//! reply through its start, as the engine holds it, and what `start_view`
//! shows of each start.
mod common;

use serde_json::{Value, json};
use vendetta_app_wire as wire;
use vendetta_kit::chat::Chat;
use vendetta_kit::start::{start_place, start_view, start_views};

fn fixture() -> Value {
    common::kit("fast_create")
}

#[test]
fn scenarios_leave_the_chat_they_name() {
    let fixture = fixture();
    let scenarios = fixture["scenarios"].as_array().unwrap();
    assert_eq!(scenarios.len(), 7);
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
fn the_message_an_agent_starts_with_is_no_queued_card() {
    let fixture = fixture();
    let mut chat = Chat::new();
    for frame in fixture["scenarios"][0]["frames"].as_array().unwrap() {
        chat.apply(frame);
    }
    assert!(chat.find(Some("t7"), "701").is_some());
    assert_eq!(chat.queued(Some("t7"), false, true).cards, []);
    // What the owner queued behind it still waits.
    chat.apply(&json!({"type": "queue", "seq": 13, "topic": "t7",
        "items": [{"id": "q1", "text": "then the docs"}], "paused": false}));
    let ids: Vec<_> = chat.queued(Some("t7"), false, true).cards;
    assert_eq!(
        ids.iter().map(|card| card.id.as_str()).collect::<Vec<_>>(),
        ["q1"]
    );
}

#[test]
fn views_word_each_start() {
    for case in fixture()["views"].as_array().unwrap() {
        let start: wire::Start = serde_json::from_value(case["start"].clone()).unwrap();
        let now = case["now_ms"].as_i64().unwrap();
        let view = start_view(&start, now);
        assert_eq!(json!(view), case["view"]);
        // The view kept for that time, as an app picks it as its clock ticks.
        let kept = start_views(&start)
            .into_iter()
            .rfind(|timed| timed.from_ms <= now)
            .map(|timed| timed.view);
        assert_eq!(json!(kept), case["view"]);
    }
}

#[test]
fn a_start_names_where_its_agent_will_run() {
    for case in fixture()["places"].as_array().unwrap() {
        let start: wire::Start = serde_json::from_value(case["start"].clone()).unwrap();
        let workers: Vec<wire::WorkerAddress> =
            serde_json::from_value(case["workers"].clone()).unwrap();
        let at = start_place(&start, &workers);
        assert_eq!(json!(at), case["at"], "{start:?}");
    }
}

/// The device keeps what the owner writes to a chat whose agent is still starting, in its order,
/// and it goes once the agent is ready.
#[test]
fn a_message_to_a_starting_chat_waits_here_until_its_agent_is_ready() {
    use vendetta_kit::chat::Effect;
    use vendetta_kit::chat::STARTING;
    let topic = |start: Value| {
        json!({"id": "t9", "title": "New", "state": "running", "read": "0", "created_ms": 1,
            "group": "g1", "master": false, "manager": false, "muted": false, "kept": false,
            "ephemeral": false, "reload_pending": false, "start": start})
    };
    let mut chat = Chat::new();
    chat.apply(
        &json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "groups": [],
        "topics": [topic(Value::Null)], "messages": [], "root_read": "0", "queues": []}),
    );
    let write = |chat: &mut Chat, id: &str, at: i64| {
        let frame = json!({"type": "send", "client_id": id, "topic": "t9", "text": id});
        chat.add_outgoing(id, &json!({"topic": "t9", "ts": at, "text": id}));
        chat.keep_send(id, &frame);
    };
    // One went as the agent was replaced: refused, it waits.
    write(&mut chat, "c1", 10);
    chat.went_to("c1", 10);
    let start = json!({"phase": "launching", "since_ms": 1});
    chat.apply(&json!({"type": "topic", "seq": 2, "topic": topic(start)}));
    let refused = json!({"type": "send_failed", "client_id": "c1", "reason": "starting",
        "message": wire::Refusal::Starting.sentence()});
    let effects = chat.apply(&refused);
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::SendFailed { .. }))
    );
    write(&mut chat, "c2", 20);
    assert!(chat.hold_behind("c2"));
    let shown = chat.queued(Some("t9"), false, true).cards;
    assert_eq!(shown.len(), 2);
    assert!(shown.iter().all(|c| c.reason.as_deref() == Some(STARTING)));
    assert_eq!(chat.held(), [], "nothing goes while it starts");
    chat.apply(&json!({"type": "topic", "seq": 3, "topic": topic(Value::Null)}));
    let goes: Vec<_> = chat.held().into_iter().map(|h| h.client_id).collect();
    assert_eq!(goes, ["c1", "c2"]);
    assert_eq!(chat.ago("c1", 30), None, "as if never written");
    // Refused though nothing says it starts: the owner's to send again, never in a circle.
    let effects = chat.apply(&refused);
    assert!(
        matches!(&effects[..], [Effect::SendFailed { reason: Some(r), .. }] if r == "starting")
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
