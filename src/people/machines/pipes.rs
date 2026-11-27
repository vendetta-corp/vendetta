//! Byte streams carried over a machine's link: each connection to a socket
//! the reporter serves inside the machine (`sockets.rs`) is one pipe, joined
//! on the host to the proxy socket of the same name. Both ends run the same
//! code: a reader thread copies the local socket into `data` lines while the
//! peer has room, a writer thread copies the peer's `data` into the local
//! socket and acks what it wrote. Each direction holds at most [`WINDOW`]
//! bytes not yet acked, so neither side buffers more, whatever the far
//! socket's reader does. `eof` is a half-close, `shut` an end of both ways.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    io::{ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    sync::{Arc, Condvar, Mutex, OnceLock},
    thread,
};

/// Bytes either direction of a pipe may have in flight, not yet acked.
pub const WINDOW: usize = 256 * 1024;
/// The most one `data` line carries.
pub const CHUNK: usize = 32 * 1024;
/// Pipes open at once on one link.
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
    send: Sender,
    streams: Mutex<HashMap<u32, Arc<Stream>>>,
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
    pub fn new(send: Sender) -> Arc<Self> {
        Arc::new(Self {
            send,
            streams: Mutex::default(),
        })
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.streams.lock().unwrap().len()
    }

    /// Takes pipe `s`, before its socket is connected: the peer's bytes wait
    /// for [`Pipes::start`].
    pub fn open(&self, s: u32) -> anyhow::Result<()> {
        let mut streams = self.streams.lock().unwrap();
        anyhow::ensure!(!streams.contains_key(&s), "Pipe {s} is open already");
        anyhow::ensure!(streams.len() < MAX_PIPES, "Too many connections");
        streams.insert(
            s,
            Arc::new(Stream {
                s,
                socket: OnceLock::new(),
                state: Mutex::default(),
                changed: Condvar::new(),
            }),
        );
        Ok(())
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
            let spawned = thread::Builder::new()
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
        thread::spawn(move || {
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

    fn pair() -> Pair {
        let cut = Arc::new(AtomicBool::new(false));
        let held = Arc::new(AtomicUsize::new(0));
        let (to_far, far_lines) = wire(cut.clone());
        let (to_near, near_lines) = wire(cut.clone());
        let near = Pipes::new(to_far);
        let far = Pipes::new(to_near);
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
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    let _ = std::io::copy(&mut stream, &mut writer);
                    let _ = writer.shutdown(std::net::Shutdown::Write);
                });
            }
        });
        path
    }

    /// One connection carried near to far: the client's end, as a process
    /// inside the machine holds it.
    fn connect(pair: &Pair, s: u32, server: &std::path::Path) -> UnixStream {
        let (client, near_end) = UnixStream::pair().unwrap();
        pair.near.open(s).unwrap();
        pair.far.open(s).unwrap();
        pair.near.start(s, near_end);
        pair.far.start(s, UnixStream::connect(server).unwrap());
        client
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
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn many_connections_at_once_each_carry_their_own_bytes_both_ways() {
        let dir = tempfile::tempdir().unwrap();
        let server = echo(dir.path());
        let pair = pair();
        let connected: Vec<_> = (0..MAX_PIPES as u32)
            .map(|s| (s, connect(&pair, s, &server)))
            .collect();
        // One more than the link carries is refused at once.
        assert!(pair.near.open(MAX_PIPES as u32).is_err());
        let clients: Vec<_> = connected
            .into_iter()
            .map(|(s, client)| {
                thread::spawn(move || {
                    let sent = pattern(s, 64 * 1024 + s as usize * 4099);
                    let mut writer = client.try_clone().unwrap();
                    let body = sent.clone();
                    let writing = thread::spawn(move || {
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
            pair.near.len() == 0 && pair.far.len() == 0
        });
        assert!(pair.held.load(Ordering::Acquire) <= WINDOW);
    }

    #[test]
    fn a_reader_that_stops_holds_back_its_sender_within_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("slow.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let pair = pair();
        let client = connect(&pair, 7, &path);
        let (server, _) = listener.accept().unwrap();
        // The client writes far more than the window and the sockets hold;
        // the server reads nothing yet.
        let total = 16 * 1024 * 1024;
        let writing = {
            let mut client = client.try_clone().unwrap();
            thread::spawn(move || client.write_all(&pattern(1, total)).unwrap())
        };
        thread::sleep(Duration::from_millis(500));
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
        let clients: Vec<_> = (0..8).map(|s| connect(&pair, s, &server)).collect();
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
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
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
        let client = connect(&pair, 1, &server);
        pair.far.shut(1, Some("gone".into()), true);
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut rest = Vec::new();
        assert_eq!((&client).read_to_end(&mut rest).unwrap(), 0);
        wait_until("near shut", || pair.near.len() == 0);
        // Opened near, never connected far: the far end says so.
        let (client, near_end) = UnixStream::pair().unwrap();
        pair.near.open(2).unwrap();
        pair.near.start(2, near_end);
        (pair.far.send)(Pipe::Shut {
            s: 2,
            error: Some("No such socket".into()),
        });
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert_eq!((&client).read_to_end(&mut rest).unwrap(), 0);
    }

    #[test]
    fn a_peer_past_its_window_loses_the_pipe() {
        let pair = pair();
        pair.near.open(3).unwrap();
        let big = STANDARD.encode(vec![0; WINDOW + 1]);
        pair.near.receive(Pipe::Data { s: 3, data: big });
        assert_eq!(pair.near.len(), 0);
        pair.near.open(4).unwrap();
        pair.near.receive(Pipe::Data {
            s: 4,
            data: "not base64!".into(),
        });
        assert_eq!(pair.near.len(), 0);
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
