//! The model fed the server's fixture frames (`fixtures/app`), and the
//! requests it sends as the apps send them.
use super::*;
use std::path::Path;

fn fixture(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/app")
        .join(name);
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    raw["frames"].as_array().unwrap().clone()
}

/// A model online, fed `frames`, with what it sent taken.
fn online(frames: &[Value]) -> Model {
    let mut model = Model::new(Some(Arc::new(Mutex::new(Resume::default()))));
    model.apply(Incoming::Link(Link::Online));
    for frame in frames {
        model.apply(Incoming::Frame(frame.clone()));
    }
    model.outbox.clear();
    model
}

fn sent(model: &mut Model) -> Vec<Value> {
    std::mem::take(&mut model.outbox)
}

#[test]
fn fixture_frames_reach_the_state_the_apps_reach_and_say_what_changed() {
    let frames = fixture("sync.json");
    let mut model = Model::new(None);
    model.apply(Incoming::Link(Link::Online));
    let first = model.apply(Incoming::Frame(frames[0].clone()));
    assert!(first.list && first.open);
    model.open_chat("t1");
    let mut changed = Changed::default();
    for frame in &frames[1..] {
        let applied = model.apply(Incoming::Frame(frame.clone()));
        changed.list |= applied.list;
        changed.open |= applied.open;
    }
    assert!(changed.list && changed.open);
    // The expected state of the fixture: t2 deleted, t1's queue, unread counts.
    assert!(model.topic("t2").is_none());
    assert_eq!(model.chat.state.queues["t1"].items[0].id, "q1");
    let ids: Vec<&str> = model
        .chat
        .list("t1")
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(ids, ["101", "102", "104"]);
    // Opening t1 read it; 104 came while it was open.
    assert_eq!(model.unread("t0"), 0);
    // A replayed event (seq 12 again) changes nothing.
    let replay = frames.last().unwrap().clone();
    assert!(!model.apply(Incoming::Frame(replay)).any());
}

#[test]
fn opening_a_chat_reads_it_and_asks_for_its_commands() {
    let frames = fixture("sync.json");
    let mut model = online(&frames[..1]);
    assert_eq!(model.unread("t1"), 1);
    model.open_chat("t1");
    let out = sent(&mut model);
    assert_eq!(
        out[0],
        json!({"type": "read", "topic": "t1", "upto": "102"})
    );
    assert_eq!(out[1]["type"], "agents");
    assert_eq!(out[1]["action"], "commands");
    assert_eq!(out[1]["args"], json!({"topic": "t1"}));
    assert_eq!(model.unread("t1"), 0);
    // Asked once: the list arrives and is kept.
    model.ask_commands("t1");
    assert!(sent(&mut model).is_empty());
    let request = out[1]["request"].clone();
    model.apply(Incoming::Frame(json!({"type": "agents_result", "request": request, "ok": true,
        "value": {"commands": [{"name": "/compact", "description": "Compact"}, {"name": "bad name"}, {"name": "compact"}]}})));
    assert_eq!(
        model.commands["t1"],
        [("compact".to_owned(), "Compact".to_owned())]
    );
}

#[test]
fn a_send_shows_at_once_and_goes_again_once_after_a_dropped_link() {
    let frames = fixture("sync.json");
    let mut model = online(&frames[..1]);
    let client = model.send("t1", "  hi there ", None, &[]).unwrap();
    let out = sent(&mut model);
    assert_eq!(
        out,
        [json!({"type": "send", "client_id": client, "topic": "t1", "text": "hi there"})]
    );
    assert_eq!(
        model.chat.find_local(&client).unwrap().delivery,
        Some(Delivery::Sending)
    );
    // The link drops before Vendetta answers: it waits as sending, and the
    // hello lists the keys held.
    model.apply(Incoming::Link(Link::Waiting(0.5)));
    assert_eq!(
        model.chat.find_local(&client).unwrap().delivery,
        Some(Delivery::Sending)
    );
    let resume = model.resume.clone().unwrap();
    assert_eq!(resume.lock().unwrap().epoch, "a");
    assert!(!resume.lock().unwrap().known.is_empty());
    model.apply(Incoming::Link(Link::Online));
    assert_eq!(sent(&mut model), out);
    // Dropped again unanswered: now it fails, never a third time.
    model.apply(Incoming::Link(Link::Connecting));
    assert_eq!(
        model.chat.find_local(&client).unwrap().delivery,
        Some(Delivery::Failed)
    );
    model.apply(Incoming::Link(Link::Online));
    assert!(sent(&mut model).iter().all(|f| f["type"] != "send"));
}

#[test]
fn a_confirmed_send_is_not_sent_again() {
    let mut model = online(&fixture("sync.json")[..1]);
    let client = model.send("t1", "hello", Some("102"), &[]).unwrap();
    let out = sent(&mut model);
    assert_eq!(out[0]["reply_to"], "102");
    model.apply(Incoming::Frame(
        json!({"type": "sent", "client_id": client, "id": "120"}),
    ));
    model.apply(Incoming::Link(Link::Waiting(1.0)));
    model.apply(Incoming::Link(Link::Online));
    assert!(sent(&mut model).iter().all(|f| f["type"] != "send"));
}

#[test]
fn a_send_to_a_starting_agent_goes_to_its_queue() {
    let mut model = online(&fixture("sync.json")[..1]);
    let client = model.send("t3", "first", None, &[]).unwrap();
    sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "send_failed", "client_id": client,
        "message": "It is starting", "reason": "starting"}),
    ));
    let out = sent(&mut model);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0]["type"], "queue");
    assert_eq!(out[0]["action"], "add");
    assert_eq!(out[0]["text"], "first");
    assert!(model.chat.find_local(&client).is_none());
}

#[test]
fn sends_a_restart_lost_go_again_under_their_ids() {
    let mut model = online(&fixture("sync.json")[..1]);
    let lost = json!({"type": "lost", "seq": 30, "sends": [
        {"client_id": "c-old", "id": "101", "topic": "t1"},
        {"client_id": "c-gone", "id": "999", "topic": "t1"}
    ]});
    // 101 is the owner's "hello", which carried no client id in the snapshot.
    model.apply(Incoming::Frame(lost.clone()));
    let out = sent(&mut model);
    assert_eq!(
        out,
        [json!({"type": "send", "client_id": "c-old", "topic": "t1", "text": "hello"})]
    );
    // Said again on the next connection: sent once only.
    model.apply(Incoming::Frame(lost));
    assert!(sent(&mut model).is_empty());
}

#[test]
fn stop_and_interrupt_go_again_once_and_other_requests_settle_uncertain() {
    let mut model = online(&fixture("sync.json")[..1]);
    model.interrupt("t1");
    model.rename("t1", " New name ");
    let out = sent(&mut model);
    assert_eq!(out[0]["action"], "interrupt");
    assert_eq!(out[1]["args"], json!({"topic": "t1", "name": "New name"}));
    assert!(model.busy.contains("t1"));
    model.apply(Incoming::Link(Link::Waiting(1.0)));
    // The rename's outcome is unknown: said, never sent again.
    assert!(model.toast.as_ref().is_some_and(|(_, warn)| *warn));
    model.apply(Incoming::Link(Link::Online));
    let again = sent(&mut model);
    assert_eq!(again.iter().filter(|f| f["type"] == "agents").count(), 1);
    assert_eq!(again[0]["request"], out[0]["request"]);
    model.apply(Incoming::Frame(
        json!({"type": "agents_result", "request": out[0]["request"], "ok": true, "value": {}}),
    ));
    assert!(!model.busy.contains("t1"));
}

#[test]
fn a_refused_request_says_why() {
    let mut model = online(&fixture("sync.json")[..1]);
    model.delete("t1");
    let out = sent(&mut model);
    model.apply(Incoming::Frame(
        json!({"type": "agents_result", "request": out[0]["request"],
        "ok": false, "message": "It is working"}),
    ));
    assert_eq!(model.toast, Some(("It is working".into(), true)));
    // Offline, nothing goes.
    model.apply(Incoming::Link(Link::Waiting(1.0)));
    model.delete("t1");
    assert!(sent(&mut model).is_empty());
    assert_eq!(
        model.toast,
        Some(("Offline. Nothing was sent.".into(), true))
    );
}

#[test]
fn older_messages_come_only_past_the_top_and_once_at_a_time() {
    let mut model = online(&[json!({"type": "snapshot", "epoch": "e", "seq": 1,
        "topics": [{"id": "t1", "title": "A", "state": "idle", "read": "0", "created_ms": 1,
            "group": "g1", "master": false, "manager": false, "muted": false, "kept": false,
            "ephemeral": false, "reload_pending": false}],
        "messages": [{"id": "50", "topic": "t1", "from": "agent", "ts": 5, "kind": "text",
            "text": "newest", "format": "markdown"}],
        "older": ["t1"]})]);
    assert!(model.load_older("t1"));
    let out = sent(&mut model);
    assert_eq!(out[0]["type"], "older");
    assert_eq!(out[0]["before"], "50");
    assert!(!model.load_older("t1"));
}

#[test]
fn mark_all_read_reads_every_chat_in_one_request() {
    let mut model = online(&fixture("sync.json")[..1]);
    model.mark_all_read();
    let out = sent(&mut model);
    assert_eq!(out.len(), 1);
    let reads = out[0]["reads"].as_array().unwrap();
    assert!(reads.contains(&json!({"topic": "t1", "upto": "102"})));
    assert!(reads.contains(&json!({"topic": "t2", "upto": "110"})));
}

#[test]
fn a_chat_of_another_worker_is_out_of_reach_while_direct() {
    let mut model = online(&fixture("sync.json")[..1]);
    let mut topic = model.topic("t1").unwrap().clone();
    topic.worker = Some(vendetta_app_wire::TopicWorker {
        id: "w2".into(),
        name: "pi".into(),
    });
    assert!(model.unreachable(&topic).is_none());
    let worker = |id: &str, state| Worker {
        id: id.into(),
        name: id.into(),
        url: None,
        state,
    };
    use vendetta_app_wire::WorkerState::*;
    model.apply(Incoming::Endpoint {
        direct: None,
        workers: vec![worker("w1", Linked), worker("w2", Unreachable)],
    });
    assert!(model.unreachable(&topic).is_some());
    assert_eq!(model.state_of(&topic), None);
    model.apply(Incoming::Endpoint {
        direct: Some(worker("w2", Linked)),
        workers: Vec::new(),
    });
    assert!(model.unreachable(&topic).is_none());
}

#[test]
fn a_wanted_conversation_opens_once_a_chat_names_it() {
    let mut model = online(&fixture("sync.json")[..1]);
    model.want("abc".into());
    let mut topic = json!({"id": "t9", "title": "New", "state": "starting", "read": "0",
        "created_ms": 1, "group": "g1", "master": false, "manager": false, "muted": false,
        "kept": false, "ephemeral": false, "reload_pending": false, "conversation": "abc"});
    model.apply(Incoming::Frame(
        json!({"type": "topic", "seq": 50, "topic": topic.take()}),
    ));
    assert_eq!(model.open.as_deref(), Some("t9"));
    assert!(model.wanted.is_none());
}
