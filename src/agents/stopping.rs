//! Stops a SIGTERM has not ended yet: by process key, when the Stop reached the
//! process. Listings show it as `stopping_ms`; `kill_agent` takes only a
//! process that has one, so a Force stop never reaches another run.
use std::collections::HashMap;
use std::sync::Mutex;

/// The most pending stops kept; the oldest go first.
const MOST: usize = 256;

struct Pending {
    pid: u32,
    start: String,
    since_ms: i64,
}

static PENDING: Mutex<Option<HashMap<String, Pending>>> = Mutex::new(None);

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// A Stop's SIGTERM reached process `key` (`pid`, started at `start`). A
/// second Stop keeps the first one's time.
pub(crate) fn record(key: &str, pid: u32, start: &str) {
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

/// When a Stop reached process `key`, while that process still runs.
pub(crate) fn since(key: &str) -> Option<i64> {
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
pub(crate) fn forget(key: &str) {
    if let Some(pending) = PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_mut()
    {
        pending.remove(key);
    }
}

fn alive(entry: &Pending) -> bool {
    vendetta_protocol::process::process_start(entry.pid) == entry.start
        && !vendetta_protocol::process::zombie(entry.pid)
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
        let start = vendetta_protocol::process::process_start(pid);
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
}
