//! An agent's Progress in the app: the strip, the card and updates, and
//! replies to items.

use super::*;

fn plan(items: &[(&str, &str)]) -> Value {
    json!({"phases":[{"name":"Plan","items":items
        .iter()
        .map(|(text, status)| json!({"text":text,"status":status}))
        .collect::<Vec<_>>()}]})
}

fn events(hub: &crate::app::Hub, kind: &str) -> Vec<Value> {
    hub.lock()
        .recorded()
        .into_iter()
        .map(|(_, event)| serde_json::from_str::<Value>(&event).unwrap())
        .filter(|event| event["type"] == kind)
        .collect()
}

fn reply(hub: &crate::app::Hub, topic: &str, plan: &str, item: &str) -> Result<String> {
    hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: format!("reply-{item}"),
        device: None,
        topic: Some(topic.into()),
        text: Some("Did you also cover the expired-token case?".into()),
        reply_to: None,
        progress_item: Some(crate::app_wire::ProgressItemTarget {
            plan: plan.into(),
            item: item.into(),
        }),
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    })
}

#[test]
fn the_strip_card_and_updates_reach_the_app_quietly_and_read() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    harness.lock().todos = Some(plan(&[("Fix login", "in_progress"), ("Review", "pending")]));
    router.tick().unwrap();

    let strip = events(&hub, "agent_progress");
    assert_eq!(strip.len(), 1);
    assert_eq!(strip[0]["topic"], topic.as_str());
    let progress = strip[0]["progress"].clone();
    assert_eq!(progress["summary"]["now"]["text"], "Fix login");
    let snapshot = hub.lock().snapshot_json();
    assert_eq!(
        snapshot["progress"],
        json!([{"topic": topic, "progress": progress}])
    );
    assert_eq!(app_topic(&hub)["id"], topic.as_str());

    let card = app_messages(&hub).pop().unwrap();
    assert_eq!(card["format"], "progress_card");
    assert_eq!(card["text"], "Progress 0/2\n▶ Fix login\n○ Review");
    assert_eq!(card["progress"], progress);
    // Cards and updates notify no one and count as read.
    assert_eq!(hub.lock().unread(), 0);

    harness.lock().todos = Some(plan(&[("Fix login", "done"), ("Review", "in_progress")]));
    router.tick().unwrap();
    let update = app_messages(&hub).pop().unwrap();
    assert_eq!(update["format"], "progress_update");
    assert_eq!(update["text"], "Progress 1/2 · ✓ Fix login · ▶ Review");
    assert_eq!(update["progress_update"]["plan"], progress["id"]);
    assert_eq!(update["progress_update"]["changes"][0]["kind"], "done");
    // The newest update is edited in place.
    harness.lock().todos = Some(plan(&[
        ("Fix login", "done"),
        ("Review", "in_progress"),
        ("Docs", "pending"),
    ]));
    router.tick().unwrap();
    let edited = app_messages(&hub).pop().unwrap();
    assert_eq!(edited["id"], update["id"]);
    assert_eq!(
        edited["text"],
        "Progress 1/3 · ✓ Fix login · ▶ Review · + Docs"
    );
    assert!(edited["rev"].as_u64() > update["rev"].as_u64());
    assert_eq!(hub.lock().unread(), 0);
    let topic_todo = hub.lock().todo(&topic).unwrap();
    assert_eq!((topic_todo.done, topic_todo.total), (1, 3));

    harness.lock().todos = Some(Value::Null);
    router.tick().unwrap();
    let last = events(&hub, "agent_progress").pop().unwrap();
    assert_eq!(
        last,
        json!({"type": "agent_progress", "topic": topic, "seq": last["seq"]})
    );
    assert!(hub.lock().snapshot_json().get("progress").is_none());
}

#[test]
fn a_reply_to_an_item_resolves_against_the_current_plan() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    harness.lock().todos = Some(plan(&[("Fix login", "done"), ("Review", "pending")]));
    router.tick().unwrap();
    let plan_id = events(&hub, "agent_progress")[0]["progress"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let stale = |error: anyhow::Error| error.to_string();
    assert_eq!(
        reply(&hub, &topic, &plan_id, "9")
            .map_err(stale)
            .unwrap_err(),
        "That Progress item is no longer in the plan"
    );
    assert_eq!(
        reply(&hub, &topic, "other", "1")
            .map_err(stale)
            .unwrap_err(),
        "That Progress item is no longer in the plan"
    );
    let id = reply(&hub, &topic, &plan_id, "1").unwrap();
    let message = app_messages(&hub)
        .into_iter()
        .find(|message| message["id"] == id.as_str())
        .unwrap();
    assert_eq!(
        message["progress_item"],
        json!({"plan": plan_id, "item": "1", "text": "Fix login"})
    );
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness).last().unwrap().1["text"],
        "Replied-to item of your Progress, now done (quoted context):\n\"Fix login\"\n\nCurrent message:\nDid you also cover the expired-token case?"
    );
    // One reference at a time.
    let both = hub.submit(crate::app::OwnerInput {
        page_marks: None,
        preamble: None,
        postscript: None,
        client_id: "both".into(),
        device: None,
        topic: Some(topic.clone()),
        text: Some("both".into()),
        reply_to: Some(id),
        progress_item: Some(crate::app_wire::ProgressItemTarget {
            plan: plan_id,
            item: "1".into(),
        }),
        page: None,
        attachments: Vec::new(),
        marks: Vec::new(),
    });
    assert!(both.is_err());
}
