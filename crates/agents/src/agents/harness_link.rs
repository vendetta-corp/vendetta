//! The harnesses as the worker calls them: each a plugin serves over its
//! socket ([`HarnessLink::Remote`]), through the same calls ([`Harness`]).
//! The tests' fixture harnesses are served on loopback sockets of the test
//! process and called the same way.
//!
//! A call may wait on another process, so none is made on the scan thread or
//! inside a watched loop's iteration: those threads call
//! [`forbid_calls_on_this_thread`], and a call there fails a debug build.

use anyhow::{Context, Result, bail, ensure};
use std::{
    cell::Cell,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};
use vendetta_harness::{
    Harness,
    rpc::{Exchange, Remote, Request, Through},
};

pub enum HarnessLink {
    Remote(Arc<Remote>),
    /// A plugin's harness, for a process that is not the worker: each call
    /// goes through the worker's `harness_call`.
    Relayed(Through<Relay>),
}

/// What a relayed call waits past its own deadline: the worker holding it
/// while the harness's plugin starts ([`STARTING`]), and the way there and back.
const RELAY_SLACK: Duration = STARTING.saturating_add(Duration::from_secs(5));

/// Carries a call through the worker that serves the harness.
pub struct Relay(pub String);

impl Exchange for Relay {
    fn exchange(&self, request: &Request) -> Result<serde_json::Value> {
        let worker = vendetta_protocol_rt::Client::connect(
            &vendetta_protocol_rt::socket_path()?,
            "harness-relay",
        )?;
        // The worker answers by the call's own deadline, or says it could not.
        worker.call_timeout(
            "harness_call",
            serde_json::json!({"harness": self.0, "request": request}),
            request.limits().deadline + RELAY_SLACK,
        )
    }
}

impl HarnessLink {
    pub fn get(&self) -> &dyn Harness {
        // Debug builds catch a call placed where none may wait; a release
        // worker never pays the check.
        if cfg!(debug_assertions) {
            assert!(
                !FORBIDDEN.get(),
                "A harness call on a thread that must not wait on one"
            );
        }
        match self {
            Self::Remote(remote) => remote.as_ref(),
            Self::Relayed(relayed) => relayed,
        }
    }
}

thread_local! {
    static FORBIDDEN: Cell<bool> = const { Cell::new(false) };
}

/// This thread scans or runs a watched loop: no harness call may run on it.
pub fn forbid_calls_on_this_thread() {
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
pub fn later(job: impl FnOnce() + Send + 'static) -> bool {
    static QUEUE: Mutex<Option<mpsc::SyncSender<Job>>> = Mutex::new(None);
    let mut queue = QUEUE.lock().unwrap();
    let sender = queue.get_or_insert_with(|| {
        let (sender, jobs) = mpsc::sync_channel::<Job>(QUEUED);
        let _ = vendetta_instance::Builder::new()
            .name("harness-calls".into())
            .spawn(move || {
                for job in jobs {
                    let _watch = vendetta_protocol_rt::Heartbeat::new("harness call", CALL_LIMIT);
                    job();
                }
            });
        sender
    });
    sender.try_send(Box::new(job)).is_ok()
}

/// Runs `job`, which calls one harness and may wait on what is not the
/// harness's own, such as a server of the owner's, on a thread `name` of its
/// own, so that no other call waits behind it. `false` when none started.
pub fn aside(name: &str, job: impl FnOnce() + Send + 'static) -> bool {
    vendetta_instance::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _watch = vendetta_protocol_rt::Heartbeat::new("harness call", CALL_LIMIT);
            job();
        })
        .is_ok()
}

/// What `call` gives, run on the `harness-calls` thread, when it answers
/// within `wait`; nothing otherwise. The waiting thread makes no call itself.
pub fn within<T: Send + 'static>(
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

/// How long a launch waits for a harness whose plugin is starting.
const STARTING: Duration = Duration::from_secs(10);

/// Harness `id` for a launch, its resume, or a live change: while its plugin
/// starts, held up to [`STARTING`], then `harness_unavailable`.
pub fn held(id: &str) -> Result<HarnessLink> {
    held_within(id, STARTING)
}

fn held_within(id: &str, wait: Duration) -> Result<HarnessLink> {
    hold(wait, || link(id), || super::harness_plugins::starting(id))
}

/// `attempt` about harness `id`, asked again while its plugin starts, up to
/// [`STARTING`]: what it declares may not have arrived yet. In the worker,
/// as its registry says. Elsewhere, as `vendetta schedule` just after the
/// worker started, while the enabled plugin has kept no declaration: the
/// kept declarations are read again before each try.
pub fn while_starting<T>(id: &str, mut attempt: impl FnMut() -> Result<T>) -> Result<T> {
    if vendetta_base::in_worker() {
        return hold(STARTING, attempt, || super::harness_plugins::starting(id));
    }
    let Ok(config) = vendetta_base::config::load_current() else {
        return attempt();
    };
    hold_until_kept(
        &vendetta_protocol_rt::state_directory().join("harnesses"),
        &vendetta_plugins::harness_plugin_names(&config.plugins),
        id,
        || crate::agents::harness_plugins::identify_kept_harnesses(&config),
        attempt,
    )
}

/// `attempt`, after `reread` each time, asked again while harness `id`'s
/// plugin among `plugins` has kept no declaration in `directory`, up to
/// [`STARTING`].
fn hold_until_kept<T>(
    directory: &std::path::Path,
    plugins: &[String],
    id: &str,
    mut reread: impl FnMut(),
    mut attempt: impl FnMut() -> Result<T>,
) -> Result<T> {
    hold(
        STARTING,
        || {
            reread();
            attempt()
        },
        || super::harness_plugins::kept_pending(directory, plugins, id),
    )
}

/// The first launchable harness, the default when none is configured. Just
/// after the worker starts, no harness plugin may have declared one yet: held
/// up to [`STARTING`] while one is starting (elsewhere, while an enabled
/// plugin has kept no declaration), then `harness_unavailable`.
pub(crate) fn first_launchable() -> Result<vendetta_protocol::ProviderId> {
    let first = || {
        vendetta_base::harnesses::launchable()
            .next()
            .map(|harness| harness.id().clone())
            .context("harness_unavailable: no harness plugin has declared a harness")
    };
    if vendetta_base::in_worker() {
        return hold(STARTING, first, super::harness_plugins::any_starting);
    }
    let Ok(config) = vendetta_base::config::load_current() else {
        return first();
    };
    let directory = vendetta_protocol_rt::state_directory().join("harnesses");
    let plugins = vendetta_plugins::harness_plugin_names(&config.plugins);
    hold(
        STARTING,
        || {
            crate::agents::harness_plugins::identify_kept_harnesses(&config);
            first()
        },
        || {
            plugins
                .iter()
                .filter_map(|plugin| plugin.strip_prefix("harness-"))
                .any(|id| super::harness_plugins::kept_pending(&directory, &plugins, id))
        },
    )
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
        // Asked before the attempt: a declaration landing between the two
        // gets one more try instead of ending the wait with a stale failure.
        let starting = starting();
        match attempt() {
            Err(_) if starting && std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            answered => return answered,
        }
    }
}

/// Harness `id` as the worker calls it; `harness_unavailable` while the
/// plugin that serves it is not running.
pub fn link(id: &str) -> Result<HarnessLink> {
    if let Some(index) = vendetta_base::harnesses::all()
        .iter()
        .position(|harness| harness.declaration.id == id)
    {
        ensure!(
            vendetta_base::harnesses::in_process(),
            "{id} has no harness to call"
        );
        return Ok(HarnessLink::Remote(loopback::remote(index)?));
    }
    if !vendetta_base::in_worker() {
        ensure!(
            vendetta_base::harnesses::get(id).is_some(),
            "Unknown harness: {id}"
        );
        return Ok(HarnessLink::Relayed(Through(Relay(id.to_owned()))));
    }
    let remote = || match super::harness_plugins::remote(id) {
        Some(remote) => Ok(HarnessLink::Remote(remote?)),
        None => bail!("Unknown harness: {id}"),
    };
    // A plugin that runs only while asked for starts now, if it was not running.
    if super::harness_plugins::wake(id) {
        return hold(STARTING, remote, || super::harness_plugins::starting(id));
    }
    remote()
}

/// The harnesses a test process serves itself
/// (`harnesses::serve_in_process`), each on a socket of this process.
mod loopback {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use vendetta_harness::served::Served;

    vendetta_instance::instance_local! {
        /// Each fixture harness served on a socket of this process, reached as
        /// a plugin's is: once for each worker, so that it reads that one's folders.
        static SERVED: Mutex<Vec<Option<Arc<Remote>>>> = Mutex::new(Vec::new());
    }

    pub(super) fn remote(index: usize) -> Result<Arc<Remote>> {
        let mut served = SERVED.lock().unwrap();
        if served.len() <= index {
            served.resize(index + 1, None);
        }
        if let Some(remote) = &served[index] {
            return Ok(remote.clone());
        }
        let harness = vendetta_base::harnesses::all()[index].plugin;
        let id = harness.declaration().id;
        static SOCKETS: AtomicUsize = AtomicUsize::new(0);
        let socket = SOCKETS.fetch_add(1, Ordering::Relaxed);
        let path = vendetta_protocol_rt::dirs::of_test_process("loopback")
            .join(format!("{id}-{socket}.sock"));
        vendetta_harness::rpc::serve_at(&path, Arc::new(Served::new(harness)), std::process::id())?;
        let pid = std::process::id();
        let remote = Arc::new(Remote::connect(
            &path,
            id,
            pid,
            vendetta_protocol_rt::process::process_start(pid),
        )?);
        served[index] = Some(remote.clone());
        Ok(remote)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_the_worker_a_starting_plugins_harness_is_awaited_until_it_keeps_its_declaration() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let plugins = vec!["harness-late".to_owned()];
        let kept = directory.path().join("late.json");
        let rereads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        // Kept once two tries have failed: the launch was held across them.
        let writer = {
            let (kept, rereads) = (kept.clone(), rereads.clone());
            vendetta_instance::spawn(move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                while rereads.load(std::sync::atomic::Ordering::Acquire) < 2 {
                    assert!(std::time::Instant::now() < deadline, "never tried twice");
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::fs::write(kept, "{}").unwrap();
            })
        };
        let started = std::time::Instant::now();
        let declared = hold_until_kept(
            directory.path(),
            &plugins,
            "late",
            || {
                rereads.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            },
            || {
                anyhow::ensure!(kept.exists(), "Unknown harness: late");
                Ok(())
            },
        );
        writer.join().unwrap();
        assert!(declared.is_ok(), "{declared:?}");
        // Held: it waited between its tries.
        assert!(started.elapsed() >= Duration::from_millis(50));
        assert!(
            rereads.load(std::sync::atomic::Ordering::Acquire) > 2,
            "the kept declarations are read again before each try"
        );
        // A harness no enabled plugin serves is refused at once.
        let started = std::time::Instant::now();
        let refused = hold_until_kept(
            directory.path(),
            &plugins,
            "nobody",
            || {},
            || anyhow::bail!("Unknown harness: nobody") as Result<()>,
        );
        assert!(refused.is_err());
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn fixture_harnesses_answer_over_loopback_sockets() {
        vendetta_layers_testing::serve();
        let link = link("fixture").unwrap();
        assert!(matches!(link, HarnessLink::Remote(_)));
        assert_eq!(link.get().hello().unwrap().id, "fixture");
        assert!(link_error("no-such-harness").starts_with("Unknown harness"));
    }

    #[test]
    fn harness_call_gives_each_completing_harness_its_own_command() {
        vendetta_layers_testing::serve();
        let call = |id: &str, request: serde_json::Value| {
            let request: vendetta_harness::rpc::Request = serde_json::from_value(request).unwrap();
            vendetta_harness::rpc::answer(link(id).unwrap().get(), request)
        };
        let complete = serde_json::json!({"method": "complete_command",
            "params": {"prompt": "Rewrite this", "effort": "low", "model": null}});
        let command = call("fixture", complete).unwrap();
        assert_eq!(
            (&command["argv"][0], &command["argv"][1]),
            (&"fixture".into(), &"-p".into())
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
        // It declares during a failing try: it stops starting, and the next try answers.
        let declared = Cell::new(false);
        let answer = hold(
            Duration::from_secs(5),
            || {
                if declared.replace(true) {
                    return Ok(7);
                }
                bail!("harness_unavailable: no harness plugin has declared a harness")
            },
            || !declared.get(),
        );
        assert_eq!(answer.unwrap(), 7);
    }

    fn link_error(id: &str) -> String {
        match link(id) {
            Ok(_) => panic!("{id} is linked"),
            Err(error) => format!("{error:#}"),
        }
    }
}
