//! This worker's harnesses as it tells its coordinator, which picks a computer
//! for Auto by them, and what its Master starts on, by which the coordinator
//! picks the Master's: judged again now and then on a thread of its own, since a
//! harness may have to be asked, and told when that changed.

use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::coordinator::{HarnessHere, MasterStart};

/// How often they are judged. The computer picked judges once more by itself,
/// so one signed out meanwhile starts no agent. `VENDETTA_TEST_HARNESSES_MS`
/// in a test.
const EVERY: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(crate) struct Known {
    pub harnesses: Vec<HarnessHere>,
    /// None while the config never read.
    pub master: Option<MasterStart>,
}

/// What a verdict rests on that this worker hears of: the coordinator's
/// logins, and the config, by how often it was reloaded.
type By = ([Option<bool>; 3], u64);

vendetta_instance::instance_local! {
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static JUDGED: Mutex<Option<(Instant, By)>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static RELOADS: AtomicU64 = AtomicU64::new(0);
}
vendetta_instance::instance_local! {
    static RUNNING: AtomicBool = AtomicBool::new(false);
}

/// Another config applies.
pub(crate) fn reloaded() {
    RELOADS.fetch_add(1, Ordering::Release);
}

/// Both as last judged, none before the first time, and judges them again
/// aside when that is due, the coordinator says other of its logins, or the
/// config at `path` was reloaded.
pub(crate) fn known(path: &Path) -> Option<Known> {
    let every = vendetta_protocol::timer("HARNESSES", EVERY);
    let by: By = (
        vendetta_projects::startable::coordinators(),
        RELOADS.load(Ordering::Acquire),
    );
    let due = (JUDGED.lock().unwrap()).is_none_or(|(at, last)| at.elapsed() >= every || by != last);
    if due && !RUNNING.swap(true, Ordering::AcqRel) {
        let path = path.to_owned();
        let spawned = vendetta_instance::Builder::new()
            .name("harnesses judged".into())
            .spawn(move || {
                // Plugins that still start have not said which harnesses there are.
                if let Some(harnesses) = vendetta_projects::startable::harnesses() {
                    let master = super::coordinator::master_start(&path);
                    let mut known = KNOWN.lock().unwrap();
                    // One half written says nothing: what was read last stays.
                    let master = master.or_else(|| known.take().and_then(|last| last.master));
                    *known = Some(Known { harnesses, master });
                    drop(known);
                    *JUDGED.lock().unwrap() = Some((Instant::now(), by));
                }
                RUNNING.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            RUNNING.store(false, Ordering::Release);
        }
    }
    KNOWN.lock().unwrap().clone()
}
