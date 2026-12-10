//! The agents layer of the `vendetta` binary: agents (discovery, status,
//! launch, the relay, history) and the terminals they are shown in. It
//! builds on `vendetta-base`; what it asks of the areas above is
//! `agents::above`, which the binary registers.

pub mod agents;
pub mod terminals;

use vendetta_base as base;
use vendetta_base::{config, listing};
use vendetta_media as media;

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
