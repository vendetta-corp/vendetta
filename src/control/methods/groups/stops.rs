//! Stops of group chats' turns: each carried out once it can be, on a thread
//! that sleeps until the agents' listing changes, or for a while when a turn
//! took no notice, and ends with the last one.

use super::{
    Control, Duration, HashMap, Instant, LANES, Mutex, PoisonError, Result, State, Turn, Value,
    group_members, json, relay, text, turn_lane,
};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use vendetta_agents::{agents::handle::Listing, terminals::terminal};
use vendetta_projects::projects::reconcile::Watcher;

/// How long after an interrupt the same work of an agent is not interrupted
/// again: some harnesses take a second one, once they rest, as a wish to quit.
/// And how long one that runs on is left before it is looked at again.
const AGAIN: Duration = Duration::from_secs(10);
/// The longest wait for something no listing may show.
const UNSEEN: Duration = Duration::from_secs(2);

vendetta_instance::instance_local! {
    /// Where the worker hands out its listings as they change.
    static LISTINGS: Mutex<Option<Watcher>> = const { Mutex::new(None) };
}
vendetta_instance::instance_local! {
    /// A thread carries out the stops.
    static WATCHING: Mutex<bool> = const { Mutex::new(false) };
}
vendetta_instance::instance_local! {
    /// By process, the last work interrupted: when its harness started it.
    static INTERRUPTED: Mutex<HashMap<String, (Option<i64>, Instant)>> =
        Mutex::new(HashMap::new());
}

/// The agents' listings from now on, as they change.
pub(super) struct Changes(Option<Receiver<Listing>>);

impl Changes {
    pub fn new() -> Self {
        let listings = LISTINGS.lock().unwrap_or_else(PoisonError::into_inner);
        Self(listings.as_ref().map(|watch| watch()))
    }

    /// Waits for the next, however long, or for `most`. False when there are no
    /// more: the worker ends.
    fn wait(&self, most: Option<Duration>) -> bool {
        self.0.as_ref().is_some_and(|next| match most {
            None => next.recv().is_ok(),
            Some(most) => !matches!(next.recv_timeout(most), Err(RecvTimeoutError::Disconnected)),
        })
    }

    /// Waits for the next, or a moment for what no listing shows. False once
    /// `until` has passed.
    pub fn wait_until(&self, until: Instant) -> bool {
        let left = until.saturating_duration_since(Instant::now());
        let most = left.min(vendetta_protocol::scaled(UNSEEN));
        let told = self.0.as_ref().map(|next| next.recv_timeout(most));
        if matches!(told, None | Some(Err(RecvTimeoutError::Disconnected))) {
            std::thread::sleep(most);
        }
        !left.is_zero()
    }
}

/// The turns whose stop is still to be carried out.
fn stopping() -> Vec<Turn> {
    let groups = group_members::current();
    let turns = groups.turns.iter().filter(|turn| turn.stopping);
    turns.cloned().collect()
}

/// Whether a call submits `turn` now, which looks for a stop once it has.
pub(super) fn submits(turn: &Turn) -> bool {
    turn.state == State::Sending && LANES.instance_value().busy(&turn_lane(&turn.id))
}

/// Turn `id`'s stop is carried out.
fn over(id: &str) {
    let saved = group_members::update(|groups| {
        if let Some(turn) = groups.turn_mut(id) {
            turn.stopping = false;
        }
        Ok(())
    });
    if let Err(error) = saved {
        eprintln!("Group turns: {error:#}");
    }
}

/// Whether the work `process` started at `started_ms` may be interrupted now,
/// and that it is.
fn interrupts(process: &str, started_ms: Option<i64>, now: Instant) -> bool {
    let mut interrupted = INTERRUPTED.lock().unwrap_or_else(PoisonError::into_inner);
    interrupted.retain(|_, (_, at)| now.duration_since(*at) < AGAIN);
    // One that no longer says when it started may be the same.
    if let Some((known, _)) = interrupted.get(process)
        && (*known == started_ms || known.is_none() || started_ms.is_none())
    {
        return false;
    }
    interrupted.insert(process.to_owned(), (started_ms, now));
    true
}

/// How a turn that was to end stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ended {
    Over,
    /// Not yet: a listing that changes says when it can be.
    Waits,
    /// It runs on, whatever it was told, and no listing may change meanwhile.
    Runs,
}

impl Control {
    /// Ends turn `turn` if it can be now. Only while it is the agent's current
    /// one, so never another prompt's.
    fn end_turn(&mut self, turn: &Turn) -> Result<Ended> {
        let Some(agent) = self.running(&turn.conversation, &turn.process)? else {
            return Ok(Ended::Over);
        };
        match relay::standing(text(&agent, "conversation_key"), &turn.id) {
            relay::Standing::Over => Ok(Ended::Over),
            relay::Standing::Runs if agent["state"] == "running" => {
                self.interrupt_turn(&agent)?;
                Ok(Ended::Runs)
            }
            // At a card, or perhaps answering another prompt: it ends by itself,
            // or a later listing tells.
            relay::Standing::Runs | relay::Standing::Shared => Ok(Ended::Waits),
        }
    }

    /// Interrupts the work of a listed agent, unless it was just now.
    fn interrupt_turn(&mut self, agent: &Value) -> Result<()> {
        let process = text(agent, "process_key");
        if !interrupts(process, agent["turn_started_ms"].as_i64(), Instant::now()) {
            return Ok(());
        }
        let sent = self.call("interrupt_agent", json!({"id": agent["id"]}));
        if !sent
            .as_ref()
            .is_ok_and(|sent| sent["interrupt_sent"] == true)
        {
            let mut interrupted = INTERRUPTED.lock().unwrap_or_else(PoisonError::into_inner);
            interrupted.remove(process);
        }
        sent.map(drop)
    }

    /// Tries to stop `turn`, and takes note if it is over.
    fn try_stop(&mut self, turn: &Turn) -> Ended {
        let ended = self.end_turn(turn).unwrap_or_else(|error| {
            eprintln!("Group turns: not stopped yet: {error:#}");
            Ended::Runs
        });
        if ended == Ended::Over {
            over(&turn.id);
        }
        ended
    }

    /// Stops `turn` now if it can be, else as soon: whether it is over.
    pub(super) fn carry_out_stop(&mut self, turn: &Turn) -> bool {
        let over = self.try_stop(turn) == Ended::Over;
        if !over {
            self.watch_stops();
        }
        over
    }

    /// Carries out the stops that could not be at once: of a turn on its way or
    /// just taken, or at an open card.
    pub(super) fn watch_stops(&self) {
        let mut watching = WATCHING.lock().unwrap_or_else(PoisonError::into_inner);
        if *watching || stopping().is_empty() {
            return;
        }
        let mut control = Self::new(self.terminals.clone()).local_only();
        let spawned = vendetta_instance::Builder::new()
            .name("group-stops".into())
            .spawn(move || control.carry_out_stops());
        *watching = spawned.is_ok();
    }

    fn carry_out_stops(&mut self) {
        // From before the first look, so no change is missed.
        let changes = Changes::new();
        loop {
            let turns = {
                let mut watching = WATCHING.lock().unwrap_or_else(PoisonError::into_inner);
                let turns = stopping();
                *watching = !turns.is_empty();
                turns
            };
            if turns.is_empty() {
                return;
            }
            let mut runs = false;
            for turn in &turns {
                // On its way, it is stopped once it is there.
                runs |= submits(turn) || self.try_stop(turn) == Ended::Runs;
            }
            let most = runs.then(|| vendetta_protocol::scaled(AGAIN));
            if !stopping().is_empty() && !changes.wait(most) {
                *WATCHING.lock().unwrap_or_else(PoisonError::into_inner) = false;
                return;
            }
        }
    }
}

/// Lets groups' turns wait on the worker's `listings`, and goes on with the
/// stops the last worker had not carried out.
pub(crate) fn start(socket: std::path::PathBuf, listings: Watcher) -> Result<()> {
    *LISTINGS.lock().unwrap_or_else(PoisonError::into_inner) = Some(listings);
    Control::new(terminal::open(Some(socket))?).watch_stops();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_piece_of_work_is_interrupted_once_in_a_while() {
        vendetta_instance::Instance::new("group-interrupts").run(|| {
            let now = Instant::now();
            assert!(interrupts("p", Some(1), now));
            // The listing lags, or no longer says when it started.
            assert!(!interrupts("p", Some(1), now + Duration::from_secs(2)));
            assert!(!interrupts("p", None, now + Duration::from_secs(2)));
            // Another agent's, and what it began since.
            assert!(interrupts("q", None, now + Duration::from_secs(2)));
            assert!(interrupts("p", Some(9), now + Duration::from_secs(3)));
            // It took no notice.
            assert!(interrupts("p", Some(9), now + Duration::from_secs(13)));
        });
    }
}
