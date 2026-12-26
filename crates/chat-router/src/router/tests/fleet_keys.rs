//! The coordinator's app, away from every worker: each key names its worker,
//! and what one worker says is never taken for another's agent. And the repair
//! of what was saved before every key did (`names.rs`).
use super::question_menus::sent_prompts;
use super::*;
use crate::router::names::{Joined, Names};
use std::collections::BTreeMap;

const A: &str = "00112233aabbccdd";
const B: &str = "ffeeddccbbaa9988";

fn inner() -> String {
    vendetta_protocol::serialized_key("conversation", &["omp", "session-a"])
}

fn process() -> String {
    vendetta_protocol::serialized_key("process", &["boot", "omp", "7", "1"])
}

fn on(worker: &str, key: &str) -> String {
    vendetta_protocol::worker_key(worker, key).unwrap()
}

fn on_b() -> String {
    on(B, &inner())
}

/// The coordinator's app with a chat of B's agent.
fn chat_of_b(state: &str) -> (tempfile::TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture(state);
    {
        let mut h = harness.lock();
        h.away_from_worker = true;
        h.agents[0]["conversation_key"] = json!(on_b());
        h.agents[0]["process_key"] = json!(on(B, &process()));
        h.workers = Some(json!({"workers": [{"id": B, "name": "beta", "state": "linked"}]}));
    }
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].conversation_key, on_b());
    (directory, harness, router)
}

fn told_ended(harness: &Arc<Mutex<Harness>>) -> Option<String> {
    harness.lock().chats.clone().unwrap()[0].ended.clone()
}

fn times(harness: &Arc<Mutex<Harness>>, words: &str) -> usize {
    let texts = sent_text(harness);
    texts.iter().filter(|text| text.contains(words)).count()
}

/// B's final as the coordinator's app records it: read through worker B.
fn final_on_b(directory: &std::path::Path) -> vendetta_protocol::FinalReference {
    vendetta_protocol::FinalReference {
        conversation: inner(),
        worker: Some(B.into()),
        ..final_reference(directory, "delivered")
    }
}

/// A retired topic sharing its key with the live one of its conversation goes
/// as the state loads, and the rest loads.
#[test]
fn retired_topics_sharing_a_live_ones_key_go_as_the_state_loads() {
    let (directory, harness, mut router) = chat_of_b("idle");
    let live_destination = router.state.topics[0].destination.clone();
    let saved = serde_json::to_value(&router.state.topics[0]).unwrap();
    for thread in ["retired-a", "retired-b"] {
        let mut retired: Topic = serde_json::from_value(saved.clone()).unwrap();
        retired.destination.as_mut().unwrap().thread = Some(thread.into());
        retired.deleted = true;
        retired.superseded = true;
        retired.closed = true;
        router.state.topics.push(retired);
    }
    router.persist().unwrap();
    drop(router);
    let router = reopen(&directory, &harness);
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].destination, live_destination);
    assert_eq!(router.state.topics[0].conversation_key, on_b());
}

/// Worker B's Delete, as every plugin of the coordinator's has it.
#[test]
fn a_deletion_takes_the_chat_it_names_once_its_agent_is_gone() {
    let (_directory, harness, mut router) = chat_of_b("idle");
    let chat = router.state.topics[0].destination.clone().unwrap();
    let request = local_request(&mut router, &harness, DeletionState::Ready);
    assert_eq!(request.conversation_key, on_b());
    // The same conversation on another worker is another's.
    let mut other = request.clone();
    other.conversation_key = on(A, &inner());
    other.process_key = on(A, &process());
    harness.lock().deletions = vec![other];
    let agents = std::mem::take(&mut harness.lock().agents);
    router.deletions_settled(false);
    router.tick().unwrap();
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Blocked);
    assert!(harness.lock().deleted_topics.is_empty());
    // Still running, it stays.
    harness.lock().agents = agents;
    harness.lock().deletions = vec![request.clone()];
    router.deletions_settled(false);
    router.tick().unwrap();
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Blocked);
    harness.lock().agents.clear();
    harness.lock().deletions = vec![request];
    router.deletions_settled(false);
    router.tick().unwrap();
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Deleted);
    assert_eq!(harness.lock().deleted_topics, [chat]);
}

/// A chat is said to be over only on its own worker's word.
#[test]
fn an_exited_chat_is_called_gone_by_its_own_worker_alone() {
    let (_directory, harness, mut router) = chat_of_b("idle");
    let agents = b_drops_off(&harness);
    for _ in 0..2 {
        let _ = router.tick();
        assert_eq!(told_ended(&harness), None);
    }
    b_returns(&harness, agents);
    harness.lock().agents.clear();
    let due = |router: &mut Router| {
        for (_, again) in router.chats.ended.values_mut() {
            *again = Instant::now();
        }
        let _ = router.tick();
    };
    due(&mut router);
    due(&mut router);
    assert!(told_ended(&harness).unwrap().contains("can't continue"));
}

/// A chat saved with no worker's name whose worker is not known: nothing any
/// worker says ends it, a message to it is not sent, and it is over only when
/// every worker answered that it has no such conversation.
#[test]
fn a_chat_that_names_no_worker_waits_until_every_worker_answered() {
    let (_directory, harness, mut router) = chat_of_b("idle");
    router.state.topics[0].conversation_key = inner();
    router.state.topics[0].process_key = process();
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.gone.0 = true;
        h.workers = Some(json!({"workers": [{"id": B, "name": "beta", "state": "unreachable"}]}));
    }
    router.tick().unwrap();
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    assert!(!router.state.topics[0].closed);
    assert_eq!(told_ended(&harness), None);
    let missing = "beta can't be asked";
    assert_eq!(times(&harness, missing), 1);
    // As do a stop and a delete, of which nothing is done.
    update(&mut router, &harness, 2, "/stop", false);
    router.tick().unwrap();
    assert_eq!(times(&harness, missing), 2);
    update(&mut router, &harness, 3, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    assert_eq!(times(&harness, missing), 3);
    assert!(router.state.topics[0].pending.is_none());
    // What acts on it by its key alone changes no worker's copy of it.
    let said = times(&harness, missing);
    for (sequence, words) in [(4, "/mute"), (5, "/keep"), (6, "/usage")] {
        update(&mut router, &harness, sequence, words, false);
        router.tick().unwrap();
    }
    assert_eq!(
        times(&harness, missing),
        said + 3,
        "{:?}",
        sent_text(&harness)
    );
    let changed = |(name, _): &(String, Value)| name == "mute_agents" || name == "keep_agents";
    assert!(!mutations(&harness).iter().any(changed));
    assert!(!router.state.topics[0].deleted);
    // Opened, it says so too, once.
    {
        let mut h = harness.lock();
        h.wants_history = true;
        h.opened_histories = vec![router.state.topics[0].destination.clone().unwrap()];
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(times(&harness, missing), said + 4);
    harness.lock().wants_history = false;
    // Back, B has it: still not over, though which worker it is stays open.
    harness.lock().workers =
        Some(json!({"workers": [{"id": B, "name": "beta", "state": "linked"}]}));
    harness.lock().history = vec![json!({"id": "archive-b", "provider": "omp",
        "conversation_key": on_b(), "process_key": on(B, &process()),
        "session_id": "session-a", "cwd": "/owned", "exited": true, "resumed": false})];
    let due = |router: &mut Router| {
        for (_, again) in router.chats.ended.values_mut() {
            *again = Instant::now();
        }
        router.tick().unwrap();
    };
    due(&mut router);
    assert_eq!(told_ended(&harness), None);
    harness.lock().history.clear();
    due(&mut router);
    assert!(told_ended(&harness).is_some());
    update(&mut router, &harness, 7, "again", false);
    router.tick().unwrap();
    assert_eq!(times(&harness, "conversation is gone"), 1);
    assert!(sent_prompts(&harness).is_empty());
    // Over, it takes no stop and goes by command.
    update(&mut router, &harness, 8, "/stop", false);
    router.tick().unwrap();
    assert_eq!(times(&harness, missing), said + 4);
    assert_eq!(times(&harness, "isn't known"), said + 4);
    update(&mut router, &harness, 9, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    assert!(router.state.topics[0].deleted);
}

/// B's agent with what it asks shown; and its card's chat.
fn asks_from_b(
    ask: impl Fn(&Arc<Mutex<Harness>>),
) -> (tempfile::TempDir, Arc<Mutex<Harness>>, Router, Destination) {
    let (directory, harness, mut router) = chat_of_b("idle");
    harness.lock().approval_buttons = true;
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

/// The state file of `router`, whose topics name B, as one saved while the app
/// was relayed to B: by plain keys, B recorded beside them. The first `n` topics.
fn saved_plainly(directory: &std::path::Path, n: usize) -> PathBuf {
    let path = directory.join("state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for list in ["waiting", "idle_observations", "held_inputs"] {
        if let Some(value) = state.get_mut(list) {
            vendetta_protocol::computers::plain(B, value);
        }
    }
    for topic in state["topics"].as_array_mut().unwrap().iter_mut().take(n) {
        vendetta_protocol::computers::plain(B, topic);
        topic["worker"] = json!(B);
    }
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    // A Mac's temporary folder is behind a link.
    path.canonicalize().unwrap()
}

/// The files the repair reads and writes.
fn files(names: &Names) -> BTreeMap<PathBuf, Vec<u8>> {
    let read = |path: &PathBuf| Some((path.clone(), fs::read(path).ok()?));
    names.files().iter().filter_map(read).collect()
}

fn enrolled() -> std::collections::HashSet<String> {
    [A, B].map(str::to_owned).into()
}

/// What each chat had read of its transcript is in a file of its own: named
/// again without it, every reply since would be sent twice.
#[test]
fn a_repaired_chat_keeps_what_it_had_read_and_loads_whole() {
    let (directory, harness, mut router) = chat_of_b("idle");
    router.state.topics[0].final_reference = Some(final_on_b(directory.path()));
    router.state.topics[0].name = "Before".into();
    router.persist().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    drop(router);
    let path = saved_plainly(directory.path(), 1);
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["waiting"] = json!([{"prompt": "5f-1", "destination": destination, "message": "9"}]);
    state["idle_observations"] =
        json!({inner(): {"activity_key": "x", "process_key": process(), "since_ms": 5}});
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    // Loaded and written once without the worker, then read on, which only the
    // small file says.
    let mut router = reopen(&directory, &harness);
    router.state.topics[0].name = "Renamed".into();
    router.persist().unwrap();
    router.state.topics[0].cursor = Some("further".into());
    router.persist().unwrap();
    drop(router);
    let state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_ne!(state["topics"][0]["cursor"], "further");

    let mut names = Names::open(&path).unwrap().unwrap();
    assert!(names.unnamed());
    let found = [(inner(), B.to_owned())].into();
    assert_eq!(names.name(&enrolled(), &found).unwrap(), []);
    assert!(names.changed().unwrap());
    names.save().unwrap();

    let mut names = Names::open(&path).unwrap().unwrap();
    let before = files(&names);
    assert!(!names.unnamed() && names.unknown(&enrolled()).is_empty());
    names.name(&enrolled(), &Default::default()).unwrap();
    assert!(!names.changed().unwrap());
    assert_eq!(files(&names), before);
    let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["waiting"][0]["prompt"], format!("{B}/5f-1"));
    assert_eq!(
        saved["idle_observations"][on_b()]["process_key"],
        on(B, &process())
    );

    let router = reopen(&directory, &harness);
    let topic = &router.state.topics[0];
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(
        (&topic.conversation_key, &topic.process_key),
        (&on_b(), &on(B, &process()))
    );
    assert_eq!(topic.cursor.as_deref(), Some("further"));
    let reference = topic.final_reference.as_ref().unwrap();
    assert_eq!(
        (reference.worker.as_deref(), &*reference.record_id),
        (Some(B), "delivered")
    );
}

/// Two chats of one conversation, one under each name it had, become the one
/// something waits in, else the one last heard of; while it does in both, both stay.
#[test]
fn two_saved_chats_of_one_conversation_become_one_once_nothing_waits() {
    for busy in [0, 1, 2] {
        let (directory, harness, mut router) = chat_of_b("idle");
        router.state.topics[0].observed_ms = Some(1);
        let first = serde_json::to_value(&router.state.topics[0]).unwrap();
        let mut second: Topic = serde_json::from_value(first).unwrap();
        second.destination.as_mut().unwrap().thread = Some("second".into());
        second.conversation_key = on(A, &inner());
        second.observed_ms = Some(2);
        router.state.topics.push(second);
        let old = router.state.topics[0].destination.clone().unwrap();
        for topic in router.state.topics.iter_mut().take(busy) {
            topic.pending = Some(Pending::Input { sequence: 1 });
        }
        router.persist().unwrap();
        drop(router);
        let path = saved_plainly(directory.path(), 1);
        let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        state["topics"][1]["conversation_key"] = json!(on_b());
        fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
        let mut names = Names::open(&path).unwrap().unwrap();
        let joined = names.name(&enrolled(), &Default::default()).unwrap();
        let bound: Vec<String> = names
            .bound()
            .into_iter()
            .map(|chat| chat.conversation)
            .collect();
        let first = old.thread.clone().unwrap();
        let expected = match busy {
            0 => Some((first, "second".to_owned())),
            1 => Some(("second".to_owned(), first)),
            _ => None,
        };
        match expected {
            Some((gone, into)) => {
                assert_eq!(joined, [Joined { gone, into }]);
                assert_eq!(bound, [on_b()]);
            }
            None => assert_eq!((joined.len(), bound), (0, vec![inner(), on_b()])),
        }
        names.save().unwrap();
        assert_eq!(
            reopen(&directory, &harness).state.topics.len(),
            if busy == 2 { 2 } else { 1 }
        );
    }
}
