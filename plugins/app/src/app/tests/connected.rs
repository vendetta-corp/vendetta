//! A chat without its agent, or whose conversation is gone, says so; and the daily check of the
//! agents against the chats.
use super::*;
use std::time::{Duration, Instant};

const GRACE: Duration = Duration::from_secs(11);

fn agent(conversation: &str, chat: Option<&str>) -> crate::router::Agent {
    serde_json::from_value(
        json!({"id": format!("agent-{conversation}"), "provider": "claude",
        "conversation_key": conversation, "process_key": format!("p-{conversation}"),
        "session_id": "s", "project": "p", "title": "New", "state": "idle", "chat": chat}),
    )
    .unwrap()
}

fn bound(topic: &str, conversation: &str) -> BoundChat {
    BoundChat {
        topic: topic.into(),
        conversation_key: conversation.into(),
        ..Default::default()
    }
}

fn shown(hub: &Hub, topic: &str) -> (Option<wire::TopicLacks>, TopicState) {
    let state = hub.lock();
    let wire = state.wire_topic(state.topic(topic).unwrap());
    (wire.lacks, wire.state)
}

/// A chat Create opened, its start done and its agent not bound yet.
fn started(hub: &Hub, process: &str) -> (String, String) {
    let mut state = hub.lock();
    let launch = LaunchRecord {
        provider: "claude".into(),
        process_key: Some(process.into()),
        ..Default::default()
    };
    let start = serde_json::from_value(json!({"phase": "waiting", "since_ms": 0, "choices": {}}));
    let topic = state
        .open_chat("p", None, "Claude", start.unwrap(), launch, "c-a".into())
        .unwrap();
    state.end_start(&topic).unwrap();
    let chat = state.agent_chat(&topic).unwrap();
    (topic, chat)
}

#[test]
fn a_chat_whose_agent_is_gone_says_so_until_it_is_back() {
    let (_directory, hub, _app) = hub();
    let (topic, chat) = started(&hub, "p-a");
    let now = Instant::now();
    let list = |agents: &[crate::router::Agent], at: Instant| {
        hub.lock().agents_listed(agents, at);
    };
    // Before the router said which chats it has, nothing is known.
    list(&[], now);
    list(&[], now + GRACE);
    assert_eq!(shown(&hub, &topic), (None, TopicState::Idle));
    hub.lock().set_chats(Vec::new());
    // Listed, and with no conversation yet, as one nobody wrote to: truly empty.
    list(&[agent("a", Some(&chat))], now);
    list(&[agent("a", Some(&chat))], now + GRACE);
    assert_eq!(shown(&hub, &topic), (None, TopicState::Idle));
    // Missing from one listing is not gone.
    list(&[agent("b", None)], now + GRACE);
    assert_eq!(shown(&hub, &topic), (None, TopicState::Idle));
    list(&[agent("b", None)], now + GRACE * 2);
    let lost = (Some(wire::TopicLacks::Unconnected), TopicState::Exited);
    assert_eq!(shown(&hub, &topic), lost);
    list(&[agent("a", Some(&chat))], now + GRACE * 2);
    assert_eq!(shown(&hub, &topic), (None, TopicState::Idle));
    // One that can't say the chat's id is known by the process the launch named, and what an
    // agent started, with a chat of its own, stands for nobody.
    list(&[agent("a", None)], now + GRACE * 2);
    assert_eq!(shown(&hub, &topic), (None, TopicState::Idle));
    hub.lock().set_chats(vec![bound("other", "child")]);
    let child = agent("child", Some(&chat));
    list(std::slice::from_ref(&child), now + GRACE * 2);
    list(&[child], now + GRACE * 3);
    assert_eq!(shown(&hub, &topic), lost);
    hub.lock().set_chats(Vec::new());
    list(&[agent("a", None)], now + GRACE * 3);
    // Bound, its conversation says how it is.
    list(&[], now + GRACE * 4);
    list(&[], now + GRACE * 5);
    assert_eq!(shown(&hub, &topic), lost);
    hub.lock().set_chats(vec![bound(&topic, "a")]);
    assert_eq!(shown(&hub, &topic).0, None);
}

#[test]
fn a_chat_whose_agents_worker_is_away_keeps_what_it_said() {
    let (_directory, hub, _app) = hub();
    let key = vendetta_protocol::conversation_key("boot", "claude", 1, "1", "a");
    let key = vendetta_protocol::worker_key(&"1".repeat(16), &key).unwrap();
    let (topic, _) = started(&hub, &key);
    hub.lock().set_chats(Vec::new());
    let now = Instant::now();
    hub.lock().agents_listed(&[], now);
    hub.lock().agents_listed(&[], now + GRACE);
    assert_eq!(shown(&hub, &topic), (None, TopicState::Idle));
}

#[test]
fn a_chat_the_router_lost_says_it_has_no_agent() {
    let (_directory, hub, mut app) = hub();
    let id = topic(&mut app).thread.unwrap();
    let now = Instant::now();
    hub.lock().set_chats(vec![bound(&id, "a")]);
    hub.lock().agents_listed(&[], now);
    hub.lock().agents_listed(&[], now + GRACE);
    assert_eq!(shown(&hub, &id).0, None, "bound, an exited one too");
    hub.lock().set_chats(Vec::new());
    hub.lock().agents_listed(&[], now);
    hub.lock().agents_listed(&[], now + GRACE);
    assert_eq!(shown(&hub, &id).0, Some(wire::TopicLacks::Unconnected));
}

#[test]
fn a_chat_from_before_says_why_it_has_nothing_until_the_log_has_it() {
    let (directory, hub, mut app) = hub();
    let ids = [(); 2].map(|()| topic(&mut app).thread.unwrap());
    let [id, unbound] = ids.each_ref().map(String::as_str);
    assert_eq!(shown(&hub, id).0, None, "a new one says nothing");
    drop((app, hub));
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    let says = || shown(&hub, id).0;
    assert_eq!(says(), Some(wire::TopicLacks::Loading));
    assert!(
        hub.lock().unlogged().is_empty(),
        "not known which are bound"
    );
    hub.lock().set_chats(vec![bound(id, "a")]);
    let unlogged = hub.lock().unlogged();
    assert_eq!(unlogged.len(), 1);
    assert_eq!(shown(&hub, unbound).0, None, "it never had a conversation");
    hub.lock().history_says(id, Some(wire::TopicLacks::Unsaved));
    assert_eq!(says(), Some(wire::TopicLacks::Unsaved));
    let kept = crate::app::live_log::KeptChat {
        log: wire::ChatInLog {
            worker: String::new(),
            chat: "c".into(),
        },
        n: 1,
        at_ms: 1,
        created_ms: 1,
        said: None,
        queue: Vec::new(),
        by: None,
        queue_only: false,
    };
    let key = unlogged[0].key.clone();
    hub.lock().logs_listed("", vec![(key, kept)], true);
    assert_eq!(says(), None);
    assert!(hub.lock().unlogged().is_empty());
    hub.lock().logs_gone("", &["c".into()]);
    assert_eq!(says(), Some(wire::TopicLacks::Unsaved));
    // Another conversation is all this process's own.
    hub.lock().set_chats(vec![bound(id, "b")]);
    assert_eq!(says(), None);
}

#[test]
fn the_daily_check_names_what_differs_once_it_stays_so() {
    let (_directory, hub, mut app) = hub();
    let one = topic(&mut app).thread.unwrap();
    let (lost, _) = started(&hub, "p-gone");
    let mut state = hub.lock();
    state.set_chats(vec![bound(&one, "a")]);
    let start = Instant::now();
    let agents = [agent("a", None), agent("b", None)];
    state.agents_listed(&agents, start);
    state.agents_listed(&agents, start + GRACE);
    let minute = Duration::from_secs(60);
    assert_eq!(state.daily_check(&agents, start), None, "not at once");
    let first = start + minute * 10;
    assert_eq!(state.daily_check(&agents, first), None, "looked at twice");
    let said = state.daily_check(&agents, first + minute).unwrap();
    assert!(said.contains("found 2 differing"), "{said}");
    assert!(said.contains("agent agent-b has no chat"), "{said}");
    assert!(
        said.contains(&format!("chat {lost} has no agent")),
        "{said}"
    );
    // A day until the next, which finds nothing where they agree.
    assert_eq!(state.daily_check(&agents, first + minute * 60), None);
    let day = first + minute + minute * 60 * 24;
    let agree = &agents[..1];
    state.delete_starting(&lost).unwrap();
    assert_eq!(state.daily_check(agree, day), None);
    assert_eq!(state.daily_check(agree, day + minute), None);
}

#[test]
fn the_worker_is_told_every_chat_with_a_conversation_and_how_its_history_stands() {
    let (_directory, hub, mut app) = hub();
    let ids = [(); 6].map(|()| topic(&mut app).thread.unwrap());
    let [read, waits, deleted, unsaved, gone, _unbound] = ids.each_ref().map(String::as_str);
    // Before the router said which are bound, none is known to have no conversation.
    assert!(hub.lock().app_chats().is_err());
    let mut state = hub.lock();
    state.set_chats(vec![
        bound(read, "a"),
        bound(waits, "b"),
        bound(deleted, "c"),
        bound(unsaved, "d"),
        bound(gone, "e"),
    ]);
    state.persisted.topics.get_mut(deleted).unwrap().deleted = true;
    use vendetta_protocol::services::AppHistory::{Lacks, Shown, Waits};
    use wire::TopicLacks::{Loading, Missing, Unsaved};
    for (topic, says) in [(waits, Loading), (unsaved, Unsaved), (gone, Missing)] {
        state.history_says(topic, Some(says));
    }
    let mut chats = state.app_chats().unwrap();
    chats.sort_by(|one, other| one.conversation_key.cmp(&other.conversation_key));
    let told: Vec<_> = (chats.iter())
        .map(|chat| (chat.topic.as_str(), chat.history))
        .collect();
    let expected = [
        (read, Shown),
        (waits, Waits),
        (unsaved, Lacks),
        (gone, Shown),
    ];
    assert_eq!(told, expected);
}

/// Row 41: a group has no agent of its own and no conversation to be missing.
#[test]
fn a_group_is_no_chat_without_its_agent_or_conversation() {
    let (directory, hub, _app) = hub();
    let group = json!({"id": "00000000000000a1", "title": "Shop", "created_ms": 1,
        "members": [], "asks": []});
    let topic = {
        let mut state = hub.lock();
        let none = groups::Listed::owners(Vec::new());
        state.groups_listed(none).unwrap();
        let group = serde_json::from_value(group).unwrap();
        state.group_made(group).unwrap()
    };
    let again = Hub::open(directory.path().to_path_buf()).unwrap();
    for hub in [&*hub, &again] {
        let mut state = hub.lock();
        state.set_chats(Vec::new());
        let start = Instant::now();
        for at in [start, start + GRACE] {
            state.agents_listed(&[], at);
        }
        let day = Duration::from_secs(24 * 60 * 60);
        for at in [start, start + day, start + day * 2] {
            assert_eq!(state.daily_check(&[], at), None);
        }
        assert!(state.app_chats().unwrap().is_empty());
        assert!(state.unlogged().is_empty());
        drop(state);
        assert_eq!(shown(hub, &topic), (None, TopicState::Idle));
    }
}
