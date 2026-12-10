//! The people layer of the `vendetta` binary: people and sharing, sandboxes,
//! hosts, the Claude and git proxies, logins, and secrets. It builds on
//! `vendetta-agents`; what it asks of the areas above is `people::above`,
//! which the binary registers.

pub mod claude_login;
pub mod claude_proxy;
pub mod credentials;
pub mod git_proxy;
pub mod hosts;
pub mod identity;
pub mod login_bridge;
pub mod people;
pub mod proxies;
pub mod secrets;

use vendetta_agents::{agents, terminals};
use vendetta_base as base;
use vendetta_base::config;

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
