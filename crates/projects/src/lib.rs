//! The projects layer of the `vendetta` binary: projects and their files,
//! workflows, and schedules. It builds on `vendetta-people`.

#![warn(unreachable_pub)]

pub mod above;
pub mod places;
pub mod projects;
pub mod scheduling;
pub mod workflows;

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
