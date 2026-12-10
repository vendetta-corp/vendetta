//! What every area of the `vendetta` binary builds on and nothing in it calls up: the
//! settings each area reads from `config.toml`, with their checks, and what this process and
//! worker are.

pub mod app_devices;
pub mod config;
pub mod credentials;
pub mod enrollment;
pub mod file_wake;
pub mod files;
pub mod harnesses;
pub mod identity;
pub mod install;
pub mod link;
pub mod listing;
pub mod logins;
pub mod peer;
pub mod places;
pub mod project_identity;
pub mod proxies;
pub mod settings;
pub mod source;
pub mod worker_state;

use std::sync::atomic::{AtomicBool, Ordering};

/// Set in the worker, which reads its plugins' state itself.
static IN_WORKER: AtomicBool = AtomicBool::new(false);

/// This process is the worker from now on.
pub fn serving() {
    IN_WORKER.store(true, Ordering::Release);
}

/// Whether this process is the worker.
pub fn in_worker() -> bool {
    IN_WORKER.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) mod test_support {
    /// A temporary directory with a short, canonical path. On macOS the usual
    /// one lies behind the `/var` symlink and is long for a socket's path.
    pub(crate) fn tempdir() -> std::io::Result<tempfile::TempDir> {
        if cfg!(target_os = "macos") {
            tempfile::Builder::new()
                .prefix("mx")
                .tempdir_in("/private/tmp")
        } else {
            tempfile::tempdir()
        }
    }
}
