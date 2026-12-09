//! The harness registry and what the worker reads through it: detection,
//! sessions, commands, and models, dispatched by harness id so callers never
//! match on harness names.

pub(crate) mod commands;
pub(crate) mod detect;
pub(crate) mod info;
pub(crate) mod sessions;

pub(crate) use crate::base::harnesses as registry;
#[cfg(test)]
mod registry_tests;

pub(crate) use registry::capabilities;

pub(crate) use sessions::{recover_metadata, resolve_session_file};
pub(crate) use vendetta_harness::safe_session_id;

use crate::agents::history::Recorded as _;
use anyhow::{Result, bail, ensure};
use std::path::Path;

/// Arguments that resume this exact archived conversation.
pub(super) fn resume_arguments(entry: &crate::agents::history::Entry) -> Result<Vec<String>> {
    ensure!(entry.exited, "Only exited history can be restored");
    ensure!(entry.process_exited(), "This agent is still running");
    let provider = crate::agents::harness::registry::id_of(&entry.provider)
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
        "The saved working directory is missing or unavailable: {}",
        entry.cwd
    );
    crate::agents::harnesses::resume(provider, id, &entry.session_file, &entry.cwd)
}
