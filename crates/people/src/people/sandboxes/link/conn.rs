//! Multiplexed sandbox link connection, channel leasing, ops, and pipe forwarding.

use super::Link;
use crate::people::sandboxes::report::{Down, Hello, Op, ToSandbox};
use crate::people::sandboxes::sockets;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    process::Child,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};
use vendetta_link::{Channels, MAX_LINE, Pipe, Pipes, SILENCE, Side, WRITE_DEADLINE, Writer};
use vendetta_protocol::Frame;
use vendetta_protocol_rt::Uncertain;

/// A call's answer: a result, the sandbox's error (certain), or an end of
/// the link or channel after the call was written (uncertain).
pub(super) enum Reply {
    Done(Value),
    Refused(String),
    Uncertain(String),
}

/// A request that was never written, as the link ended first, was full, or no
/// time was left: certainly not done.
#[derive(Debug)]
pub(super) struct Unwritten(pub(super) String);

impl std::fmt::Display for Unwritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unwritten {}

/// What carries a link: the runtime's exec stream, or a process whose
/// stdio is the pipe.
pub(super) enum Carrier {
    Process(Child),
    Stream(std::os::unix::net::UnixStream),
}

impl Carrier {
    /// Ends the pipe: the reporter inside reads the end of its input.
    fn end(&mut self) {
        match self {
            Self::Process(child) => {
                let _ = child.kill();
            }
            Self::Stream(stream) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
    }

    /// Ends it and reaps a process carrier; a stream has nothing to reap. What
    /// closed the link may not have ended it yet, and waits for its lock here.
    pub(super) fn reap(&mut self) {
        self.end();
        if let Self::Process(child) = self {
            let _ = child.wait();
        }
    }
}

/// What the link reads its reporter from.
pub(super) type Reading = Box<dyn std::io::Read + Send>;

pub(super) struct Conn {
    pub(super) carrier: Mutex<Carrier>,
    /// Lines for the writer thread, the only one that touches stdin, so no
    /// caller ever blocks on a reporter that stopped reading.
    pub(super) writer: Writer,
    /// Requests and ops awaiting their answer, by channel and id (channel 0: ops).
    pub(super) pending: Mutex<HashMap<(u32, u64), SyncSender<Reply>>>,
    /// Channels opened, said hello, and free for a call.
    pub(super) free: Mutex<Vec<u32>>,
    /// The numbers of the channels it opens.
    pub(super) numbers: Channels,
    next_id: AtomicU64,
    pub(super) closed: AtomicBool,
    pub(super) hello: Mutex<Option<Hello>>,
    /// Its agents read since it said hello: until then the snapshot is the
    /// last link's, whose agents may have died with the sandbox, so it does
    /// not read running.
    pub(super) fresh: AtomicBool,
    /// Connections to the proxy sockets, from inside the sandbox.
    pub(super) pipes: Arc<Pipes>,
    /// The sockets the reporter serves, by name, as last told.
    pub(super) served: Mutex<BTreeMap<String, PathBuf>>,
}

/// The tools report a sandbox is told (docs/protocol.md, "Harness tools"): its
/// one target's folder as it sees it, and the revision the tools plugin
/// delivered there. Sent when the link starts and whenever it changes, so
/// the sandbox's own harnesses register exactly that.
#[derive(Default)]
pub(super) struct ToolsPush {
    sent: Option<Value>,
    /// A refusal waits before it is tried again: an image that does not know the call.
    retry_at: Option<Instant>,
}

impl ToolsPush {
    pub(super) fn push(&mut self, link: &Link) {
        let Some(report) = link.tools_report() else {
            return;
        };
        if self.sent.as_ref() == Some(&report)
            || self.retry_at.is_some_and(|at| Instant::now() < at)
        {
            return;
        }
        // A host's sandbox is told once the files it reloads from are copied in.
        if !link.files_current() {
            return;
        }
        match link.call("tools_report", report.clone(), Duration::from_secs(5)) {
            Ok(_) => {
                self.sent = Some(report);
                self.retry_at = None;
            }
            Err(_) => self.retry_at = Some(Instant::now() + Duration::from_secs(5)),
        }
    }
}

/// Op ids live on this pseudo-channel in `pending`.
pub(super) const OPS: u32 = u32::MAX;

impl Conn {
    pub(super) fn new_fields(carrier: Carrier, writer: Writer, pipes: Arc<Pipes>) -> Self {
        Self {
            carrier: Mutex::new(carrier),
            writer,
            pending: Mutex::default(),
            free: Mutex::default(),
            numbers: Channels::new(Side::Dialer),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            hello: Mutex::new(None),
            fresh: AtomicBool::new(false),
            pipes,
            served: Mutex::default(),
        }
    }

    /// Queues one line. A reporter that stops reading backs the queue up,
    /// which closes the link rather than block the caller.
    pub(super) fn write(&self, down: &Down) -> Result<()> {
        self.send(down.to_vec()?)
    }

    fn send(&self, line: Vec<u8>) -> Result<()> {
        ensure!(
            !self.closed.load(Ordering::Acquire),
            "sandbox_unreachable: the sandbox's link ended"
        );
        if self.writer.send(line).is_err() {
            self.close();
            bail!("sandbox_unreachable: the sandbox stopped reading its link");
        }
        Ok(())
    }

    /// Queues a request's line. One that finds no room behind others as large
    /// is refused, and they go on: a reporter that stopped reading is found by
    /// its pings ([`Self::stalled`]).
    fn ask(&self, line: Vec<u8>) -> Result<()> {
        ensure!(
            !self.closed.load(Ordering::Acquire),
            "sandbox_unreachable: the sandbox's link ended"
        );
        self.writer.send(line).map_err(|_| {
            anyhow!("sandbox_busy: the sandbox's link is still sending what came before; try again")
        })
    }

    #[cfg(test)]
    pub(super) fn send_frame(&self, c: u32, frame: &Frame) -> Result<()> {
        self.send(vendetta_link::frame_line(c, &serde_json::to_vec(frame)?))
    }

    /// Whether the reporter stopped reading or answering.
    pub(super) fn stalled(&self) -> bool {
        self.writer.stalled(
            WRITE_DEADLINE,
            vendetta_protocol::deadline("LINK_SILENCE", SILENCE),
        )
    }

    /// Asks the reporter for a sign of life; its answer counts as reading.
    pub(super) fn ping(&self) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let _ = self.write(&Down::Other(ToSandbox::Op { id, op: Op::Ping }));
    }

    /// Fails every waiting call: they may have reached the sandbox, so
    /// their outcome is uncertain.
    pub(super) fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.carrier.lock().unwrap().end();
        self.pipes.shut_all();
        for (_, waiter) in self.pending.lock().unwrap().drain() {
            let _ = waiter.try_send(Reply::Uncertain("The sandbox's link ended".into()));
        }
    }

    pub(super) fn fail_channel(&self, c: u32, error: &str) {
        self.free.lock().unwrap().retain(|free| *free != c);
        let mut pending = self.pending.lock().unwrap();
        let keys: Vec<_> = pending
            .keys()
            .filter(|(channel, _)| *channel == c)
            .copied()
            .collect();
        for key in keys {
            if let Some(waiter) = pending.remove(&key) {
                // Written, then the channel ended: it may have run.
                let _ = waiter.try_send(Reply::Uncertain(error.to_owned()));
            }
        }
    }

    pub(super) fn wait(
        &self,
        key: (u32, u64),
        receiver: mpsc::Receiver<Reply>,
        timeout: Duration,
    ) -> Result<Value> {
        match receiver.recv_timeout(vendetta_protocol_rt::deadline::within(timeout)) {
            Ok(Reply::Done(value)) => Ok(value),
            Ok(Reply::Refused(error)) => Err(anyhow!(error)),
            Ok(Reply::Uncertain(error)) => Err(Uncertain(error).into()),
            Err(_) => {
                self.pending.lock().unwrap().remove(&key);
                Err(Uncertain("The sandbox did not answer in time".into()).into())
            }
        }
    }

    /// One request on channel `c`, which answers one at a time.
    pub(super) fn request(
        &self,
        c: u32,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let frame = Frame::Request {
            id,
            method: method.into(),
            params,
        };
        let line = vendetta_link::frame_line(c, &serde_json::to_vec(&frame)?);
        // Its newline fits too. A longer one would end the link, and every
        // stream of the sandbox's agents with it.
        ensure!(
            line.len() < MAX_LINE,
            "sandbox_unsupported: {method} is {} MiB, and a sandbox takes at most {} MiB at \
             once: send less, as with fewer or smaller pictures",
            line.len().div_ceil(1 << 20),
            MAX_LINE >> 20,
        );
        if vendetta_protocol_rt::deadline::within(timeout).is_zero() {
            let late = "sandbox_unreachable: no time was left to ask the sandbox; nothing was sent";
            return Err(Unwritten(late.into()).into());
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        self.pending.lock().unwrap().insert((c, id), sender);
        if let Err(error) = self.ask(line) {
            self.pending.lock().unwrap().remove(&(c, id));
            return Err(Unwritten(format!("{error:#}")).into());
        }
        self.wait((c, id), receiver, timeout)
    }

    /// Opens channel `c` and says hello on it. Nothing the caller asked for
    /// has been sent yet, so a failure here is certain.
    pub(super) fn open(&self, c: u32) -> Result<()> {
        self.write(&Down::Open { c })?;
        self.request(
            c,
            "hello",
            json!({"plugin": "sandbox-link", "protocol": vendetta_protocol::PROTOCOL}),
            Duration::from_secs(10),
        )
        .map(drop)
        .map_err(|error| {
            let _ = self.write(&Down::Close { c });
            certain(error)
        })
    }

    pub(super) fn lease(self: &Arc<Self>) -> Result<Lease> {
        let free = self.free.lock().unwrap().pop();
        let c = match free {
            Some(c) => c,
            None => {
                // Every channel is busy: each call holds one for at most its
                // deadline, so this one waits for none of them, and the calls
                // in flight go on.
                let c = self.numbers.allocate().context(
                    "sandbox_busy: every channel of the sandbox's link is in use; try again",
                )?;
                self.open(c)?;
                c
            }
        };
        Ok(Lease {
            conn: self.clone(),
            c,
            healthy: true,
        })
    }

    /// The reporter closed channel `c`: its number may be opened again.
    pub(super) fn closed_channel(&self, c: u32) {
        let free = self.free.lock().unwrap();
        if !free.contains(&c) {
            self.numbers.reuse(c);
        }
    }

    /// Tells the reporter the sockets `folders` hold now, when they changed.
    pub(super) fn serve(&self, folders: &sockets::Folders) {
        let found = sockets::scan(folders);
        let mut served = self.served.lock().unwrap();
        if *served == found {
            return;
        }
        let sockets = found.keys().cloned().collect();
        *served = found;
        let _ = self.write(&Down::Other(ToSandbox::Serve { sockets }));
    }

    /// A process inside connected to served socket `socket`: joined to the
    /// host's socket of that name, or refused.
    pub(super) fn connect(&self, s: u32, socket: &str) {
        let path = self.served.lock().unwrap().get(socket).cloned();
        let refuse = |error: &str| {
            let _ = self.write(&Down::Pipe(Pipe::Shut {
                s,
                error: Some(error.into()),
            }));
        };
        let Some(path) = path else {
            return refuse("No such socket");
        };
        if let Err(error) = self.pipes.accept(s) {
            return refuse(&format!("{error:#}"));
        }
        self.pipes.join(s, path, Vec::new());
    }

    pub(super) fn op(&self, op: Op) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::sync_channel(1);
        self.pending.lock().unwrap().insert((OPS, id), sender);
        if let Err(error) = self.write(&Down::Other(ToSandbox::Op { id, op })) {
            self.pending.lock().unwrap().remove(&(OPS, id));
            return Err(error);
        }
        self.wait((OPS, id), receiver, Duration::from_secs(15))
    }
}

/// A channel held for a sequence of calls; it returns to the pool unless a
/// call on it timed out or failed uncertainly.
pub struct Lease {
    conn: Arc<Conn>,
    c: u32,
    healthy: bool,
}

impl Lease {
    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let result = self.conn.request(self.c, method, params, timeout);
        if result.as_ref().is_err_and(vendetta_protocol_rt::uncertain) {
            self.healthy = false;
        }
        result
    }

    /// Whether every call on it was answered, so another may go on it.
    pub(super) fn healthy(&self) -> bool {
        self.healthy
    }

    /// Whether its link ended.
    pub(super) fn closed(&self) -> bool {
        self.conn.closed.load(Ordering::Acquire)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if self.healthy && !self.closed() {
            self.conn.free.lock().unwrap().push(self.c);
        } else {
            let _ = self.conn.write(&Down::Close { c: self.c });
            self.conn.fail_channel(self.c, "Channel closed");
        }
    }
}

/// A failure before anything was written: certain, whatever it says.
pub fn certain(error: anyhow::Error) -> anyhow::Error {
    if vendetta_protocol_rt::uncertain(&error) {
        anyhow!("{error:#}")
    } else {
        error
    }
}
