//! The two named pipes a headless Claude reads from and writes to. It holds both ends of each, so
//! neither closes with its keeper. Only whole lines are given: a half-written one with another
//! after it ends Claude.

use super::super::private_dir;
use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::{
        fd::{AsRawFd, RawFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt, net::UnixListener},
    },
    path::{Path, PathBuf},
    time::Instant,
};
use vendetta_harness::native::{clear_kept, keep_lock};

/// The longest line read, pictures in a tool's result included; a longer one is passed over.
const LINE_LIMIT: usize = 64 * 1024 * 1024;
/// The most read at once, so that a flood keeps no command and no heartbeat waiting.
const READ_LIMIT: usize = 1024 * 1024;
/// What a pipe takes whole or not at all, on every system.
const WHOLE: usize = 512;

pub(super) struct Pipes {
    paths: [PathBuf; 2],
    input: File,
    output: File,
    /// Read of the next line.
    line: Vec<u8>,
    /// The line being read is too long.
    skipping: bool,
    /// What Claude has not taken yet: the rest of a line, and whole ones after it.
    unsent: Vec<u8>,
    /// What it took last ended within a line.
    mid_line: bool,
    /// While this is held, no other keeper has them.
    _lock: File,
}

fn both_ways(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).open(path)
}

fn make(path: &Path) -> Result<()> {
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: `name` is a path that ends in NUL.
    if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
        return Err(std::io::Error::last_os_error()).context("Make Claude's pipes");
    }
    Ok(())
}

impl Pipes {
    /// New pipes named by `nonce`, in `folder`.
    pub(super) fn make(folder: &Path, nonce: &str) -> Result<Self> {
        private_dir(folder)?;
        let paths = ["in", "out"].map(|end| folder.join(format!("{nonce}.{end}")));
        let lock = keep_lock(&paths[0]).context("The keeper has no lock")?;
        for path in &paths {
            make(path)?;
        }
        // A pipe opens without waiting only once its other end is.
        let _open = (both_ways(&paths[0])?, both_ways(&paths[1])?);
        Self::open(paths, lock)
    }

    /// Those of the Claude that reads `input`, which holds both, when they have no keeper.
    pub(super) fn of(input: &Path) -> Result<Self> {
        let lock = keep_lock(input).context("It has a keeper")?;
        Self::open(["in", "out"].map(|end| input.with_extension(end)), lock)
    }

    fn open(paths: [PathBuf; 2], lock: File) -> Result<Self> {
        Ok(Self {
            input: OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&paths[0])?,
            output: OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&paths[1])?,
            paths,
            line: Vec::new(),
            skipping: false,
            unsent: Vec::new(),
            mid_line: false,
            _lock: lock,
        })
    }

    /// Where its keeper notes what it knows.
    pub(super) fn notes(&self) -> PathBuf {
        self.paths[0].with_extension("json")
    }

    /// Whether a keeper that ends now may leave half a line to Claude.
    pub(super) fn may_break(&self) -> bool {
        self.mid_line || self.unsent.len() > WHOLE
    }

    /// Whether nothing is half read or half written, so that another keeper can go on.
    pub(super) fn rests(&self) -> bool {
        self.unsent.is_empty() && self.line.is_empty() && !self.skipping
    }

    /// Claude's own ends: its input, and its output.
    pub(super) fn ends(&self) -> Result<(File, File)> {
        Ok((both_ways(&self.paths[0])?, both_ways(&self.paths[1])?))
    }

    /// The whole lines in the next [`READ_LIMIT`] of what Claude wrote; what is no JSON is passed
    /// over.
    pub(super) fn read(&mut self) -> Result<Vec<Value>> {
        let mut lines = Vec::new();
        let mut chunk = [0; 64 * 1024];
        let mut taken = 0;
        while taken < READ_LIMIT {
            let read = match self.output.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            };
            taken += read;
            for part in chunk[..read].split_inclusive(|byte| *byte == b'\n') {
                if !self.skipping {
                    self.line.extend_from_slice(part);
                }
                if self.line.len() > LINE_LIMIT {
                    self.skipping = true;
                    self.line = Vec::new();
                }
                if part.ends_with(b"\n") {
                    let line = std::mem::take(&mut self.line);
                    if !std::mem::take(&mut self.skipping) {
                        lines.extend(serde_json::from_slice::<Value>(&line).ok());
                    }
                }
            }
        }
        Ok(lines)
    }

    /// Puts `line` behind what Claude has not taken yet.
    pub(super) fn say(&mut self, line: &Value) -> Result<()> {
        serde_json::to_writer(&mut self.unsent, line)?;
        self.unsent.push(b'\n');
        Ok(())
    }

    /// Gives Claude as much as it takes now.
    pub(super) fn flush(&mut self) -> Result<()> {
        while !self.unsent.is_empty() {
            match self.input.write(&self.unsent) {
                Ok(written) => {
                    if let Some(last) = self.unsent.drain(..written).next_back() {
                        self.mid_line = last != b'\n';
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Waits until Claude wrote, takes more, someone calls at `socket`, `wake` is readable, or `until`.
    pub(super) fn wait(
        &self,
        socket: &UnixListener,
        wake: Option<RawFd>,
        until: Instant,
    ) -> Result<()> {
        let watch = |fd, events| libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let mut watched = vec![
            watch(self.output.as_raw_fd(), libc::POLLIN),
            watch(socket.as_raw_fd(), libc::POLLIN),
        ];
        if let Some(fd) = wake {
            watched.push(watch(fd, libc::POLLIN));
        }
        if !self.unsent.is_empty() {
            watched.push(watch(self.input.as_raw_fd(), libc::POLLOUT));
        }
        let left = until.saturating_duration_since(Instant::now());
        // Rounded up, else the last millisecond spins.
        let left = left.as_millis() as i32 + 1;
        // SAFETY: `watched` holds as many entries as it says.
        let ready = unsafe { libc::poll(watched.as_mut_ptr(), watched.len() as _, left) };
        let error = std::io::Error::last_os_error();
        if ready < 0 && error.kind() != ErrorKind::Interrupted {
            return Err(error.into());
        }
        Ok(())
    }

    pub(super) fn remove(&self) {
        clear_kept(&self.paths[0]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_line_claude_has_in_part_may_break_until_its_end() {
        let folder = tempfile::tempdir().unwrap();
        let mut pipes = Pipes::make(&folder.path().join("keep"), "one").unwrap();
        let (mut input, _output) = pipes.ends().unwrap();
        pipes.say(&json!("short")).unwrap();
        assert!(!pipes.may_break(), "it goes whole or not at all");
        pipes.flush().unwrap();
        assert!(!pipes.may_break() && pipes.rests());
        let mut taken = [0; 256];
        assert_eq!(input.read(&mut taken).unwrap(), "\"short\"\n".len());
        // Linux gives room by whole pages: into an empty pipe, the 3 bytes past them go last.
        pipes.say(&json!("x".repeat(512 * 1024))).unwrap();
        assert_eq!(pipes.unsent.len() % 4096, 3);
        assert!(pipes.may_break());
        pipes.flush().unwrap();
        while pipes.unsent.len() > WHOLE {
            assert!(input.read(&mut taken).unwrap() > 0);
            pipes.flush().unwrap();
        }
        // The rest is short, and still the end of a line Claude has in part.
        assert!(!pipes.unsent.is_empty() && pipes.may_break());
        while !pipes.unsent.is_empty() {
            assert!(input.read(&mut taken).unwrap() > 0);
            pipes.flush().unwrap();
        }
        assert!(!pipes.may_break() && pipes.rests());
    }
}
