//! A worker's own app shows its own agents' chats alone: those of other
//! workers' agents are kept and hidden, and shown again where every agent is.
use super::*;
use crate::router_tests::{app_fixture, app_router};
use vendetta_chat_router::testing::{
    RouterTesting as _,
    prelude::{self, Harness},
};
use vendetta_protocol::{serialized_key, worker_key};

const VM: &str = "90f3161ee73892d5";

fn key(session: &str) -> String {
    serialized_key("conversation", &["omp", session])
}

/// The chats a device is given.
fn shown(hub: &Hub) -> Vec<String> {
    let snapshot = hub.lock().snapshot_json();
    let topics = snapshot["topics"].as_array().unwrap().iter();
    topics
        .map(|topic| topic["id"].as_str().unwrap().to_owned())
        .collect()
}

/// A new chat of project vendetta.
fn chat(hub: &Arc<Hub>, name: &str) -> String {
    let mut app = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
    let made = app.create(&format!("▶ vendetta / {name}"), None).unwrap();
    made.thread.unwrap()
}

/// The names of what the app's file keeps of each chat.
fn saved_fields(directory: &tempfile::TempDir) -> Vec<String> {
    let saved = std::fs::read(directory.path().join(TOPICS_FILE)).unwrap();
    let saved: Value = serde_json::from_slice(&saved).unwrap();
    let topics = saved["topics"].as_object().unwrap().values();
    topics
        .flat_map(|topic| topic.as_object().unwrap().keys().cloned())
        .collect()
}

/// The router of a start anew on what `hub` holds, showing its own worker's
/// agents alone or not.
fn started(
    directory: &tempfile::TempDir,
    harness: &Arc<prelude::Mutex<Harness>>,
    own_alone: bool,
) -> (Arc<Hub>, crate::router::Router) {
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    if own_alone {
        let saved = crate::app_server::saved_chats(directory.path());
        hub.lock().show_own_alone(saved);
    }
    let router = app_router(directory.path(), harness, &hub);
    (hub, router)
}

#[test]
fn another_workers_chat_is_hidden_and_never_ended_or_deleted() {
    let (directory, harness, hub, mut router) = app_fixture("idle");
    let theirs = worker_key(VM, &key("session-a")).unwrap();
    harness.lock().agents[0]["conversation_key"] = json!(theirs);
    router.tick().unwrap();
    let topic = shown(&hub).remove(0);
    {
        let mut state = hub.lock();
        let unread = state.next_id();
        state.persisted.topics.get_mut(&topic).unwrap().unread = vec![unread];
        state.save().unwrap();
        assert_eq!(state.unread(), 1);
    }
    drop((router, hub));
    let fields = saved_fields(&directory);

    // This worker's own app from now on: its worker lists that agent no more, and
    // the history says its conversation is deleted, which is not its to say.
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history.clear();
        h.deleted.insert(theirs);
    }
    let (hub, mut router) = started(&directory, &harness, true);
    // From the first snapshot, before the router reports any chat.
    assert!(shown(&hub).is_empty(), "{:?}", shown(&hub));
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert!(shown(&hub).is_empty(), "{:?}", shown(&hub));
    let bound = &router.state.topics[0];
    assert!(!bound.closed && !bound.deleted, "its agent counts as ended");
    {
        let mut state = hub.lock();
        // Nobody is asked, again and again, what became of its conversation.
        assert!(state.app_chats().is_ok(), "the chats are known");
        assert!(state.unlogged().is_empty() && !state.history_loads());
        // Devices hear no more of it.
        assert_eq!(state.unread(), 0);
        let (sender, pushed) = std::sync::mpsc::sync_channel(8);
        state.push = vec![sender];
        let mut said = |chat: Option<&String>| {
            let mut said = wire::Message::new(
                "9".into(),
                chat.cloned(),
                Sender::Agent,
                1,
                Kind::Text,
                "Done.".into(),
            );
            said.format = TextFormat::Markdown;
            super::super::reads::notify(&mut state, &said);
            pushed.try_recv().is_ok()
        };
        assert!(!said(Some(&topic)));
        assert!(said(None), "the message is one that pushes");
        let seq = state.seq;
        let meta = state.topic(&topic).cloned().expect("it is kept");
        state.emit_topic(&meta);
        assert_eq!(state.seq, seq);
        assert!(
            state.snapshot_json()["groups"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    // Nothing of it is saved: the version before refuses a field it doesn't know.
    hub.lock().save().unwrap();
    drop((router, hub));
    assert_eq!(saved_fields(&directory), fields);

    // Where every agent shows, it is back as it was.
    let (hub, _router) = started(&directory, &harness, false);
    assert_eq!(shown(&hub), [topic]);
    assert_eq!(hub.lock().unread(), 1);
}

/// A connected device takes the chats anew as one is hidden or shown again.
#[test]
fn a_chat_that_changes_its_computer_gives_the_chats_another_epoch() {
    let directory = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let topic = chat(&hub, "Fix it");
    let mut state = hub.lock();
    state.show_own_alone([]);
    let mut report = |key: String| {
        let before = state.epoch.clone();
        state.set_chats(vec![BoundChat {
            topic: topic.clone(),
            conversation_key: key,
            ..Default::default()
        }]);
        (state.epoch != before, state.hidden(&topic))
    };
    let own = key("session-a");
    let theirs = worker_key(VM, &own).unwrap();
    assert_eq!(report(own.clone()), (false, false));
    assert_eq!(report(theirs.clone()), (true, true));
    assert_eq!(report(theirs), (false, true));
    assert_eq!(report(own), (true, false));
}

/// Devices send back the managers they were given as all there are, so they
/// are given none that is hidden (`set_managers` keeps those).
#[test]
fn a_manager_on_another_computer_is_not_given_to_devices() {
    let directory = tempfile::tempdir().unwrap();
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let [member, here, there] = ["member", "here", "there"].map(|name| chat(&hub, name));
    let theirs = worker_key(VM, &key("there")).unwrap();
    let mut state = hub.lock();
    state.show_own_alone([(there.clone(), theirs.clone())]);
    let bound = |topic: &String, key: String| BoundChat {
        topic: topic.clone(),
        conversation_key: key,
        ..Default::default()
    };
    // As its agent's listing names them, then as the teams do.
    state.set_chats(vec![
        BoundChat {
            managers: vec![theirs.clone(), key("here")],
            ..bound(&member, key("member"))
        },
        bound(&here, key("here")),
        bound(&there, theirs),
    ]);
    let managers = |state: &State| {
        let snapshot = state.snapshot_json();
        let mut topics = snapshot["topics"].as_array().unwrap().iter();
        topics.find(|topic| topic["id"] == member.as_str()).unwrap()["managers"].clone()
    };
    assert_eq!(managers(&state), json!([here]));
    state.set_teams(HashMap::from([(
        member.clone(),
        Placement {
            managers: vec![there, here.clone()],
            ..Placement::default()
        },
    )]));
    assert_eq!(managers(&state), json!([here]));
}

/// Its sandboxes and the people on it are the worker's own: a chat of theirs that
/// ended weeks ago, which no listing has, stays listed, and its worker is asked by its key.
#[test]
fn a_sandboxs_and_a_persons_old_chats_stay_listed() {
    for wrapped in [
        vendetta_protocol::sandbox_key("lab", &key("session-a")).unwrap(),
        vendetta_protocol::peer_key("maria", &key("session-a")).unwrap(),
    ] {
        let (directory, harness, hub, mut router) = app_fixture("idle");
        harness.lock().agents[0]["conversation_key"] = json!(wrapped);
        router.tick().unwrap();
        let topic = shown(&hub).remove(0);
        drop((router, hub));
        {
            let mut h = harness.lock();
            h.agents.clear();
            h.history.clear();
        }
        let (hub, mut router) = started(&directory, &harness, true);
        for _ in 0..4 {
            router.tick().unwrap();
        }
        assert_eq!(shown(&hub), [topic], "{wrapped}");
        let chats = hub.lock().app_chats().unwrap();
        let keys: Vec<&str> = chats
            .iter()
            .map(|chat| chat.conversation_key.as_str())
            .collect();
        assert_eq!(keys, [wrapped.as_str()]);
    }
}
