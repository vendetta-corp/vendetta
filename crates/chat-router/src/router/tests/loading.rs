//! A messaging state loads whole but for what one topic holds out of step:
//! that is put right, or the topic dropped, and every other topic loads.
use super::*;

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

/// Discord's chats: grouped by project, each with a read position from the
/// moment it is made.
fn grouped(state: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, router) = fixture(state);
    {
        let mut harness = harness.lock();
        harness.groups_projects = true;
        harness.group_state_path = Some(directory.path().join("state.json"));
    }
    (directory, harness, router)
}

fn read_to_here(router: &mut Router) -> Destination {
    let destination = router.state.topics[0].destination.clone().unwrap();
    let cursor = HistoryCursor {
        destination: destination.clone(),
        message_id: 42,
    };
    assert!(router.record_history(&cursor).unwrap());
    destination
}

/// A share that ends takes its chat and that chat's record. What still names
/// the chat, its read position or a notice no one confirmed, goes as the state
/// loads: it kept messaging from starting.
#[test]
fn the_state_loads_after_a_share_ended() {
    for lost_notice in [false, true] {
        let (directory, harness, mut router) = grouped("idle");
        let own = vendetta_protocol::conversation_key("", "claude", 0, "", "session-a");
        let process = vendetta_protocol::process_key("boot", "claude", 100, "7");
        {
            let mut h = harness.lock();
            let agent = &mut h.agents[0];
            for (field, key) in [("conversation_key", &own), ("process_key", &process)] {
                agent[field] = json!(vendetta_protocol::peer_key("ana", key).unwrap());
            }
            agent["shared"] = json!({"by": "Ana", "person": "ana", "key": own, "state": "linked"});
        }
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        if lost_notice {
            router.state.notices.push(NoticeIntent {
                destination: destination.clone(),
                chunk: 0,
            });
        } else {
            read_to_here(&mut router);
        }
        harness.lock().agents.clear();
        router.control = Backend::script(|name, _| match name {
            "shares" => Ok(json!({"received": []})),
            "people" => Ok(json!({"people": [{"name": "ana", "state": "linked"}]})),
            _ => bail!("not asked"),
        });
        for _ in 0..2 {
            router.shared.due = true;
            router.end_shares().unwrap();
            for since in router.shared.uncovered.values_mut() {
                *since -= Duration::from_secs(60);
            }
        }
        assert!(router.state.topics.is_empty(), "the share's chat went");
        assert_eq!(harness.lock().deleted_topics, [destination]);
        router.persist().unwrap();
        drop(router);
        let router = reopen(&directory, &harness);
        assert!(router.state.notices.is_empty() && router.state.history.is_empty());
    }
}

/// A deleted conversation that runs again gets a new chat in its record's
/// place, and the state loads though the old chat had been read.
#[test]
fn the_state_loads_after_a_deleted_conversation_was_resumed() {
    let (directory, harness, mut router) = grouped("idle");
    router.tick().unwrap();
    let old = read_to_here(&mut router);
    router.delete_bound_topic(0, 0).unwrap();
    {
        let mut h = harness.lock();
        h.agents[0]["process_key"] = json!("process-resumed");
        h.agents[0]["id"] = json!("live-resumed");
        h.replaced = vec![("process-a".into(), "process-resumed".into())];
    }
    for _ in 0..3 {
        let _ = router.tick();
    }
    let new = router.state.topics[0].destination.clone().unwrap();
    assert!(new != old && !router.state.topics[0].deleted);
    router.persist().unwrap();
    drop(router);
    let router = reopen(&directory, &harness);
    assert_eq!(router.state.topics[0].destination, Some(new));
    assert!(router.state.history.is_empty());
}
