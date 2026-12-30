//! The harness registry and what the worker reads through it: detection,
//! sessions, commands, and models, dispatched by harness id so callers never
//! match on harness names.

pub mod commands;
pub mod detect;
pub mod info;
pub mod sessions;

use vendetta_base::harnesses as registry;
#[cfg(test)]
mod registry_tests;

pub use registry::capabilities;

pub use sessions::{at_home, recover_metadata, resolve_session_file};
pub use vendetta_harness::safe_session_id;

use crate::agents::history::Recorded as _;
use anyhow::{Result, bail, ensure};
use std::path::Path;

/// Arguments that resume this exact archived conversation.
pub(super) fn resume_arguments(entry: &crate::agents::history::Entry) -> Result<Vec<String>> {
    ensure!(entry.exited, "Only exited history can be restored");
    ensure!(
        entry.process_exited() || crate::agents::history::went_on(entry),
        "This agent is still running"
    );
    let provider = vendetta_base::harnesses::id_of(&entry.provider)
        .filter(|provider| capabilities(provider).launchable);
    let Some(provider) = provider else {
        bail!("Cannot restore unknown provider: {}", entry.provider);
    };
    let id = &entry.session_id;
    if !capabilities(provider).resumes_from_file || entry.session_file.is_empty() {
        ensure!(
            safe_session_id(id),
            "This history has no safe session ID to resume"
        );
    }
    ensure!(
        !entry.cwd.is_empty()
            && Path::new(&entry.cwd).is_absolute()
            && !entry.cwd.chars().any(char::is_control)
            && Path::new(&entry.cwd).is_dir(),
        "The saved working directory is missing or unavailable: {}{}",
        entry.cwd,
        if capabilities(provider).transcript_cwd {
            " (`vendetta agent resume --cwd FOLDER` goes on in another)"
        } else {
            ""
        }
    );
    crate::agents::harnesses::resume(provider, id, &entry.session_file, &entry.cwd)
}
