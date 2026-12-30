//! The router over the app's own transport, with the router crate's harness.

use vendetta_chat_router::testing::{prelude::*, *};

mod app_chats;
mod app_progress;
mod app_transport;
mod unmade_chats;

/// The app router's state, by a name the app finds it by.
const ROUTER_STATE: &str = "messaging-app-test.json";

pub(crate) fn app_fixture(
    state: &str,
) -> (TempDir, Arc<Mutex<Harness>>, Arc<crate::app::Hub>, Router) {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let harness = Arc::new(Mutex::new(Harness {
        agents: vec![agent(state)],
        ..Harness::default()
    }));
    let hub = Arc::new(crate::app::Hub::open(directory.path().to_path_buf()).unwrap());
    let router = app_router(directory.path(), &harness, &hub);
    (directory, harness, hub, router)
}

/// The app's router over `hub`, on the state it kept in `directory`.
pub(crate) fn app_router(
    directory: &std::path::Path,
    harness: &Arc<Mutex<Harness>>,
    hub: &Arc<crate::app::Hub>,
) -> Router {
    let stop = Arc::new(AtomicBool::new(false));
    let transport = Box::new(crate::app::App::with_hub(hub.clone(), stop.clone()));
    open_with(
        directory.join(ROUTER_STATE),
        harness.clone(),
        false,
        stop,
        transport,
    )
}

fn app_topic(hub: &crate::app::Hub) -> Value {
    let snapshot = hub.lock().snapshot_json();
    let topics = snapshot["topics"].as_array().unwrap();
    assert_eq!(topics.len(), 1, "{snapshot}");
    topics[0].clone()
}

fn app_messages(hub: &crate::app::Hub) -> Vec<Value> {
    let state = hub.lock();
    let mut messages: Vec<Value> = state
        .messages
        .values()
        .flatten()
        .map(|message| serde_json::to_value(message).unwrap())
        .collect();
    messages.sort_by_key(|message| message["id"].as_str().unwrap().parse::<u64>().unwrap());
    messages
}
