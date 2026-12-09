//! Fetching from a source (`source`): the public index, a staged clone,
//! and the config tables an install writes. Plugins and workflows install
//! through it.

pub(crate) mod config;
pub(crate) mod fetch;
pub(crate) mod index;
pub(crate) mod record;
pub(crate) use crate::base::source;

use anyhow::{Context, Result, bail};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_protocol::now_ms_i64 as now_ms;

pub(crate) const FETCH_TIME: Duration = Duration::from_secs(5 * 60);
pub(crate) const STAGING: &str = ".staging";

/// Installed plugins' folders: `<data>/plugins/NAME/COMMIT/`.
pub fn root() -> PathBuf {
    vendetta_protocol::data_directory().join("plugins")
}

/// Runs `argv` in `cwd` for at most `limit`: its output to stderr, or kept
/// and shown only if it fails when `quiet`.
pub(crate) fn run(argv: &[String], cwd: Option<&Path>, limit: Duration, quiet: bool) -> Result<()> {
    let (program, args) = argv.split_first().context("An empty command")?;
    let mut command = std::process::Command::new(program);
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
    let shown = shell_words(argv);
    let mut child = command
        .spawn()
        .with_context(|| format!("Running `{shown}`"))?;
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(log) = &log {
                let _ = std::fs::remove_file(log);
            }
            bail!("`{shown}` took over {} minutes", limit.as_secs() / 60);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let output = log
        .as_ref()
        .map(|log| {
            let text = std::fs::read_to_string(log).unwrap_or_default();
            let _ = std::fs::remove_file(log);
            text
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
pub(crate) fn tempfile_in(folder: &Path, what: &str) -> Result<PathBuf> {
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
