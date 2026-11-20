//! Provider-specific knowledge. Each submodule owns one harness; this module
//! dispatches by provider so callers never match on provider names.

pub(crate) mod claude;
pub(crate) mod commands;
pub(crate) mod detect;
pub(crate) mod info;
pub(crate) mod sessions;

pub(crate) mod registry;

pub(crate) use registry::capabilities;

pub(crate) use sessions::{provider_executable, recover_metadata, resolve_session_file};
pub(crate) use vendetta_provider::safe_session_id;

use crate::chooser::history::Recorded as _;
use anyhow::{Result, bail, ensure};
use std::path::{Path, PathBuf};
use vendetta_protocol::Provider;

pub(super) fn session_metadata(
    path: &Path,
    provider: Provider,
    id: &str,
) -> Option<(String, String)> {
    vendetta_provider::session_metadata(registry::plugin(provider), path, id)
}

/// Arguments that resume this exact archived conversation.
pub(super) fn resume_arguments(entry: &crate::chooser::history::Entry) -> Result<Vec<&str>> {
    ensure!(entry.exited, "Only exited history can be restored");
    ensure!(entry.process_exited(), "This agent is still running");
    let provider = Provider::parse(&entry.provider)
        .filter(|provider| capabilities(provider.as_str()).launchable);
    let Some(provider) = provider else {
        bail!("Cannot restore unknown provider: {}", entry.provider);
    };
    let id = &entry.session_id;
    if provider != Provider::Omp || entry.session_file.is_empty() {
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
    registry::plugin(provider).resume_arguments(&vendetta_provider::ResumeTarget {
        session_id: id,
        session_file: &entry.session_file,
        cwd: &entry.cwd,
    })
}

/// Where the agent's local files live beside its transcript, when the provider has them.
pub(crate) fn local_root(provider: Provider, transcript: &Path) -> Option<PathBuf> {
    registry::plugin(provider).local_root(transcript)
}
