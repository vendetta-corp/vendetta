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

/// The router of a start anew on what `hub` holds, showing its own worker's
/// agents alone or not.
fn started(
    directory: &tempfile::TempDir,
    harness: &Arc<prelude::Mutex<Harness>>,
    own_alone: bool,
) -> (Arc<Hub>, crate::router::Router) {
    let hub = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    hub.lock().own_alone = own_alone;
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

    // This worker's own app from now on: its worker lists that agent no more, and
    // the history says its conversation is deleted, which is not its to say.
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history.clear();
        h.deleted.insert(theirs);
    }
    let (hub, mut router) = started(&directory, &harness, true);
    let before = hub.lock().epoch.clone();
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert!(shown(&hub).is_empty(), "{:?}", shown(&hub));
    let bound = &router.state.topics[0];
    assert!(!bound.closed && !bound.deleted, "its agent counts as ended");
    {
        let mut state = hub.lock();
        // Devices take the chats anew, without it, and hear no more of it.
        assert_ne!(state.epoch, before);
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
    drop((router, hub));

    // Hidden from the first snapshot after a restart, before anything is listed.
    let (hub, router) = started(&directory, &harness, true);
    assert!(shown(&hub).is_empty());
    drop((router, hub));

    // Where every agent shows, it is back as it was.
    let (hub, _router) = started(&directory, &harness, false);
    assert_eq!(shown(&hub), [topic]);
    assert_eq!(hub.lock().unread(), 1);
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
