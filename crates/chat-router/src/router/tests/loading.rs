//! A messaging state loads whole but for what one topic holds out of step:
//! that is put right, or the topic dropped, and every other topic loads.
use super::*;
use sha2::{Digest, Sha256};

#[test]
fn one_inconsistent_topic_never_keeps_the_rest_from_loading() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    drop(router);
    let path = directory.path().join("state.json");
    let mut state = on_disk(&path);
    let topic = state["topics"][0].clone();
    let copy = |key: &str, thread: &str| {
        let mut copy = topic.clone();
        copy["conversation_key"] = json!(vendetta_protocol::serialized_key(
            "conversation",
            &["omp", key]
        ));
        copy["process_key"] = json!(format!("{}-{key}", topic["process_key"].as_str().unwrap()));
        copy["destination"]["thread"] = json!(thread);
        copy["final_reference"] = Value::Null;
        copy
    };
    // A second topic whose delivered final names another conversation: cleared.
    let mut foreign = copy("session-b", "thread-b");
    foreign["final_reference"] =
        serde_json::to_value(final_reference(directory.path(), "elsewhere")).unwrap();
    // A third no load could take: dropped, with the inactivity stop naming it.
    let mut broken = copy("session-c", "thread-c");
    broken["name"] = json!("x".repeat(600));
    let stop = json!({
        "conversation_key": broken["conversation_key"],
        "process_key": broken["process_key"],
        "provider": "omp",
        "destination": broken["destination"],
        "phase": "requested",
    });
    let topics = state["topics"].as_array_mut().unwrap();
    topics.push(foreign);
    topics.push(broken);
    state["idle_stops"] = json!([stop]);
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();

    let router = reopen(&directory, &harness);
    let threads: Vec<_> = router
        .state
        .topics
        .iter()
        .map(|topic| topic.destination.as_ref().unwrap().thread.clone().unwrap())
        .collect();
    assert_eq!(threads.len(), 2, "{threads:?}");
    assert!(threads.iter().any(|thread| thread == "thread-b"));
    assert!(
        router
            .state
            .topics
            .iter()
            .all(|topic| topic.final_reference.is_none())
    );
    assert!(router.state.idle_stops.is_empty());
    // What loaded saves and loads again.
    drop(router);
    assert_eq!(reopen(&directory, &harness).state.topics.len(), 2);
}

/// Several topics no load could take, as the coordinator's app held six
/// (2026-12-19): each goes, with the history cursor naming its chat, and the
/// rest loads.
#[test]
fn every_inconsistent_topic_goes_and_the_rest_loads() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    drop(router);
    let path = directory.path().join("state.json");
    let mut state = on_disk(&path);
    let topic = state["topics"][0].clone();
    let broken = |key: &str, thread: &str| {
        let mut copy = topic.clone();
        copy["conversation_key"] = json!(vendetta_protocol::serialized_key(
            "conversation",
            &["omp", key]
        ));
        copy["process_key"] = json!(format!("{}-{key}", topic["process_key"].as_str().unwrap()));
        copy["destination"]["thread"] = json!(thread);
        copy["final_reference"] = Value::Null;
        copy["name"] = json!("x".repeat(600));
        copy
    };
    let mut bad_provider = broken("session-d", "thread-d");
    bad_provider["name"] = json!("fine");
    bad_provider["provider"] = json!("Not A Provider");
    let topics = state["topics"].as_array_mut().unwrap();
    topics.push(broken("session-b", "thread-b"));
    topics.push(broken("session-c", "thread-c"));
    topics.push(bad_provider);
    let cursor = json!({"destination": state["topics"][1]["destination"], "message_id": 7});
    state["history"].as_array_mut().unwrap().push(cursor);
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();

    let router = reopen(&directory, &harness);
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(
        router.state.topics[0].conversation_key,
        topic["conversation_key"].as_str().unwrap()
    );
    assert!(
        router
            .state
            .history
            .iter()
            .all(|cursor| cursor.destination.thread.as_deref() != Some("thread-b"))
    );
    drop(router);
    assert_eq!(reopen(&directory, &harness).state.topics.len(), 1);
}

#[test]
fn a_state_no_topic_explains_still_refuses_to_load() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    drop(router);
    let path = directory.path().join("state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["owner"] = json!("someone-else");
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    // Another owner's state is never taken apart to load: the open fails.
    let opened = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        reopen(&directory, &harness)
    }));
    assert!(opened.is_err());
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap()["topics"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// Yesterday's file, whose references said their transcript's device and
/// inode too, and the cursors file beside it: both load, and nothing is lost.
#[test]
fn a_state_whose_references_say_more_than_today_loads_whole() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    drop(router);
    let path = directory.path().join("state.json");
    let mut state = on_disk(&path);
    let kept = |name: &str| {
        let mut reference = serde_json::to_value(final_reference(directory.path(), name)).unwrap();
        reference["device"] = json!(41);
        reference["inode"] = json!(1234);
        reference
    };
    let topic = &mut state["topics"][0];
    topic["cursor"] = json!("cursor-first");
    topic["final_reference"] = kept("first");
    topic["conversation_key"] = json!("conversation-a");
    let raw = serde_json::to_vec(&state).unwrap();
    let load = |expected: &str| {
        let (_, state) = StateFile::open(path.clone()).unwrap();
        let topic = state.unwrap().topics.remove(0);
        assert_eq!(topic.cursor, Some(format!("cursor-{expected}")));
        assert_eq!(
            topic.final_reference,
            Some(final_reference(directory.path(), expected))
        );
    };
    let (store, _) = StateFile::open(path.clone()).unwrap();
    let cursors = store.cursors_path();
    drop(store);
    fs::write(&path, &raw).unwrap();
    load("first");
    let file: String = Sha256::digest(&raw)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let side = json!({"generation": state["generation"], "state": file, "cursors": [
        {"topic": 0, "conversation_key": "conversation-a", "cursor": "cursor-second",
            "final_reference": kept("second")}]});
    fs::write(&cursors, serde_json::to_vec(&side).unwrap()).unwrap();
    fs::set_permissions(&cursors, fs::Permissions::from_mode(0o600)).unwrap();
    load("second");
    // The router starts on it, and what it saves is today's shape.
    let mut router = reopen(&directory, &harness);
    assert!(router.state.topics[0].final_reference.is_some());
    router.state.topics[0].pending = Some(Pending::Blocked);
    router.persist().unwrap();
    drop(router);
    assert_eq!(on_disk(&path)["topics"][0]["cursor"], "cursor-second");
}
