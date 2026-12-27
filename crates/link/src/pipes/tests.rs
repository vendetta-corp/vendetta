//! Unit tests for link pipes, windowing, suspension, and socket joins.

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
            let line: Pipe = serde_json::from_slice(&serde_json::to_vec(&line).unwrap()).unwrap();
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
    // Their threads end with their last pipe, as these tests check.
    pair_lingering(Duration::ZERO)
}

fn pair_lingering(linger: Duration) -> Pair {
    let cut = Arc::new(AtomicBool::new(false));
    let held = Arc::new(AtomicUsize::new(0));
    let (to_far, far_lines) = wire(cut.clone());
    let (to_near, near_lines) = wire(cut.clone());
    let near = Pipes::lingering(Side::Dialer, to_far, MAX_PIPES, linger);
    let far = Pipes::lingering(Side::Listener, to_near, MAX_PIPES, linger);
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
    // Both ends, the server, and every client live in this one process.
    vendetta_protocol_rt::raise_open_files();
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

#[test]
fn a_resumable_pipe_survives_link_suspension_and_resumption() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("slow-echo.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let pair1 = pair();
    let (client, near_end) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let s1 = pair1
        .near
        .open_resumable("pipe-1".into(), "host".into(), "claude.sock".into())
        .unwrap();
    pair1
        .far
        .accept_resumable(s1, "pipe-1".into(), "host".into(), "claude.sock".into())
        .unwrap();
    pair1.near.start(s1, near_end);
    let far_end = UnixStream::connect(&path).unwrap();
    let (mut server, _) = listener.accept().unwrap();
    pair1.far.start(s1, far_end);

    // First half of the stream before suspension.
    let part1 = pattern(11, 400 * 1024);
    // Read as it is written: macOS's sockets hold too little for it all.
    let mut first = client.try_clone().unwrap();
    let part1_send = part1.clone();
    let writing = vendetta_instance::spawn(move || first.write_all(&part1_send).unwrap());
    let mut echoed1 = vec![0u8; part1.len()];
    let echo_thread = vendetta_instance::spawn(move || {
        let mut buf = [0u8; 32 * 1024];
        loop {
            match server.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if server.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = server.shutdown(std::net::Shutdown::Write);
    });
    (&client).read_exact(&mut echoed1).unwrap();
    assert_eq!(echoed1, part1);
    writing.join().unwrap();

    // Start sending part2 while suspending both ends mid-flight.
    let part2 = pattern(22, 512 * 1024);
    let mut writer = client.try_clone().unwrap();
    let part2_send = part2.clone();
    let writing = vendetta_instance::spawn(move || {
        writer.write_all(&part2_send).unwrap();
        writer.shutdown(std::net::Shutdown::Write).unwrap();
    });
    // Wait until some bytes of part2 have entered the pipe before suspending.
    wait_until("part2 bytes entered pipe", || {
        pair1
            .near
            .streams
            .lock()
            .unwrap()
            .get(&s1)
            .is_some_and(|st| st.state.lock().unwrap().tx_offset > part1.len() as u64)
    });
    pair1.cut.store(true, Ordering::Release);
    let mut near_suspended = pair1.near.suspend_all();
    let mut far_suspended = pair1.far.suspend_all();
    assert_eq!(near_suspended.len(), 1);
    assert_eq!(far_suspended.len(), 1);

    // Resume on a brand-new Pipes pair (even through into_parts/from_parts!).
    let (near_meta, near_sock) = near_suspended.pop().unwrap().into_parts();
    let near_restored = SuspendedPipe::from_parts(near_meta, near_sock).unwrap();
    let (far_meta, far_sock) = far_suspended.pop().unwrap().into_parts();
    let far_restored = SuspendedPipe::from_parts(far_meta, far_sock).unwrap();

    let pair2 = pair();
    let s2 = pair2.near.open_resuming(near_restored).unwrap();
    let near_rx = pair2
        .near
        .streams
        .lock()
        .unwrap()
        .get(&s2)
        .unwrap()
        .state
        .lock()
        .unwrap()
        .rx_written;
    let near_weof = pair2
        .near
        .streams
        .lock()
        .unwrap()
        .get(&s2)
        .unwrap()
        .state
        .lock()
        .unwrap()
        .wrote_eof;
    let (far_rx, far_weof) = pair2
        .far
        .resume_accept(s2, far_restored, near_rx, near_weof)
        .unwrap();
    pair2.far.start_resumed_accept(s2, near_weof);
    pair2.near.finish_resume_open(s2, far_rx, far_weof);

    writing.join().unwrap();
    let mut echoed2 = Vec::new();
    (&client).read_to_end(&mut echoed2).unwrap();
    assert_eq!(echoed2.len(), part2.len());
    assert!(echoed2 == part2, "resumed stream corrupted bytes");
    echo_thread.join().unwrap();
    wait_until("resumed pipes finished", || {
        pair2.near.is_empty() && pair2.far.is_empty()
    });
}

#[test]
fn reopen_pending_resume_only_when_unstarted() {
    let pair1 = pair();
    let (mut client, near_sock) = UnixStream::pair().unwrap();
    let s1 = pair1
        .near
        .open_resumable("pipe-unstarted".into(), "host".into(), "claude.sock".into())
        .unwrap();
    pair1.near.start(s1, near_sock);
    client.write_all(b"POST /v1/messages").unwrap();
    wait_until("unacked queued", || {
        pair1
            .near
            .streams
            .lock()
            .unwrap()
            .get(&s1)
            .is_some_and(|st| st.state.lock().unwrap().tx_offset > 0)
    });
    pair1.cut.store(true, Ordering::Release);
    let mut suspended = pair1.near.suspend_all();
    assert_eq!(suspended.len(), 1);

    let pair2 = pair();
    let s2 = pair2.near.open_resuming(suspended.pop().unwrap()).unwrap();
    assert_eq!(
        pair2.near.reopen_pending_resume(s2),
        Some(("pipe-unstarted".into(), "host".into(), "claude.sock".into()))
    );
    // Once resumed/reopened, pending_resume clears and it cannot reopen again.
    pair2.far.accept(s2).unwrap();
    let (far_sock, mut server) = UnixStream::pair().unwrap();
    pair2.far.start(s2, far_sock);
    pair2.near.finish_resume_open(s2, 0, false);
    assert_eq!(pair2.near.reopen_pending_resume(s2), None);
    let mut buf = [0u8; 32];
    let n = server.read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"POST /v1/messages");
    drop(client);
    drop(server);
    wait_until("reopened pipe finished", || {
        pair2.near.is_empty() && pair2.far.is_empty()
    });
}

/// Threads of this process named `name`.
#[cfg(target_os = "linux")]
fn threads(name: &str) -> usize {
    thread_ids(name).len()
}

/// The ids of this process's threads named `name`, in order.
#[cfg(target_os = "linux")]
fn thread_ids(name: &str) -> Vec<u64> {
    let mut ids: Vec<u64> = std::fs::read_dir("/proc/self/task")
        .unwrap()
        .filter_map(|task| {
            let path = task.ok()?.path();
            let comm = std::fs::read_to_string(path.join("comm")).ok()?;
            (comm.trim_end() == name)
                .then(|| path.file_name()?.to_str()?.parse().ok())
                .flatten()
        })
        .collect();
    ids.sort_unstable();
    ids
}

/// A pipe opened near whose far end is not joined yet: its number and the client's end.
fn half_open(pair: &Pair) -> (u32, UnixStream) {
    let (client, near_end) = UnixStream::pair().unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let s = pair.near.open().unwrap();
    pair.far.accept(s).unwrap();
    pair.near.start(s, near_end);
    (s, client)
}

#[cfg(target_os = "linux")]
#[test]
fn one_thread_on_each_end_copies_every_pipe_and_ends_with_the_last() {
    // Both ends, the server, and every client live in this one process.
    vendetta_protocol_rt::raise_open_files();
    let dir = tempfile::tempdir().unwrap();
    let server = echo(dir.path());
    let pair = pair();
    let clients: Vec<_> = (0..MAX_PIPES).map(|_| connect(&pair, &server)).collect();
    for client in &clients {
        (&*client).write_all(b"ping").unwrap();
        let mut answer = [0; 4];
        (&*client).read_exact(&mut answer).unwrap();
    }
    assert_eq!(threads("link pipes"), 2, "one per end");
    assert_eq!(threads("pipe connect"), 0);
    drop(clients);
    wait_until("pipes removed", || {
        pair.near.is_empty() && pair.far.is_empty()
    });
    wait_until("the threads ended", || threads("link pipes") == 0);
}

/// Four pipes carrying bytes, two of them resumable, and the clients' ends.
#[cfg(target_os = "linux")]
fn busy(pair: &Pair, server: &std::path::Path) -> Vec<(u32, UnixStream)> {
    let carried: Vec<_> = (0..4)
        .map(|n| {
            if n % 2 == 0 {
                return connect_from(&pair.near, &pair.far, server);
            }
            let (client, near_end) = UnixStream::pair().unwrap();
            let id = format!("pipe-{n}");
            let s = pair
                .near
                .open_resumable(id.clone(), "host".into(), "echo.sock".into())
                .unwrap();
            pair.far
                .accept_resumable(s, id, "host".into(), "echo.sock".into())
                .unwrap();
            pair.near.start(s, near_end);
            pair.far.start(s, UnixStream::connect(server).unwrap());
            (s, client)
        })
        .collect();
    for (_, client) in &carried {
        (&*client).write_all(b"ping").unwrap();
        let mut answer = [0; 4];
        (&*client).read_exact(&mut answer).unwrap();
    }
    assert_eq!(threads("link pipes"), 2);
    carried
}

#[cfg(target_os = "linux")]
#[test]
fn the_threads_end_with_the_last_pipe_however_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let server = echo(dir.path());
    let ended = || wait_until("the threads ended", || threads("link pipes") == 0);
    // The link ends: each end shuts what it holds.
    let ends = pair();
    let _clients = busy(&ends, &server);
    ends.cut.store(true, Ordering::Release);
    ends.near.shut_all();
    ends.far.shut_all();
    ended();
    // The link is replaced: each end suspends what it holds.
    let ends = pair();
    let _clients = busy(&ends, &server);
    ends.cut.store(true, Ordering::Release);
    assert_eq!(ends.near.suspend_all().len(), 2);
    assert_eq!(ends.far.suspend_all().len(), 2);
    ended();
    // The peer shuts each pipe: the last one's shut comes from its line.
    let ends = pair();
    let clients = busy(&ends, &server);
    for (s, _) in &clients {
        ends.near.shut(*s, None, true);
    }
    wait_until("both ends shut", || {
        ends.near.is_empty() && ends.far.is_empty()
    });
    ended();
}

/// Between requests the threads wait for the next pipe, so the next starts
/// none; when the link ends they end at once, idle or not. The linger is
/// longer than any test's wait, so only the link's end can end them.
#[cfg(target_os = "linux")]
#[test]
fn the_threads_outlive_the_last_pipe_for_the_next_and_end_with_the_link() {
    let dir = tempfile::tempdir().unwrap();
    let server = echo(dir.path());
    for suspend in [false, true] {
        let ends = pair_lingering(Duration::from_secs(3600));
        let ping = || {
            let client = connect(&ends, &server);
            (&client).write_all(b"ping").unwrap();
            client.shutdown(std::net::Shutdown::Write).unwrap();
            let mut answer = Vec::new();
            (&client).read_to_end(&mut answer).unwrap();
            assert_eq!(answer, b"ping");
            wait_until("pipes removed", || {
                ends.near.is_empty() && ends.far.is_empty()
            });
        };
        ping();
        let waiting = thread_ids("link pipes");
        assert_eq!(waiting.len(), 2);
        ping();
        assert_eq!(thread_ids("link pipes"), waiting);
        if suspend {
            assert!(ends.near.suspend_all().is_empty());
            assert!(ends.far.suspend_all().is_empty());
        } else {
            ends.near.shut_all();
            ends.far.shut_all();
        }
        wait_until("the threads ended", || threads("link pipes") == 0);
    }
}

#[test]
fn a_join_writes_its_header_before_the_pipes_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("server.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let pair = pair();
    let (s, client) = half_open(&pair);
    // The client speaks before the far end joins: its bytes wait.
    (&client).write_all(b"hello").unwrap();
    pair.far.join(s, path, b"HEADER\n".to_vec());
    let (server, _) = listener.accept().unwrap();
    let mut got = [0; 12];
    (&server).read_exact(&mut got).unwrap();
    assert_eq!(&got, b"HEADER\nhello");
    (&server).write_all(b"answer").unwrap();
    let mut answer = [0; 6];
    (&client).read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"answer");
}

#[test]
fn a_join_that_cannot_finish_by_its_deadline_shuts_the_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let pair = pair();
    // No socket there: at once.
    let (s, client) = half_open(&pair);
    pair.far
        .join(s, dir.path().join("missing.sock"), Vec::new());
    assert_eq!((&client).read_to_end(&mut Vec::new()).unwrap(), 0);
    // A server that takes the connection and never reads a header larger
    // than the socket holds: by the deadline.
    let path = dir.path().join("deaf.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let (s, client) = half_open(&pair);
    let started = Instant::now();
    let wait = Duration::from_millis(300);
    pair.far
        .join_by(s, path.clone(), vec![0; 16 << 20], started + wait);
    let (_deaf, _) = listener.accept().unwrap();
    assert_eq!((&client).read_to_end(&mut Vec::new()).unwrap(), 0);
    assert!(started.elapsed() >= wait);
    wait_until("both ends shut", || {
        pair.near.is_empty() && pair.far.is_empty()
    });
    #[cfg(target_os = "linux")]
    assert_eq!(threads("pipe connect"), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn a_join_to_a_full_backlog_tries_again_until_its_deadline() {
    use rustix::net::{AddressFamily, SocketAddrUnix, SocketType, bind, listen, socket};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("busy.sock");
    // A server that accepts nothing, its backlog full.
    let listener = socket(AddressFamily::UNIX, SocketType::STREAM, None).unwrap();
    bind(&listener, &SocketAddrUnix::new(&path).unwrap()).unwrap();
    listen(&listener, 0).unwrap();
    let mut waiting = Vec::new();
    while let Some(stream) = vendetta_protocol_rt::bounded::try_connect(&path).unwrap() {
        waiting.push(stream);
    }
    let pair = pair();
    let (s, client) = half_open(&pair);
    let started = Instant::now();
    let wait = Duration::from_millis(300);
    pair.far
        .join_by(s, path.clone(), Vec::new(), started + wait);
    assert_eq!((&client).read_to_end(&mut Vec::new()).unwrap(), 0);
    assert!(started.elapsed() >= wait);
    // Room again: the next join connects.
    drop(waiting);
    drop(listener);
    let server = echo(dir.path());
    let (s, client) = half_open(&pair);
    pair.far.join(s, server, Vec::new());
    (&client).write_all(b"ping").unwrap();
    let mut answer = [0; 4];
    (&client).read_exact(&mut answer).unwrap();
}

#[test]
fn a_slow_reader_gets_a_long_answer_after_its_question_ended() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("answer.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let pair = pair();
    let client = connect(&pair, &path);
    let (server, _) = listener.accept().unwrap();
    let answer = pattern(5, 8 << 20);
    let serving = {
        let answer = answer.clone();
        vendetta_instance::spawn(move || {
            let mut question = Vec::new();
            (&server).read_to_end(&mut question).unwrap();
            assert_eq!(question, b"question");
            (&server).write_all(&answer).unwrap();
        })
    };
    (&client).write_all(b"question").unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    // A reader slower than the pipe: a little at a time.
    let mut got = Vec::new();
    let mut piece = [0; 4096];
    loop {
        let read = (&client).read(&mut piece).unwrap();
        if read == 0 {
            break;
        }
        got.extend_from_slice(&piece[..read]);
    }
    serving.join().unwrap();
    assert!(got == answer);
    assert!(pair.held.load(Ordering::Acquire) <= WINDOW);
    wait_until("pipe removed", || {
        pair.near.is_empty() && pair.far.is_empty()
    });
}

#[test]
fn a_server_gone_mid_stream_ends_the_pipe_both_ways() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gone.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let pair = pair();
    let client = connect(&pair, &path);
    let (server, _) = listener.accept().unwrap();
    let writing = {
        let mut client = client.try_clone().unwrap();
        vendetta_instance::spawn(move || {
            let chunk = vec![1; 64 << 10];
            // Ends once the pipe does.
            while client.write_all(&chunk).is_ok() {}
        })
    };
    let mut some = [0; 4096];
    (&server).read_exact(&mut some).unwrap();
    drop(server);
    // Its end shut with the client's bytes unread: an end of file, or a reset.
    match (&client).read_to_end(&mut Vec::new()) {
        Ok(read) => assert_eq!(read, 0),
        Err(error) => assert_eq!(error.kind(), ErrorKind::ConnectionReset),
    }
    writing.join().unwrap();
    wait_until("both ends shut", || {
        pair.near.is_empty() && pair.far.is_empty()
    });
}
