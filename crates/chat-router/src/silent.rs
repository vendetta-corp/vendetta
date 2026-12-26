//! Other places, another worker, sandbox or person, that leave the tick's reads unanswered. The
//! router has one thread for every chat, so an agent whose read was slow to fail is not asked
//! again at once, nor any other of its place once two were. Only what a tick reads by itself
//! waits so: what the owner sends or opens is always asked.

use super::Agent;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// How long the first rest is, doubled with each read still unanswered up to `REST_MAX`.
const REST: Duration = Duration::from_secs(30);
const REST_MAX: Duration = Duration::from_secs(120);

/// Until when nothing is asked, and how many reads went unanswered in a row.
struct Rest {
    until: Instant,
    times: u32,
}

/// Whom the tick reads now: an agent's process and its place, none on this worker.
type Asking = Option<(String, String)>;

#[derive(Default)]
struct Place {
    /// Its agents with a read unanswered since it last answered one.
    silent: HashSet<String>,
    rest: Option<Rest>,
}

pub(super) struct Silent {
    /// A read that takes at least this long to fail was not answered.
    pub(super) slow: Duration,
    pub(super) rest: Duration,
    pub(super) asking: Asking,
    agents: HashMap<String, Rest>,
    places: HashMap<String, Place>,
}

impl Default for Silent {
    fn default() -> Self {
        Self {
            slow: Duration::from_secs(5),
            rest: REST,
            asking: None,
            agents: HashMap::new(),
            places: HashMap::new(),
        }
    }
}

/// Where `process_key` runs, unless on this worker.
fn place(process_key: &str) -> Option<String> {
    if let Some((worker, _)) = vendetta_protocol::worker_identity(process_key) {
        Some(format!("worker {worker}"))
    } else if let Some((person, _)) = vendetta_protocol::peer_identity(process_key) {
        Some(format!("person {person}"))
    } else {
        vendetta_protocol::sandbox_identity(process_key)
            .map(|(sandbox, _)| format!("sandbox {sandbox}"))
    }
}

impl Silent {
    /// The tick reads `agent` from now on: whom it read until then.
    pub(super) fn ask(&mut self, agent: &Agent) -> Asking {
        let asking = place(&agent.process_key).map(|place| (agent.process_key.clone(), place));
        std::mem::replace(&mut self.asking, asking)
    }

    /// Whether the agent the tick reads now is left alone for the moment.
    pub(super) fn rests(&self) -> bool {
        let Some((agent, place)) = &self.asking else {
            return false;
        };
        let rests = |rest: Option<&Rest>| rest.is_some_and(|rest| Instant::now() < rest.until);
        rests(self.agents.get(agent))
            || rests(self.places.get(place).and_then(|place| place.rest.as_ref()))
    }

    /// A read of that agent, asked at `since`, was `answered` or failed.
    pub(super) fn read(&mut self, since: Instant, answered: bool) {
        let Some((agent, place)) = &self.asking else {
            return;
        };
        if answered {
            self.agents.remove(agent);
            self.places.remove(place);
            return;
        }
        if since.elapsed() < self.slow {
            return;
        }
        let next = |last: Option<&Rest>| {
            let times = last.map_or(1, |rest| rest.times.saturating_add(1));
            Rest {
                until: Instant::now()
                    + self
                        .rest
                        .saturating_mul(1 << (times - 1).min(8))
                        .min(REST_MAX),
                times,
            }
        };
        let rest = next(self.agents.get(agent));
        let kept = self.places.entry(place.clone()).or_default();
        kept.silent.insert(agent.clone());
        if kept.silent.len() > 1 {
            kept.rest = Some(next(kept.rest.as_ref()));
        }
        // Agents that ended are never asked again.
        self.agents
            .retain(|_, rest| rest.until + 5 * REST_MAX > Instant::now());
        self.agents.insert(agent.clone(), rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(silent: &mut Silent, agent: &str) -> bool {
        silent.asking = Some((agent.into(), "worker mac".into()));
        !silent.rests()
    }

    #[test]
    fn a_silent_agent_rests_ever_longer_and_its_place_once_two_are() {
        let mut silent = Silent {
            slow: Duration::ZERO,
            ..Silent::default()
        };
        let length = |silent: &Silent| {
            let rest = &silent.agents["one"];
            (rest.until - Instant::now()).as_secs() + 1
        };
        for expected in [30, 60, 120, 120] {
            silent.asking = Some(("one".into(), "worker mac".into()));
            silent.read(Instant::now(), false);
            assert_eq!(length(&silent), expected);
        }
        assert!(!asked(&mut silent, "one"));
        assert!(asked(&mut silent, "two"), "one agent speaks for its place");
        silent.read(Instant::now(), false);
        assert!(!asked(&mut silent, "three"));

        // One answer, as of what the owner sent, and the others are asked again.
        silent.read(Instant::now(), true);
        assert!(asked(&mut silent, "four"));
        assert!(!asked(&mut silent, "one"), "it answered nothing itself");
        // A read refused at once was answered.
        silent.slow = Duration::from_secs(5);
        silent.read(Instant::now(), true);
        silent.read(Instant::now(), false);
        assert!(asked(&mut silent, "one"));
    }
}
