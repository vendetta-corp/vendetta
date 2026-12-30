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

/// A chat of another worker's conversation goes once that worker says it was
/// deleted there, in the coordinator's app and beside a worker, as Telegram's: never on
/// silence, nor while a message waits in it or the owner has something unread or unsent. An
/// answer that did not come says nothing of the conversation either.
#[test]
fn a_chat_goes_once_its_own_worker_says_its_conversation_was_deleted() {
    for away in [true, false] {
        let (_directory, harness, mut router) = chat_of_b("idle");
        harness.lock().away_from_worker = away;
        let chat = router.state.topics[0].destination.clone().unwrap();
        let again = |router: &mut Router| {
            for (_, again) in router.chats.ended.values_mut() {
                *again = Instant::now();
            }
            let _ = router.tick();
        };
        let stays = |why: &str| assert!(harness.lock().deleted_topics.is_empty(), "{why}");
        let agents = b_drops_off(&harness);
        harness.lock().deleted.insert(on_b());
        let _ = router.tick();
        again(&mut router);
        stays("B is only off");
        b_returns(&harness, agents);
        {
            let mut h = harness.lock();
            h.agents.clear();
            h.history_refusal = Some("worker_unreachable: beta left the coordinator".into());
        }
        again(&mut router);
        stays("B left");
        assert_eq!(told_ended(&harness), None);
        {
            let mut h = harness.lock();
            h.history_refusal = None;
            h.deleted.clear();
        }
        again(&mut router);
        assert!(told_ended(&harness).is_some());
        stays("B says no more");
        {
            let mut h = harness.lock();
            h.deleted.insert(on_b());
            h.owner_not_done = true;
        }
        router.undeletable.insert(on_b(), Instant::now());
        again(&mut router);
        stays("it is busy");
        router.undeletable.clear();
        let _ = router.tick();
        stays("the owner is not done with it");
        harness.lock().owner_not_done = false;
        let _ = router.tick();
        assert_eq!(harness.lock().deleted_topics, [chat], "away: {away}");
        assert!(router.state.topics[0].deleted);
        again(&mut router);
        assert_eq!(harness.lock().deleted_topics.len(), 1);
    }
}

/// A worker's own app does not list another worker's agents, which says nothing of
/// them: their chats there neither end nor go, whatever the history says of them.
#[test]
fn a_chat_of_an_agent_a_workers_own_app_does_not_show_stays_as_it_is() {
    for own_alone in [true, false] {
        let (_directory, harness, mut router) = chat_of_b("idle");
        {
            let mut h = harness.lock();
            h.away_from_worker = false;
            h.own_alone = own_alone;
            h.silent_renames = true;
            h.agents.clear();
            h.deleted.insert(on_b());
        }
        let name = router.state.topics[0].name.clone();
        router.undeletable.insert(on_b(), Instant::now());
        let mut closed = false;
        for _ in 0..6 {
            for (_, again) in router.chats.ended.values_mut() {
                *again = Instant::now();
            }
            let _ = router.tick();
            closed |= router.state.topics[0].closed;
        }
        let topic = &router.state.topics[0];
        assert_eq!(closed, !own_alone);
        assert_eq!(topic.name == name, own_alone, "{}", topic.name);
        assert_eq!(told_ended(&harness).is_none(), own_alone);
        router.undeletable.clear();
        let _ = router.tick();
        assert_eq!(router.state.topics[0].deleted, !own_alone);
    }
}

/// A chat kept for its unread reply goes on a fresh word alone: its
/// conversation may have run again on its worker since the last one.
#[test]
fn a_kept_chat_goes_only_if_its_worker_says_again_that_it_was_deleted() {
    for since in ["off", "runs", "ran", "deleted"] {
        let (_directory, harness, mut router) = chat_of_b("idle");
        let agents = std::mem::take(&mut harness.lock().agents);
        {
            let mut h = harness.lock();
            h.deleted.insert(on_b());
            h.owner_not_done = true;
        }
        let _ = router.tick();
        assert!(router.chats.deleted.contains(&on_b()), "{since}");
        // Read before anything asked again: only the drop itself can.
        harness.lock().owner_not_done = false;
        match since {
            "off" => drop(b_drops_off(&harness)),
            "runs" => {
                let mut h = harness.lock();
                h.agents = agents;
                h.deleted.clear();
            }
            "ran" => harness.lock().deleted.clear(),
            _ => {}
        }
        let _ = router.tick();
        let gone = harness.lock().deleted_topics.len();
        assert_eq!(gone, usize::from(since == "deleted"), "{since}");
        assert!(since == "deleted" || router.chats.deleted.is_empty());
        if since == "off" {
            b_returns(&harness, Vec::new());
            for (_, again) in router.chats.ended.values_mut() {
                *again = Instant::now();
            }
            let _ = router.tick();
            assert_eq!(harness.lock().deleted_topics.len(), 1);
        }
    }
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
        h.opens_missed = true;
        h.opened_unnamed = vec![router.state.topics[0].destination.clone().unwrap()];
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(times(&harness, missing), said + 4);
    harness.lock().opens_missed = false;
    // Back, B has none of it either.
    harness.lock().workers =
        Some(json!({"workers": [{"id": B, "name": "beta", "state": "linked"}]}));
    let due = |router: &mut Router| {
        for (_, again) in router.chats.ended.values_mut() {
            *again = Instant::now();
        }
        router.tick().unwrap();
    };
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

/// Opened once it is over, such a chat says only that: its computer is not looked for.
#[test]
fn an_opened_chat_that_is_over_does_not_say_its_computer_is_looked_for() {
    let (_directory, harness, mut router) = held_chat(&[("beta", B, "linked")]);
    {
        let mut h = harness.lock();
        h.opens_missed = true;
        h.opened_unnamed = vec![router.state.topics[0].destination.clone().unwrap()];
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(told_ended(&harness).is_some());
    assert_eq!(times(&harness, "isn't known"), 0);
    // One not looked at yet says nothing till it is, and then what is so.
    let key = router.state.topics[0].conversation_key.clone();
    router.chats.ended.clear();
    router.chats.unread.insert(key.clone());
    router.tell_unnamed(key.clone());
    assert_eq!(times(&harness, "isn't known"), 0);
    router.chats.unread.clear();
    router.tell_unnamed(key);
    assert_eq!(times(&harness, "isn't known"), 1);
}

/// The app's Delete of such a chat: taken once it is over, never before.
#[test]
fn the_delete_button_takes_a_chat_that_names_no_worker_once_it_is_over() {
    let (_directory, harness, mut router) = held_chat(&[("beta", B, "unreachable")]);
    router.tick().unwrap();
    let chat = router.state.topics[0].destination.clone().unwrap();
    let press = |sequence| {
        let mut update = rich_update(sequence, chat.clone());
        update.callback = Some(crate::Callback {
            id: format!("press-{sequence}"),
            data: crate::DELETE_OVER.into(),
            message_id: String::new(),
        });
        harness.lock().rich_updates.push(update);
    };
    press(1);
    router.tick().unwrap();
    assert!(!router.state.topics[0].deleted);
    harness.lock().workers = fleet(&[("beta", B, "linked")]);
    for (_, again) in router.chats.ended.values_mut() {
        *again = Instant::now();
    }
    router.tick().unwrap();
    press(2);
    router.tick().unwrap();
    assert_eq!(harness.lock().deleted_topics, std::slice::from_ref(&chat));
    assert!(router.state.topics[0].deleted);
}

fn fleet(workers: &[(&str, &str, &str)]) -> Option<Value> {
    let listed =
        |(name, id, state): &(&str, &str, &str)| json!({"id": id, "name": name, "state": state});
    Some(json!({"workers": workers.iter().map(listed).collect::<Vec<_>>()}))
}

/// The coordinator's app with a chat saved without a computer, and no agent.
fn held_chat(workers: &[(&str, &str, &str)]) -> (tempfile::TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = chat_of_b("idle");
    router.state.topics[0].conversation_key = inner();
    router.state.topics[0].process_key = process();
    let mut h = harness.lock();
    h.agents.clear();
    h.gone.0 = true;
    h.workers = fleet(workers);
    drop(h);
    (directory, harness, router)
}

fn entry_on(worker: &str) -> Value {
    json!({"id": format!("archive-{worker}"), "provider": "omp",
        "conversation_key": on(worker, &inner()), "process_key": on(worker, &process()),
        "session_id": "session-a", "cwd": "/owned", "exited": true, "resumed": false})
}

/// The fleet is looked at again at the next tick.
fn look(router: &mut Router) {
    router.unnamed.looked = None;
    router.tick().unwrap();
}

/// Without a restart: as the computer that was off links, all are asked, and the one that has
/// the conversation has the chat, before its agent would get a second one.
#[test]
fn a_chat_gets_its_computer_as_that_links() {
    let (_directory, harness, mut router) =
        held_chat(&[("alpha", A, "linked"), ("beta", B, "unreachable")]);
    // A copy elsewhere is no proof while B is off.
    harness.lock().history = vec![entry_on(A)];
    look(&mut router);
    assert_eq!(router.state.topics[0].conversation_key, inner());
    let chat = router.state.topics[0].destination.clone();
    {
        let mut h = harness.lock();
        h.workers = fleet(&[("alpha", A, "linked"), ("beta", B, "linked")]);
        h.history = vec![entry_on(A), entry_on(B)];
    }
    // Two have it: it stays open which is meant.
    look(&mut router);
    assert_eq!(router.state.topics[0].conversation_key, inner());
    harness.lock().workers = fleet(&[("alpha", A, "unreachable"), ("beta", B, "linked")]);
    look(&mut router);
    {
        let mut h = harness.lock();
        h.workers = fleet(&[("alpha", A, "linked"), ("beta", B, "linked")]);
        h.history = vec![entry_on(B)];
        h.agents = vec![agent("idle")];
        h.agents[0]["conversation_key"] = json!(on_b());
        h.agents[0]["process_key"] = json!(on(B, &process()));
        h.gone.0 = false;
    }
    look(&mut router);
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].conversation_key, on_b());
    assert_eq!(router.state.topics[0].process_key, on(B, &process()));
    assert_eq!(router.state.topics[0].destination, chat);
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    assert_eq!(sent_prompts(&harness).len(), 1);
}

/// Its agent got a second chat meanwhile: the two become that one, once nothing of the first
/// is under way.
#[test]
fn a_chat_joins_its_conversations_other_chat_once_nothing_of_it_is_under_way() {
    let (_directory, harness, mut router) = chat_of_b("idle");
    let second = router.state.topics[0].destination.clone();
    let mut held: Topic =
        serde_json::from_value(serde_json::to_value(&router.state.topics[0]).unwrap()).unwrap();
    held.conversation_key = inner();
    held.process_key = process();
    held.destination.as_mut().unwrap().thread = Some("held".into());
    held.pending = Some(Pending::DeleteTopic { sequence: 1 });
    router.state.topics.insert(0, held);
    harness.lock().history = vec![entry_on(B)];
    look(&mut router);
    assert_eq!(router.state.topics.len(), 2);
    router.state.topics[0].pending = None;
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].destination, second);
    assert_eq!(router.state.topics[0].conversation_key, on_b());
}

/// As they join, what the agent still asks is asked in the chat that stays.
#[test]
fn an_open_approval_is_kept_as_two_chats_join() {
    let (_directory, harness, mut router, second) =
        asks_from_b(|harness| super::question_menus::open_approval(harness, &"a".repeat(32)));
    assert_eq!(router.state.topics[0].approvals.len(), 1);
    let mut held: Topic =
        serde_json::from_value(serde_json::to_value(&router.state.topics[0]).unwrap()).unwrap();
    held.conversation_key = inner();
    held.process_key = process();
    held.destination.as_mut().unwrap().thread = Some("held".into());
    // Only the chat that goes shows it.
    router.state.topics[0].approvals.clear();
    router.state.topics.insert(0, held);
    harness.lock().history = vec![entry_on(B)];
    look(&mut router);
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].destination, Some(second));
    assert_eq!(router.state.topics[0].approvals.len(), 1);
}

/// While the router runs, only a chat without a computer gets one: a removed computer's keeps
/// its name, though another has a copy, and takes no live agent's chat.
#[test]
fn a_named_chat_keeps_its_computer_while_the_router_runs() {
    let (_directory, harness, mut router) = chat_of_b("idle");
    let copy = |router: &Router, thread: &str| -> Topic {
        let mut topic: Topic =
            serde_json::from_value(serde_json::to_value(&router.state.topics[0]).unwrap()).unwrap();
        topic.destination.as_mut().unwrap().thread = Some(thread.into());
        topic
    };
    let mut removed = copy(&router, "removed");
    removed.conversation_key = on(A, &inner());
    removed.process_key = on(A, &process());
    let mut held = copy(&router, "held");
    held.conversation_key = inner();
    held.process_key = process();
    router.state.topics.push(removed);
    router.state.topics.push(held);
    {
        let mut h = harness.lock();
        h.workers = fleet(&[("beta", B, "linked")]);
        h.history = vec![entry_on(B)];
    }
    look(&mut router);
    let keys = router.state.topics.iter();
    let keys: Vec<&str> = keys.map(|topic| topic.conversation_key.as_str()).collect();
    assert_eq!(keys, [on_b(), on(A, &inner())]);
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

/// A worker gone for good that nobody removed: its chat waits, and costs no read at every turn.
#[test]
fn a_worker_that_stays_away_is_not_asked_for_its_history_at_every_turn() {
    use super::sandbox_agents::histories_asked;
    let (_directory, harness, mut router) = chat_of_b("idle");
    router.left_retry = Duration::from_secs(600);
    b_drops_off(&harness);
    router.tick().unwrap();
    let asked = histories_asked(&harness);
    assert!(asked > 0);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(histories_asked(&harness), asked);
    assert!(!router.state.topics[0].closed);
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

/// B is linked again and has not listed its agents yet: its history says that it runs.
#[test]
fn a_question_waits_on_its_card_while_its_worker_starts() {
    let (_directory, harness, mut router, destination) = asks_from_b(|harness| {
        harness.lock().agents[0]["state"] = json!("input");
        pending_question(harness);
    });
    let (menus, name) = {
        let topic = &router.state.topics[0];
        (topic.question_menus.clone(), topic.name.clone())
    };
    assert_eq!(menus.len(), 1, "{:?}", sent_text(&harness));
    let data = harness.lock().sent.last().unwrap()["reply_markup"]["inline_keyboard"][0][0]
        ["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    let agents = {
        let mut h = harness.lock();
        let agents = std::mem::take(&mut h.agents);
        let mut entry = agents[0].clone();
        entry["exited"] = json!(false);
        h.history = vec![entry];
        agents
    };
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert!(harness.lock().unanswerable.is_empty());
    let topic = &router.state.topics[0];
    assert!(!topic.closed && !topic.closing);
    assert_eq!((&topic.question_menus, &topic.name), (&menus, &name));
    harness.lock().agents = agents;
    router.tick().unwrap();
    click(&harness, 1, destination, &data);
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

/// Its computer is off: a delete waits, the chat stays and says so, and it is taken back there.
#[test]
fn a_delete_waits_for_a_computer_that_is_off_and_is_taken_back() {
    let (_directory, harness, mut router) = chat_of_b("idle");
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.away = true;
        h.workers = Some(json!({"workers": [{"id": B, "name": "beta", "state": "unreachable"}]}));
    }
    router.tick().unwrap();
    let waits = |harness: &Arc<Mutex<Harness>>| {
        let chats = harness.lock().chats.clone().unwrap();
        chats[0]
            .deletion
            .as_ref()
            .map(crate::app_wire::TopicDeletion::says)
    };
    assert_eq!(waits(&harness), None);
    // None waits yet.
    update(&mut router, &harness, 1, "/undelete", false);
    router.tick().unwrap();
    assert_eq!(times(&harness, "No deletion of this chat waits."), 1);
    update(&mut router, &harness, 2, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    let said = "Will be deleted when beta is back. Until then /undelete takes it back.";
    assert_eq!(times(&harness, said), 1, "{:?}", sent_text(&harness));
    router.tick().unwrap();
    let says = waits(&harness);
    assert_eq!(says.as_deref(), Some("Will be deleted when beta is back"));
    assert!(!router.state.topics[0].deleted);

    update(&mut router, &harness, 3, "/undelete", false);
    router.tick().unwrap();
    assert_eq!(times(&harness, "This chat stays."), 1);
    router.tick().unwrap();
    assert_eq!(waits(&harness), None);
    assert!(harness.lock().waiting_deletions.is_empty());
}

/// Worker B relays Ana's and Bob's chats too, Ana's first in the list. While she is away, only
/// her other chat waits with it; where only one chat is refused, none does.
#[test]
fn a_person_who_is_away_holds_up_only_their_own_notes() {
    for (why, hers) in [
        ("peer_unreachable: ana is not linked", 1),
        ("not_shared: only a shared chat has notes between people", 2),
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        let key = |person: Option<&str>, session: &str| {
            let inner = vendetta_protocol::serialized_key("conversation", &["omp", session]);
            let own = match person {
                Some(person) => vendetta_protocol::peer_key(person, &inner).unwrap(),
                None => inner,
            };
            vendetta_protocol::relayed_key(B, &own).unwrap()
        };
        let keys = [
            key(Some("ana"), "1"),
            key(Some("ana"), "2"),
            key(None, "3"),
            key(Some("bob"), "4"),
        ];
        {
            let mut h = harness.lock();
            h.away_from_worker = true;
            h.workers = Some(json!({"workers": [{"id": B, "name": "beta", "state": "linked"}]}));
            h.agents = (keys.iter().enumerate())
                .map(|(at, key)| {
                    let mut agent = project_agent("project", &at.to_string());
                    let process = ["boot", "omp", &(at + 1).to_string(), "1"];
                    let process = vendetta_protocol::serialized_key("process", &process);
                    agent["conversation_key"] = json!(key);
                    agent["process_key"] = json!(on(B, &process));
                    agent["shares"] = json!([{"id": "s-1", "person": "cleo", "name": "Cleo"}]);
                    agent
                })
                .collect();
            h.fail_person_notes = Some(why);
            h.fail_person_notes_of = "ana";
        }
        router.tick().unwrap();
        assert_eq!(router.state.topics.len(), keys.len());
        router.set_inbox(Arc::default());
        for _ in 0..5 {
            router.tick().unwrap();
        }
        let h = harness.lock();
        let asked: Vec<&str> = (h.calls.iter())
            .filter(|(name, _)| name == "person_notes")
            .map(|(_, args)| args["conversation_key"].as_str().unwrap())
            .collect();
        assert_eq!(asked[0], keys[0], "{why}");
        let times = |key: &String| asked.iter().filter(|asked| *asked == key).count();
        assert_eq!(times(&keys[0]) + times(&keys[1]), hers, "{why}: {asked:?}");
        assert_eq!((times(&keys[2]), times(&keys[3])), (1, 1), "{why}");
    }
}
