//! What the handles of the worker's open connections name. A handle is its
//! own connection's, but a command asked again under its `request_id` is asked
//! on another, while the first may still wait behind a slow call: there it
//! names the same agent for as long as the connection that listed it is open.
//! Once that ended, nothing it asked can run any more.

use super::Identity;
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};
use vendetta_people::people::{peers, remote::MAX_HANDLES, sandboxes};

/// The agent a handle names.
#[derive(Clone)]
pub(super) enum Named {
    Agent(Identity),
    Sandbox(sandboxes::route::Target),
    Peer(peers::route::Target),
    Worker(crate::worker::fleet::Target),
}

type Connections = HashMap<String, HashMap<String, Named>>;

vendetta_instance::instance_local! {
    static OPEN: Mutex<Connections> = Mutex::default();
}

fn open() -> MutexGuard<'static, Connections> {
    OPEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One connection's handles, by its namespace, until it ends.
pub(super) struct Shown(String);

impl Shown {
    pub(super) fn new(namespace: &str) -> Self {
        Self(namespace.to_owned())
    }

    /// This connection named `named` by `id`.
    pub(super) fn add(&self, id: &str, named: Named) {
        let mut open = open();
        let shown = open.entry(self.0.clone()).or_default();
        // As its own handles are bounded: a remote worker chooses its keys.
        if shown.len() >= 2 * MAX_HANDLES {
            shown.clear();
        }
        shown.insert(id.to_owned(), named);
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        open().remove(&self.0);
    }
}

/// What `id` names on whichever open connection gave it.
pub(super) fn named(id: &str) -> Option<Named> {
    open().values().find_map(|shown| shown.get(id).cloned())
}
