//! The host's attach pane (`vendetta sandbox attach-pane`): it runs the
//! runtime's attach to the sandbox's tmux, and when that ends (the sandbox
//! stopped or is being updated, its host rebooted, SSH dropped) it stays as a
//! placeholder saying so and attaches again once the sandbox runs. The pane
//! never ends on its own, so a session it is the only pane of, and the
//! client watching it, stay; `q` closes it.

use anyhow::{Context, Result};
use serde_json::json;
use std::{
    io::Write,
    os::fd::AsRawFd,
    process::Command,
    time::{Duration, Instant},
};

/// How long the attach must have run to count as attached, not refused.
const SETTLED: Duration = Duration::from_secs(3);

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

/// Runs `argv` again whenever it ends, while the sandbox is listed.
pub fn run(name: &str, argv: &[String]) -> Result<()> {
    let (program, arguments) = argv.split_first().context("No attach command")?;
    loop {
        let started = Instant::now();
        let _ = Command::new(program).args(arguments).status();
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
            if keys.key(Duration::from_secs(2)) == Some(b'q') {
                return Ok(());
            }
        }
    }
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
}
