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

use anyhow::{Result, bail};
use std::{
    cell::Cell,
    sync::{Arc, LazyLock, Mutex, mpsc},
    time::Duration,
};
use vendetta_harness::{Harness, rpc::Remote};
use vendetta_provider::served::Served;

pub(crate) enum HarnessLink {
    #[cfg_attr(feature = "harness-loopback", allow(dead_code))]
    Local(&'static Served),
    Remote(Arc<Remote>),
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
        let link = link("codex").unwrap();
        assert_eq!(
            matches!(link, HarnessLink::Remote(_)),
            cfg!(feature = "harness-loopback")
        );
        assert_eq!(link.get().hello().unwrap().id, "codex");
        assert!(link_error("no-such-harness").starts_with("Unknown harness"));
    }

    fn link_error(id: &str) -> String {
        match link(id) {
            Ok(_) => panic!("{id} is linked"),
            Err(error) => format!("{error:#}"),
        }
    }
}
