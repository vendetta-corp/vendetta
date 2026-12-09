//! The resident worker (docs/dev/worker.md): its main loop and what each alert
//! pushes, config reload, file wakes, agents' alerts and timers, Live
//! Activities, and the activity feed.

pub(crate) mod activity;
pub(crate) mod alerts;
pub(crate) mod app_devices;
pub(crate) mod codex_bridge;
pub(crate) mod config_reload;
pub(crate) mod coordinator;
pub(crate) mod credentials;
pub(crate) mod file_wake;
pub(crate) mod fleet;
pub(crate) mod identity;
pub(crate) mod leases;
pub(crate) mod live;
pub(crate) mod notifications;
pub(crate) mod origin;
pub(crate) mod proxies;
pub(crate) mod relay;
pub(crate) mod shared;

use std::sync::atomic::{AtomicBool, Ordering};

/// Set in the worker, which reads its plugins' state itself.
static IN_WORKER: AtomicBool = AtomicBool::new(false);

/// This process is the worker from now on.
pub(crate) fn serving() {
    IN_WORKER.store(true, Ordering::Release);
}

/// Whether this process is the worker.
pub(crate) fn in_worker() -> bool {
    IN_WORKER.load(Ordering::Acquire)
}

pub(crate) use vendetta_protocol::timer;
