//! Stops a SIGTERM has not ended yet: by process key, since when. Listings
//! show it as `stopping_ms`; `kill_agent` takes only a process that has one,
//! so a Force stop never reaches another run. What a stopped agent's
//! conversation leaves running is ended here too.
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use vendetta_harness::wire::Process;
use vendetta_protocol::rpc::agents::EndedBy;

pub use super::discovery::{Ended, Looks};

/// The most pending stops kept; the oldest go first.
const MOST: usize = 256;

struct Pending {
    pid: u32,
    start: String,
    since_ms: i64,
}

vendetta_instance::instance_local! {
    static PENDING: Mutex<Option<HashMap<String, Pending>>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    /// The processes ended here, by key, the newest last; kept past their exit.
    static ENDED: Mutex<VecDeque<(String, EndedBy)>> = Mutex::new(VecDeque::new());
}

/// Process `key` is about to be ended `by` that; none when it was not after all.
pub fn set_ended(key: &str, by: Option<EndedBy>) {
    let mut ended = ENDED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ended.retain(|(other, _)| other != key);
    if let Some(by) = by {
        if ended.len() >= MOST {
            ended.pop_front();
        }
        ended.push_back((key.to_owned(), by));
    }
}

/// Process `key` is about to be ended to be resumed, unless a stop of it was
/// asked for: whether it is.
pub fn restarts(key: &str) -> bool {
    let mut ended = ENDED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, by)) = ended.iter_mut().find(|(other, _)| other == key) {
        if *by == EndedBy::Stopped {
            return false;
        }
        *by = EndedBy::Restarted;
        return true;
    }
    if ended.len() >= MOST {
        ended.pop_front();
    }
    ended.push_back((key.to_owned(), EndedBy::Restarted));
    true
}

/// How process `key` was ended here, or is being ended.
pub fn ended(key: &str) -> Option<EndedBy> {
    ENDED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .find(|(other, _)| other == key)
        .map(|(_, by)| *by)
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// Agent `process` of harness `provider`, by `key`, is about to be stopped.
/// What its conversation runs in its harness's shared server ends with it,
/// unless it [`goes_on`] elsewhere; None for an agent that runs its own. Best
/// effort: a server that does not answer never keeps an agent from being
/// stopped. [`forget`] it if the process is not stopped after all.
pub fn begin(
    key: &str,
    provider: &str,
    process: &Process,
    looks: &(impl Looks + Sync + ?Sized),
) -> Option<Ended> {
    begin_all(&[(key, provider, process)], looks)
        .pop()
        .flatten()
}

/// [`begin`] for every one of `stopped`, together, in the time one takes: work
/// goes on in none of the others stopped with it.
pub fn begin_all(
    stopped: &[(&str, &str, &Process)],
    looks: &(impl Looks + Sync + ?Sized),
) -> Vec<Option<Ended>> {
    // Before looking for others: of two stopped at once, the later sees the earlier.
    for (key, _, process) in stopped {
        record(key, process.pid, &process.start);
    }
    let agents: Vec<_> = stopped
        .iter()
        .map(|(_, id, process)| (*id, *process))
        .collect();
    super::discovery::end_conversations(&agents, looks)
}

/// Whether the work of the conversation that `stopped` shows goes on without
/// it: another of the terminals `showing` it runs, and is not being stopped too.
pub fn goes_on(stopped: &Process, showing: &[Process]) -> bool {
    showing
        .iter()
        .any(|other| other != stopped && other.alive() && !stops(other))
}

/// Whether `process` is being stopped.
fn stops(process: &Process) -> bool {
    PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .flat_map(HashMap::values)
        .any(|entry| entry.pid == process.pid && entry.start == process.start)
}

/// A Stop of process `key` (`pid`, started at `start`) begins. A second Stop
/// keeps the first one's time.
pub(super) fn record(key: &str, pid: u32, start: &str) {
    let mut pending = PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let pending = pending.get_or_insert_with(HashMap::new);
    prune(pending);
    if pending.len() >= MOST
        && let Some(oldest) = pending
            .iter()
            .min_by_key(|(_, entry)| entry.since_ms)
            .map(|(key, _)| key.clone())
    {
        pending.remove(&oldest);
    }
    pending.entry(key.to_owned()).or_insert(Pending {
        pid,
        start: start.to_owned(),
        since_ms: now_ms(),
    });
}

/// Since when a Stop is under way of process `key`, while that process still runs.
pub fn since(key: &str) -> Option<i64> {
    let mut pending = PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let pending = pending.as_mut()?;
    let entry = pending.get(key)?;
    if alive(entry) {
        return Some(entry.since_ms);
    }
    pending.remove(key);
    None
}

/// The process exited: its stop is done.
pub fn forget(key: &str) {
    if let Some(pending) = PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_mut()
    {
        pending.remove(key);
    }
}

fn alive(entry: &Pending) -> bool {
    vendetta_protocol_rt::process::process_start(entry.pid) == entry.start
        && !vendetta_protocol_rt::process::zombie(entry.pid)
}

fn prune(pending: &mut HashMap<String, Pending>) {
    pending.retain(|_, entry| alive(entry));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_holds_for_its_process_alone_while_it_runs() {
        let pid = std::process::id();
        let start = vendetta_protocol_rt::process::process_start(pid);
        record("own-process", pid, &start);
        let first = since("own-process").expect("recorded");
        // Stopped again: the first Stop's time stands.
        record("own-process", pid, &start);
        assert_eq!(since("own-process"), Some(first));
        // Another run with that pid is never the stopped one.
        record("other-run", pid, "1");
        assert_eq!(since("other-run"), None);
        assert_eq!(since("never-stopped"), None);
        forget("own-process");
        assert_eq!(since("own-process"), None);
    }

    #[test]
    fn how_a_process_ended_is_kept_past_its_exit_and_bounded() {
        set_ended("stopped", Some(EndedBy::Stopped));
        set_ended("not after all", Some(EndedBy::Stopped));
        set_ended("not after all", None);
        assert_eq!(ended("stopped"), Some(EndedBy::Stopped));
        assert_eq!(ended("not after all"), None);
        // Force restarted while it stopped: the last one counts.
        set_ended("stopped", Some(EndedBy::Restarted));
        assert_eq!(ended("stopped"), Some(EndedBy::Restarted));
        for number in 0..MOST {
            set_ended(&number.to_string(), Some(EndedBy::Stopped));
        }
        assert_eq!(ended("stopped"), None, "the oldest goes first");
        assert_eq!(ended("0"), Some(EndedBy::Stopped));
    }

    #[test]
    fn a_stop_asked_for_wins_over_a_restart_whichever_comes_first() {
        set_ended("stop first", Some(EndedBy::Stopped));
        assert!(!restarts("stop first"));
        assert_eq!(ended("stop first"), Some(EndedBy::Stopped));
        assert!(restarts("restart first"));
        assert!(restarts("restart first"));
        assert_eq!(ended("restart first"), Some(EndedBy::Restarted));
        // Seen once the process is gone, before it is resumed.
        set_ended("restart first", Some(EndedBy::Stopped));
        assert_eq!(ended("restart first"), Some(EndedBy::Stopped));
    }

    /// A process of its own, ended with the test.
    struct Terminal(std::process::Child, Process);

    impl Terminal {
        fn start() -> Self {
            let child = std::process::Command::new("sleep")
                .arg("600")
                .spawn()
                .unwrap();
            let start = vendetta_protocol_rt::process::process_start(child.id());
            let process = Process {
                pid: child.id(),
                start,
            };
            Self(child, process)
        }
    }

    impl Drop for Terminal {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn work_goes_on_only_where_a_terminal_not_stopped_too_shows_it() {
        let (first, second) = (Terminal::start(), Terminal::start());
        let showing = [first.1.clone(), second.1.clone()];
        assert!(!goes_on(&first.1, &showing[..1]), "itself alone");
        assert!(goes_on(&first.1, &showing));
        // Both stopped at once: whichever is recorded last ends it.
        record("first", first.1.pid, &first.1.start);
        assert!(goes_on(&first.1, &showing));
        assert!(!goes_on(&second.1, &showing));
        record("second", second.1.pid, &second.1.start);
        assert!(!goes_on(&first.1, &showing));
        // One not stopped after all goes on showing it.
        forget("second");
        assert!(goes_on(&first.1, &showing));
        let ended = second.1.clone();
        drop(second);
        assert!(!goes_on(&first.1, &[ended]));
        forget("first");
    }
}
