//! A messaging state loads whole but for what one topic holds out of step:
//! that is put right, or the topic dropped, and every other topic loads.
use super::*;

#[test]
fn one_inconsistent_topic_never_keeps_the_rest_from_loading() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    drop(router);
    let path = directory.path().join("state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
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
