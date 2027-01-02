//! One worker ↔ coordinator link, as either end runs it, over
//! `crates/link`'s envelope: channels this end opens to call the other
//! (`lease`), channels the other opens into this end, each served by a local
//! stream of control frames (`accept`), events on channel 0 both ways, and
//! pipes, each a connection to one of the coordinator's proxies
//! (`proxies.rs`), windowed as `vendetta_link::pipes` carries them.
//! One thread owns the WebSocket ([`drive`]); everything else queues lines.

pub mod agents;
mod calls;
mod driver;
mod forward;
pub mod lists;
pub mod offers;
pub mod settled;
#[cfg(test)]
mod tests;
pub mod wire;

pub use calls::{
    Calls, Handler, SCHEDULE_TIME, ask, ask_coordinator, coordinator_call, link, linked, schedules,
    set_link,
};
pub use driver::{Driver, Pass, drive, drive_suspending};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Write,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};
use vendetta_link::{Channels, EVENTS, Pipe, Pipes, Side, pipes::SuspendedPipe};
use vendetta_protocol::{
    Event, Frame,
    rpc::coordinator::{COORDINATOR_UNREACHABLE, LINK_PROTOCOL},
};
use vendetta_protocol_rt::Uncertain;
use wire::{Line, Own};

/// Lines queued for the peer at most; past it, the link closes.
const QUEUED: usize = 4096;
/// Bytes queued for the peer at most, as lines run up to
/// [`vendetta_link::MAX_LINE`]: a few of the largest fit, and a peer slow to
/// read costs this end no more memory than this before the link closes.
const QUEUED_BYTES: usize = 128 * 1024 * 1024;
/// A channel's local reader that takes nothing this long loses the channel:
/// the link's one thread writes to it, and never waits longer on one.
const LOCAL_WRITE: Duration = Duration::from_secs(5);
/// Connections to the coordinator's proxies open at once on one link: as
/// many as a worker's target takes of both (`plugins/claude-proxy`).
pub(crate) const PIPES: usize = 768;

/// How long the other end has to answer a channel's hello.
/// `VENDETTA_TEST_LINK_HELLO_MS` in a test.
fn hello_time() -> Duration {
    vendetta_protocol::deadline("LINK_HELLO", Duration::from_secs(10))
}

/// A call that was never sent: the link is down, or the other end gave its
/// channel no hello. In the words of a worker, whose other end is the
/// coordinator; there it is a worker (`route.rs`, which says so).
#[derive(Debug)]
pub struct Unsent(String);

impl Unsent {
    pub fn why(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Unsent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{COORDINATOR_UNREACHABLE}: {}", self.0)
    }
}

impl std::error::Error for Unsent {}

enum Reply {
    Done(Value),
    Refused(String),
    Uncertain(String),
}

/// Opens a local stream for a channel the peer opened: control frames in
/// and out, as a connection to a control socket carries.
pub type Accept = Box<dyn Fn() -> Result<UnixStream> + Send + Sync>;
/// An event from the peer, on channel 0.
pub(crate) type OnEvent = Box<dyn Fn(Event) + Send + Sync>;

/// The lines a link queued for its peer, in order, as [`drive`] takes them.
pub struct Lines {
    lines: Receiver<Vec<u8>>,
    queued: Arc<AtomicUsize>,
}

impl Lines {
    fn taken(&self, line: Vec<u8>) -> Vec<u8> {
        self.queued.fetch_sub(line.len(), Ordering::AcqRel);
        line
    }

    pub fn try_recv(&self) -> Option<Vec<u8>> {
        self.lines.try_recv().ok().map(|line| self.taken(line))
    }

    /// The next line, waiting for one; none once the link is gone.
    #[cfg(test)]
    pub fn recv(&self) -> Option<Vec<u8>> {
        self.lines.recv().ok().map(|line| self.taken(line))
    }
}

pub struct Link {
    out: SyncSender<Vec<u8>>,
    /// Bytes of the lines in `out`, bounded by `bound`.
    queued: Arc<AtomicUsize>,
    bound: usize,
    channels: Channels,
    pending: Mutex<HashMap<(u32, u64), SyncSender<Reply>>>,
    next_id: AtomicU64,
    closed: AtomicBool,
    suspending: AtomicBool,
    /// The link protocol both ends speak.
    protocol: AtomicU32,
    /// The peer's channels into this end: the local stream serving each.
    served: Mutex<HashMap<u32, UnixStream>>,
    /// Channels this end opened as streams ([`Link::open_stream`]): the far
    /// end of each. Its reader holds the number until its last line is read.
    streams: Mutex<HashMap<u32, UnixStream>>,
    accept: Accept,
    on_event: OnEvent,
    seq: AtomicU64,
    /// Lines and pings heard from the peer.
    heard: AtomicU64,
    /// When it was last heard, and last asked whether it is there
    /// ([`Self::answers`]), in milliseconds from `began`.
    began: Instant,
    heard_ms: AtomicU64,
    asked_ms: AtomicU64,
    /// It was heard since it was asked.
    answered: AtomicBool,
    /// `heard` when a channel's hello went unanswered: nothing more is asked of a peer that
    /// hangs until it is heard again, so it costs each caller nothing.
    hung: Mutex<Option<u64>>,
    /// Connections to the coordinator's proxies, the worker's end opening them.
    pipes: Arc<Pipes>,
    /// Written whenever a line is queued, so [`drive`] sends it at once
    /// rather than at its next look up from the socket.
    wake: (UnixStream, UnixStream),
    /// The local streams of its channels, read by one thread.
    forwards: Arc<forward::Forwards>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.forwards.poke();
    }
}

impl Link {
    pub fn new(side: Side, accept: Accept, on_event: OnEvent) -> (Arc<Self>, Lines) {
        Self::bounded(side, accept, on_event, QUEUED_BYTES)
    }

    fn bounded(side: Side, accept: Accept, on_event: OnEvent, bound: usize) -> (Arc<Self>, Lines) {
        let (out, lines) = mpsc::sync_channel(QUEUED);
        let queued = Arc::new(AtomicUsize::new(0));
        let wake = UnixStream::pair().expect("a socket pair");
        for end in [&wake.0, &wake.1] {
            end.set_nonblocking(true).expect("a nonblocking socket");
        }
        (
            Arc::new_cyclic(|this: &std::sync::Weak<Self>| Self {
                out,
                queued: queued.clone(),
                bound,
                channels: Channels::new(side),
                pending: Mutex::default(),
                next_id: AtomicU64::new(1),
                closed: AtomicBool::new(false),
                suspending: AtomicBool::new(false),
                protocol: AtomicU32::new(LINK_PROTOCOL),
                served: Mutex::default(),
                streams: Mutex::default(),
                accept,
                on_event,
                seq: AtomicU64::new(0),
                heard: AtomicU64::new(0),
                began: Instant::now(),
                heard_ms: AtomicU64::new(0),
                asked_ms: AtomicU64::new(0),
                answered: AtomicBool::new(false),
                hung: Mutex::default(),
                pipes: {
                    let this = this.clone();
                    Pipes::with_most(
                        side,
                        Box::new(move |pipe| {
                            this.upgrade()
                                .is_some_and(|link| link.send(&Line::Pipe(pipe)).is_ok())
                        }),
                        PIPES,
                    )
                },
                wake,
                forwards: Arc::new(forward::Forwards::new().expect("a link's channel reader")),
            }),
            Lines { lines, queued },
        )
    }

    /// Its ends agreed on link protocol `protocol`: the newest until told.
    pub fn agreed(&self, protocol: u32) {
        self.protocol.store(protocol, Ordering::Release);
    }

    pub fn protocol(&self) -> u32 {
        self.protocol.load(Ordering::Acquire)
    }

    pub fn resumable_pipes(&self) -> bool {
        self.protocol() >= 7
    }

    /// Readable whenever a line is queued, until the next [`Driver::pass`].
    pub fn wake_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        std::os::fd::AsFd::as_fd(&self.wake.0)
    }

    /// Lines are queued for the peer.
    pub fn has_queued(&self) -> bool {
        self.queued.load(Ordering::Acquire) > 0
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire) || self.suspending.load(Ordering::Acquire)
    }

    fn send_bytes(&self, line: Vec<u8>) -> Result<()> {
        ensure!(!self.closed(), Unsent("the link is down".into()));
        let size = line.len();
        let queued = self.queued.fetch_add(size, Ordering::AcqRel) + size;
        if queued > self.bound || self.out.try_send(line).is_err() {
            self.queued.fetch_sub(size, Ordering::AcqRel);
            if self.resumable_pipes() {
                self.request_suspend();
            } else {
                self.close();
            }
            bail!(Unsent("the link stopped reading".into()));
        }
        // Full, it is awake already.
        let _ = (&self.wake.1).write(&[0]);
        Ok(())
    }

    pub fn send(&self, line: &Line) -> Result<()> {
        self.send_bytes(line.to_vec()?)
    }

    fn send_frame(&self, c: u32, frame: &Frame) -> Result<()> {
        self.send_bytes(vendetta_link::frame_line(c, &serde_json::to_vec(frame)?))
    }

    /// Tells the peer of an event, on channel 0.
    pub fn event(&self, event: &Event) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.send_frame(
            EVENTS,
            &Frame::Event {
                seq,
                event: event.clone(),
            },
        );
    }

    /// Ends the link: every waiting call is uncertain, every served channel shut.
    pub fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.close_channels();
        self.pipes.shut_all();
    }

    /// Signals [`drive_suspending`] to wake and exit for handover/relink.
    pub fn request_suspend(&self) {
        self.suspending.store(true, Ordering::Release);
        let _ = (&self.wake.1).write(&[0]);
    }

    /// Suspends the link for handover/relink: closes channels and pending
    /// calls as [`Self::close`], but suspends resumable pipes without shutting
    /// their local sockets.
    pub fn suspend(&self) -> Vec<SuspendedPipe> {
        if !self.resumable_pipes() {
            self.close();
            return Vec::new();
        }
        if self.closed.swap(true, Ordering::AcqRel) {
            return Vec::new();
        }
        self.close_channels();
        self.pipes.suspend_all()
    }

    fn close_channels(&self) {
        for (_, waiter) in self.pending.lock().unwrap().drain() {
            let _ = waiter.try_send(Reply::Uncertain("The coordinator's link ended".into()));
        }
        for (_, stream) in self.served.lock().unwrap().drain() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        for (_, stream) in self.streams.lock().unwrap().drain() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        self.channels.clear();
    }

    /// Carries `stream`, a local connection, to the peer's `socket` of
    /// proxy target `target`: a pipe of this end's, which the peer joins to
    /// its socket of that name or shuts. Refused, the stream ends.
    pub fn open_pipe(&self, target: &str, socket: &str, stream: UnixStream) -> Result<()> {
        self.try_open_pipe(target, socket, stream)
            .map_err(|(_, error)| error)
    }

    /// Like [`Self::open_pipe`], returning `stream` if the link could not send
    /// the connect line so the caller can wait for a relink and retry.
    pub fn try_open_pipe(
        &self,
        target: &str,
        socket: &str,
        stream: UnixStream,
    ) -> std::result::Result<(), (UnixStream, anyhow::Error)> {
        let opened = if self.resumable_pipes() {
            vendetta_protocol_rt::process::uuid().and_then(|id| {
                let s =
                    self.pipes
                        .open_resumable(id.clone(), target.to_owned(), socket.to_owned())?;
                Ok((s, Some(id)))
            })
        } else {
            self.pipes.open().map(|s| (s, None))
        };
        let (s, id) = match opened {
            Ok(pair) => pair,
            Err(error) => return Err((stream, error)),
        };
        let told = self.send(&Line::Other(Own::Connect {
            s,
            target: target.to_owned(),
            socket: socket.to_owned(),
            id,
        }));
        if let Err(error) = told {
            self.pipes.shut(s, None, false);
            return Err((stream, error));
        }
        self.pipes.start(s, stream);
        Ok(())
    }

    /// Resumes previously suspended opener pipes over this new link.
    pub fn resume_pipes(&self, pipes: Vec<SuspendedPipe>) {
        for pipe in pipes {
            let id = pipe.id.clone();
            let rx_written = pipe.rx_written;
            let wrote_eof = pipe.wrote_eof;
            let Ok(s) = self.pipes.open_resuming(pipe) else {
                continue;
            };
            if self
                .send(&Line::Other(Own::ResumePipe {
                    s,
                    id,
                    rx_written,
                    wrote_eof,
                }))
                .is_err()
            {
                self.pipes.shut(s, None, false);
            }
        }
    }

    /// Completes resuming an opener pipe once the peer answers [`Own::ResumedPipe`].
    pub fn finish_resume_open(&self, s: u32, rx_written: u64, wrote_eof: bool) {
        self.pipes.finish_resume_open(s, rx_written, wrote_eof);
    }

    /// Resumes an accepted pipe from a previous link session.
    pub fn resume_accepted(&self, s: u32, suspended: SuspendedPipe, peer_rx: u64, peer_weof: bool) {
        match self.pipes.resume_accept(s, suspended, peer_rx, peer_weof) {
            Ok((rx_written, wrote_eof)) => {
                if self
                    .send(&Line::Other(Own::ResumedPipe {
                        s,
                        rx_written,
                        wrote_eof,
                    }))
                    .is_err()
                {
                    self.pipes.shut(s, None, false);
                    return;
                }
                self.pipes.start_resumed_accept(s, peer_weof);
            }
            Err(error) => self.refuse_pipe(s, &format!("{error:#}")),
        }
    }

    /// The peer's pipe `s`, accepted and joined to `stream`, a connection of
    /// this side's own, resumable as [`Self::join_pipe_resumable`].
    pub fn join_pipe_stream(
        self: &Arc<Self>,
        s: u32,
        id: Option<String>,
        target: &str,
        socket: &str,
        stream: UnixStream,
    ) {
        let accepted = match id.filter(|_| self.resumable_pipes()) {
            Some(id) => self
                .pipes
                .accept_resumable(s, id, target.to_owned(), socket.to_owned()),
            None => self.pipes.accept(s),
        };
        match accepted {
            Ok(()) => self.pipes.start(s, stream),
            Err(error) => self.refuse_pipe(s, &format!("{error:#}")),
        }
    }

    /// The peer's pipe `s`, joined to the local socket at `path`; none, or
    /// one that does not answer, shuts it with the reason.
    pub fn join_pipe(self: &Arc<Self>, s: u32, path: Option<PathBuf>) {
        self.join_pipe_resumable(s, None, "", "", path);
    }

    /// Like [`Self::join_pipe`], tagging the pipe with `id` when present so it
    /// can survive link or process restarts.
    pub fn join_pipe_resumable(
        self: &Arc<Self>,
        s: u32,
        id: Option<String>,
        target: &str,
        socket: &str,
        path: Option<PathBuf>,
    ) {
        let refuse = |error: String| {
            let _ = self.send(&Line::Pipe(Pipe::Shut {
                s,
                error: Some(error),
            }));
        };
        let Some(path) = path else {
            return refuse("No such socket".into());
        };
        let accepted = match id.filter(|_| self.resumable_pipes()) {
            Some(id) => self
                .pipes
                .accept_resumable(s, id, target.to_owned(), socket.to_owned()),
            None => self.pipes.accept(s),
        };
        if let Err(error) = accepted {
            return refuse(format!("{error:#}"));
        }
        self.pipes.join(s, path, Vec::new());
    }

    /// The peer's pipe `s`, accepted at once, then joined to the local
    /// socket at `path` once `header` is written to it: what the socket's
    /// server reads first is this side's.
    pub fn join_pipe_with(self: &Arc<Self>, s: u32, path: PathBuf, header: Vec<u8>) {
        if let Err(error) = self.pipes.accept(s) {
            return self.refuse_pipe(s, &format!("{error:#}"));
        }
        self.pipes.join(s, path, header);
    }

    /// The peer's pipe `s`, joined to `stream`, a local end this side made.
    pub fn join_stream(self: &Arc<Self>, s: u32, stream: UnixStream) {
        if let Err(error) = self.pipes.accept(s) {
            self.refuse_pipe(s, &format!("{error:#}"));
            return;
        }
        self.pipes.start(s, stream);
    }

    /// Shuts the peer's pipe `s` with `error`, never joined.
    pub fn refuse_pipe(&self, s: u32, error: &str) {
        let _ = self.send(&Line::Pipe(Pipe::Shut {
            s,
            error: Some(error.to_owned()),
        }));
    }

    /// Pipes open now, either end's.
    #[cfg(test)]
    pub fn pipes(&self) -> usize {
        self.pipes.len()
    }

    /// The peer closed the own channel `c`: what waits on it fails, and what its holder
    /// asks later is not sent. One step under the calls' lock, so no call comes in between.
    fn channel_closed(&self, c: u32, error: &str) {
        let mut pending = self.pending.lock().unwrap();
        self.channels.closed(c);
        let keys: Vec<_> = pending
            .keys()
            .filter(|(channel, _)| *channel == c)
            .copied()
            .collect();
        for key in keys {
            if let Some(waiter) = pending.remove(&key) {
                let _ = waiter.try_send(Reply::Uncertain(error.to_owned()));
            }
        }
    }

    fn request(&self, c: u32, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::sync_channel(1);
        {
            let mut pending = self.pending.lock().unwrap();
            ensure!(
                !self.channels.is_closed(c),
                Unsent("the other side closed the connection; try again".into())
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
            return Err(error);
        }
        match receiver.recv_timeout(vendetta_protocol_rt::deadline::within(timeout)) {
            Ok(Reply::Done(value)) => Ok(value),
            Ok(Reply::Refused(error)) => Err(anyhow!(error)),
            Ok(Reply::Uncertain(error)) => Err(Uncertain(error).into()),
            Err(_) => {
                self.pending.lock().unwrap().remove(&(c, id));
                Err(Uncertain("The other side did not answer in time".into()).into())
            }
        }
    }

    /// A channel of this end's, said hello on, for a sequence of calls.
    pub fn lease(self: &Arc<Self>) -> Result<Lease> {
        self.lease_for_caller(false)
    }

    /// The peer said something.
    pub fn hear(&self) {
        self.heard.fetch_add(1, Ordering::AcqRel);
        self.heard_ms.store(self.now_ms(), Ordering::Release);
        if self.asked_ms.swap(0, Ordering::AcqRel) != 0 {
            self.answered.store(true, Ordering::Release);
        }
    }

    fn now_ms(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    /// Whether the peer was heard within `fresh`. If not it is asked, once
    /// each `fresh` until it is heard: a peer that hangs, or that the network
    /// lost, keeps its link up until its silence ends it.
    pub fn answers(&self, fresh: Duration) -> bool {
        let (now, fresh) = (self.now_ms(), fresh.as_millis() as u64);
        if now.saturating_sub(self.heard_ms.load(Ordering::Acquire)) < fresh {
            return true;
        }
        let asked = self.asked_ms.load(Ordering::Acquire);
        if asked == 0 || now.saturating_sub(asked) >= fresh {
            self.asked_ms.store(now.max(1), Ordering::Release);
            let _ = self.send(&Line::Other(Own::Ping));
        }
        false
    }

    /// Whether the peer was heard since [`Self::answers`] asked it, once.
    pub fn answered(&self) -> bool {
        self.answered.swap(false, Ordering::AcqRel)
    }

    /// The peer left a hello unanswered.
    pub fn unanswered(&self) {
        *self.hung.lock().unwrap() = Some(self.heard.load(Ordering::Acquire));
    }

    /// Whether the peer left a hello unanswered and was not heard since.
    pub fn hangs(&self) -> bool {
        *self.hung.lock().unwrap() == Some(self.heard.load(Ordering::Acquire))
    }

    /// A channel of this end's, said hello on, noting whether the caller is
    /// an owner worker. [`Unsent`] when no hello came back.
    pub fn lease_for_caller(self: &Arc<Self>, owner_caller: bool) -> Result<Lease> {
        self.lease_saying(match owner_caller {
            true => json!({
                "plugin": "coordinator-link",
                "protocol": vendetta_protocol::PROTOCOL,
                "owner_caller": true,
            }),
            false => {
                json!({"plugin": "coordinator-link", "protocol": vendetta_protocol::PROTOCOL})
            }
        })
    }

    /// A channel to a worker with the rights its own `plugin` would have there,
    /// for whole calls of what that worker runs itself.
    pub fn lease_of_plugin(self: &Arc<Self>, plugin: &str) -> Result<Lease> {
        self.lease_saying(json!({
            "plugin": format!("relay:{plugin}"),
            "protocol": vendetta_protocol::PROTOCOL,
            "whole": true,
        }))
    }

    fn lease_saying(self: &Arc<Self>, hello: Value) -> Result<Lease> {
        ensure!(
            self.closed() || !self.hangs(),
            Unsent("The other side did not answer in time".into())
        );
        let c = self
            .channels
            .allocate()
            .context("coordinator_busy: every channel of the link is in use; try again")?;
        let lease = Lease {
            link: self.clone(),
            c,
        };
        self.send(&Line::Open { c })?;
        let (began, whole) = (Instant::now(), hello_time());
        self.request(c, "hello", hello, whole).map_err(|error| {
            match error.downcast::<Uncertain>() {
                Ok(unanswered) => {
                    // A caller with less time left says nothing of the peer.
                    if began.elapsed() >= whole {
                        self.unanswered();
                    }
                    Unsent(unanswered.0).into()
                }
                Err(error) => error,
            }
        })?;
        Ok(lease)
    }

    /// A channel of this end's as a local stream of control frames: what is
    /// written to it goes to the peer, what the peer sends comes out of it,
    /// events included. Closing the stream closes the channel; the channel's
    /// or the link's end shuts the stream.
    pub fn open_stream(self: &Arc<Self>) -> Result<UnixStream> {
        let (near, far) = UnixStream::pair()?;
        far.set_write_timeout(Some(LOCAL_WRITE))?;
        let reader = far.try_clone()?;
        let c = self
            .channels
            .allocate()
            .context("coordinator_busy: every channel of the link is in use; try again")?;
        self.streams.lock().unwrap().insert(c, far);
        let opened = self.send(&Line::Open { c }).and_then(|()| {
            let kind = forward::Kind::Opened { c };
            Ok(self.forwards.add(self, kind, reader)?)
        });
        if let Err(error) = opened {
            self.stream_ended(c);
            return Err(error);
        }
        Ok(near)
    }

    /// The stream on the own channel `c` is read to its end: the channel closes, unless the
    /// peer or the link closed it, and its number is let go.
    fn stream_ended(&self, c: u32) {
        let open = self.streams.lock().unwrap().remove(&c).is_some();
        if open {
            let _ = self.send(&Line::Close { c });
        }
        self.channels.let_go(c);
    }

    /// One line from the peer; the link's own lines go back to the caller.
    pub fn received(self: &Arc<Self>, line: Line) -> Result<Option<Own>> {
        match line {
            Line::Other(own) => return Ok(Some(own)),
            Line::Open { c } => {
                if let Err(error) = self.open_served(c) {
                    self.send(&Line::Closed {
                        c,
                        error: Some(format!("{error:#}")),
                    })?;
                }
            }
            Line::Frame { c, frame } => {
                let stream = self
                    .streams
                    .lock()
                    .unwrap()
                    .get(&c)
                    .and_then(|stream| stream.try_clone().ok());
                if let Some(mut stream) = stream {
                    let written = stream
                        .write_all(frame.get().as_bytes())
                        .and_then(|()| stream.write_all(b"\n"));
                    if written.is_err()
                        && let Some(stream) = self.streams.lock().unwrap().remove(&c)
                    {
                        // Before its reader sees the end and lets the number go.
                        let told = self.send(&Line::Close { c });
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        told?;
                    }
                } else if self.channels.ours(c) && c != EVENTS {
                    let frame: Frame =
                        serde_json::from_str(frame.get()).context("Invalid frame")?;
                    if let Frame::Response { id, result, error } = frame
                        && let Some(waiter) = self.pending.lock().unwrap().remove(&(c, id))
                    {
                        let _ = waiter.try_send(match (result, error) {
                            (_, Some(error)) => Reply::Refused(error),
                            (result, None) => Reply::Done(result.unwrap_or(Value::Null)),
                        });
                    }
                } else if c == EVENTS {
                    if let Ok(Frame::Event { event, .. }) = serde_json::from_str(frame.get()) {
                        (self.on_event)(event);
                    }
                } else {
                    self.write_served(c, frame.get().as_bytes());
                }
            }
            Line::Close { c } => {
                if let Some(stream) = self.served.lock().unwrap().remove(&c) {
                    // Its reader sees the end and says it closed.
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            }
            Line::Closed { c, error } => {
                // The stream first: once the number is free, it is the next one's.
                if let Some(stream) = self.streams.lock().unwrap().remove(&c) {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
                self.channel_closed(c, error.as_deref().unwrap_or("Channel closed"));
            }
            Line::Pipe(Pipe::Shut { s, error }) => {
                if self.resumable_pipes()
                    && let Some((id, target, socket)) = self.pipes.reopen_pending_resume(s)
                {
                    if self
                        .send(&Line::Other(Own::Connect {
                            s,
                            target,
                            socket,
                            id: Some(id),
                        }))
                        .is_ok()
                    {
                        self.pipes.finish_resume_open(s, 0, false);
                    } else {
                        self.pipes.shut(s, error, false);
                    }
                } else {
                    self.pipes.receive(Pipe::Shut { s, error });
                }
            }
            Line::Pipe(pipe) => self.pipes.receive(pipe),
        }
        Ok(None)
    }

    fn open_served(self: &Arc<Self>, c: u32) -> Result<()> {
        let mut served = self.served.lock().unwrap();
        self.channels.accept(c)?;
        let opened = (|| -> Result<()> {
            let stream = (self.accept)()?;
            // A local reader that stops reading loses its channel, never the link.
            stream.set_write_timeout(Some(LOCAL_WRITE))?;
            let reader = stream.try_clone()?;
            served.insert(c, stream);
            Ok(self
                .forwards
                .add(self, forward::Kind::Served { c }, reader)?)
        })();
        if opened.is_err() {
            served.remove(&c);
            self.channels.ended(c);
        }
        opened
    }

    fn write_served(&self, c: u32, frame: &[u8]) {
        let stream = self
            .served
            .lock()
            .unwrap()
            .get(&c)
            .and_then(|stream| stream.try_clone().ok());
        let written = stream.context("No such channel").and_then(|mut stream| {
            ensure!(
                frame.len() < vendetta_protocol::MAX_FRAME,
                "Control frame is too large"
            );
            stream.write_all(frame)?;
            stream.write_all(b"\n")?;
            Ok(())
        });
        if written.is_err()
            && let Some(stream) = self.served.lock().unwrap().remove(&c)
        {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// A channel this end opened; closed when dropped. Once the peer closed it, no call goes on
/// it any more.
pub struct Lease {
    link: Arc<Link>,
    c: u32,
}

impl Lease {
    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.link.request(self.c, method, params, timeout)
    }
}

impl Drop for Lease {
    /// The number is let go behind the close: whoever has it next opens it after that.
    fn drop(&mut self) {
        if !self.link.channels.is_closed(self.c) {
            let _ = self.link.send(&Line::Close { c: self.c });
        }
        self.link.channels.let_go(self.c);
    }
}
