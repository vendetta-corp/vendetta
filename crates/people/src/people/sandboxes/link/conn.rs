//! Multiplexed sandbox link connection, channel leasing, ops, and pipe forwarding.

use super::Link;
use crate::people::sandboxes::report::{Down, Hello, Op, ToSandbox};
use crate::people::sandboxes::sockets;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};
use vendetta_link::{Channels, Pipe, Pipes, SILENCE, Side, WRITE_DEADLINE, Writer};
use vendetta_protocol::Frame;
use vendetta_protocol_rt::{Uncertain, child::LastingChild};

/// A call's answer: a result, the sandbox's error (certain), or an end of
/// the link or channel after the call was written (uncertain).
pub(super) enum Reply {
    Done(Value),
    Refused(String),
    Uncertain(String),
}

/// What carries a link: the runtime's exec stream, or a process whose
/// stdio is the pipe.
pub(super) enum Carrier {
    Process(LastingChild),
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

    /// Reaps a process carrier; a stream has nothing to reap.
    pub(super) fn reap(&mut self) {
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
        ensure!(!self.closed.load(Ordering::Acquire), "The link is down");
        if self.writer.send(line).is_err() {
            self.close();
            bail!("sandbox_unreachable: the sandbox stopped reading its link");
        }
        Ok(())
    }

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

    /// The reporter closed channel `c`: what waits on it fails, and what its holder asks
    /// later is not sent. One step under the pool's and the calls' locks, so nothing comes in
    /// between.
    pub(super) fn channel_closed(&self, c: u32, error: &str) {
        let mut free = self.free.lock().unwrap();
        let mut pending = self.pending.lock().unwrap();
        self.numbers.closed(c);
        if let Some(at) = free.iter().position(|free| *free == c) {
            free.swap_remove(at);
            self.numbers.let_go(c);
        }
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
        let (sender, receiver) = mpsc::sync_channel(1);
        {
            let mut pending = self.pending.lock().unwrap();
            ensure!(
                !self.numbers.is_closed(c),
                "sandbox_unreachable: the sandbox closed the connection; try again"
            );
            pending.insert((c, id), sender);
        }
        let frame = Frame::Request {
            id,
            method: method.into(),
            params,
        };
        if let Err(error) = self.send_frame(c, &frame) {
            self.pending.lock().unwrap().remove(&(c, id));
            // Not written: certainly not done.
            return Err(error);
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
            self.let_go(c);
            certain(error)
        })
    }

    /// Closes channel `c` and lets its number go behind the close: whoever has it next opens it
    /// after that. Also one the reporter said is closed: that may have been of the number's
    /// channel before, which an earlier version tells twice, and this one is open there still.
    fn let_go(&self, c: u32) {
        let _ = self.write(&Down::Close { c });
        self.numbers.let_go(c);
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
/// call on it timed out or failed uncertainly, or the reporter closed it.
pub struct Lease {
    conn: Arc<Conn>,
    pub(super) c: u32,
    healthy: bool,
}

impl Lease {
    pub(super) fn conn(&self) -> &Arc<Conn> {
        &self.conn
    }

    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let result = self.conn.request(self.c, method, params, timeout);
        if result.as_ref().is_err_and(vendetta_protocol_rt::uncertain) {
            self.healthy = false;
        }
        result
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        {
            let mut free = self.conn.free.lock().unwrap();
            if self.healthy
                && !self.conn.closed.load(Ordering::Acquire)
                && !self.conn.numbers.is_closed(self.c)
            {
                free.push(self.c);
                return;
            }
        }
        self.conn.let_go(self.c);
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
