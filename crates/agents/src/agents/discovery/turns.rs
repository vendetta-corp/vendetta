//! When each agent's running turn began, as the worker saw it: one map for
//! every discovery, so a client opening a chat mid-turn, reconnecting, or
//! relaunched reads the same start, never its own first sight of the turn.
use super::Signal;
use std::{collections::HashMap, ops::Not, sync::Mutex};
use vendetta_protocol::State;

/// An agent's pid, process start, and conversation.
pub(super) type Key = (u32, String, String);

/// The most turns kept before exited agents' are dropped.
const LIMIT: usize = 512;

vendetta_instance::instance_local! {
    static TURNS: Mutex<Option<HashMap<Key, (i64, Option<String>)>>> = Mutex::new(None);
}

vendetta_instance::instance_local! {
    /// The turn id and start of each turn a brief idle ended: the same id
    /// running again is that turn resuming, not a new one.
    static ENDED: Mutex<Option<HashMap<Key, (String, i64)>>> = Mutex::new(None);
}

vendetta_instance::instance_local! {
    /// The turn each process last ended on an error, by its harness's id, and when.
    static FAILED: Mutex<std::collections::BTreeMap<(u32, String), (String, i64)>> =
        const { Mutex::new(std::collections::BTreeMap::new()) };
}

/// A record that names what it tells of: its conversation, its time, and the
/// harness's ids.
type Named = (String, i64, Vec<String>);

/// How many of a process's records are kept: a listing may come after more.
const NAMED: usize = 16;

vendetta_instance::instance_local! {
    /// The newest records of each process that name what they tell of.
    static EVENTS: Mutex<std::collections::BTreeMap<(u32, String), std::collections::VecDeque<Named>>> =
        const { Mutex::new(std::collections::BTreeMap::new()) };
}

/// Keeps what `signal`, of conversation `session`, tells of by its harness's ids.
pub(super) fn note_events(pid: u32, start: &str, session: &str, signal: &Signal) {
    if signal.events.is_empty() {
        return;
    }
    let mut events = EVENTS.lock().unwrap();
    let kept = events.entry((pid, start.to_owned())).or_default();
    let named = (session.to_owned(), signal.updated_ms, signal.events.clone());
    if !kept.contains(&named) {
        kept.push_back(named);
        if kept.len() > NAMED {
            kept.pop_front();
        }
    }
    if events.len() > LIMIT {
        events.retain(|(pid, start), _| !crate::agents::history::process_exited(*pid, start));
    }
}

/// The harness's ids of what the record of `process`, a process key, told at
/// `updated_ms` in conversation `session`: how its turn ended, or what it asks.
/// Empty where the process names nothing; `None` where it does, and not this.
pub fn events(process: &str, session: &str, updated_ms: i64) -> Option<Vec<String>> {
    let events = EVENTS.lock().unwrap();
    let Some(kept) = vendetta_protocol::process_identity(process)
        .and_then(|(_, _, pid, start)| events.get(&(pid, start.to_owned())))
    else {
        return Some(Vec::new());
    };
    kept.iter()
        .rfind(|(of, at, _)| of == session && *at == updated_ms)
        .map(|(_, _, ids)| ids.clone())
}

vendetta_instance::instance_local! {
    /// When the newest approval of each process opened.
    static OPENED: Mutex<std::collections::BTreeMap<(u32, String), i64>> =
        const { Mutex::new(std::collections::BTreeMap::new()) };
}

/// Keeps the turn `signal` says ended on an error. A turn may start and fail
/// between two scans: its id is what tells it from the failure before.
pub(super) fn note_failed(pid: u32, start: &str, signal: &Signal) {
    if !matches!(signal.state, State::Idle | State::Input)
        || signal.question_pending
        || !signal.detail.starts_with("Agent error")
    {
        return;
    }
    let Some(turn) = &signal.turn else {
        return;
    };
    let mut failed = FAILED.lock().unwrap();
    let key = (pid, start.to_owned());
    // An older record, read by a slower scan, never takes a newer one's place.
    if failed
        .get(&key)
        .is_some_and(|(_, at)| *at > signal.updated_ms)
    {
        return;
    }
    failed.insert(key, (turn.clone(), signal.updated_ms));
    if failed.len() > LIMIT {
        failed.retain(|(pid, start), _| !crate::agents::history::process_exited(*pid, start));
    }
}

/// The id of the last turn of `process`, a process key, that ended on an
/// error, where its harness names its turns, and when its record said so.
pub fn failed(process: &str) -> Option<(String, i64)> {
    let (_, _, pid, start) = vendetta_protocol::process_identity(process)?;
    let failed = FAILED.lock().unwrap();
    failed.get(&(pid, start.to_owned())).cloned()
}

/// Keeps when the newest approval `signal` waits on opened: beside another
/// one its state stays the same.
pub(super) fn note_approval(pid: u32, start: &str, signal: &Signal) {
    let Some(at) = signal
        .approval_ms
        .filter(|_| signal.state == State::Approval)
    else {
        return;
    };
    let mut opened = OPENED.lock().unwrap();
    // An older record, read by a slower scan, never takes a newer one's place.
    let last = opened.entry((pid, start.to_owned())).or_insert(at);
    *last = at.max(*last);
    if opened.len() > LIMIT {
        opened.retain(|(pid, start), _| !crate::agents::history::process_exited(*pid, start));
    }
}

/// When the newest approval `process`, a process key, was seen waiting on
/// opened, where its harness tells them apart.
pub fn approval_opened(process: &str) -> Option<i64> {
    let (_, _, pid, start) = vendetta_protocol::process_identity(process)?;
    let opened = OPENED.lock().unwrap();
    opened.get(&(pid, start.to_owned())).copied()
}

/// When the turn `signal` runs began, while it runs one: not while it runs
/// only for background work its ended turn left, which says when that ended.
pub(super) fn started(key: Key, signal: &Signal, now: i64) -> Option<i64> {
    let mut turns = TURNS.lock().unwrap();
    let turns = turns.get_or_insert_with(HashMap::new);
    // A new turn id while running is a new turn, with no idle between: its
    // start is its first record's time.
    let mut known = turns
        .get(&key)
        .filter(|(_, id)| renewed(id.as_deref(), signal).not())
        .map(|(at, _)| *at);
    let mut ended = ENDED.lock().unwrap();
    let ended = ended.get_or_insert_with(HashMap::new);
    if known.is_none() && signal.state == State::Running && signal.background.is_none() {
        // A turn running anew settles the ended one: only the same id resumes
        // it; a turn with no id, or another, is a new one and the ended id is
        // never held for a later one.
        if let Some((was, at)) = ended.remove(&key)
            && signal.turn.as_deref() == Some(was.as_str())
        {
            known = Some(at);
        }
    }
    let id = signal
        .turn
        .clone()
        .or_else(|| turns.get(&key).and_then(|(_, id)| id.clone()));
    let (kept, shown) = step(known, signal, now);
    match kept {
        Some(at) => {
            turns.insert(key, (at, id));
        }
        None => {
            // A turn with an id that idles may resume under it; one that ended
            // on background work wakes as a new turn, never as itself.
            let last = turns.remove(&key);
            match last {
                Some((at, Some(id))) if signal.background.is_none() => {
                    ended.insert(key, (id, at));
                }
                _ if signal.background.is_some() => {
                    ended.remove(&key);
                }
                _ => {}
            }
        }
    }
    if ended.len() > LIMIT {
        ended.retain(|(pid, start, _), _| !crate::agents::history::process_exited(*pid, start));
    }
    if turns.len() > LIMIT {
        turns.retain(|(pid, start, _), _| !crate::agents::history::process_exited(*pid, start));
    }
    shown
}

/// A turn's or an event's id a record may carry: a short token, never free text. Records the
/// extensions write themselves are read as they are.
pub(super) fn token(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

/// A running record names another turn than the one kept.
fn renewed(kept: Option<&str>, signal: &Signal) -> bool {
    signal.state == State::Running
        && signal.background.is_none()
        && matches!((kept, signal.turn.as_deref()), (Some(was), Some(now)) if was != now)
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
    fn what_a_record_tells_of_is_known_after_the_ones_that_follow() {
        let process = vendetta_protocol::process_key("boot", "codex", 43, "9");
        let asks = |id: &str, at: i64| Signal {
            events: vec![id.to_owned()],
            ..signal(State::Input, at)
        };
        let named = |id: &str| Some(vec![id.to_owned()]);
        note_events(43, "9", "one", &signal(State::Input, 1));
        assert_eq!(events(&process, "one", 1), Some(vec![]));
        note_events(43, "9", "one", &asks("frm_1", 1));
        note_events(43, "9", "two", &asks("frm_2", 2));
        note_events(43, "9", "two", &signal(State::Running, 3));
        assert_eq!(events(&process, "one", 1), named("frm_1"));
        assert_eq!(events(&process, "two", 2), named("frm_2"));
        assert_eq!(events(&process, "two", 1), None);
        assert_eq!(events(&process, "two", 3), None);
        for at in 0..NAMED as i64 {
            note_events(43, "9", "two", &asks("frm_3", 10 + at));
        }
        assert_eq!(events(&process, "two", 2), None);
        assert_eq!(events(&process, "two", 10), named("frm_3"));
    }

    #[test]
    fn a_failed_turn_is_kept_by_its_id_and_one_that_names_none_is_not() {
        let process = vendetta_protocol::process_key("boot", "codex", 41, "9");
        let ended = |detail: &str, turn: Option<&str>| Signal {
            detail: detail.into(),
            turn: turn.map(str::to_owned),
            ..signal(State::Input, 1)
        };
        note_failed(41, "9", &ended("Turn complete", Some("t0")));
        note_failed(41, "9", &ended("Agent error · needs attention", None));
        assert_eq!(failed(&process), None);
        note_failed(41, "9", &ended("Agent error · needs attention", Some("t1")));
        // The next turn does not take it back: it is the last that failed.
        note_failed(41, "9", &signal(State::Running, 2));
        assert_eq!(
            failed(&process).map(|(turn, _)| turn).as_deref(),
            Some("t1")
        );
        let older = Signal {
            updated_ms: 0,
            ..ended("Agent error · needs attention", Some("t0"))
        };
        note_failed(41, "9", &older);
        assert_eq!(
            failed(&process).map(|(turn, _)| turn).as_deref(),
            Some("t1"),
            "read late"
        );
        let again = vendetta_protocol::process_key("boot", "codex", 41, "10");
        assert_eq!(failed(&again), None, "another process under the same pid");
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

    #[test]
    fn a_new_turn_id_while_running_starts_a_new_turn_with_no_idle_between() {
        let key: Key = (u32::MAX - 8, "start".into(), "turns-test-id".into());
        let turn = |state, updated_ms, id: &str| Signal {
            turn: Some(id.into()),
            ..signal(state, updated_ms)
        };
        assert_eq!(
            started(key.clone(), &turn(State::Running, 1_000, "a"), 1_100),
            Some(1_000)
        );
        // Republished in the same turn: kept.
        assert_eq!(
            started(key.clone(), &turn(State::Running, 1_050, "a"), 1_100),
            Some(1_000)
        );
        // A record with no id (another event) keeps it too.
        assert_eq!(
            started(key.clone(), &signal(State::Running, 1_060), 1_100),
            Some(1_000)
        );
        // Another id: a new turn, from its first record.
        assert_eq!(
            started(key.clone(), &turn(State::Running, 2_000, "b"), 2_100),
            Some(2_000)
        );
        assert_eq!(
            started(key, &turn(State::Approval, 2_500, "b"), 2_600),
            None
        );
    }

    #[test]
    fn a_turn_id_is_a_short_token() {
        for id in ["t1", "msg_01HZ", "step-4", "019a-b.c:d"] {
            assert!(token(id), "{id}");
        }
        assert!(!token(""));
        assert!(!token("two words"));
        assert!(!token(&"a".repeat(65)));
    }

    #[test]
    fn a_turn_idling_briefly_resumes_with_its_start_under_the_same_id() {
        let key: Key = (u32::MAX - 9, "start".into(), "turns-test-idle".into());
        let turn = |state, updated_ms, id: &str| Signal {
            turn: Some(id.into()),
            ..signal(state, updated_ms)
        };
        assert_eq!(
            started(key.clone(), &turn(State::Running, 1_000, "a"), 1_100),
            Some(1_000)
        );
        assert_eq!(
            started(key.clone(), &turn(State::Idle, 1_500, "a"), 1_600),
            None
        );
        // The same turn running again keeps its start.
        assert_eq!(
            started(key.clone(), &turn(State::Running, 1_700, "a"), 1_800),
            Some(1_000)
        );
        // Another id after an idle is a new turn.
        assert_eq!(
            started(key.clone(), &turn(State::Idle, 2_000, "a"), 2_100),
            None
        );
        assert_eq!(
            started(key, &turn(State::Running, 2_200, "b"), 2_300),
            Some(2_200)
        );
    }

    /// One listing of a manager's quiet turn through the worker's turn starts,
    /// as the relay reads it: whether it is still quiet.
    fn listed(key: &Key, conversation: &str, signal: &Signal, now: i64) -> bool {
        let started = started(key.clone(), signal, now);
        let state = match signal.state {
            State::Running => "running",
            State::Input => "input",
            _ => "idle",
        };
        let mut agents = vec![serde_json::json!({"conversation_key": conversation,
            "state": state, "updated_ms": signal.updated_ms, "turn_started_ms": started})];
        crate::agents::relay::observe_quiet(&mut agents, now);
        agents[0]["quiet"] == true
    }

    #[test]
    fn a_quiet_turn_stays_quiet_through_an_idle_when_its_harness_names_the_turn() {
        // Codex's task id, agy's prompt step, omp's prompt, opencode's message.
        for (n, id) in ["turn-1", "step-4", "t1k-1", "msg_01"]
            .into_iter()
            .enumerate()
        {
            let conversation = format!("turns-quiet-{n}");
            let key: Key = (
                u32::MAX - 20 - n as u32,
                "start".into(),
                conversation.clone(),
            );
            let turn = |state, updated_ms, id: &str| Signal {
                turn: Some(id.into()),
                ..signal(state, updated_ms)
            };
            crate::agents::relay::begin_quiet(&conversation, 1_000);
            assert!(listed(
                &key,
                &conversation,
                &turn(State::Running, 1_200, id),
                1_300
            ));
            // The harness reads idle in the middle of the turn, then running again.
            assert!(listed(
                &key,
                &conversation,
                &turn(State::Idle, 1_500, id),
                1_600
            ));
            assert!(listed(
                &key,
                &conversation,
                &turn(State::Running, 1_800, id),
                1_900
            ));
            // Its next prompt is another turn: loud.
            assert!(listed(
                &key,
                &conversation,
                &turn(State::Input, 2_000, id),
                2_100
            ));
            assert!(!listed(
                &key,
                &conversation,
                &turn(State::Running, 2_500, "next"),
                2_600
            ));
        }
    }

    #[test]
    fn a_turn_with_no_id_forgets_the_ended_turns_id() {
        let key: Key = (u32::MAX - 40, "start".into(), "turns-test-forget".into());
        let turn = |state, updated_ms, id: Option<&str>| Signal {
            turn: id.map(Into::into),
            ..signal(state, updated_ms)
        };
        assert_eq!(
            started(key.clone(), &turn(State::Running, 1_000, Some("a")), 1_100),
            Some(1_000)
        );
        assert_eq!(
            started(key.clone(), &turn(State::Idle, 1_200, Some("a")), 1_300),
            None
        );
        // The next turn names none: a new start, and the ended id is dropped...
        assert_eq!(
            started(key.clone(), &turn(State::Running, 2_000, None), 2_100),
            Some(2_000)
        );
        assert_eq!(
            started(key.clone(), &turn(State::Idle, 2_200, None), 2_300),
            None
        );
        // ...so a later record naming it again resumes nothing.
        assert_eq!(
            started(key, &turn(State::Running, 3_000, Some("a")), 3_100),
            Some(3_000)
        );
    }

    #[test]
    fn a_turn_ended_on_background_work_is_never_resumed() {
        let key: Key = (
            u32::MAX - 41,
            "start".into(),
            "turns-test-background".into(),
        );
        let turn = |state, updated_ms| Signal {
            turn: Some("a".into()),
            ..signal(state, updated_ms)
        };
        assert_eq!(
            started(key.clone(), &turn(State::Running, 1_000), 1_100),
            Some(1_000)
        );
        // The turn ends with its work still running: shown running, no turn start.
        let ended = Signal {
            background: Some(vendetta_protocol::agent::BackgroundWork {
                jobs: 1,
                since_ms: 1_200,
            }),
            ..turn(State::Running, 1_200)
        };
        assert_eq!(started(key.clone(), &ended, 1_300), None);
        // The work wakes it under the same id: a new turn, from its own record.
        assert_eq!(
            started(key, &turn(State::Running, 2_000), 2_100),
            Some(2_000)
        );
    }

    #[test]
    fn a_harness_naming_no_turn_gets_a_new_start_after_an_idle() {
        let conversation = "turns-quiet-none";
        let key: Key = (u32::MAX - 30, "start".into(), conversation.into());
        crate::agents::relay::begin_quiet(conversation, 1_000);
        assert!(listed(
            &key,
            conversation,
            &signal(State::Running, 1_200),
            1_300
        ));
        assert!(listed(
            &key,
            conversation,
            &signal(State::Idle, 1_500),
            1_600
        ));
        assert!(!listed(
            &key,
            conversation,
            &signal(State::Running, 1_800),
            1_900
        ));
    }
}
