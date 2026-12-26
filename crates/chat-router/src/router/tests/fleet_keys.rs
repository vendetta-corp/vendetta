//! One topic per conversation across the fleet: the coordinator's app sees
//! the worker it is relayed through unwrapped and every other wrapped, so as
//! the relay moves a conversation comes under the other form of its key.
use super::delivery_timeouts::age_pending_delivery;
use super::question_menus::sent_prompts;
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
    harness.lock().away_from_worker = true;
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
fn two_topics_of_one_conversation_become_the_one_listed() {
    let (_directory, harness, mut router) = fixture("idle");
    // As before this was so: the relay's id unknown, a second topic was made.
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    listed_as(&harness, &inner());
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 2);
    let older = router.state.topics[0].destination.clone();
    let newer = router.state.topics[1].destination.clone().unwrap();
    // Its id known, the chat of the listed key stays and the other goes.
    harness.lock().fleet_id = Some(B.into());
    router.tick().unwrap();
    let topics = live(&router);
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0].destination, Some(newer));
    assert_eq!(topics[0].conversation_key, inner());
    assert_eq!(harness.lock().deleted_topics, [older.unwrap()]);
    // And it stays so.
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 1);
}

/// The other order, as the coordinator's app held it (2026-12-12): the older
/// topic holds the key listed now, and the newer, made while the relay named
/// it wrapped, read exited beside it.
#[test]
fn two_topics_of_one_conversation_become_the_older_one_when_it_holds_the_listed_key() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().away_from_worker = true;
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
    // form back: the retired one, which held that form, goes, so no two
    // topics share a key, and no third is made.
    harness.lock().fleet_id = Some(A.into());
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    router.tick().unwrap();
    let topics = live(&router);
    assert_eq!(topics.len(), 1, "one topic for the conversation");
    assert_eq!(topics[0].destination, older);
    assert_eq!(topics[0].conversation_key, on_b());
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(harness.lock().deleted_topics, std::slice::from_ref(&newer));
    // The state saved then loads (the coordinator's app's did not, 2026-12-19).
    router.persist().unwrap();
    drop(router);
    let router = reopen(&directory, &harness);
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].destination, older);
    assert_eq!(harness.lock().deleted_topics, [newer]);
}

/// A state saved holding retired twins, each sharing its key with the live
/// topic of its conversation, as the coordinator's app's held six: the twins
/// go as it loads, and the rest loads.
#[test]
fn retired_twins_sharing_a_live_topics_key_go_as_the_state_loads() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().fleet_id = Some(A.into());
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    let live_destination = router.state.topics[0].destination.clone();
    let saved = serde_json::to_value(&router.state.topics[0]).unwrap();
    for thread in ["retired-a", "retired-b"] {
        let mut twin: Topic = serde_json::from_value(saved.clone()).unwrap();
        twin.destination.as_mut().unwrap().thread = Some(thread.into());
        twin.deleted = true;
        twin.superseded = true;
        twin.closed = true;
        router.state.topics.push(twin);
    }
    router.persist().unwrap();
    drop(router);
    let router = reopen(&directory, &harness);
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].destination, live_destination);
    assert_eq!(router.state.topics[0].conversation_key, on_b());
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
    harness.lock().away_from_worker = true;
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
    assert_eq!(live(&router)[0].conversation_key, inner());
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

/// A deletion of the conversation as another worker of the fleet names it.
fn deleted_as(router: &mut Router, harness: &Arc<Mutex<Harness>>, worker: &str) {
    let mut request = local_request(router, harness, DeletionState::Ready);
    let wrapped = |key: &str| vendetta_protocol::worker_key(worker, key).unwrap();
    request.conversation_key = wrapped(&request.conversation_key);
    request.process_key = wrapped(&request.process_key);
    harness.lock().deletions = vec![request];
}

fn own_process(harness: &Arc<Mutex<Harness>>) {
    harness.lock().agents[0]["process_key"] = json!(vendetta_protocol::serialized_key(
        "process",
        &["boot", "omp", "7", "1"]
    ));
}

#[test]
fn a_chat_bound_while_relayed_through_its_own_worker_goes_when_another_deletes_it() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    harness.lock().away_from_worker = true;
    // Relayed through B: B's conversation comes unwrapped, and its chat is so bound.
    harness.lock().fleet_id = Some(B.into());
    listed_as(&harness, &inner());
    own_process(&harness);
    router.tick().unwrap();
    let chat = router.state.topics[0].destination.clone().unwrap();
    // Relayed through A now, which names what B deleted by its wrapped key.
    harness.lock().fleet_id = Some(A.into());
    deleted_as(&mut router, &harness, B);
    harness.lock().agents.clear();
    router.deletions_settled(false);
    router.tick().unwrap();
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Deleted);
    assert_eq!(harness.lock().deleted_topics, [chat]);
}

#[test]
fn a_deletion_by_the_wrapped_key_never_takes_the_chat_of_an_agent_still_running() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    harness.lock().fleet_id = Some(B.into());
    listed_as(&harness, &inner());
    own_process(&harness);
    router.tick().unwrap();
    // Listed unwrapped still, by the worker it runs on, to an app that restarted
    // and has met no wrapped key yet.
    drop(router);
    let mut router = reopen(&directory, &harness);
    deleted_as(&mut router, &harness, B);
    router.deletions_settled(false);
    router.tick().unwrap();
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Blocked);
    assert!(harness.lock().deleted_topics.is_empty());
}

/// B's agent in a chat of the coordinator's app, bound while relayed through B.
fn bound_through_b(router: &mut Router, harness: &Arc<Mutex<Harness>>) -> Value {
    harness.lock().away_from_worker = true;
    harness.lock().fleet_id = Some(B.into());
    listed_as(harness, &inner());
    own_process(harness);
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].conversation_key, inner());
    harness.lock().agents[0].clone()
}

/// The relay is A now, B is not listed for the moment, and A, which never ran
/// B's process, finds it gone.
fn relay_moves_to_a(harness: &Arc<Mutex<Harness>>) {
    let mut h = harness.lock();
    h.fleet_id = Some(A.into());
    h.agents.clear();
    h.gone.0 = true;
}

/// `agent` as A sees B's.
fn seen_from_a(agent: &Value) -> Value {
    let mut agent = agent.clone();
    for field in ["conversation_key", "process_key"] {
        let key = agent[field].as_str().unwrap().to_owned();
        agent[field] = json!(vendetta_protocol::worker_key(B, &key).unwrap());
    }
    agent
}

/// B's history as A hands it on: the agent exited.
fn exits_on_b(harness: &Arc<Mutex<Harness>>, agent: &Value) {
    let mut entry = seen_from_a(agent);
    entry["id"] = json!("archive-b");
    entry["cwd"] = json!("/owned");
    entry["resumed"] = json!(false);
    entry["exited"] = json!(true);
    harness.lock().history = vec![entry];
}

fn times(harness: &Arc<Mutex<Harness>>, words: &str) -> usize {
    let sent = sent_text(harness);
    sent.iter().filter(|text| text.contains(words)).count()
}

#[test]
fn an_agent_that_exits_as_the_relay_moves_leaves_its_last_answer() {
    let (directory, harness, mut router) = fixture("idle");
    let agent = bound_through_b(&mut router, &harness);
    drop(router);
    let mut router = reopen(&directory, &harness);
    relay_moves_to_a(&harness);
    exits_on_b(&harness, &agent);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("end", &[("last", "LAST")], false),
    );
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(replies(&harness), ["LAST"]);
    assert!(router.state.topics[0].closed);
}

#[test]
fn a_stop_is_not_said_to_be_done_by_a_worker_that_never_ran_the_agent() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    let agent = bound_through_b(&mut router, &harness);
    harness.lock().close_stopping = true;
    update(&mut router, &harness, 10, "/stop", false);
    router.tick().unwrap();
    relay_moves_to_a(&harness);
    for _ in 0..2 {
        let _ = router.tick();
    }
    assert_eq!(
        times(&harness, "Agent exit confirmed"),
        0,
        "it still runs on B"
    );
    exits_on_b(&harness, &agent);
    for _ in 0..2 {
        let _ = router.tick();
    }
    assert_eq!(times(&harness, "Agent exit confirmed"), 1);
}

#[test]
fn a_chat_is_not_deleted_while_its_agent_still_runs_on_its_worker() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    bound_through_b(&mut router, &harness);
    harness.lock().close_stopping = true;
    update(&mut router, &harness, 10, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    relay_moves_to_a(&harness);
    for _ in 0..2 {
        let _ = router.tick();
    }
    assert!(
        harness.lock().deleted_topics.is_empty(),
        "it still runs on B"
    );
}

#[test]
fn a_deletion_in_the_other_form_of_the_key_goes_once_the_stop_it_waited_for_ends() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    // With the worker's events, only what changed is looked at again.
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    bound_through_b(&mut router, &harness);
    let chat = router.state.topics[0].destination.clone().unwrap();
    harness.lock().close_stopping = true;
    update(&mut router, &harness, 10, "/stop", false);
    router.tick().unwrap();
    deleted_as(&mut router, &harness, B);
    router.deletions_settled(false);
    harness.lock().agents.clear();
    harness.lock().history.clear();
    inbox.push(vendetta_protocol::Event::Agents);
    for _ in 0..2 {
        let _ = router.tick();
    }
    assert!(harness.lock().deleted_topics.is_empty());
    harness.lock().gone.0 = true;
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(harness.lock().deleted_topics, [chat]);
}

/// B's agent resumes as another process, as A sees it, once a prompt restores it.
fn resumes_on_b(harness: &Arc<Mutex<Harness>>, agent: &Value) {
    let mut resumed = agent.clone();
    let process = vendetta_protocol::serialized_key("process", &["boot", "omp", "8", "2"]);
    resumed["id"] = json!("resumed");
    resumed["process_key"] = json!(process);
    resumed["state"] = json!("idle");
    harness.lock().resumed_agents = Some(vec![seen_from_a(&resumed)]);
}

/// A chat whose agent on B was told to stop, with two messages waiting, the
/// second sent to an album's exact agent.
fn waiting_for_a_stop(router: &mut Router, harness: &Arc<Mutex<Harness>>) -> Value {
    let agent = bound_through_b(router, harness);
    harness.lock().close_stopping = true;
    for (sequence, text) in [(10, "/stop"), (11, "first"), (12, "second")] {
        update(router, harness, sequence, text, false);
        router.tick().unwrap();
    }
    let process = router.state.topics[0].process_key.clone();
    let held = router.held_prompts.get_mut(&inner()).unwrap();
    assert_eq!(held.len(), 2);
    held.updates[1].album_target = Some((inner(), process));
    agent
}

#[test]
fn what_waits_for_a_stop_goes_after_the_relay_moved() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    let agent = waiting_for_a_stop(&mut router, &harness);
    relay_moves_to_a(&harness);
    let _ = router.tick();
    assert!(sent_prompts(&harness).is_empty());
    exits_on_b(&harness, &agent);
    resumes_on_b(&harness, &agent);
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(sent_prompts(&harness), ["first", "second"]);
    assert!(router.state.held_inputs.is_empty());
    assert_eq!(times(&harness, "Nothing was submitted"), 0);
    assert_eq!(live(&router).len(), 1);
}

#[test]
fn a_relay_that_moves_back_finds_the_chat_and_what_waits_again() {
    let (directory, harness, mut router) = platform_fixture("running", true);
    let agent = waiting_for_a_stop(&mut router, &harness);
    relay_moves_to_a(&harness);
    let _ = router.tick();
    assert_eq!(router.state.topics[0].conversation_key, on_b());
    {
        let mut h = harness.lock();
        h.fleet_id = Some(B.into());
        h.gone.0 = false;
        h.agents = vec![agent];
    }
    for _ in 0..2 {
        let _ = router.tick();
    }
    assert_eq!(live(&router).len(), 1, "a second chat for one conversation");
    assert_eq!(router.state.topics[0].conversation_key, inner());
    assert_eq!(router.held_prompts[&inner()].len(), 2);
    assert_eq!(times(&harness, "Agent exit confirmed"), 0);
    router.persist().unwrap();
    drop(router);
    let router = reopen(&directory, &harness);
    assert_eq!(router.state.topics[0].conversation_key, inner());
}

/// A conversation that once had two chats keeps the retired one's record,
/// under the form of the key no listing named then.
#[test]
fn a_retired_twin_does_not_keep_a_chat_from_following_the_relay() {
    let (directory, harness, mut router) = fixture("idle");
    let agent = bound_through_b(&mut router, &harness);
    let mut twin: Topic =
        serde_json::from_value(serde_json::to_value(&router.state.topics[0]).unwrap()).unwrap();
    twin.conversation_key = on_b();
    twin.worker = None;
    twin.destination.as_mut().unwrap().thread = Some("retired".into());
    twin.deleted = true;
    twin.superseded = true;
    twin.closed = true;
    router.state.topics.insert(0, twin);
    router.persist().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    relay_moves_to_a(&harness);
    exits_on_b(&harness, &agent);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("end", &[("last", "LAST")], false),
    );
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(replies(&harness), ["LAST"]);
    router.persist().unwrap();
    drop(router);
    let router = reopen(&directory, &harness);
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].conversation_key, on_b());
}

#[test]
fn an_inactivity_stop_is_confirmed_after_the_relay_moved() {
    for restarted in [false, true] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        harness.lock().idle_eligible = true;
        harness.lock().agents[0]["cwd"] = json!("/owned");
        router.configure_idle_timeout(crate::IdleTimeoutSettings {
            enabled: true,
            timeout_secs: 10,
        });
        let agent = bound_through_b(&mut router, &harness);
        let observed = router.state.idle_observations.get_mut(&inner()).unwrap();
        observed.since_ms = chrono::Utc::now().timestamp_millis() - 11_000;
        // Signaled, and its answer lost: only its history says that it exited.
        harness.lock().fail_close = true;
        assert!(router.check_idle_timeouts().is_err());
        let process = router.state.topics[0].process_key.clone();
        assert!(router.idle_exit_unconfirmed(&inner(), &process));
        if restarted {
            drop(router);
            router = reopen(&directory, &harness);
        }
        relay_moves_to_a(&harness);
        let _ = router.tick();
        assert!(!router.state.topics[0].closed, "its exit is not confirmed");
        exits_on_b(&harness, &agent);
        harness.lock().batches.insert(
            Some("baseline".into()),
            batch("end", &[("last", "LAST")], false),
        );
        for _ in 0..3 {
            let _ = router.tick();
        }
        let process = router.state.topics[0].process_key.clone();
        assert!(!router.idle_exit_unconfirmed(&on_b(), &process));
        assert!(router.idle_stop_requested(&on_b(), &process));
        assert_eq!(replies(&harness), ["LAST"]);
        assert!(router.state.topics[0].closed);
    }
}

/// The exited agent's last answer is uncertain and a message waits behind it;
/// the relay moves, and its conversation is resumed elsewhere.
#[test]
fn a_message_behind_an_uncertain_answer_goes_after_the_relay_moved() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    let agent = bound_through_b(&mut router, &harness);
    harness.lock().close_stopping = true;
    for (sequence, text) in [(10, "/stop"), (11, "waiting")] {
        update(&mut router, &harness, sequence, text, false);
        router.tick().unwrap();
    }
    {
        let mut h = harness.lock();
        let mut entry = agent.clone();
        entry["id"] = json!("archive-b");
        entry["exited"] = json!(true);
        h.agents.clear();
        h.history = vec![entry];
        h.batches.insert(
            Some("baseline".into()),
            batch("end", &[("last", "LAST")], false),
        );
        h.fail_send_at = Some(h.send_attempts + 1);
    }
    let _ = router.tick();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { .. })
    ));
    relay_moves_to_a(&harness);
    resumes_on_b(&harness, &agent);
    {
        let mut h = harness.lock();
        h.agents = h.resumed_agents.take().unwrap();
        h.history.clear();
    }
    let _ = router.tick();
    age_pending_delivery(&mut router);
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(sent_prompts(&harness), ["waiting"]);
    assert_eq!(times(&harness, "unsent prompt"), 0);
    assert_eq!(live(&router).len(), 1);
}

/// A resume whose outcome was never seen keeps its chat waiting only until its
/// fence expires, whichever way the relay moved meanwhile.
#[test]
fn an_uncertain_resume_is_retired_after_the_relay_moved() {
    for back in [false, true] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        let agent = bound_through_b(&mut router, &harness);
        relay_moves_to_a(&harness);
        if back {
            router.tick().unwrap();
            assert_eq!(router.state.topics[0].conversation_key, on_b());
        }
        router.state.offset = Some(12);
        router.state.topics[0].closed = true;
        router.state.topics[0].pending = Some(Pending::Resume {
            sequence: 11,
            previous_process: router.state.topics[0].process_key.clone(),
        });
        router.persist().unwrap();
        drop(router);
        if back {
            harness.lock().fleet_id = Some(B.into());
        }
        let mut router = reopen(&directory, &harness);
        let _ = router.tick();
        let _ = router.tick();
        let key = if back { inner() } else { on_b() };
        assert_eq!(router.state.topics[0].conversation_key, key);
        super::expiry::backdate_fences(&mut router);
        let _ = router.tick();
        assert!(router.state.topics[0].pending.is_none(), "back: {back}");
        // It runs again there, and the next message reaches it.
        let agent = if back {
            agent.clone()
        } else {
            seen_from_a(&agent)
        };
        harness.lock().agents = vec![agent];
        router.tick().unwrap();
        update(&mut router, &harness, 20, "next", false);
        router.tick().unwrap();
        assert_eq!(sent_prompts(&harness), ["next"], "back: {back}");
        assert_eq!(live(&router).len(), 1);
    }
}

/// A worker that leaves its coordinator for another gets a new id there; its
/// own app, and the coordinator's relayed through it, keep its chats.
#[test]
fn a_worker_given_a_new_id_keeps_its_chats() {
    for relayed in [false, true] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        let running = bound_through_b(&mut router, &harness);
        harness.lock().away_from_worker = relayed;
        if !relayed {
            // A second chat, whose agent exited before.
            let mut gone = running.clone();
            let key =
                |kind: &str, parts: &[&str]| json!(vendetta_protocol::serialized_key(kind, parts));
            gone["id"] = json!("gone");
            gone["session_id"] = json!("session-b");
            gone["conversation_key"] = key("conversation", &["omp", "session-b"]);
            gone["process_key"] = key("process", &["boot", "omp", "9", "3"]);
            harness.lock().agents.push(gone);
            router.tick().unwrap();
            assert_eq!(live(&router).len(), 2);
            harness.lock().agents.truncate(1);
            router.state.topics[1].closed = true;
            router.persist().unwrap();
        }
        let keys: Vec<_> = live(&router)
            .iter()
            .map(|topic| topic.conversation_key.clone())
            .collect();
        drop(router);
        {
            let mut h = harness.lock();
            h.fleet_id = Some(A.into());
            // An agent of the new fleet's, so the worker's id is asked for.
            let mut other = seen_from_a(&running);
            other["id"] = json!("other");
            other["session_id"] = json!("session-c");
            let foreign = vendetta_protocol::serialized_key("conversation", &["omp", "session-c"]);
            other["conversation_key"] =
                json!(vendetta_protocol::worker_key("0123456789abcdef", &foreign).unwrap());
            h.agents.push(other);
        }
        let mut router = reopen(&directory, &harness);
        for _ in 0..3 {
            let _ = router.tick();
        }
        for (index, key) in keys.iter().enumerate() {
            let topic = &router.state.topics[index];
            assert_eq!(&topic.conversation_key, key);
            assert_eq!(topic.worker.as_deref(), Some(A));
            assert!(!topic.deleted);
        }
        assert_eq!(live(&router).len(), keys.len() + 1);
        assert!(harness.lock().deleted_topics.is_empty());
    }
}

/// A worker's id before it enrolled again.
const FORMER: &str = "0123456789abcdef";

fn on(worker: &str) -> String {
    vendetta_protocol::worker_key(worker, &inner()).unwrap()
}

/// The coordinator lists these workers as enrolled.
fn enrolled(harness: &Arc<Mutex<Harness>>, workers: &[&str]) {
    let workers: Vec<_> = workers
        .iter()
        .map(|id| json!({"id": id, "state": "linked"}))
        .collect();
    harness.lock().workers = Some(json!({"workers": workers}));
}

#[test]
fn a_chat_under_a_workers_former_id_and_one_under_its_new_become_the_one_listed() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().away_from_worker = true;
    harness.lock().fleet_id = Some(A.into());
    enrolled(&harness, &[A, FORMER, B]);
    listed_as(&harness, &on(FORMER));
    router.tick().unwrap();
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    // Both workers enrolled: each holds its own.
    assert_eq!(live(&router).len(), 2);
    let older = router.state.topics[0].destination.clone();
    let newer = router.state.topics[1].destination.clone().unwrap();
    enrolled(&harness, &[A, B]);
    router.enrolled = None; // Asked again after a while.
    router.tick().unwrap();
    router.tick().unwrap();
    let topics = live(&router);
    assert_eq!(topics.len(), 1, "one chat for the conversation");
    assert_eq!(topics[0].destination, Some(newer));
    assert_eq!(topics[0].conversation_key, on_b());
    assert_eq!(harness.lock().deleted_topics, [older.unwrap()]);
}

#[test]
fn a_worker_that_enrolled_again_makes_no_second_chat() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().away_from_worker = true;
    harness.lock().fleet_id = Some(A.into());
    enrolled(&harness, &[A, FORMER]);
    listed_as(&harness, &on(FORMER));
    router.tick().unwrap();
    let chat = router.state.topics[0].destination.clone();
    enrolled(&harness, &[A, B]);
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].destination, chat);
    assert_eq!(router.state.topics[0].conversation_key, on_b());
    assert!(harness.lock().deleted_topics.is_empty());
}

/// Two exited chats no listing reaches: the older bound plainly before workers
/// were recorded, the newer under its worker. The one written to last stays;
/// with nothing to tell them apart, the newer.
#[test]
fn exited_chats_of_one_conversation_keep_the_one_written_to_last() {
    for written in [None, Some(0), Some(1)] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().away_from_worker = true;
        listed_as(&harness, &inner());
        router.tick().unwrap();
        listed_as(&harness, &on_b());
        router.tick().unwrap();
        assert_eq!(live(&router).len(), 2);
        assert_eq!(router.state.topics[0].worker, None);
        let chats: Vec<_> = (0..2)
            .map(|index| router.state.topics[index].destination.clone().unwrap())
            .collect();
        {
            let mut harness = harness.lock();
            if let Some(index) = written {
                let thread = chats[index].thread.clone().unwrap();
                harness.activity.insert(thread, 7);
            }
            harness.agents.clear();
            harness.fleet_id = Some(A.into());
        }
        enrolled(&harness, &[A, B]);
        router.tick().unwrap();
        router.tick().unwrap();
        let kept = written.unwrap_or(1);
        let topics = live(&router);
        assert_eq!(topics.len(), 1, "{written:?}");
        assert_eq!(
            topics[0].destination.as_ref(),
            Some(&chats[kept]),
            "{written:?}"
        );
        assert_eq!(topics[0].conversation_key, on_b());
        assert_eq!(harness.lock().deleted_topics, [chats[1 - kept].clone()]);
    }
}

/// Two chats, under a worker's former id and its new one, neither deleted
/// while input waits in the former's; after a restart reported it, the chat
/// stays for that run, and the next one makes them one.
#[test]
fn chats_wait_to_become_one_while_input_is_held() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().away_from_worker = true;
    harness.lock().fleet_id = Some(A.into());
    enrolled(&harness, &[A, FORMER, B]);
    listed_as(&harness, &on(FORMER));
    router.tick().unwrap();
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    let older = router.state.topics[0].destination.clone().unwrap();
    router.state.offset = Some(2);
    router.record_held_input(&on(FORMER), &older, 1).unwrap();
    router.persist().unwrap();
    enrolled(&harness, &[A, B]);
    // The restart reports the lost input in the older chat, which stays.
    drop(router);
    let mut router = reopen(&directory, &harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(live(&router).len(), 2);
    assert!(harness.lock().deleted_topics.is_empty());
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 1);
    assert_eq!(harness.lock().deleted_topics, [older]);
}

/// The listed chat stays, and reads on from where the other had read to when
/// that one was written to last.
#[test]
fn the_listed_chat_takes_the_other_ones_cursor_when_that_was_written_to_last() {
    for other_last in [false, true] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().away_from_worker = true;
        listed_as(&harness, &inner());
        router.tick().unwrap();
        listed_as(&harness, &on_b());
        router.tick().unwrap();
        router.state.topics[0].cursor = Some("read".into());
        router.state.topics[1].cursor = Some("further".into());
        {
            let mut harness = harness.lock();
            let thread = router.state.topics[usize::from(other_last)]
                .destination
                .clone()
                .unwrap()
                .thread
                .unwrap();
            harness.activity.insert(thread, 7);
            harness.fleet_id = Some(B.into());
        }
        listed_as(&harness, &inner());
        router.history_shown.insert(on_b());
        let listed = json!(harness.lock().agents);
        let listed: Vec<Agent> = serde_json::from_value(listed).unwrap();
        router.follow_relay(&listed).unwrap();
        let kept = live(&router);
        assert_eq!(kept.len(), 1);
        let expected = if other_last { "further" } else { "read" };
        assert_eq!(kept[0].cursor.as_deref(), Some(expected), "{other_last}");
        // What history showed by the retired chat's key shows again.
        assert!(!router.history_shown.contains(&on_b()));
    }
}

#[test]
fn a_chat_that_will_not_delete_is_not_tried_on_every_pass() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().away_from_worker = true;
    listed_as(&harness, &inner());
    router.tick().unwrap();
    listed_as(&harness, &on_b());
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.fail_delete = true;
        harness.fleet_id = Some(B.into());
    }
    listed_as(&harness, &inner());
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(harness.lock().deleted_topics.len(), 1);
    harness.lock().fail_delete = false;
    router.undeletable.clear(); // Tried again after a while.
    router.tick().unwrap();
    assert_eq!(live(&router).len(), 1);
}

#[test]
fn the_enrolled_workers_are_not_read_on_every_pass() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().away_from_worker = true;
    harness.lock().fleet_id = Some(A.into());
    // FORMER is still enrolled: its chat stays beside B's, unlisted.
    enrolled(&harness, &[A, FORMER, B]);
    listed_as(&harness, &on(FORMER));
    router.tick().unwrap();
    listed_as(&harness, &on_b());
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert_eq!(live(&router).len(), 2);
    let asked = harness
        .lock()
        .calls
        .iter()
        .filter(|(method, _)| method == "list_workers")
        .count();
    assert_eq!(asked, 1);
}

/// How many conversations were deleted.
fn deleted(harness: &Arc<Mutex<Harness>>) -> usize {
    let harness = harness.lock();
    let events = harness.lifecycle.iter();
    events
        .filter(|event| **event == "conversation deleted")
        .count()
}

#[test]
fn a_chat_waits_while_the_relay_does_not_say_which_worker_it_is() {
    for delete in [false, true] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        let agent = bound_through_b(&mut router, &harness);
        harness.lock().close_stopping = true;
        let command = if delete { "/delete" } else { "/stop" };
        update(&mut router, &harness, 10, command, false);
        router.tick().unwrap();
        if delete {
            router.handle(&delete_click(&router, true)).unwrap();
        }
        router.persist().unwrap();
        drop(router);
        relay_moves_to_a(&harness);
        harness.lock().fail_fleet = true;
        let mut router = reopen(&directory, &harness);
        for _ in 0..2 {
            let _ = router.tick();
        }
        assert_eq!(times(&harness, "Agent exit confirmed"), 0);
        assert!(harness.lock().deleted_topics.is_empty());
        assert_eq!(deleted(&harness), 0);
        assert!(!router.state.topics[0].closed);
        harness.lock().fail_fleet = false;
        exits_on_b(&harness, &agent);
        for _ in 0..3 {
            let _ = router.tick();
        }
        assert_eq!(
            times(&harness, "Agent exit confirmed"),
            usize::from(!delete)
        );
        // The conversation is deleted, which takes its chat with it.
        assert_eq!(deleted(&harness), usize::from(delete));
    }
}

#[test]
fn nothing_is_ended_or_said_gone_while_the_relay_does_not_say_which_worker_it_is() {
    for sent in ["/stop", "/delete", "a prompt"] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        let agent = bound_through_b(&mut router, &harness);
        drop(router);
        relay_moves_to_a(&harness);
        harness.lock().fail_fleet = true;
        let mut router = reopen(&directory, &harness);
        let _ = router.tick();
        let before = sent_text(&harness).len();
        update(&mut router, &harness, 10, sent, false);
        let _ = router.tick();
        if sent == "/delete" {
            router.handle(&delete_click(&router, true)).unwrap();
        }
        let _ = router.tick();
        let said = sent_text(&harness)[before..].join("\n");
        assert!(said.contains("can't be checked now"), "{sent}: {said:?}");
        assert!(!said.contains("exit confirmed"), "{sent}: {said:?}");
        assert_eq!(deleted(&harness), 0);
        assert!(harness.lock().deleted_topics.is_empty());
        assert!(!router.state.topics[0].deleted && !router.state.topics[0].closed);
        assert!(sent_prompts(&harness).is_empty());
        // Known again, the chat is its agent's as before.
        {
            let mut h = harness.lock();
            h.fail_fleet = false;
            h.agents = vec![seen_from_a(&agent)];
        }
        for _ in 0..2 {
            let _ = router.tick();
        }
        assert_eq!(live(&router).len(), 1);
        assert_eq!(router.state.topics[0].conversation_key, on_b());
    }
}

/// A message that waits for a stopped agent's exit stays waiting, also once
/// the stop's fence expired, until it is known whose word on that exit counts.
#[test]
fn a_message_waiting_for_an_exit_stays_while_the_relay_is_unknown() {
    let (directory, harness, mut router) = platform_fixture("running", true);
    let agent = bound_through_b(&mut router, &harness);
    harness.lock().close_stopping = true;
    update(&mut router, &harness, 10, "/stop", false);
    router.tick().unwrap();
    router.persist().unwrap();
    drop(router);
    relay_moves_to_a(&harness);
    harness.lock().fail_fleet = true;
    let mut router = reopen(&directory, &harness);
    let _ = router.tick();
    update(&mut router, &harness, 11, "waiting", false);
    let _ = router.tick();
    assert_eq!(router.held_prompts[&inner()].len(), 1);
    super::expiry::backdate_fences(&mut router);
    for _ in 0..2 {
        let _ = router.tick();
    }
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(router.held_prompts[&inner()].len(), 1);
    assert!(sent_prompts(&harness).is_empty());
    // Known again, and the conversation runs in a new process on B.
    resumes_on_b(&harness, &agent);
    {
        let mut h = harness.lock();
        h.fail_fleet = false;
        h.agents = h.resumed_agents.take().unwrap();
    }
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(sent_prompts(&harness), ["waiting"]);
    assert_eq!(live(&router).len(), 1);
}

/// The app is told of no chat that it can't continue on the word of a worker
/// that never had its conversation, nor that its mute is gone.
#[test]
fn an_exited_chat_is_not_called_gone_by_another_worker() {
    let (directory, harness, mut router) = fixture("idle");
    let agent = bound_through_b(&mut router, &harness);
    exits_on_b(&harness, &agent);
    {
        let mut h = harness.lock();
        h.agents.clear();
        for field in ["conversation_key", "process_key"] {
            h.history[0][field] = agent[field].clone();
        }
        h.history[0]["muted"] = json!(true);
    }
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert!(router.state.topics[0].closed);
    let told = || harness.lock().chats.clone().unwrap();
    assert_eq!((told()[0].ended.clone(), told()[0].muted), (None, true));
    router.persist().unwrap();
    drop(router);
    relay_moves_to_a(&harness);
    exits_on_b(&harness, &agent);
    harness.lock().history[0]["muted"] = json!(true);
    harness.lock().fail_fleet = true;
    let mut router = reopen(&directory, &harness);
    for _ in 0..2 {
        let _ = router.tick();
        assert_eq!((told()[0].ended.clone(), told()[0].muted), (None, true));
    }
    harness.lock().fail_fleet = false;
    for _ in 0..2 {
        let _ = router.tick();
    }
    assert_eq!(router.state.topics[0].conversation_key, on_b());
    assert_eq!((told()[0].ended.clone(), told()[0].muted), (None, true));
}

/// The relay moves to A while B, which holds an exited chat bound with no
/// worker recorded, is away.
fn unrecorded_chat_of_a_worker_away() -> (tempfile::TempDir, Arc<Mutex<Harness>>, Router, Value) {
    let (directory, harness, mut router) = fixture("idle");
    let agent = bound_through_b(&mut router, &harness);
    exits_on_b(&harness, &agent);
    {
        let mut h = harness.lock();
        h.agents.clear();
        for field in ["conversation_key", "process_key"] {
            h.history[0][field] = agent[field].clone();
        }
    }
    for _ in 0..2 {
        router.tick().unwrap();
    }
    router.state.topics[0].worker = None;
    relay_moves_to_a(&harness);
    {
        let mut h = harness.lock();
        h.history.clear();
        h.workers = Some(json!({"workers": [{"id": B, "state": "unreachable"}]}));
    }
    router.chats.ended.clear();
    router.tick().unwrap();
    (directory, harness, router, agent)
}

fn worker_returns(harness: &Arc<Mutex<Harness>>, agent: &Value) {
    harness.lock().workers = Some(json!({"workers": [{"id": B, "state": "linked"}]}));
    exits_on_b(harness, agent);
}

fn told_ended(harness: &Arc<Mutex<Harness>>) -> Option<String> {
    harness.lock().chats.clone().unwrap()[0].ended.clone()
}

/// A chat bound with no worker recorded is not called gone while its own
/// worker can't answer, and follows it once it does, soon after.
#[test]
fn an_exited_chat_with_no_recorded_worker_is_followed_not_called_gone() {
    let (_directory, harness, mut router, agent) = unrecorded_chat_of_a_worker_away();
    assert_eq!(told_ended(&harness), None);
    worker_returns(&harness, &agent);
    // Not read again on every tick.
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].conversation_key, inner());
    // Due long before a chat known gone or resumable is.
    for (_, again) in router.chats.ended.values_mut() {
        assert!(*again <= Instant::now() + Duration::from_secs(60));
        *again = Instant::now();
    }
    for _ in 0..2 {
        router.tick().unwrap();
        assert_eq!(told_ended(&harness), None);
    }
    assert_eq!(router.state.topics[0].conversation_key, on_b());
}

#[test]
fn a_send_to_an_unrecorded_chat_of_a_worker_away_or_just_back_never_calls_it_gone() {
    let (_directory, harness, mut router, agent) = unrecorded_chat_of_a_worker_away();
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    assert_eq!(times(&harness, "can't be checked now"), 1);
    // Back, and not yet read again: the send asks every worker.
    worker_returns(&harness, &agent);
    update(&mut router, &harness, 2, "again", false);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(times(&harness, "can't be checked now"), 2);
    assert_eq!(times(&harness, "conversation is gone"), 0);
    assert_eq!(router.state.topics[0].conversation_key, on_b());
}

/// What an agent asks stays open, and is answered, on the card it was sent as.
#[test]
fn an_open_approval_keeps_its_card_after_the_relay_moved() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    bound_through_b(&mut router, &harness);
    super::question_menus::open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    let agent = harness.lock().agents[0].clone();
    let cards = harness.lock().tracked.clone();
    assert_eq!(cards.len(), 1);
    drop(router);
    let mut router = reopen(&directory, &harness);
    {
        let mut h = harness.lock();
        h.fleet_id = Some(A.into());
        h.agents = vec![seen_from_a(&agent)];
    }
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert_eq!(harness.lock().tracked, cards);
    assert!(harness.lock().cleared_keyboards.is_empty());
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "Allow once");
    click(&harness, 1, destination, &data);
    router.tick().unwrap();
    assert_eq!(super::question_menus::approval_calls(&harness).len(), 1);
    assert!(harness.lock().refusals.is_empty());
}

/// An agent of B seen from A, with what it asks shown; and its card's chat.
fn asks_from_b(
    ask: impl Fn(&Arc<Mutex<Harness>>),
) -> (tempfile::TempDir, Arc<Mutex<Harness>>, Router, Destination) {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.away_from_worker = true;
        h.approval_buttons = true;
        h.fleet_id = Some(A.into());
        h.workers = Some(json!({"workers": [{"id": B, "name": "beta", "state": "linked"}]}));
    }
    listed_as(&harness, &inner());
    own_process(&harness);
    let agent = harness.lock().agents[0].clone();
    harness.lock().agents = vec![seen_from_a(&agent)];
    router.tick().unwrap();
    ask(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    (directory, harness, router, destination)
}

/// B drops off: its agents leave the listing, and its history can't be asked.
fn b_drops_off(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    let mut h = harness.lock();
    h.workers = Some(json!({"workers": [{"id": B, "name": "beta", "state": "unreachable"}]}));
    h.history_refusal = Some("worker_unreachable: asking worker beta for its history".into());
    std::mem::take(&mut h.agents)
}

fn b_returns(harness: &Arc<Mutex<Harness>>, agents: Vec<Value>) {
    let mut h = harness.lock();
    h.workers = Some(json!({"workers": [{"id": B, "name": "beta", "state": "linked"}]}));
    h.history_refusal = None;
    h.agents = agents;
}

/// A worker out of reach proves no exit: what its agent asked stays on its
/// card, a press there says why nothing was sent, and the same card takes the
/// answer once the worker is back.
#[test]
fn an_approval_waits_on_its_card_while_its_worker_is_away() {
    let (_directory, harness, mut router, destination) =
        asks_from_b(|harness| super::question_menus::open_approval(harness, &"a".repeat(32)));
    let cards = harness.lock().tracked.clone();
    assert_eq!(cards.len(), 1);
    let name = router.state.topics[0].name.clone();
    let allow = button(&harness, "Allow once");
    let agents = b_drops_off(&harness);
    for _ in 0..2 {
        router.tick().unwrap();
    }
    click(&harness, 1, destination.clone(), &allow);
    router.tick().unwrap();
    assert!(super::question_menus::approval_calls(&harness).is_empty());
    assert_eq!(
        harness.lock().refusals,
        [
            "Nothing was sent. This chat's agent runs on worker beta, which can't be reached now. Try again once it is back"
        ]
    );
    b_returns(&harness, agents);
    // It drops off again just as the answer goes out.
    harness.lock().approval_refusal = Some("worker_unreachable: beta is not linked".into());
    click(&harness, 2, destination.clone(), &allow);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().refusals.last().unwrap(),
        "Nothing was sent. beta is not linked"
    );
    assert!(harness.lock().settled.is_empty() && harness.lock().unanswerable.is_empty());
    assert_eq!(router.state.topics[0].name, name);
    harness.lock().approval_refusal = None;
    click(&harness, 3, destination, &allow);
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked, cards);
    assert_eq!(super::question_menus::approval_calls(&harness).len(), 2);
    assert_eq!(
        harness.lock().settled,
        [(
            cards[0].1.clone(),
            crate::app_wire::ApprovalDecision::Allowed
        )]
    );
}

/// The same for a question's menu.
#[test]
fn a_question_waits_on_its_card_while_its_worker_is_away() {
    let (_directory, harness, mut router, destination) = asks_from_b(|harness| {
        harness.lock().agents[0]["state"] = json!("input");
        pending_question(harness);
    });
    let menus = router.state.topics[0].question_menus.clone();
    assert_eq!(menus.len(), 1, "{:?}", sent_text(&harness));
    let agents = b_drops_off(&harness);
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert!(harness.lock().unanswerable.is_empty());
    assert_eq!(router.state.topics[0].question_menus, menus);
    let data = harness.lock().sent.last().unwrap()["reply_markup"]["inline_keyboard"][0][0]
        ["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    click(&harness, 1, destination.clone(), &data);
    router.tick().unwrap();
    assert!(native_answers(&harness).is_empty());
    assert_eq!(
        sent_text(&harness).last().unwrap(),
        "Nothing was sent. This chat's agent runs on worker beta, which can't be reached now. Try again once it is back"
    );
    b_returns(&harness, agents);
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].question_menus, menus);
    click(&harness, 2, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
}

#[test]
fn an_open_terminal_dialog_is_not_told_again_after_the_relay_moved() {
    let (directory, harness, mut router) = fixture("idle");
    bound_through_b(&mut router, &harness);
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("input");
        h.agents[0]["updated_ms"] = json!(5);
        h.dialog = Some(json!({"id": "d".repeat(32), "question": "Switch model?", "options": []}));
    }
    router.tick().unwrap();
    assert_eq!(times(&harness, "is asking in its terminal"), 1);
    let agent = harness.lock().agents[0].clone();
    drop(router);
    let mut router = reopen(&directory, &harness);
    {
        let mut h = harness.lock();
        h.fleet_id = Some(A.into());
        h.agents = vec![seen_from_a(&agent)];
    }
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert_eq!(times(&harness, "is asking in its terminal"), 1);
    assert!(harness.lock().edits.is_empty());
    assert!(router.state.topics[0].dialog.is_some());
}

/// Two chats of one conversation whose agent exited: the one written to last,
/// here the older, stays, closed after the last answer, whichever of them holds the form listed now, and
/// also when it was closed before the conversation ran again in the newer.
#[test]
fn two_chats_of_an_exited_agent_become_the_one_written_to_last() {
    for (plain_first, closed, back) in [
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (false, true, false),
        (true, true, true),
        (false, true, true),
    ] {
        let case = format!("plain first: {plain_first}, closed: {closed}, back: {back}");
        let (directory, harness, mut router) = fixture("idle");
        let agent = bound_through_b(&mut router, &harness);
        let mut twin: Topic =
            serde_json::from_value(serde_json::to_value(&router.state.topics[0]).unwrap()).unwrap();
        twin.conversation_key = on_b();
        twin.process_key = vendetta_protocol::worker_key(B, &twin.process_key).unwrap();
        twin.worker = None;
        twin.destination.as_mut().unwrap().thread = Some("second".into());
        if back {
            // Bound before a chat kept whose worker's it is.
            router.state.topics[0].worker = None;
        }
        router.state.topics.insert(usize::from(plain_first), twin);
        router.state.topics[0].closed = closed;
        let older = router.state.topics[0].destination.clone();
        let newer = router.state.topics[1].destination.clone().unwrap();
        let written = older.clone().unwrap().thread.unwrap();
        harness.lock().activity.insert(written, 7);
        router.persist().unwrap();
        drop(router);
        let mut router = reopen(&directory, &harness);
        relay_moves_to_a(&harness);
        exits_on_b(&harness, &agent);
        let key = if back {
            let mut h = harness.lock();
            h.fleet_id = Some(B.into());
            for field in ["conversation_key", "process_key"] {
                h.history[0][field] = agent[field].clone();
            }
            inner()
        } else {
            on_b()
        };
        harness.lock().batches.insert(
            Some("baseline".into()),
            batch("end", &[("last", "LAST")], false),
        );
        for _ in 0..3 {
            let _ = router.tick();
        }
        let topics = live(&router);
        assert_eq!(topics.len(), 1, "{case}");
        assert_eq!(topics[0].destination, older, "{case}");
        assert_eq!(topics[0].conversation_key, key, "{case}");
        assert_eq!(topics[0].worker.as_deref(), back.then_some(B), "{case}");
        assert!(topics[0].closed, "{case}");
        assert_eq!(harness.lock().deleted_topics, [newer], "{case}");
        assert_eq!(replies(&harness), ["LAST"], "{case}");
        router.persist().unwrap();
        drop(router);
        assert_eq!(live(&reopen(&directory, &harness)).len(), 1, "{case}");
    }
}

#[test]
fn an_idle_agents_time_goes_on_after_the_relay_moved() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    harness.lock().idle_eligible = true;
    let settings = || crate::IdleTimeoutSettings {
        enabled: true,
        timeout_secs: 10,
    };
    router.configure_idle_timeout(settings());
    let agent = bound_through_b(&mut router, &harness);
    let since = chrono::Utc::now().timestamp_millis() - 5_000;
    let observed = router.state.idle_observations.get_mut(&inner()).unwrap();
    observed.since_ms = since;
    router.persist().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.configure_idle_timeout(settings());
    {
        let mut h = harness.lock();
        h.fleet_id = Some(A.into());
        h.agents = vec![seen_from_a(&agent)];
    }
    for _ in 0..2 {
        router.tick().unwrap();
        router.check_idle_timeouts().unwrap();
    }
    assert_eq!(router.state.idle_observations.len(), 1);
    assert_eq!(router.state.idle_observations[&on_b()].since_ms, since);
}

#[test]
fn a_chat_with_a_stop_under_way_gets_no_second_one_while_the_relay_is_unknown() {
    let (directory, harness, mut router) = platform_fixture("running", true);
    let agent = bound_through_b(&mut router, &harness);
    harness.lock().close_stopping = true;
    update(&mut router, &harness, 10, "/stop", false);
    router.tick().unwrap();
    router.persist().unwrap();
    drop(router);
    {
        let mut h = harness.lock();
        h.fleet_id = Some(A.into());
        h.fail_fleet = true;
        h.agents = vec![seen_from_a(&agent)];
    }
    let mut router = reopen(&directory, &harness);
    for _ in 0..2 {
        let _ = router.tick();
    }
    assert_eq!(live(&router).len(), 1);
    harness.lock().fail_fleet = false;
    for _ in 0..2 {
        let _ = router.tick();
    }
    assert_eq!(live(&router).len(), 1);
    assert_eq!(router.state.topics[0].conversation_key, on_b());
}

/// Two chats of one conversation, each under one form of its key, as a state
/// saved before they were made one holds them: the plain one is not asked
/// about by a key that is another worker's now.
#[test]
fn the_second_of_two_chats_is_not_settled_by_the_wrong_worker() {
    let (directory, harness, mut router) = platform_fixture("running", true);
    bound_through_b(&mut router, &harness);
    harness.lock().close_stopping = true;
    update(&mut router, &harness, 10, "/stop", false);
    router.tick().unwrap();
    let mut twin: Topic =
        serde_json::from_value(serde_json::to_value(&router.state.topics[0]).unwrap()).unwrap();
    twin.conversation_key = on_b();
    twin.process_key = vendetta_protocol::worker_key(B, &twin.process_key).unwrap();
    twin.worker = None;
    twin.pending = None;
    twin.destination.as_mut().unwrap().thread = Some("second".into());
    router.state.topics.push(twin);
    router.persist().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    relay_moves_to_a(&harness);
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(times(&harness, "Agent exit confirmed"), 0);
    assert!(!router.state.topics[0].closed);
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Terminate { .. })
    ));
}
