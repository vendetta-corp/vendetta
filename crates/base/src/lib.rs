//! What every area of the `vendetta` binary builds on and nothing in it calls up: the
//! settings each area reads from `config.toml`, with their checks, and what this process and
//! worker are.

#![warn(unreachable_pub)]

pub mod config;
pub mod enrollment;
pub mod file_wake;
pub mod files;
pub mod harnesses;
pub mod install;
pub mod link;
pub mod listing;
pub mod logins;
pub mod peer;
pub mod placement;
pub mod project_identity;
pub mod proxies;
pub mod settings;
pub mod source;
pub mod worker_state;

use std::sync::atomic::{AtomicBool, Ordering};

vendetta_instance::instance_local! {
    /// Set in the worker, which reads its plugins' state itself.
    static IN_WORKER: AtomicBool = AtomicBool::new(false);
}

/// This process is the worker from now on.
pub fn serving() {
    IN_WORKER.store(true, Ordering::Release);
}

/// Whether this process is the worker.
pub fn in_worker() -> bool {
    IN_WORKER.load(Ordering::Acquire)
}
