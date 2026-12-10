//! This worker's enrollment at a coordinator (`coordinator/enrollment.json`) and where the
//! Master runs as the coordinator last said; joining and the link are `worker::coordinator`'s.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use vendetta_protocol::rpc::coordinator::MasterWorker;

/// What `join` gave this worker: `coordinator/enrollment.json`, private.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Enrollment {
    pub(crate) worker_id: String,
    pub(crate) token: String,
}

/// Where this worker keeps its keys and enrollment.
pub(crate) fn directory() -> PathBuf {
    vendetta_protocol::state_directory().join("coordinator")
}

/// This worker's id at its coordinator, while it has joined one.
pub(crate) fn worker_id() -> Option<String> {
    enrollment().map(|enrolled| enrolled.worker_id)
}

pub(crate) fn enrollment() -> Option<Enrollment> {
    let bytes = std::fs::read(directory().join("enrollment.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Whether this worker joined a coordinator: it then holds the projects,
/// whether or not it can be reached now.
pub(crate) fn enrolled() -> bool {
    directory().join("enrollment.json").is_file()
}

/// This worker's id at its coordinator, while it is joined to one.
pub(crate) fn enrolled_id() -> Option<String> {
    enrollment().map(|enrolled| enrolled.worker_id)
}

/// Where the Master runs, as this worker knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MasterPlace {
    /// Joined to no coordinator: this worker runs its own Master, as always.
    Alone,
    /// The coordinator chose this worker.
    Here,
    /// Another worker, by name: this one starts none.
    Elsewhere(String),
    /// Joined, but no coordinator has said yet, or none can run it: none here.
    Unknown,
}

pub(crate) const MASTER_FILE: &str = "master.json";

/// Where the Master runs: kept in `coordinator/master.json` from the
/// coordinator's word at each link, so it holds while the coordinator is down.
pub(crate) fn master_place() -> MasterPlace {
    type Stamp = [Option<(std::time::SystemTime, u64)>; 2];
    // Read again whenever the enrollment or the word changes: a join, a
    // leave, or the coordinator's next word counts at once.
    static LAST: Mutex<Option<(Stamp, MasterPlace)>> = Mutex::new(None);
    let stamp: Stamp = ["enrollment.json", MASTER_FILE].map(|name| {
        std::fs::metadata(directory().join(name))
            .ok()
            .and_then(|meta| Some((meta.modified().ok()?, meta.len())))
    });
    let mut last = LAST.lock().unwrap();
    if let Some((known, place)) = last.as_ref()
        && *known == stamp
    {
        return place.clone();
    }
    let place = match enrollment() {
        None => MasterPlace::Alone,
        Some(enrolled) => match told_master() {
            Some(master) if master.id == enrolled.worker_id => MasterPlace::Here,
            Some(master) => MasterPlace::Elsewhere(master.name),
            None => MasterPlace::Unknown,
        },
    };
    *last = Some((stamp, place.clone()));
    place
}

/// What the coordinator last said of the Master's worker.
pub(crate) fn told_master() -> Option<MasterWorker> {
    let told: Option<Option<MasterWorker>> = std::fs::read(directory().join(MASTER_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    told.flatten()
}

/// Whether this worker may run its own Master.
pub(crate) fn runs_master() -> bool {
    matches!(master_place(), MasterPlace::Alone | MasterPlace::Here)
}
