//! Replays `fixtures/app/progress-plan.json`: a chat's Progress as the engine
//! holds it, the card and updates in its messages, and an owner reply to an item.
use serde_json::{Value, json};
use std::path::Path;
use vendetta_kit::chat::{self, Chat};

fn fixture(part: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/app/progress-plan.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    match part {
        "plan" => fixture["plan"].clone(),
        _ => fixture,
    }
}

fn snapshot(progress: Value) -> Value {
    json!({
        "type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "groups": [], "topics": [],
        "root_read": "0", "queues": [], "messages": [], "progress": progress,
        "features": {"personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900},
    })
}

/// What the strip shows of a chat's Progress, in the fixtures' `strip` shape.
fn strip(chat: &Chat, topic: &str) -> Option<Value> {
    let summary = &chat.state.progress.get(topic)?.summary;
    let text =
        |item: &Option<vendetta_app_wire::ProgressItem>| item.as_ref().map(|i| i.text.clone());
    let mut shown = json!({"done": summary.done, "total": summary.total, "now": text(&summary.now), "next": text(&summary.next)});
    if let Some(last) = text(&summary.last_done) {
        shown["last_done"] = last.into();
    }
    Some(shown)
}

#[test]
fn a_snapshot_holds_each_chats_progress() {
    let plan = fixture("plan");
    let mut chat = Chat::new();
    chat.apply(&snapshot(json!([
        {"topic": "t-lead", "progress": plan["progress"]},
        {"topic": "t-other"},
    ])));
    assert_eq!(chat.state.progress.len(), 1);
    assert_eq!(
        chat.state.progress["t-lead"].id,
        plan["progress"]["id"].as_str().unwrap()
    );
    assert!(chat.take_changes().progress);
    // A later snapshot without it clears it.
    chat.apply(&snapshot(json!([])));
    assert!(chat.state.progress.is_empty());
}

#[test]
fn frames_leave_the_strip_card_updates_and_item_reply() {
    let frames = fixture("frames");
    let mut chat = Chat::new();
    chat.apply(&snapshot(json!([])));
    let mut seq = 1;
    for step in frames["steps"].as_array().unwrap() {
        let note = step["note"].as_str().unwrap();
        for frame in step["frames"].as_array().unwrap() {
            seq += 1;
            let mut frame = frame.clone();
            frame["seq"] = seq.into();
            chat.apply(&frame);
        }
        if let Some(expected) = step.get("strip") {
            // The fixture names what the strip shows; `last_done` only when it is.
            let held = strip(&chat, "t-lead").unwrap();
            for (key, value) in expected.as_object().unwrap() {
                assert_eq!(
                    held.get(key).unwrap_or(&Value::Null),
                    value,
                    "{note}: {key}"
                );
            }
        }
    }
    // Cleared at the end.
    assert_eq!(strip(&chat, "t-lead"), None);

    let list = chat.list(&chat::key(Some("t-lead")));
    let by_id = |id: &str| list.iter().find(|m| m.id == id).unwrap();
    let card = by_id("201");
    assert_eq!(json!(card.format), json!("progress_card"));
    assert_eq!(card.progress.as_ref().unwrap().phases[0].items.len(), 5);
    let first = by_id("202");
    assert_eq!(json!(first.format), json!("progress_update"));
    assert_eq!(first.progress_update.as_ref().unwrap().changes.len(), 2);
    // The newest update, edited in place while newest, its changes counted
    // from the list before it.
    let edited = by_id("204").progress_update.as_ref().unwrap();
    let kinds: Vec<Value> = edited.changes.iter().map(|c| json!(c.kind)).collect();
    assert_eq!(
        kinds,
        ["done", "added", "done", "done", "removed"].map(|kind| json!(kind))
    );
    assert_eq!((edited.done, edited.total), (5, 5));
    let reply = by_id("205").progress_item.as_ref().unwrap();
    assert_eq!((reply.plan.as_str(), reply.item.as_str()), ("p-7f3a", "1"));
    assert_eq!(reply.text, "Fix login token refresh");
}

#[test]
fn an_older_revision_of_the_held_plan_changes_nothing() {
    let progress = fixture("plan")["progress"].clone();
    let mut chat = Chat::new();
    chat.apply(&snapshot(json!([{"topic": "t", "progress": progress}])));
    chat.take_changes();
    let held = progress["rev"].as_u64().unwrap();
    let event = |seq: u64, progress: Value| json!({"type": "agent_progress", "seq": seq, "topic": "t", "progress": progress});
    let mut older = progress.clone();
    older["rev"] = (held - 1).into();
    chat.apply(&event(2, older.clone()));
    assert_eq!(chat.state.progress["t"].rev, held);
    assert!(!chat.take_changes().progress);
    // A replaced plan starts its own revisions.
    older["id"] = "p-new".into();
    chat.apply(&event(3, older));
    assert_eq!(chat.state.progress["t"].id, "p-new");
    assert!(chat.take_changes().progress);
    chat.apply(&json!({"type": "agent_progress", "seq": 4, "topic": "t"}));
    assert!(chat.state.progress.is_empty());
}
