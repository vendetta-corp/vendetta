//! The `list_order` event: the list recomputed once what it reads changed
//! and the changes paused, published only when it differs from the last.

use super::Hub;
use crate::control::load::{Count, count};
use crate::control::methods::{ListPart, ListReading};
use serde_json::Value;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use vendetta_protocol::Event;
use vendetta_protocol::rpc::teams::ListOrder;

/// How long after a failed read the list is read again.
const RETRY: Duration = Duration::from_secs(2);
/// How long the changes pause before the list is recomputed: a burst of
/// events, such as sandboxes made again and their agents resumed, is read
/// once it settles.
const QUIET: Duration = Duration::from_millis(200);
/// How long a burst that does not settle waits at most.
const MOST: Duration = Duration::from_secs(2);

/// Which listings changed: this worker's own, and the fleet's, which another
/// worker's events say and only a read through the coordinator reads again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Changed {
    own_agents: bool,
    own_history: bool,
    fleet_agents: bool,
    fleet_history: bool,
    other: bool,
}

impl Changed {
    fn any(&self) -> bool {
        self.own_agents || self.own_history || self.fleet_agents || self.fleet_history || self.other
    }

    fn all() -> Self {
        Self {
            own_agents: true,
            own_history: true,
            fleet_agents: true,
            fleet_history: true,
            other: true,
        }
    }
}

/// The list last published, which of its readings changed since, and when.
pub(super) struct ListState {
    last: Option<ListOrder>,
    changed: Changed,
    /// The first change heard since the list was last read, and the latest.
    first: Option<Instant>,
    latest: Option<Instant>,
}

impl Default for ListState {
    /// Nothing read yet: everything to read, at once.
    fn default() -> Self {
        Self {
            last: None,
            changed: Changed::all(),
            first: None,
            latest: None,
        }
    }
}

impl ListState {
    /// Notes what `event` says changed: of another worker's, from the
    /// coordinator, with `fleet`.
    pub(super) fn heard(&mut self, event: &Event, fleet: bool) {
        let changed = &mut self.changed;
        match (event, fleet) {
            (Event::Agents, false) => changed.own_agents = true,
            (Event::Agents, true) => changed.fleet_agents = true,
            (Event::History, false) => changed.own_history = true,
            (Event::History, true) => changed.fleet_history = true,
            (Event::Teams | Event::Order | Event::Pins | Event::ProjectFiles, _) => {
                changed.other = true
            }
            _ => return,
        }
        let now = Instant::now();
        self.first.get_or_insert(now);
        self.latest = Some(now);
        stir();
    }

    /// When [`Self::take`] gives what changed, if nothing more does; none with nothing changed.
    fn due(&self) -> Option<Instant> {
        self.changed.any().then(|| {
            let settled = self.latest.map(|at| at + QUIET + self.gathered());
            let overdue = self.first.map(|at| at + MOST);
            settled
                .into_iter()
                .chain(overdue)
                .min()
                .unwrap_or_else(Instant::now)
        })
    }

    /// Another worker's agents come gathered, so their changes pause for as much longer.
    fn gathered(&self) -> Duration {
        match self.changed.fleet_agents {
            true => vendetta_base::link::agents::gather(),
            false => Duration::ZERO,
        }
    }

    /// What changed, once the changes paused for [`QUIET`] and [`Self::gathered`],
    /// or began [`MOST`] ago, or `None`; clears it.
    fn take(&mut self, now: Instant) -> Option<Changed> {
        if !self.changed.any() {
            return None;
        }
        let settled =
            (self.latest).is_none_or(|at| now.duration_since(at) >= QUIET + self.gathered());
        let overdue = self.first.is_some_and(|at| now.duration_since(at) >= MOST);
        if !(settled || overdue) {
            return None;
        }
        (self.first, self.latest) = (None, None);
        Some(std::mem::take(&mut self.changed))
    }

    /// Marks again what failed to read: read on the next turn.
    fn again(&mut self, failed: Changed) {
        let changed = &mut self.changed;
        changed.own_agents |= failed.own_agents;
        changed.own_history |= failed.own_history;
        changed.fleet_agents |= failed.fleet_agents;
        changed.fleet_history |= failed.fleet_history;
    }

    /// Clamps any burst timestamps recorded during a recompute so `QUIET` and
    /// `MOST` are measured from the end of that recompute.
    fn settled_from(&mut self, now: Instant) {
        if let Some(first) = self.first.as_mut()
            && *first < now
        {
            *first = now;
        }
        if let Some(latest) = self.latest.as_mut()
            && *latest < now
        {
            *latest = now;
        }
    }
}

vendetta_instance::instance_local! {
    /// Rung when the list may have to be recomputed.
    static STIRRED: vendetta_protocol_rt::Chime = vendetta_protocol_rt::Chime::new();
}

/// Has [`list_loop`] look at what changed, and whether anyone listens.
pub(super) fn stir() {
    STIRRED.ring();
}

impl Hub {
    /// Keeps `list`, telling subscribers when it differs from the last.
    pub(super) fn list_order(&mut self, list: ListOrder) {
        if self.list.last.as_ref() != Some(&list) {
            self.list.last = Some(list);
            self.publish(&Event::ListOrder);
        }
    }
}

/// The listings the list order reads, each as last read: this worker's own
/// and the fleet's apart, so a change to one reads only it again.
#[derive(Default)]
struct Listings {
    own_agents: Vec<Value>,
    fleet_agents: Vec<Value>,
    own_history: Vec<Value>,
    fleet_history: Vec<Value>,
}

impl Listings {
    /// The listings as `list_agents` and `list_history` merge them: the
    /// fleet's after this worker's, history newest first.
    fn merged(&self) -> (Vec<Value>, Vec<Value>) {
        let agents = [&self.own_agents[..], &self.fleet_agents[..]].concat();
        let mut history = [&self.own_history[..], &self.fleet_history[..]].concat();
        history.sort_by_key(|entry| {
            std::cmp::Reverse(entry["updated_ms"].as_i64().unwrap_or_default())
        });
        (agents, history)
    }
}

/// Recomputes the list after a change it reads, once the changes pause,
/// while anyone listens: the listings that changed read again, the rest as
/// last read. Another worker's Agents events never read the fleet's history.
pub(super) fn list_loop(tmux_socket: &std::path::Path, hub: &Mutex<Hub>, stop: &AtomicBool) {
    let heartbeat = vendetta_protocol_rt::Heartbeat::new("List order", Duration::from_secs(120));
    let mut control = None;
    let mut listings = Listings::default();
    // After a failed read, when to read again.
    let mut retry: Option<Instant> = None;
    let log_every = crate::control::load::every();
    while !stop.load(Ordering::Acquire) {
        heartbeat.beat();
        // This loop always runs: it logs the worker's load counts too.
        crate::control::load::log_when_due(log_every);
        let due = {
            let mut hub = hub.lock().unwrap();
            if hub.active() {
                hub.list.due()
            } else {
                hub.list = ListState::default();
                None
            }
        };
        let now = Instant::now();
        let wait = due.map(|at| at.max(retry.unwrap_or(at)).saturating_duration_since(now));
        if wait != Some(Duration::ZERO) {
            let most = vendetta_protocol_rt::QUIET.min(log_every);
            STIRRED.wait(wait.map_or(most, |wait| wait.min(most)));
            continue;
        }
        retry = None;
        let changed = {
            let mut hub = hub.lock().unwrap();
            if !hub.active() {
                hub.list = ListState::default();
                continue;
            }
            hub.list.take(Instant::now())
        };
        let Some(changed) = changed else {
            continue;
        };
        if control.is_none() {
            let scans = hub.lock().unwrap().scans.clone();
            control = vendetta_agents::terminals::terminal::open(Some(tmux_socket.to_path_buf()))
                .ok()
                .map(|host| crate::control::methods::Control::new(host).sharing_scans(scans));
        }
        let Some(control) = control.as_mut() else {
            continue;
        };
        let failed = control.one_moment(|control| {
            let mut read = |wanted: bool,
                            reading: ListReading,
                            part: ListPart,
                            name: &'static str,
                            into: &mut Vec<Value>| {
                if !wanted {
                    return false;
                }
                count(Count::ListOrderRead(name));
                match control.list_part(reading, part) {
                    Ok(listing) => {
                        *into = listing;
                        false
                    }
                    Err(error) => {
                        eprintln!("List order: {name}: {error:#}");
                        true
                    }
                }
            };
            Changed {
                own_agents: read(
                    changed.own_agents,
                    ListReading::Agents,
                    ListPart::Own,
                    "own agents",
                    &mut listings.own_agents,
                ),
                fleet_agents: read(
                    changed.fleet_agents,
                    ListReading::Agents,
                    ListPart::Fleet,
                    "fleet agents",
                    &mut listings.fleet_agents,
                ),
                own_history: read(
                    changed.own_history,
                    ListReading::History,
                    ListPart::Own,
                    "own history",
                    &mut listings.own_history,
                ),
                fleet_history: read(
                    changed.fleet_history,
                    ListReading::History,
                    ListPart::Fleet,
                    "fleet history",
                    &mut listings.fleet_history,
                ),
                other: false,
            }
        });
        if failed.any() {
            // Read again a while later.
            let mut hub = hub.lock().unwrap();
            hub.list.again(failed);
            hub.list.settled_from(Instant::now());
            retry = Some(Instant::now() + RETRY);
            continue;
        }
        count(Count::ListOrder);
        let (agents, history) = listings.merged();
        let list = crate::control::methods::list_order_of(&agents, &history);
        let mut hub = hub.lock().unwrap();
        hub.list_order(list);
        hub.list.settled_from(Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(state: &mut ListState, now: Instant) {
        state.take(now).unwrap();
    }

    #[test]
    fn a_burst_is_read_once_it_pauses_or_has_waited_long_enough() {
        let mut state = ListState::default();
        let start = Instant::now();
        // Nothing read yet: read at once.
        read_all(&mut state, start);
        state.heard(&Event::History, false);
        // Mid-burst: not yet.
        assert_eq!(state.take(Instant::now()), None);
        assert_eq!(state.due(), state.latest.map(|at| at + QUIET));
        // Once the events pause.
        let quiet = Instant::now() + QUIET;
        let changed = state.take(quiet).unwrap();
        assert!(changed.own_history && !changed.fleet_history && !changed.own_agents);
        assert_eq!(state.take(quiet + MOST), None, "nothing more changed");
        assert_eq!(state.due(), None);
        // A burst that never pauses is read once it is MOST old.
        state.heard(&Event::Agents, true);
        let first = state.first.unwrap();
        state.latest = Some(first + MOST);
        assert_eq!(state.due(), Some(first + MOST));
        assert_eq!(state.take(first + MOST - Duration::from_millis(1)), None);
        assert!(state.take(first + MOST).unwrap().fleet_agents);
    }

    #[test]
    fn another_workers_agents_events_never_read_its_history() {
        let mut state = ListState::default();
        read_all(&mut state, Instant::now());
        for _ in 0..50 {
            state.heard(&Event::Agents, true);
            state.heard(&Event::Agents, false);
        }
        let changed = state.take(Instant::now() + MOST).unwrap();
        assert_eq!(
            changed,
            Changed {
                own_agents: true,
                fleet_agents: true,
                ..Changed::default()
            }
        );
        state.heard(&Event::History, true);
        let changed = state.take(Instant::now() + MOST).unwrap();
        assert!(changed.fleet_history && !changed.own_history);
    }

    #[test]
    fn the_merged_history_is_newest_first_across_workers() {
        let listings = Listings {
            own_history: vec![
                serde_json::json!({"updated_ms": 1}),
                serde_json::json!({"updated_ms": 5}),
            ],
            fleet_history: vec![serde_json::json!({"updated_ms": 3})],
            ..Listings::default()
        };
        let (_, history) = listings.merged();
        let order: Vec<i64> = history
            .iter()
            .map(|entry| entry["updated_ms"].as_i64().unwrap())
            .collect();
        assert_eq!(order, [5, 3, 1]);
    }

    #[test]
    fn another_workers_agents_are_a_burst_as_far_apart_as_they_are_gathered() {
        let mut state = ListState::default();
        read_all(&mut state, Instant::now());
        state.heard(&Event::Agents, true);
        let first = state.latest.unwrap();
        // The next that worker tells comes this much later.
        let next = first + vendetta_base::link::agents::gather();
        assert_eq!(state.take(next + QUIET / 2), None);
        assert!(state.take(next + QUIET).unwrap().fleet_agents);
    }
}
