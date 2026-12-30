//! One Claude for each conversation, and one keeper for each Claude, which goes on without one.

use super::super::{is_claude, store};
use super::pipes::Pipes;
use super::{Held, Keeper};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_harness::native::{self, Kept};
use vendetta_protocol_rt::process;

/// How far a process's start, as the system counts it, may be off the clock.
const CLOCK_MS: i64 = 2_000;

/// Takes over the Claude `pid`, whose keeper is gone: how it is held, and what was noted of it.
pub(super) fn take(pid: u32) -> Result<(Held, Kept)> {
    let input = native::kept_input(pid).context("No keeper started this process")?;
    let pipes = Pipes::of(&input)?;
    let noted = std::fs::read(pipes.notes()).context("Nothing is noted of it")?;
    let noted: Kept = serde_json::from_slice(&noted)?;
    anyhow::ensure!(noted.pid == pid && noted.runs(), "Another process is noted");
    // Its transcript lies where Claude writes it.
    let folder = process::environment(pid).unwrap_or_default();
    let folder = folder.split(|byte| *byte == 0).find_map(|entry| {
        std::str::from_utf8(entry)
            .ok()?
            .strip_prefix("CLAUDE_CONFIG_DIR=")
    });
    // SAFETY: nothing else runs in this process yet.
    match folder {
        Some(folder) => unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", folder) },
        None => unsafe { std::env::remove_var("CLAUDE_CONFIG_DIR") },
    }
    let held = Held {
        child: None,
        pid,
        start: noted.start.clone(),
        pipes,
        told: true,
        errors: None,
        half: noted.half,
        noted: Vec::new(),
    };
    Ok((held, noted))
}

impl Held {
    /// Notes what `keeper` knows, when that changed.
    pub(super) fn note(&mut self, keeper: &Keeper) -> Result<()> {
        let identity = &keeper.desk.host.identity;
        let noted = serde_json::to_vec(&Kept {
            provider: identity.provider.clone(),
            pid: self.pid,
            start: self.start.clone(),
            session: identity.session_id.clone(),
            running: keeper.desk.running,
            unread: keeper.turns.unread(),
            half: self.half,
            parts: keeper.noted(),
        })?;
        if noted != self.noted {
            store(&self.pipes.notes(), &noted)?;
            self.noted = noted;
        }
        Ok(())
    }
}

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
