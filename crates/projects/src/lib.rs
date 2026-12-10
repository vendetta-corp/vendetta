//! The projects layer of the `vendetta` binary: projects and their files,
//! workflows, and schedules. It builds on `vendetta-people`.

pub mod above;
pub mod places;
pub mod projects;
pub mod scheduling;
pub mod workflows;

use vendetta_agents::{agents, terminals};
use vendetta_base as base;
use vendetta_base::config;
use vendetta_people::{git_proxy, people, secrets};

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
