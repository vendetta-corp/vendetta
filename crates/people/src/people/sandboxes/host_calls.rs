//! Inside a sandbox: plugin commands whose plugin runs on the host, such as
//! `vendetta diff`. The sandbox's worker holds each call and announces it
//! (`host_call`); its host's link takes it (`host_take`), asks the host's
//! plugin with the caller pinned to this sandbox, and answers (`host_reply`).
//! Nothing here runs anything of the host's: the sandbox only waits. Calls
//! are kept in memory only, as one may hold a secret.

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
pub(super) const MAX: usize = 32;

struct Call {
    payload: Value,
    /// The request ID that took it.
    taken: Option<String>,
    reply: SyncSender<Result<Value, String>>,
}

#[derive(Default)]
struct Registry {
    calls: HashMap<u64, Call>,
    /// The last call's number: the first is any, so an answer still on its
    /// way when this worker restarted never fits a call of the next run.
    last: Option<u64>,
    /// The worker stops: no host takes a call any more.
    closed: bool,
}

fn registry() -> &'static Mutex<Registry> {
    vendetta_instance::instance_local! {
        static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    }
    REGISTRY.get_or_init(Mutex::default)
}

/// This run's first call number: random, and small enough for any JSON reader.
fn first() -> Result<u64> {
    let uuid = vendetta_protocol_rt::process::uuid()?;
    let digits: String = uuid.chars().filter(char::is_ascii_hexdigit).collect();
    let digits = digits.get(..12).context("A short UUID")?;
    Ok(u64::from_str_radix(digits, 16)?)
}

/// Holds a call for the host: its number, and where its answer comes.
pub fn begin(payload: Value) -> Result<(u64, Receiver<Result<Value, String>>)> {
    let mut registry = registry().lock().unwrap();
    anyhow::ensure!(!registry.closed, "host_gone: this worker is stopping");
    anyhow::ensure!(
        registry.calls.len() < MAX,
        "host_busy: too many commands wait for the host"
    );
    let call = match registry.last {
        Some(last) => last + 1,
        None => first()?,
    };
    registry.last = Some(call);
    let (reply, answer) = mpsc::sync_channel(1);
    registry.calls.insert(
        call,
        Call {
            payload,
            taken: None,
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
        .filter(|(_, call)| call.taken.is_none())
        .map(|(id, _)| *id)
        .collect();
    calls.sort_unstable();
    calls
}

/// The host's link reads a call. The first `request_id` to ask takes it, and
/// asking again after a cut link reads it again; another is refused, as the
/// call is being served: its announcement and a new link's own look can both
/// find one, as can a second Vendetta's link.
pub fn take(call: u64, request_id: &str) -> Result<Value> {
    let mut registry = registry().lock().unwrap();
    let held = registry
        .calls
        .get_mut(&call)
        .context("host_gone: no such call: it ended")?;
    let taker = held.taken.get_or_insert_with(|| request_id.to_owned());
    anyhow::ensure!(taker == request_id, "host_gone: that call was taken");
    Ok(held.payload.clone())
}

/// The host's link answers a call it took. One that ended first, or was
/// answered already, by the same answer over a link since cut, is let be.
pub fn reply(call: u64, result: Result<Value, String>) {
    if let Some(held) = registry().lock().unwrap().calls.remove(&call) {
        let _ = held.reply.try_send(result);
    }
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
    fn a_call_is_taken_by_one_request_and_answered_once() {
        let (call, answer) = begin(json!({"plugin": "diff"})).unwrap();
        assert!(untaken().contains(&call));
        assert_eq!(take(call, "one").unwrap(), json!({"plugin": "diff"}));
        assert!(!untaken().contains(&call), "taken, it is no longer offered");
        // Its answer lost with a link, the same request reads it again;
        // another one, which would run it a second time, does not.
        assert_eq!(take(call, "one").unwrap(), json!({"plugin": "diff"}));
        let error = take(call, "two").unwrap_err().to_string();
        assert!(error.contains("was taken"), "{error}");
        assert_eq!(take(call, "one").unwrap(), json!({"plugin": "diff"}));
        reply(call, Ok(json!({"id": "c1"})));
        // Answered again over the next link: the first answer stands.
        reply(call, Ok(json!({"id": "c2"})));
        assert_eq!(wait(call, &answer).unwrap(), json!({"id": "c1"}));
        let error = take(call, "one").unwrap_err().to_string();
        assert!(error.contains("it ended"), "{error}");
        let (call, answer) = begin(json!({})).unwrap();
        reply(call, Err("refused".into()));
        assert_eq!(wait(call, &answer).unwrap_err().to_string(), "refused");
    }

    #[test]
    fn an_answer_from_before_a_restart_fits_no_call_after_it() {
        let run = |name: &str| {
            vendetta_instance::Instance::new(name).run(|| {
                let (call, answer) = begin(json!({})).unwrap();
                (call, answer)
            })
        };
        let (before, _) = run("before");
        vendetta_instance::Instance::new("after").run(|| {
            let (call, answer) = begin(json!({"plugin": "diff"})).unwrap();
            assert_ne!(call, before);
            reply(before, Ok(json!("another agent's")));
            assert_eq!(untaken(), [call], "still waiting for its own answer");
            reply(call, Ok(json!("its own")));
            assert_eq!(wait(call, &answer).unwrap(), json!("its own"));
        });
    }
}
