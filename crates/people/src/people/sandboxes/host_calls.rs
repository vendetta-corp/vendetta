//! Inside a sandbox: plugin commands whose plugin runs on the host, such as
//! `vendetta diff`. The sandbox's worker holds each call and announces it
//! (`host_call`); its host's link takes it (`host_take`), asks the host's
//! plugin with the caller pinned to this sandbox, and answers (`host_reply`).
//! Nothing here runs anything of the host's: the sandbox only waits.

use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Mutex, OnceLock,
        mpsc::{self, Receiver, SyncSender},
    },
    time::Duration,
};

/// How long a command waits for the host: the host's own plugin call's
/// time, with room for the link.
pub const WAIT: Duration = Duration::from_secs(40);
/// Calls waiting at once, at most.
const MAX: usize = 32;

struct Call {
    payload: Value,
    taken: bool,
    reply: SyncSender<Result<Value, String>>,
}

#[derive(Default)]
struct Registry {
    calls: HashMap<u64, Call>,
    next: u64,
    /// The worker stops: no host takes a call any more.
    closed: bool,
}

fn registry() -> &'static Mutex<Registry> {
    vendetta_instance::instance_local! {
        static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    }
    REGISTRY.get_or_init(Mutex::default)
}

/// Holds a call for the host: its number, and where its answer comes.
pub fn begin(payload: Value) -> Result<(u64, Receiver<Result<Value, String>>)> {
    let mut registry = registry().lock().unwrap();
    anyhow::ensure!(!registry.closed, "host_gone: this worker is stopping");
    anyhow::ensure!(
        registry.calls.len() < MAX,
        "host_busy: too many commands wait for the host"
    );
    registry.next += 1;
    let call = registry.next;
    let (reply, answer) = mpsc::sync_channel(1);
    registry.calls.insert(
        call,
        Call {
            payload,
            taken: false,
            reply,
        },
    );
    Ok((call, answer))
}

/// The worker stops: every waiting call fails now, and later ones at once,
/// so no connection holds its stop for a host that will not answer.
pub fn close() {
    let mut registry = registry().lock().unwrap();
    registry.closed = true;
    for (_, call) in registry.calls.drain() {
        let _ = call
            .reply
            .try_send(Err("host_gone: this worker is stopping".to_owned()));
    }
}

/// What publishes an event to the worker's subscribers.
type Publish = Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>;

vendetta_instance::instance_local! {
    /// What announces a call to the host's link: the worker's event hub.
    static ANNOUNCE: OnceLock<Publish> = OnceLock::new();
}

/// How this worker announces the calls it holds; once per process. A
/// worker started again takes calls again.
pub fn install(publish: Publish) {
    let _ = ANNOUNCE.set(publish);
    registry().lock().unwrap().closed = false;
}

/// Holds a call, announces it, and waits `time` for the host's answer: for
/// the worker's own asks, which no connection's hub announces.
pub fn ask(payload: Value, time: Duration) -> Result<Value> {
    let (call, answer) = begin(payload)?;
    if let Some(announce) = ANNOUNCE.get() {
        announce(&vendetta_protocol::Event::HostCall { call });
    }
    wait_for(call, &answer, time)
}

/// The calls the host has not taken: what a host that may have missed their
/// announcement (a new link, or an event queue that overflowed) takes now.
pub fn untaken() -> Vec<u64> {
    let registry = registry().lock().unwrap();
    let mut calls: Vec<u64> = registry
        .calls
        .iter()
        .filter(|(_, call)| !call.taken)
        .map(|(id, _)| *id)
        .collect();
    calls.sort_unstable();
    calls
}

/// The host's link reads a call, once.
pub fn take(call: u64) -> Result<Value> {
    let mut registry = registry().lock().unwrap();
    let held = registry
        .calls
        .get_mut(&call)
        .context("host_gone: no such call, or it was taken")?;
    anyhow::ensure!(!held.taken, "host_gone: that call was taken");
    held.taken = true;
    Ok(held.payload.clone())
}

/// The host's link answers a call it took.
pub fn reply(call: u64, result: Result<Value, String>) -> Result<()> {
    let held = registry()
        .lock()
        .unwrap()
        .calls
        .remove(&call)
        .context("host_gone: no such call: it ended first")?;
    let _ = held.reply.try_send(result);
    Ok(())
}

/// Waits for the host's answer; past `WAIT` the call is dropped.
pub fn wait(call: u64, answer: &Receiver<Result<Value, String>>) -> Result<Value> {
    wait_for(call, answer, WAIT)
}

/// Waits `time` for the host's answer, for a call that waits on the owner
/// there; past it the call is dropped.
pub fn wait_for(
    call: u64,
    answer: &Receiver<Result<Value, String>>,
    time: Duration,
) -> Result<Value> {
    let result = answer.recv_timeout(time);
    registry().lock().unwrap().calls.remove(&call);
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(anyhow::anyhow!(error)),
        Err(_) => Err(anyhow::anyhow!(
            "host_timeout: the host did not answer in time; nothing was resent"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stopping_worker_fails_its_waiting_calls_at_once() {
        // An instance of its own: no other test's calls are closed.
        vendetta_instance::Instance::new("stopping").run(|| {
            let (call, answer) = begin(json!({"plugin": "diff"})).unwrap();
            let started = std::time::Instant::now();
            close();
            let error = wait(call, &answer).unwrap_err().to_string();
            assert!(error.contains("stopping"), "{error}");
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "it waited out its time"
            );
            assert!(
                begin(json!({})).is_err(),
                "a stopping worker holds no new call"
            );
            install(Box::new(|_| {}));
            assert!(begin(json!({})).is_ok(), "started again, it takes calls");
        });
    }

    #[test]
    fn a_call_is_taken_once_and_answered() {
        let (call, answer) = begin(json!({"plugin": "diff"})).unwrap();
        assert!(untaken().contains(&call));
        assert_eq!(take(call).unwrap(), json!({"plugin": "diff"}));
        assert!(!untaken().contains(&call), "taken, it is no longer offered");
        assert!(take(call).is_err(), "taken once");
        reply(call, Ok(json!({"id": "c1"}))).unwrap();
        assert_eq!(wait(call, &answer).unwrap(), json!({"id": "c1"}));
        assert!(reply(call, Ok(json!(1))).is_err(), "answered once");
        let (call, answer) = begin(json!({})).unwrap();
        reply(call, Err("refused".into())).unwrap();
        assert_eq!(wait(call, &answer).unwrap_err().to_string(), "refused");
    }
}
