//! The host's attach pane (`vendetta sandbox attach-pane`): it runs the
//! runtime's attach to the sandbox's tmux, and when that ends (the sandbox
//! stopped or is being updated, its host rebooted, SSH dropped) it stays as a
//! placeholder saying so and attaches again once the sandbox runs. The pane
//! never ends on its own, so a session it is the only pane of, and the
//! client watching it, stay; `q` closes it. When an install replaces the
//! binary it runs, it execs the installed one in place, same pid, terminal,
//! and argv, handing over the attach still running.

use anyhow::{Context, Result};
use serde_json::json;
use std::{
    io::Write,
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// How long the attach must have run to count as attached, not refused.
const SETTLED: Duration = Duration::from_secs(3);

/// What a pane execs into the installed binary with: `PID:MS`, the attach
/// still running and how long it has, or `WAITING`, the placeholder.
const HANDOFF_ENV: &str = "VENDETTA_ATTACH_PANE_CHILD";
const WAITING: &str = "waiting";

/// How often a pane looks for an install that replaced its binary.
const CHECK: Duration = Duration::from_secs(2);

/// The sandbox's state as the worker lists it; `None` once it is gone.
fn state(name: &str) -> Option<String> {
    let socket = vendetta_protocol::socket_path().ok()?;
    let client = vendetta_protocol::Client::connect(&socket, "attach-pane").ok()?;
    let listing = client.call("list_sandboxes", json!({})).ok()?;
    let sandbox = listing["sandboxes"]
        .as_array()?
        .iter()
        .find(|sandbox| sandbox["name"] == name)?;
    sandbox["state"].as_str().map(str::to_owned)
}

/// What the placeholder says for a state.
fn sentence(name: &str, state: Option<&str>) -> String {
    match state {
        Some("stopped") => format!("{name} is stopped. This pane attaches again once it runs."),
        Some("updating") => {
            format!("{name} is being updated. This pane attaches again once it runs.")
        }
        Some("unreachable" | "unavailable") => {
            format!("{name} cannot be reached. This pane attaches again once it is back.")
        }
        Some("running") => format!("Waiting for {name}'s agents."),
        _ => format!("Waiting for {name}."),
    }
}

/// The terminal in single-key mode while it lives, as it was after.
struct Keys {
    saved: Option<libc::termios>,
}

impl Keys {
    fn new() -> Self {
        let fd = std::io::stdin().as_raw_fd();
        // SAFETY: termios is plain data, filled by tcgetattr on our own stdin.
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut saved) } != 0 {
            return Self { saved: None };
        }
        let mut raw = saved;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO);
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 0;
        // SAFETY: as above.
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) };
        Self { saved: Some(saved) }
    }

    /// A key pressed within `wait`, if any.
    fn key(&self, wait: Duration) -> Option<u8> {
        let fd = std::io::stdin().as_raw_fd();
        let mut poll = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one pollfd of our own.
        let ready = unsafe { libc::poll(&mut poll, 1, wait.as_millis() as i32) };
        if ready <= 0 {
            return None;
        }
        let mut byte = 0u8;
        // SAFETY: reads one byte into our own buffer.
        let read = unsafe { libc::read(fd, (&raw mut byte).cast(), 1) };
        if read == 1 {
            Some(byte)
        } else {
            // Its terminal is gone: nothing will press a key again.
            std::thread::sleep(wait);
            None
        }
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        if let Some(saved) = &self.saved {
            // SAFETY: restores what tcgetattr gave.
            unsafe { libc::tcsetattr(std::io::stdin().as_raw_fd(), libc::TCSANOW, saved) };
        }
    }
}

/// The runtime's attach, as this process's child.
struct Attach {
    pid: libc::pid_t,
    started: Instant,
}

impl Attach {
    fn spawn(program: &str, arguments: &[String]) -> Option<Self> {
        let child = Command::new(program)
            .args(arguments)
            .env_remove(HANDOFF_ENV)
            .spawn()
            .ok()?;
        Some(Self {
            pid: child.id() as libc::pid_t,
            started: Instant::now(),
        })
    }

    /// `PID:MS`, as `reexec` writes it.
    fn parse(value: &str) -> Option<Self> {
        let (pid, ran) = value.split_once(':')?;
        let ran = Duration::from_millis(ran.parse().ok()?);
        Some(Self {
            pid: pid.parse().ok()?,
            started: Instant::now().checked_sub(ran).unwrap_or_else(Instant::now),
        })
    }

    /// Whether it ended (or is no child of ours), reaping it.
    fn ended(&self) -> bool {
        let mut status = 0;
        // SAFETY: waits on our own child without blocking.
        unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) != 0 }
    }
}

/// The installed binary, once an install has replaced the one this runs.
fn installed() -> Option<PathBuf> {
    crate::worker::notifications::replaced_binary(std::process::id()).filter(|path| path.is_file())
}

/// Execs the installed binary with this process's argv, handing it `attach`;
/// returns only when it could not.
fn reexec(installed: &Path, attach: Option<&Attach>) -> std::io::Error {
    let mut arguments = std::env::args_os();
    let mut command = Command::new(installed);
    if let Some(first) = arguments.next() {
        command.arg0(first);
    }
    command.args(arguments);
    match attach {
        Some(attach) => command.env(
            HANDOFF_ENV,
            format!("{}:{}", attach.pid, attach.started.elapsed().as_millis()),
        ),
        None => command.env(HANDOFF_ENV, WAITING),
    };
    command.exec()
}

/// Runs `argv` again whenever it ends, while the sandbox is listed.
pub fn run(name: &str, argv: &[String]) -> Result<()> {
    let (program, arguments) = argv.split_first().context("No attach command")?;
    // Once an exec failed, this image stays: it tries no more.
    let mut replaceable = true;
    // What the image before this one handed over, if any.
    let handoff = std::env::var(HANDOFF_ENV).ok();
    let mut waiting = handoff.as_deref() == Some(WAITING);
    let mut attach = handoff.as_deref().and_then(Attach::parse);
    loop {
        let attach_now = if std::mem::take(&mut waiting) {
            None
        } else {
            attach.take().or_else(|| Attach::spawn(program, arguments))
        };
        let started = attach_now.as_ref().map_or_else(Instant::now, |a| a.started);
        if let Some(running) = &attach_now {
            while !running.ended() {
                if replaceable && let Some(path) = installed() {
                    let error = reexec(&path, Some(running));
                    eprintln!("Running the installed {}: {error}", path.display());
                    replaceable = false;
                }
                std::thread::sleep(CHECK);
            }
        }
        let quick = started.elapsed() < SETTLED;
        // Waits until the sandbox runs, saying why, or the owner closes it.
        let mut said = None;
        let keys = Keys::new();
        let mut first = true;
        loop {
            // None while the worker restarts, or once the project is gone:
            // either way it waits, and q closes it.
            let now = state(name);
            let running = now.as_deref() == Some("running");
            // An attach refused while it runs (no session yet) waits a little.
            if running && !(quick && first) {
                break;
            }
            let line = sentence(name, now.as_deref());
            if said.as_ref() != Some(&line) {
                let mut out = std::io::stdout();
                let _ = write!(
                    out,
                    "\x1b[2J\x1b[H{line}\r\nPress q to close this pane.\r\n"
                );
                let _ = out.flush();
                said = Some(line);
            }
            first = false;
            if keys.key(CHECK) == Some(b'q') {
                return Ok(());
            }
            if replaceable && let Some(path) = installed() {
                // The terminal as it was: the next image sets its own mode.
                drop(keys);
                let error = reexec(&path, None);
                eprintln!("Running the installed {}: {error}", path.display());
                replaceable = false;
                break;
            }
        }
    }
}

/// Attach panes of this state directory, any build's (`machine attach-pane`
/// before the rename), that still run a binary an install has replaced: a
/// build from before panes exec the installed one. Each pid with its path.
pub(crate) fn stale_panes() -> Vec<(u32, PathBuf)> {
    let state = vendetta_protocol::state_directory();
    let mut found: Vec<(u32, PathBuf)> = vendetta_protocol::process::table()
        .into_keys()
        .filter(|pid| {
            vendetta_protocol::process::command_line(*pid).is_some_and(|line| {
                let words: Vec<&[u8]> = line.split(|byte| *byte == 0).collect();
                is_attach_pane(&words)
            })
        })
        .filter(|pid| {
            vendetta_protocol::process::environment(*pid)
                .and_then(|environment| vendetta_protocol::state_directory_of(&environment))
                .is_some_and(|dir| dir == state)
        })
        .filter_map(|pid| {
            crate::worker::notifications::replaced_binary(pid).map(|path| (pid, path))
        })
        .collect();
    found.sort();
    found
}

/// Whether a command line is an attach pane's: `vendetta sandbox attach-pane`,
/// or `machine` as builds before the rename named it.
fn is_attach_pane(words: &[&[u8]]) -> bool {
    matches!(
        words.get(1..3),
        Some([b"sandbox" | b"machine", b"attach-pane"])
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_placeholder_says_why_and_that_it_comes_back() {
        assert_eq!(
            sentence("shop", Some("stopped")),
            "shop is stopped. This pane attaches again once it runs."
        );
        assert!(sentence("shop", Some("updating")).contains("being updated"));
        assert!(sentence("shop", Some("unreachable")).contains("cannot be reached"));
    }

    #[test]
    fn attach_panes_of_either_name_are_found() {
        let pane = |words: &[&str]| {
            let words: Vec<&[u8]> = words.iter().map(|word| word.as_bytes()).collect();
            is_attach_pane(&words)
        };
        assert!(pane(&[
            "/bin/vendetta",
            "sandbox",
            "attach-pane",
            "shop",
            "--"
        ]));
        assert!(pane(&[
            "/bin/vendetta",
            "machine",
            "attach-pane",
            "shop",
            "--"
        ]));
        assert!(!pane(&["/bin/vendetta", "sandbox", "attach", "shop"]));
        assert!(!pane(&["/bin/vendetta", "notify", "run"]));
    }

    #[test]
    fn a_handed_over_attach_keeps_its_age() {
        let attach = Attach::parse("4242:5000").unwrap();
        assert!(Attach::parse("4242").is_none());
        assert_eq!(attach.pid, 4242);
        assert!(attach.started.elapsed() >= Duration::from_secs(5));
    }
}
