//! The worker's own whole listings, built once for every connection that asks
//! while nothing they are made of changed: a change wakes many clients at
//! once, and each asks for the same listing.

use super::{Arc, Control, Result, state_generation};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// What the listings are made of besides the scan: equal, nothing they show
/// changed.
#[derive(Clone, PartialEq)]
pub(super) struct Inputs {
    /// Events published that change a listing.
    published: u64,
    /// Calls that change the worker's state.
    state: u64,
    marks: vendetta_agents::agents::marks::Marks,
    /// The Master's project, which marks its conversations, and the one that
    /// would hold it here had it not moved.
    master: Option<&'static str>,
    moved: Option<&'static str>,
}

impl Inputs {
    pub(super) fn now(control: &Control) -> Self {
        Self {
            published: crate::control::server::listing_published(),
            state: state_generation(),
            marks: vendetta_agents::agents::marks::Marks::now(),
            master: control.master_project(),
            moved: vendetta_agents::agents::master_start::moved(control.terminals.socket())
                .ok()
                .flatten(),
        }
    }
}

/// How long a connection waits for another's build of the listing it wants
/// before it builds its own: a build that waits on something never holds
/// every listing.
const WAIT: Duration = Duration::from_secs(1);

/// How many listings of one kind are kept, one for each `limit` asked.
const KEPT: usize = 4;

/// One kind of listing, as last built.
pub(super) struct Built<T> {
    /// What this kind alone is made of besides, by how often it changed.
    own: fn() -> u64,
    state: Mutex<State<T>>,
    done: Condvar,
}

struct State<T> {
    kept: Vec<Entry<T>>,
    /// The scan and `limit` of each build under way.
    building: Vec<(u64, usize)>,
}

struct Entry<T> {
    scan: u64,
    limit: usize,
    inputs: (Inputs, u64),
    until: Instant,
    listing: Arc<T>,
}

impl<T> Built<T> {
    pub(super) const fn new(own: fn() -> u64) -> Self {
        Self {
            own,
            state: Mutex::new(State {
                kept: Vec::new(),
                building: Vec::new(),
            }),
            done: Condvar::new(),
        }
    }

    /// The listing of `limit` entries on `control`'s scan: the one kept, no
    /// older than `fresh`, while its inputs are as they were; the one another
    /// connection is building now; else `build`'s, kept when nothing it is
    /// made of changed meanwhile.
    pub(super) fn get(
        &self,
        control: &mut Control,
        limit: usize,
        fresh: Duration,
        build: impl FnOnce(&mut Control) -> Result<T>,
    ) -> Result<Arc<T>> {
        let scan = control.recent_scan_id();
        if scan == 0 {
            return build(control).map(Arc::new);
        }
        let deadline = Instant::now() + WAIT;
        let mut state = self.lock();
        let inputs = loop {
            let inputs = (Inputs::now(control), (self.own)());
            if let Some(entry) = state.kept.iter().find(|entry| {
                entry.scan == scan
                    && entry.limit == limit
                    && Instant::now() < entry.until
                    && entry.inputs == inputs
            }) {
                return Ok(entry.listing.clone());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || !state.building.contains(&(scan, limit)) {
                break inputs;
            }
            state = self
                .done
                .wait_timeout(state, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        };
        state.building.push((scan, limit));
        drop(state);
        let _building = Building(self, (scan, limit));
        let listing = Arc::new(build(control)?);
        if (Inputs::now(control), (self.own)()) == inputs {
            let mut state = self.lock();
            state
                .kept
                .retain(|entry| entry.limit != limit && entry.inputs == inputs);
            state.kept.truncate(KEPT - 1);
            state.kept.push(Entry {
                scan,
                limit,
                inputs,
                until: Instant::now() + fresh,
                listing: listing.clone(),
            });
        }
        Ok(listing)
    }

    /// Drops the listings too old to answer with.
    pub(super) fn release(&self) {
        self.lock()
            .kept
            .retain(|entry| Instant::now() < entry.until);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// A build under way, ended when dropped, whether it succeeded or not.
struct Building<'a, T>(&'a Built<T>, (u64, usize));

impl<T> Drop for Building<'_, T> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        if let Some(at) = state.building.iter().position(|of| *of == self.1) {
            state.building.swap_remove(at);
        }
        self.0.done.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::super::{SharedScan, bump_state_generation};
    use super::*;
    use crate::control::load::{Count, counted};
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    /// Long past any test's length: nothing here goes stale by age.
    const LONG: Duration = Duration::from_secs(600);

    /// Connections of one worker, which share its scans.
    fn connections() -> (tempfile::TempDir, impl Fn() -> Control) {
        // SAFETY: before this test starts a thread; nextest runs each in a
        // process of its own.
        unsafe { std::env::set_var("VENDETTA_TEST_AGENT_SCAN_MS", LONG.as_millis().to_string()) };
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let socket = dir.path().join("no-tmux");
        let shared = SharedScan::default();
        (dir, move || {
            let host = vendetta_agents::terminals::terminal::open(Some(socket.clone())).unwrap();
            Control::new(host).sharing_scans(shared.clone())
        })
    }

    /// A control on the connections' shared scan.
    fn on_scan(open: &impl Fn() -> Control) -> Control {
        let mut control = open();
        control.read(|control| control.snapshot()).unwrap();
        control
    }

    #[test]
    fn a_listing_is_built_again_only_once_something_it_shows_changed() {
        let (_dir, open) = connections();
        let list = |what: &str| {
            open()
                .read(|control| control.call(what, json!({})))
                .unwrap()
        };
        // In what no file or event says at once: a quiet turn of an agent.
        let quiet = || vendetta_agents::agents::relay::begin_quiet("claude:a", 1);
        for (what, change) in [
            ("list_agents", &bump_state_generation as &dyn Fn()),
            ("list_agents", &quiet),
            ("list_history", &bump_state_generation),
        ] {
            list(what);
            let (built, scanned) = (counted(Count::Built(what)), counted(Count::Scanned));
            assert!(built > 0 && scanned > 0);
            list(what);
            assert_eq!(counted(Count::Built(what)), built, "{what} unchanged");
            change();
            list(what);
            assert_eq!(counted(Count::Built(what)), built + 1, "{what} changed");
            assert_eq!(counted(Count::Scanned), scanned, "on one scan");
        }
    }

    #[test]
    fn a_caller_is_looked_for_on_the_newest_scan() {
        let (_dir, open) = connections();
        on_scan(&open);
        let scanned = counted(Count::Scanned);
        open().read(Control::calling_agent);
        open().read(|control| control.call("list_agents", json!({"local": true})).unwrap());
        assert_eq!(counted(Count::Scanned), scanned);
    }

    /// A chat left open on an exited agent of another worker asks again and
    /// again.
    #[test]
    fn the_coordinator_asking_for_an_agent_that_ended_scans_nothing() {
        let (_dir, open) = connections();
        on_scan(&open);
        let scanned = counted(Count::Scanned);
        let ended = vendetta_protocol::process_key(
            vendetta_ui_common::process::boot_id(),
            "claude",
            std::process::id(),
            "1",
        );
        let ask = |mut control: Control| control.read(|control| control.known_agent(&ended));
        assert!(ask(open().coordinator_link(true)).is_none());
        assert_eq!(counted(Count::Scanned), scanned);
        // A sandbox's host asks for a caller that may be newer than the scan.
        assert!(ask(open()).is_none());
        assert_eq!(counted(Count::Scanned), scanned + 1);
    }

    #[test]
    fn a_listing_too_old_to_answer_with_is_let_go() {
        let (_dir, open) = connections();
        let listings = Built::<usize>::new(|| 0);
        let mut control = on_scan(&open);
        listings.get(&mut control, 0, LONG, |_| Ok(1)).unwrap();
        let old = listings.get(&mut control, 5, Duration::ZERO, |_| Ok(2));
        listings.release();
        assert_eq!(Arc::strong_count(&old.unwrap()), 1);
        assert_eq!(listings.lock().kept.len(), 1);
    }

    #[test]
    fn an_agent_proven_gone_makes_only_a_scan_that_lists_it_stale() {
        let (_dir, open) = connections();
        on_scan(&open);
        let scanned = counted(Count::Scanned);
        let gone = vendetta_protocol::process_key(
            vendetta_ui_common::process::boot_id(),
            "claude",
            std::process::id(),
            "1",
        );
        let answer = open()
            .call("process_gone", json!({"process_key": gone}))
            .unwrap();
        assert_eq!(answer["gone"], true);
        on_scan(&open);
        assert_eq!(counted(Count::Scanned), scanned);
    }

    #[test]
    fn connections_that_ask_together_share_one_build() {
        let (_dir, open) = connections();
        let (listings, builds) = (Built::<usize>::new(|| 0), AtomicUsize::new(0));
        let (started, building) = std::sync::mpsc::channel();
        let ask = |mut control: Control, started: Option<std::sync::mpsc::Sender<()>>| {
            *listings
                .get(&mut control, 0, LONG, |_| {
                    if let Some(started) = started {
                        started.send(()).unwrap();
                    }
                    Ok(builds.fetch_add(1, Ordering::SeqCst))
                })
                .unwrap()
        };
        let (first, others) = (on_scan(&open), [(); 6].map(|()| on_scan(&open)));
        std::thread::scope(|scope| {
            let ask = &ask;
            vendetta_instance::scoped(scope, move || ask(first, Some(started)));
            building.recv().unwrap();
            for control in others {
                vendetta_instance::scoped(scope, move || assert_eq!(ask(control, None), 0));
            }
        });
        assert_eq!(builds.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_build_that_failed_is_kept_for_no_one() {
        let (_dir, open) = connections();
        let listings = Built::<usize>::new(|| 0);
        let mut control = on_scan(&open);
        let failed = listings.get(&mut control, 0, LONG, |_| anyhow::bail!("no"));
        assert!(failed.is_err());
        let started = Instant::now();
        assert_eq!(*listings.get(&mut control, 0, LONG, |_| Ok(7)).unwrap(), 7);
        assert!(started.elapsed() < WAIT, "waited for a build that ended");
    }

    #[test]
    fn what_one_kind_is_made_of_alone_makes_only_it_stale() {
        vendetta_instance::instance_local! {
            static CHANGED: AtomicU64 = AtomicU64::new(0);
        }
        let (_dir, open) = connections();
        let mut control = on_scan(&open);
        let (history, agents) = (
            Built::<usize>::new(|| CHANGED.load(Ordering::SeqCst)),
            Built::<usize>::new(|| 0),
        );
        for (built, expected) in [(1, (1, 1)), (2, (1, 1)), (3, (3, 1))] {
            if built == 3 {
                CHANGED.fetch_add(1, Ordering::SeqCst);
            }
            let mut get =
                |of: &Built<usize>| *of.get(&mut control, 0, LONG, |_| Ok(built)).unwrap();
            assert_eq!((get(&history), get(&agents)), expected);
        }
    }

    #[test]
    fn a_change_while_it_was_built_makes_it_stale() {
        let (_dir, open) = connections();
        let listings = Built::<usize>::new(|| 0);
        let mut control = on_scan(&open);
        listings
            .get(&mut control, 0, LONG, |_| {
                bump_state_generation();
                Ok(1)
            })
            .unwrap();
        assert_eq!(*listings.get(&mut control, 0, LONG, |_| Ok(2)).unwrap(), 2);
        // Each limit is a listing of its own.
        assert_eq!(*listings.get(&mut control, 5, LONG, |_| Ok(3)).unwrap(), 3);
        assert_eq!(*listings.get(&mut control, 0, LONG, |_| Ok(4)).unwrap(), 2);
    }
}
