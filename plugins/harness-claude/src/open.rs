//! One Claude for each conversation.

use anyhow::{Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_harness::{Plugin, detect};
use vendetta_protocol_rt::process;

/// How far a process's start, as the system counts it, may be off the clock.
const CLOCK_MS: i64 = 2_000;

/// Whether process `name` with arguments `args` is a Claude this helper serves.
/// Claude's own rules first, then the program its worker runs it through.
pub fn is_claude(name: &str, args: &[u8]) -> bool {
    let claude = &crate::Claude;
    detect::identifies(&claude.declaration().detect, name, args)
        || detect::own(claude).is_some_and(|detect| detect::identifies(&detect, name, args))
}

/// The running Claude that has `session` open.
pub(crate) fn open_in(session: &str) -> Option<u32> {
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
    holder(&folder?.join("sessions"), session, runs)
}

/// Refuses while another Claude has `session`: it would not refuse itself, and both would write
/// one transcript.
pub fn alone(session: &str) -> Result<()> {
    match open_in(session) {
        Some(pid) => bail!(
            "Another Claude (process {pid}) has this conversation open. Close it there, then try again"
        ),
        None => Ok(()),
    }
}

/// The running Claude that says in `folder`, a file each, that it has `session`.
fn holder(folder: &Path, session: &str, runs: impl Fn(u32, i64) -> bool) -> Option<u32> {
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

#[cfg(test)]
mod tests {
    #[test]
    fn one_claude_has_a_conversation() {
        let folder = tempfile::tempdir().unwrap();
        let write =
            |name: &str, said: &str| std::fs::write(folder.path().join(name), said).unwrap();
        write("7.json", r#"{"pid":7,"sessionId":"one"}"#);
        write("8.json", r#"{"pid":8,"sessionId":"two"}"#);
        write("9.json", "half");
        let holder =
            |session, runs: fn(u32, i64) -> bool| super::holder(folder.path(), session, runs);
        assert_eq!(holder("one", |_, _| true), Some(7));
        // A file its Claude left behind holds nothing.
        assert_eq!(holder("one", |_, _| false), None);
        assert_eq!(holder("three", |_, _| true), None);
    }
}
