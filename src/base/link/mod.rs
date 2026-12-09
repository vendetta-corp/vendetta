//! One worker ↔ coordinator link, as either end runs it, over
//! `crates/link`'s envelope: channels this end opens to call the other
//! (`lease`), channels the other opens into this end, each served by a local
//! stream of control frames (`accept`), events on channel 0 both ways, and
//! pipes, each a connection to one of the coordinator's proxies
//! (`proxies.rs`), windowed as `vendetta_link::pipes` carries them.
//! One thread owns the WebSocket ([`drive`]); everything else queues lines.

pub(crate) mod wire;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};
use vendetta_link::{Channels, EVENTS, Pipe, Pipes, Side};
use vendetta_protocol::{Event, Frame, Uncertain};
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
pub const PIPES: usize = 192;

enum Reply {
    Done(Value),
    Refused(String),
    Uncertain(String),
}

/// Opens a local stream for a channel the peer opened: control frames in
/// and out, as a connection to a control socket carries.
pub type Accept = Box<dyn Fn() -> Result<UnixStream> + Send + Sync>;
/// An event from the peer, on channel 0.
pub type OnEvent = Box<dyn Fn(Event) + Send + Sync>;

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
    /// The peer's channels into this end: the local stream serving each.
    served: Mutex<HashMap<u32, UnixStream>>,
    /// Channels this end opened as streams ([`Link::open_stream`]): the far
    /// end of each, with its generation, as a number is used again.
    streams: Mutex<HashMap<u32, (u64, UnixStream)>>,
    generation: AtomicU64,
    accept: Accept,
    on_event: OnEvent,
    seq: AtomicU64,
    /// Connections to the coordinator's proxies, the worker's end opening them.
    pipes: Arc<Pipes>,
    /// Written whenever a line is queued, so [`drive`] sends it at once
    /// rather than at its next look up from the socket.
    wake: (UnixStream, UnixStream),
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
                served: Mutex::default(),
                streams: Mutex::default(),
                generation: AtomicU64::new(0),
                accept,
                on_event,
                seq: AtomicU64::new(0),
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
            }),
            Lines { lines, queued },
        )
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn send_bytes(&self, line: Vec<u8>) -> Result<()> {
        ensure!(!self.closed(), "coordinator_unreachable: the link is down");
        let size = line.len();
        let queued = self.queued.fetch_add(size, Ordering::AcqRel) + size;
        if queued > self.bound || self.out.try_send(line).is_err() {
            self.queued.fetch_sub(size, Ordering::AcqRel);
            self.close();
            bail!("coordinator_unreachable: the link stopped reading");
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
        for (_, waiter) in self.pending.lock().unwrap().drain() {
            let _ = waiter.try_send(Reply::Uncertain("The coordinator's link ended".into()));
        }
        for (_, stream) in self.served.lock().unwrap().drain() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        for (_, (_, stream)) in self.streams.lock().unwrap().drain() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        self.channels.clear();
        self.pipes.shut_all();
    }

    /// Carries `stream`, a local connection, to the peer's `socket` of
    /// proxy target `target`: a pipe of this end's, which the peer joins to
    /// its socket of that name or shuts. Refused, the stream ends.
    pub fn open_pipe(&self, target: &str, socket: &str, stream: UnixStream) -> Result<()> {
        let s = self.pipes.open()?;
        let told = self.send(&Line::Other(Own::Connect {
            s,
            target: target.to_owned(),
            socket: socket.to_owned(),
        }));
        if let Err(error) = told {
            self.pipes.shut(s, None, false);
            return Err(error);
        }
        self.pipes.start(s, stream);
        Ok(())
    }

    /// The peer's pipe `s`, joined to the local socket at `path`; none, or
    /// one that does not answer, shuts it with the reason.
    pub fn join_pipe(self: &Arc<Self>, s: u32, path: Option<PathBuf>) {
        let refuse = |error: String| {
            let _ = self.send(&Line::Pipe(Pipe::Shut {
                s,
                error: Some(error),
            }));
        };
        let Some(path) = path else {
            return refuse("No such socket".into());
        };
        if let Err(error) = self.pipes.accept(s) {
            return refuse(format!("{error:#}"));
        }
        let pipes = self.pipes.clone();
        let spawned = thread::Builder::new()
            .name("pipe connect".into())
            .spawn(move || match UnixStream::connect(&path) {
                Ok(stream) => pipes.start(s, stream),
                Err(error) => pipes.shut(s, Some(error.to_string()), true),
            });
        if spawned.is_err() {
            self.pipes.shut(s, Some("Could not connect".into()), true);
        }
    }

    /// The peer's pipe `s`, accepted at once, then joined to the local
    /// socket at `path` once `header` is written to it: what the socket's
    /// server reads first is this side's.
    pub fn join_pipe_with(self: &Arc<Self>, s: u32, path: PathBuf, header: Vec<u8>) {
        if let Err(error) = self.pipes.accept(s) {
            return self.refuse_pipe(s, &format!("{error:#}"));
        }
        let pipes = self.pipes.clone();
        let spawned = thread::Builder::new()
            .name("pipe connect".into())
            .spawn(move || match UnixStream::connect(&path) {
                Ok(mut stream) => match stream.write_all(&header) {
                    Ok(()) => pipes.start(s, stream),
                    Err(error) => pipes.shut(s, Some(error.to_string()), true),
                },
                Err(error) => pipes.shut(s, Some(error.to_string()), true),
            });
        if spawned.is_err() {
            self.pipes.shut(s, Some("Could not connect".into()), true);
        }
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

    fn fail_channel(&self, c: u32, error: &str) {
        let mut pending = self.pending.lock().unwrap();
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
        self.pending.lock().unwrap().insert((c, id), sender);
        let frame = Frame::Request {
            id,
            method: method.into(),
            params,
        };
        if let Err(error) = self.send_frame(c, &frame) {
            self.pending.lock().unwrap().remove(&(c, id));
            return Err(error);
        }
        match receiver.recv_timeout(timeout) {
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
        let c = self
            .channels
            .allocate()
            .context("coordinator_busy: every channel of the link is in use; try again")?;
        let lease = Lease {
            link: self.clone(),
            c,
        };
        self.send(&Line::Open { c })?;
        self.request(
            c,
            "hello",
            json!({"plugin": "coordinator-link", "protocol": vendetta_protocol::PROTOCOL}),
            Duration::from_secs(10),
        )
        .map_err(|error| anyhow!("{error:#}"))?;
        Ok(lease)
    }

    /// A channel of this end's as a local stream of control frames: what is
    /// written to it goes to the peer, what the peer sends comes out of it,
    /// events included. Closing the stream closes the channel; the channel's
    /// or the link's end shuts the stream.
    pub fn open_stream(self: &Arc<Self>) -> Result<UnixStream> {
        let c = self
            .channels
            .allocate()
            .context("coordinator_busy: every channel of the link is in use; try again")?;
        let (near, far) = UnixStream::pair()?;
        far.set_write_timeout(Some(LOCAL_WRITE))?;
        let reader = far.try_clone()?;
        let generation = self.generation.fetch_add(1, Ordering::Relaxed);
        self.streams.lock().unwrap().insert(c, (generation, far));
        if let Err(error) = self.send(&Line::Open { c }) {
            self.streams.lock().unwrap().remove(&c);
            self.channels.reuse(c);
            return Err(error);
        }
        let link = self.clone();
        thread::Builder::new()
            .name("coordinator stream".into())
            .spawn(move || link.forward_opened(c, generation, reader))?;
        Ok(near)
    }

    /// Copies an opened stream's frames to the peer; at its end, closes the channel.
    fn forward_opened(&self, c: u32, generation: u64, stream: UnixStream) {
        let mut reader = BufReader::new(stream);
        while let Ok(Some(frame)) = vendetta_link::read_line(&mut reader) {
            if self
                .send_bytes(vendetta_link::frame_line(c, &frame))
                .is_err()
            {
                break;
            }
        }
        // Still this stream's: this end ends it. Gone, or the number another
        // stream's since: the peer or the link ended it first.
        let mut streams = self.streams.lock().unwrap();
        if streams.get(&c).is_some_and(|(at, _)| *at == generation) {
            streams.remove(&c);
            drop(streams);
            let _ = self.send(&Line::Close { c });
        }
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
                    .and_then(|(_, stream)| stream.try_clone().ok());
                if let Some(mut stream) = stream {
                    let written = stream
                        .write_all(frame.get().as_bytes())
                        .and_then(|()| stream.write_all(b"\n"));
                    if written.is_err()
                        && let Some((_, stream)) = self.streams.lock().unwrap().remove(&c)
                    {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        self.send(&Line::Close { c })?;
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
                if let Some((_, stream)) = self.streams.lock().unwrap().remove(&c) {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
                self.fail_channel(c, error.as_deref().unwrap_or("Channel closed"));
                self.channels.reuse(c);
            }
            Line::Pipe(pipe) => self.pipes.receive(pipe),
        }
        Ok(None)
    }

    fn open_served(self: &Arc<Self>, c: u32) -> Result<()> {
        let mut served = self.served.lock().unwrap();
        self.channels.accept(c)?;
        let stream = match (self.accept)() {
            Ok(stream) => stream,
            Err(error) => {
                self.channels.ended(c);
                return Err(error);
            }
        };
        // A local reader that stops reading loses its channel, never the link.
        stream.set_write_timeout(Some(LOCAL_WRITE))?;
        let reader = stream.try_clone()?;
        served.insert(c, stream);
        let link = self.clone();
        thread::Builder::new()
            .name("coordinator channel".into())
            .spawn(move || link.forward(c, reader))?;
        Ok(())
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

    /// Copies a served channel's local frames to the peer, then says it closed.
    fn forward(&self, c: u32, stream: UnixStream) {
        let mut reader = BufReader::new(stream);
        let error = loop {
            match vendetta_link::read_line(&mut reader) {
                Ok(Some(frame)) => {
                    if self
                        .send_bytes(vendetta_link::frame_line(c, &frame))
                        .is_err()
                    {
                        break None;
                    }
                }
                Ok(None) => break None,
                Err(error) => break Some(format!("{error:#}")),
            }
        };
        {
            let mut served = self.served.lock().unwrap();
            served.remove(&c);
            self.channels.ended(c);
        }
        let _ = self.send(&Line::Closed { c, error });
    }
}

/// A channel this end opened; closed when dropped.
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
    fn drop(&mut self) {
        let _ = self.link.send(&Line::Close { c: self.c });
        self.link.fail_channel(self.c, "Channel closed");
    }
}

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
    mut own: impl FnMut(Own) -> Result<()>,
    mut tick: impl FnMut() -> Result<bool>,
) -> Result<()> {
    use std::os::fd::AsRawFd;
    let silence = wire::silence();
    let (mut heard, mut pinged) = (Instant::now(), Instant::now());
    // Since when queued bytes have waited for the peer to read them.
    let mut stalled: Option<Instant> = None;
    // The last read took a message: more may be buffered past the socket.
    let mut busy = true;
    let idle_ms = i32::try_from(idle.as_millis()).unwrap_or(i32::MAX);
    let result = (|| -> Result<()> {
        loop {
            ensure!(!link.closed(), "The link was closed");
            // Queue more only while the socket takes what is queued: a
            // peer slow to read holds its lines here, where the queue's
            // bound applies, never blocking this loop's reads.
            if stalled.is_none() {
                while let Some(line) = lines.try_recv() {
                    match socket.write(Message::text(String::from_utf8(line)?)) {
                        Ok(()) => {}
                        Err(tungstenite::Error::Io(error)) if waits(&error) => {
                            // Kept in the socket's buffer, sent by a later flush.
                            stalled.get_or_insert_with(Instant::now);
                            break;
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
            }
            match socket.flush() {
                Ok(()) => stalled = None,
                Err(tungstenite::Error::Io(error)) if waits(&error) => {
                    stalled.get_or_insert_with(Instant::now);
                }
                Err(error) => return Err(error.into()),
            }
            ensure!(
                stalled.is_none_or(|since| since.elapsed() < vendetta_link::WRITE_DEADLINE),
                "The other side read nothing for {} s",
                vendetta_link::WRITE_DEADLINE.as_secs()
            );
            let readable = busy || {
                // Wait for the peer, a line queued, or room to write once stalled.
                let mut fds = [
                    libc::pollfd {
                        fd,
                        events: libc::POLLIN | if stalled.is_some() { libc::POLLOUT } else { 0 },
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: link.wake.0.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                let queued = stalled.is_none() && link.queued.load(Ordering::Acquire) > 0;
                // SAFETY: two valid pollfds, for the length given.
                unsafe { libc::poll(fds.as_mut_ptr(), 2, if queued { 0 } else { idle_ms }) };
                // Every wake is for lines the next pass takes.
                while (&link.wake.0)
                    .read(&mut [0; 256])
                    .is_ok_and(|read| read > 0)
                {}
                fds[0].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0
            };
            busy = false;
            if readable {
                match socket.read() {
                    Ok(Message::Text(text)) => {
                        heard = Instant::now();
                        busy = true;
                        let line = Line::parse(text.as_bytes()).context("Invalid link line")?;
                        match link.received(line)? {
                            Some(Own::Ping) => link.send(&Line::Other(Own::Pong))?,
                            Some(Own::Pong) => {}
                            Some(other) => own(other)?,
                            None => {}
                        }
                    }
                    Ok(Message::Close(_)) => return Ok(()),
                    Ok(_) => {
                        heard = Instant::now();
                        busy = true;
                    }
                    Err(tungstenite::Error::Io(error)) if waits(&error) => {}
                    Err(
                        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed,
                    ) => {
                        return Ok(());
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            ensure!(heard.elapsed() < silence, "The other side went silent");
            if pinged.elapsed() >= wire::ping_every() {
                pinged = Instant::now();
                link.send(&Line::Other(Own::Ping))?;
            }
            if !tick()? {
                return Ok(());
            }
        }
    })();
    link.close();
    result
}

/// Serves control frames on a local stream with `handle`, as a control
/// socket would: the far end of what [`Accept`] returns, for an end that
/// answers a channel in-process.
pub fn serve_frames(
    stream: UnixStream,
    handle: impl Fn(&str, Value) -> Result<Value> + Send + Sync + 'static,
) -> Result<()> {
    let handle = Arc::new(handle);
    let writer = Arc::new(Mutex::new(stream.try_clone()?));
    let mut reader = BufReader::new(stream);
    loop {
        let Some(frame) = vendetta_protocol::read_frame(&mut reader)? else {
            return Ok(());
        };
        let Frame::Request { id, method, params } = frame else {
            continue;
        };
        // Each request answers on its own, so a slow fan-out holds up none behind it.
        let (handle, writer) = (handle.clone(), writer.clone());
        thread::Builder::new()
            .name("coordinator call".into())
            .spawn(move || {
                let result = if method == "hello" {
                    Ok(json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": ""}))
                } else {
                    handle(&method, params)
                };
                let frame = Frame::response(id, result, "The answer is too large");
                let _ = vendetta_protocol::write_frame(&mut *writer.lock().unwrap(), &frame);
            })?;
        let _ = reader.fill_buf();
    }
}

/// This worker's link to its coordinator, while it is up.
static LINK: std::sync::Mutex<Option<Arc<Link>>> = Mutex::new(None);

/// The coordinator's link while it is up.
pub(crate) fn set_link(link: Option<Arc<Link>>) {
    *LINK.lock().unwrap() = link;
}

pub(crate) fn link() -> Option<Arc<Link>> {
    LINK.lock().unwrap().clone().filter(|link| !link.closed())
}

/// Whether the coordinator's link is up.
pub(crate) fn linked() -> bool {
    link().is_some()
}

/// A store call to the coordinator (`projects_*`), refused
/// `coordinator_unreachable` while its link is down.
pub(crate) fn coordinator_call(method: &str, params: Value) -> Result<Value> {
    let link = link().ok_or_else(|| {
        anyhow::anyhow!(
            "{}: the coordinator cannot be reached",
            vendetta_protocol::rpc::coordinator::COORDINATOR_UNREACHABLE
        )
    })?;
    ask(&link, method, params, Duration::from_secs(20))
}

/// Asks the coordinator `method`, while this worker is linked.
pub(crate) fn ask_coordinator(method: &str, params: Value, timeout: Duration) -> Result<Value> {
    let link = link().ok_or_else(|| anyhow::anyhow!("The coordinator is not linked"))?;
    ask(&link, method, params, timeout)
}

/// Asks the coordinator, on a channel of this worker's.
pub(crate) fn ask(
    link: &Arc<Link>,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value> {
    link.lease()?.call(method, params, timeout)
}

/// A schedule change or claim: the coordinator answers from its own state.
pub(crate) const SCHEDULE_TIME: Duration = Duration::from_secs(15);

/// A call on the coordinator's schedules (`schedules_commit`,
/// `schedules_claim`): refused `coordinator_unreachable` while it is down.
pub(crate) fn schedules(method: &str, params: Value) -> Result<Value> {
    let link = link().ok_or_else(|| {
        anyhow::anyhow!(
            "{}: the coordinator keeps the schedules, and it cannot be reached",
            vendetta_protocol::rpc::coordinator::COORDINATOR_UNREACHABLE
        )
    })?;
    ask(&link, method, params, SCHEDULE_TIME)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both ends of a real link over loopback TCP, each with `queued` lines
    /// of its own already waiting, driven until each has had `expect` of the
    /// other's or `within` passes. The sockets' timeouts are the ends' own,
    /// as the worker and the coordinator set them.
    fn exchange(queued: usize, size: usize, within: Duration) -> (usize, usize, Vec<String>) {
        use std::net::{TcpListener, TcpStream};
        use std::sync::atomic::AtomicUsize;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let line = || {
            Line::Other(Own::Devices {
                devices: json!("x".repeat(size)),
                revoked: Vec::new(),
                web_push_key: None,
            })
        };
        let errors = Arc::new(Mutex::new(Vec::new()));
        let got = [Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0))];
        let deadline = Instant::now() + within;
        let end = |side: Side, got: Arc<AtomicUsize>, errors: Arc<Mutex<Vec<String>>>| {
            let (link, lines) = Link::new(
                side,
                Box::new(|| Err(anyhow!("no channels"))),
                Box::new(|_| {}),
            );
            for _ in 0..queued {
                link.send(&line()).unwrap();
            }
            (link, lines, got, errors)
        };
        let server = {
            let (link, lines, got, errors) = end(Side::Listener, got[0].clone(), errors.clone());
            thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                crate::coordinator::serve::prepare(&stream).unwrap();
                let fd = std::os::fd::AsRawFd::as_raw_fd(&stream);
                let mut socket = finish(tungstenite::accept(stream));
                let result = drive(
                    &mut socket,
                    fd,
                    crate::coordinator::serve::TICK,
                    &link,
                    &lines,
                    |_| {
                        got.fetch_add(1, Ordering::Relaxed);
                        Ok(())
                    },
                    || Ok(Instant::now() < deadline && got.load(Ordering::Relaxed) < queued),
                );
                if let Err(error) = result {
                    errors
                        .lock()
                        .unwrap()
                        .push(format!("coordinator: {error:#}"));
                }
            })
        };
        let client = {
            let (link, lines, got, errors) = end(Side::Dialer, got[1].clone(), errors.clone());
            thread::spawn(move || {
                let stream = TcpStream::connect(address).unwrap();
                crate::coordinator::serve::prepare(&stream).unwrap();
                let fd = std::os::fd::AsRawFd::as_raw_fd(&stream);
                let (mut socket, _) = finish(tungstenite::client(
                    format!("ws://{address}/v1/worker"),
                    stream,
                ));
                let result = drive(
                    &mut socket,
                    fd,
                    crate::worker::coordinator::IDLE,
                    &link,
                    &lines,
                    |_| {
                        got.fetch_add(1, Ordering::Relaxed);
                        Ok(())
                    },
                    || Ok(Instant::now() < deadline && got.load(Ordering::Relaxed) < queued),
                );
                if let Err(error) = result {
                    errors.lock().unwrap().push(format!("worker: {error:#}"));
                }
            })
        };
        let _ = server.join();
        let _ = client.join();
        let errors = errors.lock().unwrap().clone();
        (
            got[0].load(Ordering::Relaxed),
            got[1].load(Ordering::Relaxed),
            errors,
        )
    }

    /// A handshake to its end: `prepare`'s short read timeout can interrupt
    /// it before the other side has written, as `serve::handshake` allows.
    fn finish<R: tungstenite::handshake::HandshakeRole>(
        mut attempt: Result<R::FinalResult, tungstenite::HandshakeError<R>>,
    ) -> R::FinalResult {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match attempt {
                Ok(done) => return done,
                Err(tungstenite::HandshakeError::Interrupted(middle)) => {
                    assert!(Instant::now() < deadline, "the handshake took too long");
                    attempt = middle.handshake();
                }
                Err(tungstenite::HandshakeError::Failure(error)) => panic!("handshake: {error}"),
            }
        }
    }

    #[test]
    fn both_ends_sending_more_than_the_socket_holds_keep_the_link() {
        // 20 MiB each way at once: far past what loopback buffers hold.
        let (coordinator, worker, errors) = exchange(40, 512 * 1024, Duration::from_secs(60));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!((coordinator, worker), (40, 40));
    }

    /// Two ends joined in memory: what one queues, the other receives.
    fn pump(lines: Lines, to: Arc<Link>) {
        thread::spawn(move || {
            while let Some(line) = lines.recv() {
                let line = Line::parse(&line).unwrap();
                let _ = to.received(line);
            }
        });
    }

    fn end(side: Side, name: &'static str, events: SyncSender<Event>) -> (Arc<Link>, Lines) {
        Link::new(
            side,
            Box::new(move || {
                let (near, far) = UnixStream::pair()?;
                thread::spawn(move || {
                    serve_frames(far, move |method, params| {
                        Ok(json!({"answered_by": name, "method": method, "params": params}))
                    })
                });
                Ok(near)
            }),
            Box::new(move |event| {
                let _ = events.send(event);
            }),
        )
    }

    #[test]
    fn an_opened_stream_carries_frames_both_ways_and_ends_with_its_channel() {
        let (to_worker, _worker_events) = mpsc::sync_channel(8);
        let (to_coordinator, _coordinator_events) = mpsc::sync_channel(8);
        let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
        let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
        pump(worker_out, coordinator.clone());
        pump(coordinator_out, worker.clone());
        let stream = coordinator.open_stream().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream.try_clone().unwrap();
        for (id, method) in [(1, "hello"), (2, "list_agents")] {
            let frame = Frame::Request {
                id,
                method: method.into(),
                params: json!({}),
            };
            vendetta_protocol::write_frame(&mut writer, &frame).unwrap();
            let Some(Frame::Response { id: answered, .. }) =
                vendetta_protocol::read_frame(&mut reader).unwrap()
            else {
                panic!("no response");
            };
            assert_eq!(answered, id);
        }
        // The link's end ends the stream.
        coordinator.close();
        assert!(
            vendetta_protocol::read_frame(&mut reader)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_number_used_again_belongs_to_the_new_stream_alone() {
        let (to_worker, _worker_events) = mpsc::sync_channel(8);
        let (to_coordinator, _coordinator_events) = mpsc::sync_channel(8);
        let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
        let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
        pump(worker_out, coordinator.clone());
        pump(coordinator_out, worker.clone());
        let first = coordinator.open_stream().unwrap();
        let c = *coordinator.streams.lock().unwrap().keys().next().unwrap();
        // Once it answers, the peer has the channel open.
        first
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let hello = Frame::Request {
            id: 1,
            method: "hello".into(),
            params: json!({}),
        };
        vendetta_protocol::write_frame(&mut first.try_clone().unwrap(), &hello).unwrap();
        vendetta_protocol::read_frame(&mut BufReader::new(first.try_clone().unwrap())).unwrap();
        // The peer ends it first; the number is free, and the next stream takes it.
        worker.received(Line::Close { c }).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while coordinator.streams.lock().unwrap().contains_key(&c) {
            assert!(Instant::now() < deadline, "the peer's end did not arrive");
            thread::sleep(Duration::from_millis(10));
        }
        let second = coordinator.open_stream().unwrap();
        assert!(coordinator.streams.lock().unwrap().contains_key(&c));
        drop(first);
        second
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut writer = second.try_clone().unwrap();
        let mut reader = BufReader::new(second);
        // The first stream's end, however late, leaves the second working.
        thread::sleep(Duration::from_millis(100));
        let frame = Frame::Request {
            id: 7,
            method: "hello".into(),
            params: json!({}),
        };
        vendetta_protocol::write_frame(&mut writer, &frame).unwrap();
        let Some(Frame::Response { id, .. }) = vendetta_protocol::read_frame(&mut reader).unwrap()
        else {
            panic!("no response");
        };
        assert_eq!(id, 7);
    }

    #[test]
    fn either_end_opens_channels_and_calls_the_other() {
        let (to_worker, worker_events) = mpsc::sync_channel(8);
        let (to_coordinator, coordinator_events) = mpsc::sync_channel(8);
        let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
        let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
        pump(worker_out, coordinator.clone());
        pump(coordinator_out, worker.clone());
        let mut up = worker.lease().unwrap();
        let mut down = coordinator.lease().unwrap();
        let answer = up
            .call("fleet_list", json!({"x": 1}), Duration::from_secs(5))
            .unwrap();
        assert_eq!(answer["answered_by"], "coordinator");
        assert_eq!(answer["params"], json!({"x": 1}));
        let answer = down
            .call("list_agents", json!({}), Duration::from_secs(5))
            .unwrap();
        assert_eq!(answer["answered_by"], "worker");
        // Many at once, each on its own channel.
        let calls: Vec<_> = (0..8)
            .map(|n| {
                let worker = worker.clone();
                thread::spawn(move || {
                    worker
                        .lease()
                        .unwrap()
                        .call("m", json!({"n": n}), Duration::from_secs(5))
                        .unwrap()["params"]["n"]
                        .clone()
                })
            })
            .collect();
        let mut seen: Vec<i64> = calls
            .into_iter()
            .map(|c| c.join().unwrap().as_i64().unwrap())
            .collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..8).collect::<Vec<_>>());
        worker.event(&Event::Agents);
        coordinator.event(&Event::History);
        assert_eq!(
            coordinator_events
                .recv_timeout(Duration::from_secs(5))
                .unwrap(),
            Event::Agents
        );
        assert_eq!(
            worker_events.recv_timeout(Duration::from_secs(5)).unwrap(),
            Event::History
        );
        // A closed link fails what waits, and refuses what comes.
        coordinator.close();
        assert!(
            down.call("list_agents", json!({}), Duration::from_secs(5))
                .is_err()
        );
        assert!(coordinator.lease().is_err());
    }

    #[test]
    fn a_pipe_carries_a_connection_to_the_peers_socket_until_the_link_ends() {
        use std::os::unix::net::UnixListener;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("proxy.sock");
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let _ = std::io::copy(&mut stream, &mut writer);
                });
            }
        });
        let (to_worker, _worker_events) = mpsc::sync_channel(8);
        let (to_coordinator, _coordinator_events) = mpsc::sync_channel(8);
        let (worker, worker_out) = end(Side::Dialer, "worker", to_worker);
        let (coordinator, coordinator_out) = end(Side::Listener, "coordinator", to_coordinator);
        // The coordinator joins each pipe the worker names to its socket, as
        // `serve.rs` does for `connect`.
        {
            let coordinator = coordinator.clone();
            let path = path.clone();
            thread::spawn(move || {
                while let Some(line) = worker_out.recv() {
                    match Line::parse(&line).unwrap() {
                        Line::Other(Own::Connect { s, target, socket }) => coordinator.join_pipe(
                            s,
                            (target == "host" && socket == "claude.sock").then(|| path.clone()),
                        ),
                        line => {
                            let _ = coordinator.received(line);
                        }
                    }
                }
            });
        }
        pump(coordinator_out, worker.clone());
        let clients: Vec<_> = (0..8)
            .map(|n| {
                let (client, near) = UnixStream::pair().unwrap();
                worker.open_pipe("host", "claude.sock", near).unwrap();
                client
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let sent = vec![n as u8; 300 * 1024];
                let mut writer = client.try_clone().unwrap();
                let body = sent.clone();
                thread::spawn(move || writer.write_all(&body).unwrap());
                let mut echoed = vec![0; sent.len()];
                (&client).read_exact(&mut echoed).unwrap();
                assert!(echoed == sent, "connection {n} got other bytes back");
                client
            })
            .collect();
        assert_eq!(worker.pipes(), 8);
        // A socket the peer has none of: refused, the client sees its end.
        let (refused, near) = UnixStream::pair().unwrap();
        worker.open_pipe("host", "other.sock", near).unwrap();
        refused
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!((&refused).read(&mut [0; 1]).unwrap(), 0);
        // The link ends: every connection ends with it, on both ends.
        worker.close();
        coordinator.close();
        for client in &clients {
            let mut rest = Vec::new();
            assert_eq!((&*client).read_to_end(&mut rest).unwrap(), 0);
        }
        assert_eq!((worker.pipes(), coordinator.pipes()), (0, 0));
        let (_late, near) = UnixStream::pair().unwrap();
        assert!(worker.open_pipe("host", "claude.sock", near).is_err());
    }

    #[test]
    fn a_peer_slow_to_read_closes_the_link_at_the_byte_bound_not_only_the_line_bound() {
        let (link, lines) = Link::bounded(
            Side::Listener,
            Box::new(|| bail!("no channels here")),
            Box::new(|_| {}),
            1000,
        );
        link.send_bytes(vec![b'x'; 600]).unwrap();
        // Taken by the link's thread: its bytes no longer count.
        assert_eq!(lines.try_recv().map(|line| line.len()), Some(600));
        link.send_bytes(vec![b'x'; 600]).unwrap();
        // Two lines, far under the line bound, past the byte bound.
        let error = link.send_bytes(vec![b'x'; 600]).unwrap_err();
        assert!(error.to_string().contains("stopped reading"), "{error}");
        assert!(link.closed());
    }
}
