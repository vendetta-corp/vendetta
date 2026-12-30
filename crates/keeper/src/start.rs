//! Starting a program that will run without a terminal, and what is said when it can't.

use super::keep::{Launch, Speaker};
use super::{nonce, pipes::Pipes};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::{
        fd::AsRawFd,
        unix::{fs::OpenOptionsExt, process::CommandExt},
    },
    process::{Child, Command},
};
use vendetta_harness::native;

/// Of the terminal that started the worker, never this one's.
const NOT_ITS_OWN: &[&str] = &["TMUX", "TMUX_PANE", "KITTY_PID", "KITTY_WINDOW_ID"];

/// Of `[--] [env [--] NAME=VALUE…]… PROGRAM ARGUMENT…`, as the worker launches an agent. The
/// environment becomes this process's: the keeper finds the program's files by it too.
pub fn launch<S: Speaker>(arguments: &[String]) -> Result<S::Launch> {
    let mut rest = arguments;
    while let [first, after @ ..] = rest {
        match first.split_once('=') {
            Some((name, value)) => {
                ensure!(!name.is_empty(), "Invalid environment");
                // SAFETY: nothing else runs in this process yet.
                unsafe { std::env::set_var(name, value) };
            }
            None if first == "env" || first == "--" => {}
            None => break,
        }
        rest = after;
    }
    let (program, own) = rest
        .split_first()
        .with_context(|| format!("keep takes {}'s command", S::NAME))?;
    S::Launch::read(program, own)
}

/// The program, on `pipes`, and what it writes to stderr: a file no folder names, so its words end
/// with it.
pub(crate) fn start(mut command: Command, pipes: &Pipes) -> Result<(Child, File)> {
    let path = native::keep_directory().join(format!("{}.err", nonce()?));
    let errors = File::options()
        .read(true)
        .append(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    let (input, output) = pipes.ends()?;
    command
        .stdin(input)
        .stdout(output)
        .stderr(errors.try_clone()?)
        .process_group(0);
    for name in NOT_ITS_OWN {
        command.env_remove(name);
    }
    let child = command
        .spawn()
        .with_context(|| format!("Start {}", command.get_program().to_string_lossy()))?;
    Ok((child, errors))
}

/// The last line of what an ended program wrote to `errors`.
pub(crate) fn why_it_ended(name: &str, mut errors: File) -> Option<String> {
    let end = errors.seek(SeekFrom::End(0)).ok()?;
    errors
        .seek(SeekFrom::Start(end.saturating_sub(4096)))
        .ok()?;
    let mut said = Vec::new();
    errors.read_to_end(&mut said).ok()?;
    let said = String::from_utf8_lossy(&said);
    let line = said.lines().rev().find(|line| !line.trim().is_empty())?;
    let line: String = line.trim().chars().filter(|c| !c.is_control()).collect();
    Some(format!(
        "{name} ended as it started: {}",
        line.chars().take(300).collect::<String>()
    ))
}

/// Lets go of the output and errors of whoever started this keeper, who waits for their end.
pub(crate) fn let_go() -> Result<()> {
    let nothing = File::options().write(true).open("/dev/null")?;
    for fd in [1, 2] {
        // SAFETY: both are open descriptors of this process.
        ensure!(
            unsafe { libc::dup2(nothing.as_raw_fd(), fd) } == fd,
            "The keeper holds on to its starter's output"
        );
    }
    Ok(())
}
