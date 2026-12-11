//! Byte streams carried over a link: each pipe joins a local socket on one
//! end to one on the other. Either end opens a pipe, numbered in its own
//! range ([`Side`]); the other accepts it. Both ends run the same code: a
//! reader thread copies the local socket into `data` lines while the peer
//! has room, a writer thread copies the peer's `data` into the local socket
//! and acks what it wrote. Each direction holds at most [`WINDOW`] bytes not
//! yet acked, so neither side buffers more, whatever the far socket's reader
//! does. `eof` is a half-close, `shut` an end of both ways.

use crate::Side;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    io::{ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    sync::{Arc, Condvar, Mutex, OnceLock},
};

/// Bytes either direction of a pipe may have in flight, not yet acked.
pub const WINDOW: usize = 256 * 1024;
/// The most one `data` line carries.
pub const CHUNK: usize = 32 * 1024;
/// Pipes open at once on one link, unless it says otherwise ([`Pipes::with_most`]).
pub const MAX_PIPES: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Pipe {
    /// Bytes, base64.
    Data { s: u32, data: String },
    /// The receiver wrote `n` more bytes to its socket: the sender may send them again.
    Ack { s: u32, n: u64 },
    /// The sender's socket will send nothing more; the receiver shuts its write side.
    Eof { s: u32 },
    /// The pipe is gone both ways.
    Shut {
        s: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// Writes a line to the peer; false once the link is down.
pub type Sender = Box<dyn Fn(Pipe) -> bool + Send + Sync>;

pub struct Pipes {
    side: Side,
    send: Sender,
    streams: Mutex<HashMap<u32, Arc<Stream>>>,
    /// The next number this end tries for a pipe it opens, within its range.
    next: Mutex<u32>,
    /// Pipes open at once, either end's.
    most: usize,
}

struct Stream {
    s: u32,
    socket: OnceLock<UnixStream>,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// Sent to the peer, not acked yet.
    in_flight: usize,
    /// The peer's bytes, not written to the socket yet.
    inbound: VecDeque<Vec<u8>>,
    inbound_bytes: usize,
    got_eof: bool,
    sent_eof: bool,
    wrote_eof: bool,
    shut: bool,
}

impl Pipes {
    pub fn new(side: Side, send: Sender) -> Arc<Self> {
        Self::with_most(side, send, MAX_PIPES)
    }

    /// Pipes taking at most `most` open at once; both ends of a link take the same.
    pub fn with_most(side: Side, send: Sender, most: usize) -> Arc<Self> {
        Arc::new(Self {
            side,
            send,
            streams: Mutex::default(),
            next: Mutex::new(0),
            most,
        })
    }

    /// Pipes open now, either end's.
    pub fn len(&self) -> usize {
        self.streams.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Opens a pipe of this end's, before its socket is connected: its
    /// number, for the line that tells the peer, which then accepts it.
    pub fn open(&self) -> anyhow::Result<u32> {
        let mut streams = self.streams.lock().unwrap();
        anyhow::ensure!(streams.len() < self.most, "Too many connections");
        let mut next = self.next.lock().unwrap();
        // Fewer than `most` are open, so a free number is near.
        let s = loop {
            let s = self.side.number(*next);
            *next = (*next + 1) % Side::RANGE;
            if !streams.contains_key(&s) {
                break s;
            }
        };
        Self::insert(&mut streams, s);
        Ok(s)
    }

    /// Takes the peer's pipe `s`, before its socket is connected: the peer's
    /// bytes wait for [`Pipes::start`].
    pub fn accept(&self, s: u32) -> anyhow::Result<()> {
        anyhow::ensure!(!self.side.owns(s), "Pipe {s} is not the peer's to open");
        let mut streams = self.streams.lock().unwrap();
        anyhow::ensure!(!streams.contains_key(&s), "Pipe {s} is open already");
        anyhow::ensure!(streams.len() < self.most, "Too many connections");
        Self::insert(&mut streams, s);
        Ok(())
    }

    fn insert(streams: &mut HashMap<u32, Arc<Stream>>, s: u32) {
        streams.insert(
            s,
            Arc::new(Stream {
                s,
                socket: OnceLock::new(),
                state: Mutex::default(),
                changed: Condvar::new(),
            }),
        );
    }

    /// Joins pipe `s` to its socket and starts copying.
    pub fn start(self: &Arc<Self>, s: u32, socket: UnixStream) {
        let Some(stream) = self.streams.lock().unwrap().get(&s).cloned() else {
            // Shut while it was connecting.
            let _ = socket.shutdown(std::net::Shutdown::Both);
            return;
        };
        let _ = stream.socket.set(socket);
        if stream.state.lock().unwrap().shut {
            // Shut between the lookup and here: the shut found no socket to end.
            if let Some(socket) = stream.socket.get() {
                let _ = socket.shutdown(std::net::Shutdown::Both);
            }
            return;
        }
        for reading in [true, false] {
            let (pipes, stream) = (self.clone(), stream.clone());
            let spawned = vendetta_instance::Builder::new()
                .name(format!("pipe {s}"))
                .spawn(move || {
                    if reading {
                        pipes.read_loop(&stream);
                    } else {
                        pipes.write_loop(&stream);
                    }
                });
            if spawned.is_err() {
                self.shut(s, Some("Could not start the pipe".into()), true);
                return;
            }
        }
    }

    /// Ends pipe `s` both ways, telling the peer when `tell`.
    pub fn shut(&self, s: u32, error: Option<String>, tell: bool) {
        let Some(stream) = self.streams.lock().unwrap().remove(&s) else {
            return;
        };
        stream.state.lock().unwrap().shut = true;
        stream.changed.notify_all();
        if let Some(socket) = stream.socket.get() {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        if tell {
            (self.send)(Pipe::Shut { s, error });
        }
    }

    /// The link ended: every pipe ends with it.
    pub fn shut_all(&self) {
        let open: Vec<u32> = self.streams.lock().unwrap().keys().copied().collect();
        for s in open {
            self.shut(s, None, false);
        }
    }

    /// One line from the peer. A peer that sends past its window, or what is
    /// not base64, loses the pipe.
    pub fn receive(&self, pipe: Pipe) {
        let s = match &pipe {
            Pipe::Data { s, .. } | Pipe::Ack { s, .. } | Pipe::Eof { s } | Pipe::Shut { s, .. } => {
                *s
            }
        };
        let Some(stream) = self.streams.lock().unwrap().get(&s).cloned() else {
            // Shut already; its last lines may still come.
            return;
        };
        match pipe {
            Pipe::Data { data, .. } => {
                let bytes = STANDARD.decode(data.as_bytes());
                let mut state = stream.state.lock().unwrap();
                match bytes {
                    Ok(bytes) if !state.got_eof && state.inbound_bytes + bytes.len() <= WINDOW => {
                        state.inbound_bytes += bytes.len();
                        state.inbound.push_back(bytes);
                    }
                    _ => {
                        drop(state);
                        self.shut(s, Some("The pipe's peer broke its window".into()), true);
                        return;
                    }
                }
            }
            Pipe::Ack { n, .. } => {
                let mut state = stream.state.lock().unwrap();
                state.in_flight = state
                    .in_flight
                    .saturating_sub(usize::try_from(n).unwrap_or(usize::MAX));
            }
            Pipe::Eof { .. } => stream.state.lock().unwrap().got_eof = true,
            Pipe::Shut { .. } => {
                self.shut(s, None, false);
                return;
            }
        }
        stream.changed.notify_all();
    }

    /// Removes a pipe both of whose directions ended.
    fn finish(&self, stream: &Stream) {
        let done = {
            let state = stream.state.lock().unwrap();
            state.sent_eof && state.wrote_eof && !state.shut
        };
        if done {
            let mut streams = self.streams.lock().unwrap();
            if streams
                .get(&stream.s)
                .is_some_and(|open| std::ptr::eq(open.as_ref(), stream))
            {
                streams.remove(&stream.s);
            }
        }
    }

    fn read_loop(&self, stream: &Stream) {
        let s = stream.s;
        let mut socket = stream.socket.get().expect("a started pipe's socket");
        let mut buffer = vec![0; CHUNK];
        loop {
            let room = {
                let mut state = stream.state.lock().unwrap();
                while state.in_flight >= WINDOW && !state.shut {
                    state = stream.changed.wait(state).unwrap();
                }
                if state.shut {
                    return;
                }
                WINDOW - state.in_flight
            };
            let read = match socket.read(&mut buffer[..room.min(CHUNK)]) {
                Ok(read) => read,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => {
                    self.shut(s, Some(error.to_string()), true);
                    return;
                }
            };
            if read == 0 {
                {
                    let mut state = stream.state.lock().unwrap();
                    if state.shut {
                        return;
                    }
                    state.sent_eof = true;
                }
                if !(self.send)(Pipe::Eof { s }) {
                    self.shut(s, None, false);
                    return;
                }
                self.finish(stream);
                return;
            }
            stream.state.lock().unwrap().in_flight += read;
            let data = STANDARD.encode(&buffer[..read]);
            if !(self.send)(Pipe::Data { s, data }) {
                self.shut(s, None, false);
                return;
            }
        }
    }

    fn write_loop(&self, stream: &Stream) {
        let s = stream.s;
        let mut socket = stream.socket.get().expect("a started pipe's socket");
        loop {
            let chunk = {
                let mut state = stream.state.lock().unwrap();
                loop {
                    if state.shut {
                        return;
                    }
                    if let Some(chunk) = state.inbound.pop_front() {
                        state.inbound_bytes -= chunk.len();
                        break Some(chunk);
                    }
                    if state.got_eof {
                        break None;
                    }
                    state = stream.changed.wait(state).unwrap();
                }
            };
            let Some(chunk) = chunk else {
                let _ = socket.shutdown(std::net::Shutdown::Write);
                stream.state.lock().unwrap().wrote_eof = true;
                self.finish(stream);
                return;
            };
            if let Err(error) = socket.write_all(&chunk) {
                self.shut(s, Some(error.to_string()), true);
                return;
            }
            if !(self.send)(Pipe::Ack {
                s,
                n: chunk.len() as u64,
            }) {
                self.shut(s, None, false);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::net::UnixListener,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    };

    /// Two ends joined by in-memory lines, as a link joins them. Lines stop
    /// once `cut` is set, as when a link ends.
    struct Pair {
        near: Arc<Pipes>,
        far: Arc<Pipes>,
        cut: Arc<AtomicBool>,
        /// The most bytes either end held for its socket at once.
        held: Arc<AtomicUsize>,
    }

    fn wire(cut: Arc<AtomicBool>) -> (Sender, mpsc::Receiver<Pipe>) {
        let (sender, lines) = mpsc::channel();
        let sender = Mutex::new(sender);
        (
            Box::new(move |pipe| {
                !cut.load(Ordering::Acquire) && sender.lock().unwrap().send(pipe).is_ok()
            }),
            lines,
        )
    }

    fn deliver(lines: mpsc::Receiver<Pipe>, to: Arc<Pipes>, held: Arc<AtomicUsize>) {
        vendetta_instance::spawn(move || {
            for line in lines {
                // Each line goes through its wire form, as on a link.
                let line: Pipe =
                    serde_json::from_slice(&serde_json::to_vec(&line).unwrap()).unwrap();
                to.receive(line);
                let most = to
                    .streams
                    .lock()
                    .unwrap()
                    .values()
                    .map(|stream| stream.state.lock().unwrap().inbound_bytes)
                    .max()
                    .unwrap_or(0);
                held.fetch_max(most, Ordering::AcqRel);
            }
        });
    }

    /// Both ends, the server, and every client live in this one process:
    /// several hundred descriptors, past macOS's default soft limit of 256.
    fn raise_open_files() {
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: getrlimit writes one rlimit into `limit`; setrlimit reads it.
        unsafe {
            assert_eq!(libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit), 0);
            // macOS refuses more than OPEN_MAX (`<sys/syslimits.h>`).
            let wanted = limit.rlim_max.min(10_240);
            if limit.rlim_cur < wanted {
                limit.rlim_cur = wanted;
                assert_eq!(libc::setrlimit(libc::RLIMIT_NOFILE, &limit), 0);
            }
        }
    }

    fn pair() -> Pair {
        let cut = Arc::new(AtomicBool::new(false));
        let held = Arc::new(AtomicUsize::new(0));
        let (to_far, far_lines) = wire(cut.clone());
        let (to_near, near_lines) = wire(cut.clone());
        let near = Pipes::new(Side::Dialer, to_far);
        let far = Pipes::new(Side::Listener, to_near);
        deliver(far_lines, far.clone(), held.clone());
        deliver(near_lines, near.clone(), held.clone());
        Pair {
            near,
            far,
            cut,
            held,
        }
    }

    /// A server that echoes each connection, then half-closes after the client did.
    fn echo(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("echo.sock");
        let listener = UnixListener::bind(&path).unwrap();
        vendetta_instance::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                vendetta_instance::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let _ = std::io::copy(&mut stream, &mut writer);
                    let _ = writer.shutdown(std::net::Shutdown::Write);
                });
            }
        });
        path
    }

    /// One connection carried from the end that opens it to the other, which
    /// joins it to `server`: its number and the client's end.
    fn connect_from(
        opener: &Arc<Pipes>,
        acceptor: &Arc<Pipes>,
        server: &std::path::Path,
    ) -> (u32, UnixStream) {
        let (client, near_end) = UnixStream::pair().unwrap();
        // Before any cut: macOS refuses socket options once the peer is gone.
        client
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let s = opener.open().unwrap();
        acceptor.accept(s).unwrap();
        opener.start(s, near_end);
        acceptor.start(s, UnixStream::connect(server).unwrap());
        (s, client)
    }

    fn connect(pair: &Pair, server: &std::path::Path) -> UnixStream {
        connect_from(&pair.near, &pair.far, server).1
    }

    fn pattern(seed: u32, size: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(2_654_435_761) | 1;
        (0..size)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect()
    }

    fn wait_until(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn many_connections_at_once_each_carry_their_own_bytes_both_ways() {
        raise_open_files();
        let dir = tempfile::tempdir().unwrap();
        let server = echo(dir.path());
        let pair = pair();
        // Either end opens them: half each, numbered apart.
        let connected: Vec<_> = (0..MAX_PIPES)
            .map(|n| {
                if n % 2 == 0 {
                    connect_from(&pair.near, &pair.far, &server)
                } else {
                    connect_from(&pair.far, &pair.near, &server)
                }
            })
            .collect();
        let mut numbers: Vec<u32> = connected.iter().map(|(s, _)| *s).collect();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), MAX_PIPES);
        // One more than the link carries is refused at once, by either end.
        assert!(pair.near.open().is_err());
        assert!(pair.far.open().is_err());
        assert!(pair.far.accept(MAX_PIPES as u32 * 2).is_err());
        let clients: Vec<_> = connected
            .into_iter()
            .map(|(s, client)| {
                vendetta_instance::spawn(move || {
                    let sent = pattern(s, 64 * 1024 + (s % 64) as usize * 4099);
                    let mut writer = client.try_clone().unwrap();
                    let body = sent.clone();
                    let writing = vendetta_instance::spawn(move || {
                        writer.write_all(&body).unwrap();
                        // Half-close: the echo still answers everything after it.
                        writer.shutdown(std::net::Shutdown::Write).unwrap();
                    });
                    let mut echoed = Vec::new();
                    (&client).read_to_end(&mut echoed).unwrap();
                    writing.join().unwrap();
                    assert!(echoed == sent, "connection {s} got other bytes back");
                })
            })
            .collect();
        for client in clients {
            client.join().unwrap();
        }
        // Both ways ended on both ends: nothing left open.
        wait_until("pipes removed", || {
            pair.near.is_empty() && pair.far.is_empty()
        });
        assert!(pair.held.load(Ordering::Acquire) <= WINDOW);
    }

    #[test]
    fn a_reader_that_stops_holds_back_its_sender_within_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slow.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let pair = pair();
        let client = connect(&pair, &path);
        let (server, _) = listener.accept().unwrap();
        // The client writes far more than the window and the sockets hold;
        // the server reads nothing yet.
        let total = 16 * 1024 * 1024;
        let writing = {
            let mut client = client.try_clone().unwrap();
            vendetta_instance::spawn(move || client.write_all(&pattern(1, total)).unwrap())
        };
        // sleep-ok: a window in which a sender not held back would finish its 16 MiB.
        std::thread::sleep(Duration::from_millis(500));
        assert!(!writing.is_finished(), "the sender was not held back");
        assert!(pair.held.load(Ordering::Acquire) <= WINDOW);
        // Read now: everything arrives, in order.
        let mut got = vec![0; total];
        (&server).read_exact(&mut got).unwrap();
        writing.join().unwrap();
        assert!(got == pattern(1, total));
        assert!(pair.held.load(Ordering::Acquire) <= WINDOW);
    }

    #[test]
    fn a_peer_gone_ends_every_connection() {
        let dir = tempfile::tempdir().unwrap();
        let server = echo(dir.path());
        let pair = pair();
        let clients: Vec<_> = (0..8).map(|_| connect(&pair, &server)).collect();
        for client in &clients {
            (&*client).write_all(b"ping").unwrap();
            let mut answer = [0; 4];
            (&*client).read_exact(&mut answer).unwrap();
        }
        // The link ends: no more lines, and each end shuts what it holds.
        pair.cut.store(true, Ordering::Release);
        pair.near.shut_all();
        pair.far.shut_all();
        for client in &clients {
            let mut rest = Vec::new();
            assert_eq!((&*client).read_to_end(&mut rest).unwrap(), 0);
        }
        assert_eq!((pair.near.len(), pair.far.len()), (0, 0));
    }

    #[test]
    fn a_shut_from_the_peer_or_a_refused_connect_ends_the_client() {
        let dir = tempfile::tempdir().unwrap();
        let server = echo(dir.path());
        let pair = pair();
        let (s, client) = connect_from(&pair.near, &pair.far, &server);
        pair.far.shut(s, Some("gone".into()), true);
        let mut rest = Vec::new();
        assert_eq!((&client).read_to_end(&mut rest).unwrap(), 0);
        wait_until("near shut", || pair.near.is_empty());
        // Opened near, never connected far: the far end says so.
        let (client, near_end) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let s = pair.near.open().unwrap();
        pair.near.start(s, near_end);
        (pair.far.send)(Pipe::Shut {
            s,
            error: Some("No such socket".into()),
        });
        assert_eq!((&client).read_to_end(&mut rest).unwrap(), 0);
    }

    #[test]
    fn a_peer_past_its_window_loses_the_pipe() {
        let pair = pair();
        let s = pair.near.open().unwrap();
        let big = STANDARD.encode(vec![0; WINDOW + 1]);
        pair.near.receive(Pipe::Data { s, data: big });
        assert_eq!(pair.near.len(), 0);
        let s = pair.near.open().unwrap();
        pair.near.receive(Pipe::Data {
            s,
            data: "not base64!".into(),
        });
        assert_eq!(pair.near.len(), 0);
    }

    #[test]
    fn each_end_opens_only_in_its_own_range() {
        let pair = pair();
        let near = pair.near.open().unwrap();
        let far = pair.far.open().unwrap();
        assert!(Side::Dialer.owns(near) && Side::Listener.owns(far));
        // A peer may not claim a number of this end's.
        assert!(pair.near.accept(near + 1).is_err());
        assert!(pair.far.accept(far + 1).is_err());
        pair.near.accept(far).unwrap();
        pair.far.accept(near).unwrap();
        assert!(pair.far.accept(near).is_err(), "accepted twice");
    }

    #[test]
    fn lines_have_their_documented_shape() {
        assert_eq!(
            serde_json::to_value(Pipe::Data {
                s: 1,
                data: "aGk=".into()
            })
            .unwrap(),
            serde_json::json!({"data": {"s": 1, "data": "aGk="}})
        );
        assert_eq!(
            serde_json::to_value(Pipe::Shut { s: 2, error: None }).unwrap(),
            serde_json::json!({"shut": {"s": 2}})
        );
        assert!(serde_json::from_value::<Pipe>(serde_json::json!({"ack": {"s": 1}})).is_err());
    }
}
