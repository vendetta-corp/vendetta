//! One topic per conversation across the fleet: the coordinator's app sees
//! the worker it is relayed through unwrapped and every other wrapped, so as
//! the relay moves a conversation comes under the other form of its key.
use super::*;

const A: &str = "00112233aabbccdd";
const B: &str = "ffeeddccbbaa9988";

fn inner() -> String {
    vendetta_protocol::serialized_key("conversation", &["omp", "session-a"])
}

fn on_b() -> String {
    vendetta_protocol::worker_key(B, &inner()).unwrap()
}

fn listed_as(harness: &Arc<Mutex<Harness>>, key: &str) {
    harness.lock().agents[0]["conversation_key"] = json!(key);
}

fn live(router: &Router) -> Vec<&Topic> {
    router
        .state
        .topics
        .iter()
        .filter(|topic| !topic.deleted)
        .collect()
}

#[test]
fn a_conversation_listed_under_the_other_form_of_its_key_keeps_its_topic() {
    let (_directory, harness, mut router) = fixture("idle");
    // Relayed through A: B's conversation comes wrapped.
    harness.lock().fleet_id = Some(A.into());
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 1);
    // Relayed through B now: the same conversation comes unwrapped.
    harness.lock().fleet_id = Some(B.into());
    listed_as(&harness, &inner());
    router.tick().unwrap();
    router.tick().unwrap();
    let topics = live(&router);
    assert_eq!(topics.len(), 1, "a second topic for one conversation");
    assert_eq!(topics[0].conversation_key, inner());
    assert!(harness.lock().deleted_topics.is_empty());
}

#[test]
fn two_topics_of_one_conversation_become_the_older_one() {
    let (_directory, harness, mut router) = fixture("idle");
    // As before this was so: the relay's id unknown, a second topic was made.
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    listed_as(&harness, &inner());
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 2);
    let older = router.state.topics[0].destination.clone();
    let newer = router.state.topics[1].destination.clone().unwrap();
    // Its id known, the older takes the key and the newer's chat goes.
    harness.lock().fleet_id = Some(B.into());
    router.tick().unwrap();
    let topics = live(&router);
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0].destination, older);
    assert_eq!(topics[0].conversation_key, inner());
    assert_eq!(harness.lock().deleted_topics, [newer]);
    // And it stays so.
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 1);
}

/// The other order, as the coordinator's app held it (2026-12-12): the older
/// topic holds the key listed now, and the newer, made while the relay named
/// it wrapped, read exited beside it.
#[test]
fn two_topics_of_one_conversation_become_the_older_one_when_it_holds_the_listed_key() {
    let (_directory, harness, mut router) = fixture("idle");
    listed_as(&harness, &inner());
    router.tick().unwrap();
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 2);
    let older = router.state.topics[0].destination.clone();
    let newer = router.state.topics[1].destination.clone().unwrap();
    harness.lock().fleet_id = Some(B.into());
    listed_as(&harness, &inner());
    router.tick().unwrap();
    let topics = live(&router);
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0].destination, older);
    assert_eq!(topics[0].conversation_key, inner());
    assert_eq!(harness.lock().deleted_topics, std::slice::from_ref(&newer));
    // Relayed through another worker again, the older topic takes the wrapped
    // form back: the retired one is never revived, and no third is made.
    harness.lock().fleet_id = Some(A.into());
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    router.tick().unwrap();
    let topics = live(&router);
    assert_eq!(topics.len(), 1, "one topic for the conversation");
    assert_eq!(topics[0].destination, older);
    assert_eq!(topics[0].conversation_key, on_b());
    assert_eq!(router.state.topics.len(), 2);
    assert_eq!(harness.lock().deleted_topics, [newer]);
}

/// B's final as the coordinator's app records it: read through worker B.
fn final_on_b(directory: &std::path::Path) -> vendetta_protocol::FinalReference {
    vendetta_protocol::FinalReference {
        conversation: inner(),
        worker: Some(B.into()),
        ..final_reference(directory, "delivered")
    }
}

#[test]
fn a_merged_topic_keeps_its_delivered_final_and_loads_again() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().fleet_id = Some(A.into());
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    router.state.topics[0].final_reference = Some(final_on_b(directory.path()));
    router.persist().unwrap();
    // The relay moves to B: the topic takes B's own form of the key, and its
    // delivered final, read on B itself now, follows.
    harness.lock().fleet_id = Some(B.into());
    listed_as(&harness, &inner());
    router.tick().unwrap();
    let topic = &router.state.topics[0];
    assert_eq!(topic.conversation_key, inner());
    let kept = topic.final_reference.clone().unwrap();
    assert_eq!(kept.worker, None);
    assert_eq!(kept.record_id, "delivered");
    drop(router);
    let router = reopen(&directory, &harness);
    assert_eq!(live(&router).len(), 1);
    assert_eq!(router.state.topics[0].final_reference, Some(kept));
}

#[test]
fn of_two_topics_of_one_conversation_the_retired_one_loads_again_too() {
    let (directory, harness, mut router) = fixture("idle");
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    listed_as(&harness, &inner());
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 2);
    // Each has delivered a final under its own form of the key.
    router.state.topics[0].final_reference = Some(final_on_b(directory.path()));
    router.state.topics[1].final_reference = Some(vendetta_protocol::FinalReference {
        conversation: inner(),
        ..final_reference(directory.path(), "newer")
    });
    router.persist().unwrap();
    harness.lock().fleet_id = Some(B.into());
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 1);
    let retired = router
        .state
        .topics
        .iter()
        .find(|topic| topic.deleted)
        .unwrap();
    assert_eq!(retired.conversation_key, on_b());
    // Deleted, it keeps no final: no key it names can keep it from loading.
    assert!(retired.final_reference.is_none() && retired.cursor.is_none());
    drop(router);
    let router = reopen(&directory, &harness);
    assert_eq!(live(&router).len(), 1);
    assert_eq!(router.state.topics[0].conversation_key, inner());
}

/// The state as main at b7ed26560 wrote it after a merge: the topic took the
/// other form of the key and kept the final as the old form named it.
#[test]
fn a_state_whose_merged_topic_kept_its_old_final_loads() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().fleet_id = Some(B.into());
    listed_as(&harness, &inner());
    router.tick().unwrap();
    drop(router);
    let path = directory.path().join("state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["topics"][0]["final_reference"] =
        serde_json::to_value(final_on_b(directory.path())).unwrap();
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    let router = reopen(&directory, &harness);
    let topic = &router.state.topics[0];
    assert_eq!(topic.conversation_key, inner());
    let reference = topic.final_reference.as_ref().unwrap();
    assert_eq!(
        (reference.worker.as_deref(), reference.record_id.as_str()),
        (None, "delivered")
    );
}
