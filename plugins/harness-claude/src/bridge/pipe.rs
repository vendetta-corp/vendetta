//! The helper's own input and output as its link to the Mod that opened it: one JSON object a line.
//!
//! The Mod sends events, `{"v":1,"n":7,"event":"state",…}`, the fields of the event beside those
//! three. One with a number is answered under it, `{"v":1,"re":7,…}`, with `failed` when it was
//! refused. One without a number asks for no answer, and an event not known here is passed over:
//! what only streams out of Claude, as a reply's text would, needs nothing more.

use super::BODY_LIMIT;
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::AsRawFd,
    time::Instant,
};
use vendetta_keeper::IO_TIME;

/// The most one line may take; an event over [`BODY_LIMIT`] is refused, not the pipe.
const LINE_LIMIT: usize = 4 * BODY_LIMIT;

#[derive(Deserialize)]
pub(super) struct Event {
    pub(super) v: u8,
    #[serde(default)]
    pub(super) n: Option<u64>,
    pub(super) event: String,
}

pub(super) struct Pipe {
    input: File,
    output: File,
    /// What came of a line whose end has not.
    part: Vec<u8>,
    /// Whether the Mod may still send: a Mod of the release before closes it after its first line.
    open: bool,
}
impl Pipe {
    /// `output` never blocks from here on: a Claude that hangs reads nothing.
    pub(super) fn new(input: File, output: File) -> Result<Self> {
        // SAFETY: changes flags of a descriptor this process holds.
        let set = unsafe {
            let flags = libc::fcntl(output.as_raw_fd(), libc::F_GETFL);
            flags >= 0
                && libc::fcntl(output.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
        };
        ensure!(set, "The Mod's pipe could not be set");
        Ok(Self {
            input,
            output,
            part: Vec::new(),
            open: true,
        })
    }
    /// The descriptor to wait on, while the Mod may still send.
    pub(super) fn waits_on(&self) -> Option<i32> {
        self.open.then(|| self.input.as_raw_fd())
    }
    /// The whole lines that have come, never waiting for more.
    pub(super) fn lines(&mut self) -> Result<Vec<Vec<u8>>> {
        let mut lines = Vec::new();
        let mut bytes = [0; 16 * 1024];
        while self.open && ready(self.input.as_raw_fd(), libc::POLLIN, 0)? {
            let read = match self.input.read(&mut bytes) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                read => read?,
            };
            self.open = read > 0;
            let mut rest = &bytes[..read];
            while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
                self.part.extend_from_slice(&rest[..end]);
                lines.push(std::mem::take(&mut self.part));
                rest = &rest[end + 1..];
            }
            self.part.extend_from_slice(rest);
            ensure!(self.part.len() <= LINE_LIMIT, "A line over the limit");
            // Those before are answered first; the rest is still there after.
            if lines.len() >= 64 {
                break;
            }
        }
        Ok(lines)
    }
    /// Sends one line whole. One that cannot go in [`IO_TIME`] ends the pipe, and the helper with
    /// it: half a line would garble all after it.
    pub(super) fn send(&mut self, value: &Value) -> Result<()> {
        let deadline = Instant::now() + IO_TIME;
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        let mut rest = &line[..];
        while !rest.is_empty() {
            match self.output.write(rest) {
                Ok(0) => bail!("The Mod's pipe takes nothing"),
                Ok(sent) => rest = &rest[sent..],
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    ensure!(
                        !left.is_zero()
                            && ready(
                                self.output.as_raw_fd(),
                                libc::POLLOUT,
                                left.as_millis() as i32 + 1
                            )?,
                        "The Mod reads nothing"
                    );
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => (),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

/// The answer to event `n`.
pub(super) fn answer(n: u64, result: Result<Value>) -> Value {
    let mut reply = result.unwrap_or_else(|_| json!({"v":1,"ok":false,"failed":true}));
    reply["re"] = json!(n);
    reply
}

/// Whether `events` happen on `fd` within `wait` milliseconds; a closed one counts.
fn ready(fd: i32, events: i16, wait: i32) -> Result<bool> {
    let mut one = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    loop {
        // SAFETY: the kernel writes `revents` of the one entry.
        let got = unsafe { libc::poll(&mut one, 1, wait) };
        if got >= 0 {
            return Ok(got > 0);
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error.into());
        }
    }
}
