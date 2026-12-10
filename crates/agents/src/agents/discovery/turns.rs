//! When each agent's running turn began, as the worker saw it: one map for
//! every discovery, so a client opening a chat mid-turn, reconnecting, or
//! relaunched reads the same start, never its own first sight of the turn.
use super::Signal;
use std::{collections::HashMap, sync::Mutex};
use vendetta_protocol::State;

/// An agent's pid, process start, and conversation.
pub(super) type Key = (u32, String, String);

/// The most turns kept before exited agents' are dropped.
const LIMIT: usize = 512;

vendetta_instance::instance_local! {
    static TURNS: Mutex<Option<HashMap<Key, i64>>> = Mutex::new(None);
}

/// When the turn `signal` runs began, while it runs one: not while it runs
/// only for background work its ended turn left, which says when that ended.
pub(super) fn started(key: Key, signal: &Signal, now: i64) -> Option<i64> {
    let mut turns = TURNS.lock().unwrap();
    let turns = turns.get_or_insert_with(HashMap::new);
    let (kept, shown) = step(turns.get(&key).copied(), signal, now);
    match kept {
        Some(at) => {
            turns.insert(key, at);
        }
        None => {
            turns.remove(&key);
        }
    }
    if turns.len() > LIMIT {
        turns.retain(|(pid, start, _), _| !crate::agents::history::process_exited(*pid, start));
    }
    shown
}

/// The turn start kept after `signal`, and the one shown with it, given the
/// one `known` before. A turn first seen running (a worker restarted
/// mid-turn) began when its record's state last changed; an approval, a
/// question, or a bridge gone quiet pauses it, never restarts it.
pub(super) fn step(known: Option<i64>, signal: &Signal, now: i64) -> (Option<i64>, Option<i64>) {
    match signal.state {
        State::Running if signal.background.is_none() => {
            let at = known.unwrap_or(if signal.updated_ms > 0 {
                signal.updated_ms.min(now)
            } else {
                now
            });
            (Some(at), Some(at))
        }
        State::Approval | State::Unknown => (known, None),
        State::Input if signal.question_pending => (known, None),
        _ => (None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::agent::BackgroundWork;

    fn signal(state: State, updated_ms: i64) -> Signal {
        Signal {
            state,
            updated_ms,
            ..Signal::default()
        }
    }

    #[test]
    fn a_turn_keeps_its_start_until_it_ends() {
        let now = 10_000;
        // First seen mid-turn: its record's time, never the moment it was seen.
        let (kept, shown) = step(None, &signal(State::Running, 4_000), now);
        assert_eq!((kept, shown), (Some(4_000), Some(4_000)));
        // Republished with a later record time (a tool, a background job): kept.
        assert_eq!(
            step(kept, &signal(State::Running, 9_000), now),
            (Some(4_000), Some(4_000))
        );
        // An approval or a question pauses it; running again keeps the start.
        let (paused, shown) = step(kept, &signal(State::Approval, 6_000), now);
        assert_eq!((paused, shown), (Some(4_000), None));
        let asked = Signal {
            question_pending: true,
            ..signal(State::Input, 6_000)
        };
        assert_eq!(step(paused, &asked, now), (Some(4_000), None));
        assert_eq!(
            step(paused, &signal(State::Unknown, 6_000), now),
            (Some(4_000), None)
        );
        assert_eq!(
            step(paused, &signal(State::Running, 7_000), now),
            (Some(4_000), Some(4_000))
        );
        // Ended: the next turn starts afresh.
        assert_eq!(step(kept, &signal(State::Idle, 8_000), now), (None, None));
        assert_eq!(step(kept, &signal(State::Input, 8_000), now), (None, None));
        assert_eq!(
            step(None, &signal(State::Running, 9_500), now),
            (Some(9_500), Some(9_500))
        );
        // A record not yet timed, or from the future: now at the latest.
        assert_eq!(
            step(None, &signal(State::Running, 0), now),
            (Some(now), Some(now))
        );
        assert_eq!(
            step(None, &signal(State::Running, now + 5), now),
            (Some(now), Some(now))
        );
    }

    #[test]
    fn background_work_ends_the_turn() {
        // Running only for background work its ended turn left: no turn start,
        // and the turn its work wakes starts afresh.
        let background = Signal {
            background: Some(BackgroundWork {
                jobs: 1,
                since_ms: 5_000,
            }),
            ..signal(State::Running, 5_000)
        };
        assert_eq!(step(Some(1_000), &background, 6_000), (None, None));
        assert_eq!(
            step(None, &signal(State::Running, 7_000), 8_000),
            (Some(7_000), Some(7_000))
        );
    }

    #[test]
    fn the_shared_map_keeps_a_turn_across_discoveries() {
        let key: Key = (u32::MAX - 7, "start".into(), "turns-test".into());
        assert_eq!(
            started(key.clone(), &signal(State::Running, 2_000), 3_000),
            Some(2_000)
        );
        assert_eq!(
            started(key.clone(), &signal(State::Running, 2_900), 3_000),
            Some(2_000)
        );
        assert_eq!(
            started(key.clone(), &signal(State::Idle, 3_000), 3_100),
            None
        );
        assert_eq!(
            started(key, &signal(State::Running, 3_200), 3_300),
            Some(3_200)
        );
    }
}
