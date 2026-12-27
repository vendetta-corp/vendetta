//! Inside a sandbox: plugin commands whose plugin runs on the host, such as
//! `vendetta diff`. The sandbox's worker holds each call and announces it
//! (`host_call`); its host's link takes it (`host_take`), asks the host's
//! plugin with the caller pinned to this sandbox, and answers (`host_reply`).
//! Nothing here runs anything of the host's: the sandbox only waits.

use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::{plugins::HOST_COMMAND_TIME, ui::HostCallList};

/// Calls waiting at once, at most.
const MAX: usize = 32;
/// Answered calls a host may still ask of: more than it takes at once.
const ANSWERED: usize = 64;
/// How often a waiting call looks whether its caller went.
const POLL: Duration = Duration::from_millis(200);

struct Call {
    payload: Value,
    taken: bool,
    reply: SyncSender<Result<Value, String>>,
}

#[derive(Default)]
struct Registry {
    calls: HashMap<u64, Call>,
    /// The numbers of the last [`ANSWERED`] calls answered, oldest first.
    answered: VecDeque<u64>,
    /// The worker stops: no host takes a call any more.
    closed: bool,
}

/// A new call's number: random, never counted, as the host may still hold the
/// calls of this worker's last start, whose numbers mean nothing here. 53 bits,
/// which every JSON reader takes whole.
fn number() -> Result<u64> {
    Ok(u64::from_le_bytes(vendetta_secrets::sealed::random()?) >> 11)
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
    let call = number()?;
    anyhow::ensure!(!registry.calls.contains_key(&call), "host_busy: try again");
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

/// The calls held now, for a host that may have missed an event (a new link, or
/// an event queue that overflowed): it takes the ones it has not, and ends its
/// work for any that is not here. With them the last ones answered, for a host whose
/// link ended before it heard that its answer came.
pub fn held() -> HostCallList {
    let registry = registry().lock().unwrap();
    let mut held = HostCallList {
        answered: registry.answered.iter().copied().collect(),
        ..HostCallList::default()
    };
    for (id, call) in &registry.calls {
        if call.taken {
            held.taken.push(*id);
        } else {
            held.calls.push(*id);
        }
    }
    held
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

/// The host's link answers a call it took: refused when nobody waits for it.
pub fn reply(call: u64, result: Result<Value, String>) -> Result<()> {
    let gone = "host_gone: no such call: it ended first";
    // Sent under the lock: a wait that ends finds the answer, or its call still here.
    let mut registry = registry().lock().unwrap();
    let held = registry.calls.remove(&call).context(gone)?;
    held.reply.try_send(result).ok().context(gone)?;
    if registry.answered.len() == ANSWERED {
        registry.answered.pop_front();
    }
    registry.answered.push_back(call);
    Ok(())
}

/// Waits for the host's answer to a plugin command; past its time the call is dropped.
pub fn wait(call: u64, answer: &Receiver<Result<Value, String>>) -> Result<Value> {
    wait_for(call, answer, HOST_COMMAND_TIME)
}

/// Waits `time` for the host's answer, for a call that waits on the owner
/// there; past it the call is dropped.
pub fn wait_for(
    call: u64,
    answer: &Receiver<Result<Value, String>>,
    time: Duration,
) -> Result<Value> {
    let result = answer.recv_timeout(time).or_else(|_| {
        registry().lock().unwrap().calls.remove(&call);
        // Answered as its time ended.
        answer.try_recv()
    });
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(anyhow::anyhow!(error)),
        Err(_) => Err(anyhow::anyhow!(
            "host_timeout: the host did not answer in time; nothing was resent"
        )),
    }
}

/// As [`wait_for`], but once `gone` is set the call is dropped and `ended` tells the
/// host, which may be waiting on the owner for it. A stopping worker's calls are not
/// ended so: the host finds them gone once it hears the next worker ([`held`]).
pub fn wait_while(
    call: u64,
    answer: &Receiver<Result<Value, String>>,
    time: Duration,
    gone: &AtomicBool,
    ended: impl FnOnce(),
) -> Result<Value> {
    let until = Instant::now() + time;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match answer.recv_timeout(left.min(POLL)) {
            Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
            Ok(result) => return result.map_err(|error| anyhow::anyhow!(error)),
            Err(_) => return wait_for(call, answer, Duration::ZERO),
        }
        if gone.load(Ordering::Acquire) {
            let dropped = {
                let mut registry = registry().lock().unwrap();
                registry.calls.remove(&call).is_some() && !registry.closed
            };
            if dropped {
                ended();
            }
            anyhow::bail!("host_gone: the caller went");
        }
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
    fn a_call_whose_caller_went_ends_on_the_host_too_but_a_stopping_workers_does_not() {
        vendetta_instance::Instance::new("caller-went").run(|| {
            let long = Duration::from_secs(60);
            let told = AtomicBool::new(false);
            let tell = || told.store(true, Ordering::Release);
            let (call, answer) = begin(json!({"secret": "secret_ask"})).unwrap();
            take(call).unwrap();
            let error = wait_while(call, &answer, long, &AtomicBool::new(true), tell);
            assert!(error.unwrap_err().to_string().contains("the caller went"));
            assert!(told.swap(false, Ordering::AcqRel));
            assert!(reply(call, Ok(json!(1))).is_err(), "nobody hears an answer");
            // Answered while its caller is there.
            let (call, answer) = begin(json!({})).unwrap();
            reply(call, Ok(json!(1))).unwrap();
            let there = AtomicBool::new(false);
            assert_eq!(
                wait_while(call, &answer, long, &there, tell).unwrap(),
                json!(1)
            );
            // Its worker stops, which ends its caller's connection as well.
            let (call, answer) = begin(json!({})).unwrap();
            close();
            assert!(wait_while(call, &answer, long, &AtomicBool::new(true), tell).is_err());
            assert!(!told.load(Ordering::Acquire), "the host goes on");
        });
    }

    /// Each start of a worker is a process of its own, as an instance is here.
    #[test]
    fn a_call_of_the_workers_last_start_is_unknown_to_this_one() {
        let last = vendetta_instance::Instance::new("last-start");
        let old: Vec<u64> = last.run(|| (0..4).map(|_| begin(json!({})).unwrap().0).collect());
        vendetta_instance::Instance::new("this-start").run(|| {
            let new: Vec<_> = (0..4).map(|_| begin(json!({})).unwrap()).collect();
            for call in old {
                assert!(take(call).is_err());
                assert!(reply(call, Ok(json!("old"))).is_err());
            }
            assert_eq!(held().calls.len(), new.len(), "the new ones wait on");
            for (call, answer) in &new {
                assert!(answer.try_recv().is_err());
                reply(*call, Ok(json!(call))).unwrap();
                assert_eq!(wait(*call, answer).unwrap(), json!(call));
            }
        });
    }

    #[test]
    fn an_answer_nobody_waits_for_is_refused() {
        let (call, answer) = begin(json!({})).unwrap();
        drop(answer);
        assert!(reply(call, Ok(json!(1))).is_err());
        assert!(!held().answered.contains(&call), "nobody has it");
        // One that came as the wait ended is heard.
        let (call, answer) = begin(json!({})).unwrap();
        reply(call, Ok(json!(1))).unwrap();
        assert_eq!(wait_for(call, &answer, Duration::ZERO).unwrap(), json!(1));
    }

    #[test]
    fn a_call_is_taken_once_and_answered() {
        let (call, answer) = begin(json!({"plugin": "diff"})).unwrap();
        assert!(held().calls.contains(&call));
        assert_eq!(take(call).unwrap(), json!({"plugin": "diff"}));
        let now = held();
        assert!(!now.calls.contains(&call), "taken, it is no longer offered");
        assert!(now.taken.contains(&call), "but still held");
        assert!(take(call).is_err(), "taken once");
        reply(call, Ok(json!({"id": "c1"}))).unwrap();
        assert_eq!(wait(call, &answer).unwrap(), json!({"id": "c1"}));
        assert!(reply(call, Ok(json!(1))).is_err(), "answered once");
        let now = held();
        assert!(!now.taken.contains(&call));
        assert!(
            now.answered.contains(&call),
            "a host may ask whether it was"
        );
        let (call, answer) = begin(json!({})).unwrap();
        reply(call, Err("refused".into())).unwrap();
        assert_eq!(wait(call, &answer).unwrap_err().to_string(), "refused");
    }
}
