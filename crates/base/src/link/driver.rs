//! WebSocket link event loop and per-pass driver.

use super::{Lines, Link, wire::Line, wire::Own};
use anyhow::{Context, Result, ensure};
use std::{
    io::{ErrorKind, Read, Write},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

/// Whether a socket operation only has to wait: its timeout passed.
fn waits(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

/// Runs a link on `socket` until it ends: queued lines out, the peer's in,
/// pings both ways. `own` takes the link's own lines; `tick` runs between
/// reads and ends the link when it returns false. Between reads the loop
/// waits on `fd`, the socket's descriptor, and on a line being queued, at
/// most `idle`, which is how often `tick` runs while nothing comes. The
/// socket's read and write timeouts must be short: a read is tried once
/// `fd` is readable or right after one that read a message.
/// A write the peer is not reading yet waits in the socket's buffer while
/// this end goes on reading, so two ends with much to send never wait on
/// each other; the link ends only when the peer reads nothing for
/// [`vendetta_link::WRITE_DEADLINE`].
pub fn drive<S: Read + Write>(
    socket: &mut WebSocket<S>,
    fd: std::os::fd::RawFd,
    idle: Duration,
    link: &Arc<Link>,
    lines: &Lines,
    own: impl FnMut(Own) -> Result<()>,
    tick: impl FnMut() -> Result<bool>,
) -> Result<()> {
    let (result, _) = drive_inner(
        socket,
        DriveTarget {
            fd,
            idle,
            link,
            lines,
            suspend_pipes: false,
        },
        own,
        tick,
    );
    result
}

/// Like [`drive`], but suspends resumable pipes instead of shutting them when
/// the link ends or [`Link::request_suspend`] is called.
pub fn drive_suspending<S: Read + Write>(
    socket: &mut WebSocket<S>,
    fd: std::os::fd::RawFd,
    idle: Duration,
    link: &Arc<Link>,
    lines: &Lines,
    own: impl FnMut(Own) -> Result<()>,
    tick: impl FnMut() -> Result<bool>,
) -> (Result<()>, Vec<vendetta_link::pipes::SuspendedPipe>) {
    drive_inner(
        socket,
        DriveTarget {
            fd,
            idle,
            link,
            lines,
            suspend_pipes: true,
        },
        own,
        tick,
    )
}

struct DriveTarget<'a> {
    fd: std::os::fd::RawFd,
    idle: Duration,
    link: &'a Arc<Link>,
    lines: &'a Lines,
    suspend_pipes: bool,
}

fn drive_inner<S: Read + Write>(
    socket: &mut WebSocket<S>,
    target: DriveTarget<'_>,
    mut own: impl FnMut(Own) -> Result<()>,
    mut tick: impl FnMut() -> Result<bool>,
) -> (Result<()>, Vec<vendetta_link::pipes::SuspendedPipe>) {
    use std::os::fd::AsRawFd;
    let DriveTarget {
        fd,
        idle,
        link,
        lines,
        suspend_pipes,
    } = target;
    let idle_ms = i32::try_from(idle.as_millis()).unwrap_or(i32::MAX);
    let mut driver = Driver::new();
    // A first pass reads at once: the peer may have spoken already.
    let mut readable = true;
    let result = loop {
        let write = match driver.pass(socket, link, lines, readable, &mut own, &mut tick) {
            Err(error) => break Err(error),
            Ok(Pass::Ended) => break Ok(()),
            Ok(Pass::Busy) => {
                readable = true;
                continue;
            }
            Ok(Pass::Wait { write }) => write,
        };
        // Wait for the peer, a line queued, or room to write once stalled.
        let mut fds = [
            libc::pollfd {
                fd,
                events: libc::POLLIN | if write { libc::POLLOUT } else { 0 },
                revents: 0,
            },
            libc::pollfd {
                fd: link.wake.0.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let queued = !write && link.queued.load(Ordering::Acquire) > 0;
        // SAFETY: two valid pollfds, for the length given.
        unsafe { libc::poll(fds.as_mut_ptr(), 2, if queued { 0 } else { idle_ms }) };
        readable = fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0;
    };
    let suspended = if suspend_pipes {
        link.suspend()
    } else {
        link.close();
        Vec::new()
    };
    (result, suspended)
}

/// What a pass of a link left it waiting on.
pub enum Pass {
    /// The link ended, its peer closing it or `tick` ending it.
    Ended,
    /// It read a message: more may be buffered past the socket, so the next
    /// pass reads without waiting.
    Busy,
    /// For the socket to be readable, or writable when `write` (its peer
    /// has not read what is queued), a line to be queued, or the next tick.
    Wait { write: bool },
}

/// A link's loop between passes, which [`drive`] runs on its own thread
/// and a poller can run a pass at a time ([`Self::pass`]), waking on the
/// socket's descriptor and [`Link::wake_fd`].
pub struct Driver {
    silence: Duration,
    heard: Instant,
    pinged: Instant,
    /// Since when queued bytes have waited for the peer to read them.
    stalled: Option<Instant>,
}

impl Default for Driver {
    fn default() -> Self {
        Self::new()
    }
}

impl Driver {
    pub fn new() -> Self {
        Self {
            silence: super::wire::silence(),
            heard: Instant::now(),
            pinged: Instant::now(),
            stalled: None,
        }
    }

    /// One pass: queued lines out, at most one message in when `readable`,
    /// a ping when one is due, then `tick`. The socket's read and write
    /// timeouts must be short: a read is tried only when `readable`.
    /// A write the peer is not reading yet waits in the socket's buffer while
    /// this end goes on reading, so two ends with much to send never wait on
    /// each other; the link ends only when the peer reads nothing for
    /// [`vendetta_link::WRITE_DEADLINE`].
    pub fn pass<S: Read + Write>(
        &mut self,
        socket: &mut WebSocket<S>,
        link: &Arc<Link>,
        lines: &Lines,
        readable: bool,
        own: &mut impl FnMut(Own) -> Result<()>,
        tick: &mut impl FnMut() -> Result<bool>,
    ) -> Result<Pass> {
        // Every wake is for lines this pass takes.
        while (&link.wake.0)
            .read(&mut [0; 256])
            .is_ok_and(|read| read > 0)
        {}
        if link.suspending.load(Ordering::Acquire) {
            if self.stalled.is_none() {
                while let Some(line) = lines.try_recv() {
                    if socket
                        .write(Message::text(String::from_utf8(line)?))
                        .is_err()
                    {
                        break;
                    }
                }
                let _ = socket.flush();
            }
            return Ok(Pass::Ended);
        }
        ensure!(!link.closed(), "The link was closed");
        self.write(socket, lines)?;
        let mut busy = false;
        if readable {
            match socket.read() {
                Ok(Message::Text(text)) => {
                    self.heard = Instant::now();
                    link.hear();
                    busy = true;
                    let line = Line::parse(text.as_bytes()).context("Invalid link line")?;
                    match link.received(line)? {
                        Some(Own::Ping) => link.send(&Line::Other(Own::Pong))?,
                        Some(Own::Pong) => {}
                        Some(other) => own(other)?,
                        None => {}
                    }
                }
                Ok(Message::Close(_)) => return Ok(Pass::Ended),
                Ok(_) => {
                    self.heard = Instant::now();
                    link.hear();
                    busy = true;
                }
                Err(tungstenite::Error::Io(error)) if waits(&error) => {}
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    return Ok(Pass::Ended);
                }
                Err(error) => return Err(error.into()),
            }
        }
        ensure!(
            self.heard.elapsed() < self.silence,
            "The other side went silent"
        );
        if self.pinged.elapsed() >= super::wire::ping_every() {
            self.pinged = Instant::now();
            link.send(&Line::Other(Own::Ping))?;
        }
        if !tick()? {
            return Ok(Pass::Ended);
        }
        Ok(if busy {
            Pass::Busy
        } else {
            Pass::Wait {
                write: self.stalled.is_some(),
            }
        })
    }

    /// Lines queued for the peer, without reading: what a pass does first,
    /// and all a turn does that only has lines to send. Whether the socket
    /// waits for its peer to read ([`Pass::Wait`]'s `write`); none when the
    /// link is ending, for [`Self::pass`] to end it.
    pub fn send<S: Read + Write>(
        &mut self,
        socket: &mut WebSocket<S>,
        link: &Arc<Link>,
        lines: &Lines,
    ) -> Result<Option<bool>> {
        if link.closed() {
            return Ok(None);
        }
        while (&link.wake.0)
            .read(&mut [0; 256])
            .is_ok_and(|read| read > 0)
        {}
        self.write(socket, lines)?;
        Ok(Some(self.stalled.is_some()))
    }

    fn write<S: Read + Write>(&mut self, socket: &mut WebSocket<S>, lines: &Lines) -> Result<()> {
        // Queue more only while the socket takes what is queued: a
        // peer slow to read holds its lines here, where the queue's
        // bound applies, never blocking this loop's reads.
        if self.stalled.is_none() {
            while let Some(line) = lines.try_recv() {
                match socket.write(Message::text(String::from_utf8(line)?)) {
                    Ok(()) => {}
                    Err(tungstenite::Error::Io(error)) if waits(&error) => {
                        // Kept in the socket's buffer, sent by a later flush.
                        self.stalled.get_or_insert_with(Instant::now);
                        break;
                    }
                    Err(error) => return Err(error.into()),
                }
            }
        }
        match socket.flush() {
            Ok(()) => self.stalled = None,
            Err(tungstenite::Error::Io(error)) if waits(&error) => {
                self.stalled.get_or_insert_with(Instant::now);
            }
            Err(error) => return Err(error.into()),
        }
        ensure!(
            self.stalled
                .is_none_or(|since| since.elapsed() < vendetta_link::WRITE_DEADLINE),
            "The other side read nothing for {} s",
            vendetta_link::WRITE_DEADLINE.as_secs()
        );
        Ok(())
    }
}
