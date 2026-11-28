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
