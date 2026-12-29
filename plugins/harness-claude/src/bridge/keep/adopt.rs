//! One Claude for each conversation. (A Claude whose keeper is gone is not taken over yet.)

use super::super::is_claude;
use anyhow::{Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_protocol_rt::process;

/// How far a process's start, as the system counts it, may be off the clock.
const CLOCK_MS: i64 = 2_000;

/// Refuses while another Claude has `session`: it would not refuse itself, and both would write
/// one transcript.
pub(super) fn alone(session: &str) -> Result<()> {
    let folder = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".claude")));
    let runs = |pid, said_ms: i64| {
        let started = process::started_ms(&process::process_start(pid));
        !process::zombie(pid)
            && process::owner(pid) == Some(process::uid())
            && process::same_pid_namespace(pid)
            // One that started after the file was written has the number of one that ended.
            && started.is_some_and(|started| started <= said_ms + CLOCK_MS)
            && process::info(pid).is_some_and(|(_, name)| {
                is_claude(&name, &process::command_line(pid).unwrap_or_default())
            })
    };
    match folder.and_then(|folder| holder(&folder.join("sessions"), session, runs)) {
        Some(pid) => bail!(
            "Another Claude (process {pid}) has this conversation open. Close it there, then try again"
        ),
        None => Ok(()),
    }
}

/// The running Claude that says in `folder`, a file each, that it has `session`.
pub(super) fn holder(folder: &Path, session: &str, runs: impl Fn(u32, i64) -> bool) -> Option<u32> {
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|file| file.path().extension().is_some_and(|kind| kind == "json"))
        .filter_map(|file| serde_json::from_slice::<Value>(&std::fs::read(file.path()).ok()?).ok())
        .filter(|said| said["sessionId"] == session)
        .filter_map(|said| {
            let pid = u32::try_from(said["pid"].as_u64()?).ok()?;
            runs(
                pid,
                said["startedAt"].as_i64().unwrap_or(i64::MAX - CLOCK_MS),
            )
            .then_some(pid)
        })
        .next()
}
