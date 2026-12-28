//! This worker's harnesses as it tells its coordinator, which picks a computer
//! for Auto by them: judged again now and then on a thread of its own, since a
//! harness may have to be asked, and told when that changed.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::coordinator::HarnessHere;

/// How often they are judged. The computer picked judges once more by itself,
/// so one signed out meanwhile starts no agent. `VENDETTA_TEST_HARNESSES_MS`
/// in a test.
const EVERY: Duration = Duration::from_secs(30);

vendetta_instance::instance_local! {
    static KNOWN: Mutex<Option<Vec<HarnessHere>>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    /// When, and by which logins of the coordinator's.
    static JUDGED: Mutex<Option<(Instant, [Option<bool>; 3])>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static RUNNING: AtomicBool = AtomicBool::new(false);
}

/// The harnesses as last judged, none before the first time, and judges them
/// again aside when that is due, or the coordinator says other of its logins.
pub(crate) fn known() -> Option<Vec<HarnessHere>> {
    let every = vendetta_protocol::timer("HARNESSES", EVERY);
    let logins = vendetta_projects::startable::coordinators();
    let due = (JUDGED.lock().unwrap()).is_none_or(|(at, by)| at.elapsed() >= every || by != logins);
    if due && !RUNNING.swap(true, Ordering::AcqRel) {
        let spawned = vendetta_instance::Builder::new()
            .name("harnesses judged".into())
            .spawn(move || {
                // Plugins that still start have not said which harnesses there are.
                if let Some(now) = vendetta_projects::startable::harnesses() {
                    *KNOWN.lock().unwrap() = Some(now);
                    *JUDGED.lock().unwrap() = Some((Instant::now(), logins));
                }
                RUNNING.store(false, Ordering::Release);
            });
        if spawned.is_err() {
            RUNNING.store(false, Ordering::Release);
        }
    }
    KNOWN.lock().unwrap().clone()
}
