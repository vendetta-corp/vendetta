//! What every area builds on and nothing in it calls up: the settings each area reads from
//! `config.toml`, with their checks, and what this process and worker are. Phase 3 of docs/dev/build-speed.md moves it into its own
//! crate.

pub(crate) mod app_devices;
pub(crate) mod credentials;
pub(crate) mod enrollment;
pub(crate) mod file_wake;
pub(crate) mod files;
pub(crate) mod harnesses;
pub(crate) mod identity;
pub(crate) mod install;
pub(crate) mod link;
pub(crate) mod logins;
pub(crate) mod peer;
pub(crate) mod places;
pub(crate) mod project_identity;
pub(crate) mod proxies;
pub(crate) mod settings;
pub(crate) mod source;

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
