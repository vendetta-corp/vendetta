//! Fetching from a source (`source`): the public index, a staged clone,
//! and the config tables an install writes. Plugins and workflows install
//! through it.

pub mod config;
pub mod fetch;
pub mod index;
pub mod record;
use crate::{project_identity::without_login, source};

use anyhow::{Context, Result, bail};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_protocol::now_ms_i64 as now_ms;
use vendetta_protocol_rt::child::LastingChild;

pub const FETCH_TIME: Duration = Duration::from_secs(5 * 60);
pub const STAGING: &str = ".staging";

/// Installed plugins' folders: `<data>/plugins/NAME/COMMIT/`.
pub fn root() -> PathBuf {
    vendetta_protocol_rt::data_directory().join("plugins")
}

/// Runs `argv` in `cwd` for at most `limit`, then ended with all it started: its
/// output to stderr, or kept and shown only if it fails when `quiet`.
pub fn run(argv: &[String], cwd: Option<&Path>, limit: Duration, quiet: bool) -> Result<()> {
    let (program, args) = argv.split_first().context("An empty command")?;
    let mut command = vendetta_instance::command(program);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let log = if quiet {
        let log = tempfile_in(&root().join(STAGING), "log")?;
        let file = std::fs::File::create(&log)?;
        command.stdout(file.try_clone()?).stderr(file);
        Some(log)
    } else {
        command.stdout(std::io::stderr());
        None
    };
    let shown = without_login(&shell_words(argv));
    let status = LastingChild::spawn(&mut command)
        .and_then(|mut child| child.wait_until(Instant::now() + limit))
        .with_context(|| format!("Running `{shown}`"))?;
    let Some(status) = status else {
        if let Some(log) = &log {
            let _ = std::fs::remove_file(log);
        }
        bail!("`{shown}` took over {} minutes", limit.as_secs() / 60);
    };
    let output = log
        .as_ref()
        .map(|log| {
            let text = std::fs::read_to_string(log).unwrap_or_default();
            let _ = std::fs::remove_file(log);
            without_login(&text)
        })
        .unwrap_or_default();
    if !status.success() {
        let tail: Vec<&str> = output.lines().rev().take(12).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        bail!("`{shown}` failed ({status}){}", {
            if tail.is_empty() {
                String::new()
            } else {
                format!(":\n{}", tail.join("\n"))
            }
        });
    }
    Ok(())
}

/// A new path in `folder` that nothing holds.
pub fn tempfile_in(folder: &Path, what: &str) -> Result<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(folder)?;
    Ok(folder.join(format!(
        "{what}-{}-{}-{}",
        std::process::id(),
        now_ms(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )))
}

/// An argv as one would type it.
pub fn shell_words(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if !arg.is_empty()
                && arg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_./=:@+,".contains(&b))
            {
                arg.clone()
            } else {
                format!("'{}'", arg.replace('\'', r"'\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_past_its_time_ends_with_what_it_started() {
        let temp = tempfile::tempdir().unwrap();
        let shell = |script: &str| ["/bin/sh", "-c", script].map(str::to_owned);
        // Its `cat` waits for input that never comes, on a pipe it holds open both ways.
        let script = "mkfifo held; exec 3<>held; cat <&3 & echo $! >started; wait";
        let error = run(
            &shell(script),
            Some(temp.path()),
            Duration::from_secs(1),
            false,
        );
        assert!(error.unwrap_err().to_string().contains("took over"));
        // Absent, the shell was ended before it started any.
        if let Ok(started) = std::fs::read_to_string(temp.path().join("started")) {
            let pid = started.trim().parse().unwrap_or(0);
            let ended = Instant::now() + Duration::from_secs(10);
            while vendetta_protocol_rt::process::info(pid).is_some_and(|(_, name)| name == "cat") {
                assert!(Instant::now() < ended, "left behind: {pid}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// So Ctrl+C and whatever ends the command line's group reach it, and git's ssh can ask.
    #[test]
    fn a_command_stays_in_the_group_that_runs_it() {
        let temp = tempfile::tempdir().unwrap();
        let argv = ["/bin/sh", "-c", "ps -o pgid= -p $$ >group"].map(str::to_owned);
        run(&argv, Some(temp.path()), Duration::from_secs(60), false).unwrap();
        let group = std::fs::read_to_string(temp.path().join("group")).unwrap();
        // SAFETY: getpgrp has no failure mode and reads no memory.
        assert_eq!(group.trim(), unsafe { libc::getpgrp() }.to_string());
    }
}
