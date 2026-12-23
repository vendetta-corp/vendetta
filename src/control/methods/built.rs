//! The worker's own whole listings, built once for every connection that asks
//! while nothing they are made of changed: a change wakes many clients at
//! once, and each asks for the same listing.

use super::{Arc, Control, Result, state_generation};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// What the listings are made of besides the scan: equal, nothing they show
/// changed.
#[derive(Clone)]
pub(super) struct Inputs {
    /// Events published that change a listing.
    published: u64,
    /// Calls that change the worker's state.
    state: u64,
    teams: Arc<vendetta_agents::agents::teams::Teams>,
    mutes: Arc<vendetta_agents::agents::mutes::Mutes>,
    kept: Arc<vendetta_agents::agents::kept::Kept>,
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
            teams: vendetta_agents::agents::teams::current(),
            mutes: vendetta_agents::agents::mutes::current(),
            kept: vendetta_agents::agents::kept::current(),
            master: control.master_project(),
            moved: vendetta_agents::agents::master_start::moved(control.terminals.socket())
                .ok()
                .flatten(),
        }
    }
}

impl PartialEq for Inputs {
    /// Teams, mutes and kept conversations are each replaced whole on a change.
    fn eq(&self, other: &Self) -> bool {
        self.published == other.published
            && self.state == other.state
            && Arc::ptr_eq(&self.teams, &other.teams)
            && Arc::ptr_eq(&self.mutes, &other.mutes)
            && Arc::ptr_eq(&self.kept, &other.kept)
            && self.master == other.master
            && self.moved == other.moved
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
    inputs: Inputs,
    at: Instant,
    listing: Arc<T>,
}

impl<T> Built<T> {
    pub(super) const fn new() -> Self {
        Self {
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
        let lock = || self.state.lock().unwrap_or_else(|p| p.into_inner());
        let deadline = Instant::now() + WAIT;
        let mut state = lock();
        let inputs = loop {
            let inputs = Inputs::now(control);
            if let Some(entry) = state.kept.iter().find(|entry| {
                entry.scan == scan
                    && entry.limit == limit
                    && entry.at.elapsed() < fresh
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
        if Inputs::now(control) == inputs {
            let mut state = lock();
            state
                .kept
                .retain(|entry| entry.limit != limit && entry.inputs == inputs);
            state.kept.truncate(KEPT - 1);
            state.kept.push(Entry {
                scan,
                limit,
                inputs,
                at: Instant::now(),
                listing: listing.clone(),
            });
        }
        Ok(listing)
    }
}

/// A build under way, ended when dropped, whether it succeeded or not.
struct Building<'a, T>(&'a Built<T>, (u64, usize));

impl<T> Drop for Building<'_, T> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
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
    use std::sync::atomic::{AtomicUsize, Ordering};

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
        for what in ["list_agents", "list_history"] {
            list(what);
            let (built, scanned) = (counted(Count::Built(what)), counted(Count::Scanned));
            assert!(built > 0 && scanned > 0);
            list(what);
            assert_eq!(counted(Count::Built(what)), built, "{what} unchanged");
            bump_state_generation();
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
        let (listings, builds) = (Built::<usize>::new(), AtomicUsize::new(0));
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
        let listings = Built::<usize>::new();
        let mut control = on_scan(&open);
        let failed = listings.get(&mut control, 0, LONG, |_| anyhow::bail!("no"));
        assert!(failed.is_err());
        let started = Instant::now();
        assert_eq!(*listings.get(&mut control, 0, LONG, |_| Ok(7)).unwrap(), 7);
        assert!(started.elapsed() < WAIT, "waited for a build that ended");
    }

    #[test]
    fn a_change_while_it_was_built_makes_it_stale() {
        let (_dir, open) = connections();
        let listings = Built::<usize>::new();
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
