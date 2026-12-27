//! The deletions the owner asked for while the agents' workers were off, as the
//! coordinator, which keeps and carries them out (docs/dev/deletion.md), last
//! told this worker: a copy in `waiting-deletions.json`, so they show while the
//! coordinator is away too, this worker's own conversations by their plain keys.

use super::{kept::Store, shared::down};
use serde_json::Value;
use std::sync::Arc;
use vendetta_protocol::rpc::deletions::WaitingDeletion;

vendetta_instance::instance_local! {
    static WAITING: Store<Vec<WaitingDeletion>> = Store::new(
        "waiting-deletions.json",
        "waiting-deletions.lock",
        "deletions that wait",
    );
}

/// Those told last; none on a worker without a coordinator.
pub fn current() -> Arc<Vec<WaitingDeletion>> {
    match vendetta_base::enrollment::worker_id() {
        Some(_) => WAITING.current(),
        None => Arc::default(),
    }
}

/// Takes the coordinator's list, for worker `id`.
pub(super) fn received(id: &str, mut told: Vec<WaitingDeletion>) {
    for one in &mut told {
        one.conversation_key = down(id, &one.conversation_key);
    }
    if let Err(error) = WAITING.replace(&told) {
        eprintln!("Coordinator link: saving the deletions that wait: {error:#}");
    }
}

/// Gives each of `entries`, agents or conversations as listed, its `deletion`.
pub fn mark<'a>(entries: impl IntoIterator<Item = &'a mut Value>) {
    let waiting = current();
    for entry in entries {
        let key = entry["conversation_key"].as_str().unwrap_or_default();
        let own = waiting.iter().find(|one| one.conversation_key == key);
        let own = own.and_then(|one| serde_json::to_value(&one.deletion).ok());
        let Some(entry) = entry.as_object_mut() else {
            continue;
        };
        match own {
            Some(own) => entry.insert("deletion".into(), own),
            None => entry.remove("deletion"),
        };
    }
}
