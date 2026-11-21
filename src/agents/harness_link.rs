//! The harnesses as the worker calls them: each built-in one in this process
//! ([`HarnessLink::Local`]), each a plugin serves over its socket
//! ([`HarnessLink::Remote`]), through the same calls ([`Harness`]).
//!
//! A call may wait on another process, so none is made on the scan thread or
//! inside a watched loop's iteration: those threads call
//! [`forbid_calls_on_this_thread`], and a call there fails a debug or
//! loopback build.
//! Built with `harness-loopback`, the worker serves its built-in harnesses on
//! sockets of its own and calls them as it calls a plugin's, which tests and
//! `tests/server_bench.py --harness-remote` use to measure the socket's cost.

use anyhow::{Result, bail, ensure};
use std::{
    cell::Cell,
    sync::{Arc, LazyLock, Mutex, mpsc},
    time::Duration,
};
use vendetta_harness::served::Served;
use vendetta_harness::{
    Harness,
    rpc::{Exchange, Remote, Request, Through},
};

pub(crate) enum HarnessLink {
    #[cfg_attr(feature = "harness-loopback", allow(dead_code))]
    Local(&'static Served),
    Remote(Arc<Remote>),
    /// A plugin's harness, for a process that is not the worker: each call
    /// goes through the worker's `harness_call`.
    Relayed(Through<Relay>),
}

/// Carries a call through the worker that serves the harness.
pub(crate) struct Relay(String);

impl Exchange for Relay {
    fn exchange(&self, request: &Request) -> Result<serde_json::Value> {
        let worker = vendetta_protocol::Client::connect(
            &vendetta_protocol::socket_path()?,
            "harness-relay",
        )?;
        worker.call(
            "harness_call",
            serde_json::json!({"harness": self.0, "request": request}),
        )
    }
}

impl HarnessLink {
    pub(crate) fn get(&self) -> &dyn Harness {
        // Debug builds and loopback builds (tests, the bench) catch a call
        // placed where none may wait; a release worker never pays the check.
        if cfg!(any(debug_assertions, feature = "harness-loopback")) {
            assert!(
                !FORBIDDEN.get(),
                "A harness call on a thread that must not wait on one"
            );
        }
        match self {
            Self::Local(served) => *served,
            Self::Remote(remote) => remote.as_ref(),
            Self::Relayed(relayed) => relayed,
        }
    }
}

thread_local! {
    static FORBIDDEN: Cell<bool> = const { Cell::new(false) };
}

/// This thread scans or runs a watched loop: no harness call may run on it.
pub(crate) fn forbid_calls_on_this_thread() {
    FORBIDDEN.set(true);
}

type Job = Box<dyn FnOnce() + Send>;

/// The most calls waiting for the `harness-calls` thread; past it, a call is
/// dropped and its caller asks again later.
const QUEUED: usize = 1024;
/// A queued call running this long exits the worker, for its supervisor.
const CALL_LIMIT: Duration = Duration::from_secs(30);

/// Runs `job`, which calls harnesses, on the `harness-calls` thread, for a
/// thread that must not wait on one; it hands its result back itself.
/// `false` when too many calls wait already: the caller asks again later.
pub(crate) fn later(job: impl FnOnce() + Send + 'static) -> bool {
    static QUEUE: Mutex<Option<mpsc::SyncSender<Job>>> = Mutex::new(None);
    let mut queue = QUEUE.lock().unwrap();
    let sender = queue.get_or_insert_with(|| {
        let (sender, jobs) = mpsc::sync_channel::<Job>(QUEUED);
        let _ = std::thread::Builder::new()
            .name("harness-calls".into())
            .spawn(move || {
                for job in jobs {
                    let _watch = vendetta_protocol::Heartbeat::new("harness call", CALL_LIMIT);
                    job();
                }
            });
        sender
    });
    sender.try_send(Box::new(job)).is_ok()
}

/// What `call` gives, run on the `harness-calls` thread, when it answers
/// within `wait`; nothing otherwise. The waiting thread makes no call itself.
pub(crate) fn within<T: Send + 'static>(
    wait: Duration,
    call: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (answer, answered) = mpsc::sync_channel(1);
    if !later(move || {
        let _ = answer.send(call());
    }) {
        return None;
    }
    answered.recv_timeout(wait).ok()
}

/// Each built-in harness, answered in this process.
#[cfg_attr(feature = "harness-loopback", allow(dead_code))]
static BUILT_IN: LazyLock<Vec<Served>> = LazyLock::new(|| {
    super::providers::registry::all()
        .iter()
        .map(|harness| Served::new(harness.plugin))
        .collect()
});

/// How long a launch waits for a harness whose plugin is starting.
const STARTING: Duration = Duration::from_secs(10);

/// Harness `id` for a launch, its resume, or a live change: while its plugin
/// starts, held up to [`STARTING`], then `harness_unavailable`.
pub(crate) fn held(id: &str) -> Result<HarnessLink> {
    held_within(id, STARTING)
}

fn held_within(id: &str, wait: Duration) -> Result<HarnessLink> {
    hold(wait, || link(id), || super::harness_plugins::starting(id))
}

/// `attempt` about harness `id`, asked again while its plugin starts, up to
/// [`STARTING`]: what it declares may not have arrived yet.
pub(crate) fn while_starting<T>(id: &str, attempt: impl FnMut() -> Result<T>) -> Result<T> {
    hold(STARTING, attempt, || super::harness_plugins::starting(id))
}

/// `attempt`'s answer, asked again every 50 ms while it fails and
/// `starting` holds, until `wait` has passed.
fn hold<T>(
    wait: Duration,
    mut attempt: impl FnMut() -> Result<T>,
    starting: impl Fn() -> bool,
) -> Result<T> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        match attempt() {
            Err(_) if starting() && std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            answered => return answered,
        }
    }
}

/// Harness `id` as the worker calls it; `harness_unavailable` while the
/// plugin that serves it is not running.
pub(crate) fn link(id: &str) -> Result<HarnessLink> {
    if let Some(index) = super::providers::registry::all()
        .iter()
        .position(|harness| harness.declaration.id == id)
    {
        #[cfg(feature = "harness-loopback")]
        return Ok(HarnessLink::Remote(loopback::remote(index)?));
        #[cfg(not(feature = "harness-loopback"))]
        return Ok(HarnessLink::Local(&BUILT_IN[index]));
    }
    if !crate::people::capabilities::in_worker() {
        ensure!(
            super::providers::registry::get(id).is_some(),
            "Unknown harness: {id}"
        );
        return Ok(HarnessLink::Relayed(Through(Relay(id.to_owned()))));
    }
    match super::harness_plugins::remote(id) {
        Some(remote) => Ok(HarnessLink::Remote(remote?)),
        None => bail!("Unknown harness: {id}"),
    }
}

#[cfg(feature = "harness-loopback")]
mod loopback {
    use super::*;
    use std::sync::Mutex;

    /// Each built-in harness served on a socket of this process, reached as
    /// a plugin's is.
    static SERVED: Mutex<Vec<Option<Arc<Remote>>>> = Mutex::new(Vec::new());

    pub(super) fn remote(index: usize) -> Result<Arc<Remote>> {
        let mut served = SERVED.lock().unwrap();
        if served.len() <= index {
            served.resize(index + 1, None);
        }
        if let Some(remote) = &served[index] {
            return Ok(remote.clone());
        }
        let harness = super::super::providers::registry::all()[index].plugin;
        let id = harness.declaration().id;
        let directory =
            std::env::temp_dir().join(format!("vendetta-loopback-{}", std::process::id()));
        let path = directory.join(format!("{id}.sock"));
        vendetta_harness::rpc::serve_at(&path, Arc::new(Served::new(harness)), std::process::id())?;
        let pid = std::process::id();
        let remote = Arc::new(Remote::connect(
            &path,
            id,
            pid,
            vendetta_protocol::process::process_start(pid),
        )?);
        served[index] = Some(remote.clone());
        Ok(remote)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_harnesses_answer_in_process_or_over_loopback_as_built() {
        let link = link("omp").unwrap();
        assert_eq!(
            matches!(link, HarnessLink::Remote(_)),
            cfg!(feature = "harness-loopback")
        );
        assert_eq!(link.get().hello().unwrap().id, "omp");
        assert!(link_error("no-such-harness").starts_with("Unknown harness"));
    }

    #[test]
    fn harness_call_gives_each_completing_harness_its_own_command() {
        let call = |id: &str, request: serde_json::Value| {
            let request: vendetta_harness::rpc::Request = serde_json::from_value(request).unwrap();
            vendetta_harness::rpc::answer(link(id).unwrap().get(), request)
        };
        let complete = serde_json::json!({"method": "complete_command",
            "params": {"prompt": "Rewrite this", "effort": "low", "model": null}});
        let command = call("claude", complete.clone()).unwrap();
        assert_eq!(command["argv"][1], "complete");
        assert_eq!(command["stdin"], "Rewrite this");
        let command = call("omp", complete).unwrap();
        assert_eq!(
            (&command["argv"][0], &command["argv"][1]),
            (&"omp".into(), &"-p".into())
        );
        assert!(link_error("no-such-harness").starts_with("Unknown harness"));
    }

    #[test]
    fn a_launch_waits_for_a_starting_plugin_then_gives_up() {
        use std::{cell::Cell, time::Instant};
        // Answers once it has started.
        let tries = Cell::new(0);
        let answer = hold(
            Duration::from_secs(5),
            || {
                tries.set(tries.get() + 1);
                if tries.get() < 3 {
                    bail!("harness_unavailable: X is starting")
                }
                Ok(7)
            },
            || true,
        );
        assert_eq!((answer.unwrap(), tries.get()), (7, 3));
        // Never starts: the error once the wait is over.
        let began = Instant::now();
        let answer: Result<()> = hold(
            Duration::from_millis(200),
            || bail!("harness_unavailable: X is starting"),
            || true,
        );
        assert!(began.elapsed() >= Duration::from_millis(200));
        assert!(format!("{:#}", answer.unwrap_err()).starts_with("harness_unavailable"));
        // Down, not starting: no wait at all.
        let began = Instant::now();
        let answer: Result<()> = hold(
            Duration::from_secs(5),
            || bail!("harness_unavailable: X is not running"),
            || false,
        );
        assert!(answer.is_err() && began.elapsed() < Duration::from_secs(1));
    }

    fn link_error(id: &str) -> String {
        match link(id) {
            Ok(_) => panic!("{id} is linked"),
            Err(error) => format!("{error:#}"),
        }
    }
}
