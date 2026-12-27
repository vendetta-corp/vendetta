//! One socket per target, served to the target's uid alone (the socket's peer credentials),
//! within limits per target, per uid, and in all: the Claude proxy's sockets,
//! and any plugin's that serves git the same way.
use anyhow::{Context, Result};
use std::{
    io::{ErrorKind, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
use vendetta_protocol_rt::poller::{Event, Events, PollMode, Poller};

/// Where a socket is served, and for whom.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// What logs name it by.
    pub id: String,
    pub dir: PathBuf,
    /// `dir` as the target's processes see it.
    pub inside: PathBuf,
    /// The account its processes run as: the admin's, whose processes alone
    /// connect; containers reach only the sockets mounted into them.
    pub uid: u32,
    /// Whose it is, for its share of connections: a person's name, or empty
    /// for the admin's own.
    pub owner: String,
    /// Each connection to it only brings one accepted elsewhere, which is
    /// served in its place (`vendetta_handover::hand_connection`).
    pub handed: bool,
}

/// One socket per target, with its connections.
pub struct Listener {
    pub signals: Arc<Signals>,
    /// The connections being served, each removed once it ends, so stopping
    /// can end them all.
    pub connections: Connections,
    pub open: Arc<AtomicUsize>,
    pub refused_ms: Arc<AtomicU64>,
    pub thread: Option<thread::JoinHandle<Option<UnixListener>>>,
    /// Its socket's path.
    pub path: PathBuf,
    /// The file it bound there.
    pub inode: Inode,
}

/// A socket's file, as [`vendetta_handover::socket_inode`] has it: its listener
/// removes that one alone, as another proxy may have bound the path since.
pub type Inode = Option<(u64, u64)>;

impl Listener {
    /// Whether its socket is still there: a target's folder removed and made
    /// again, as a sandbox project removed and remade by its name, takes it,
    /// and the target is then served again.
    pub fn present(&self) -> bool {
        std::fs::symlink_metadata(&self.path)
            .is_ok_and(|meta| std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()))
    }
}

/// What ends a listener's accepting: each wakes its thread, which waits on its
/// socket and on these alone.
pub struct Signals {
    stop: AtomicBool,
    handover: AtomicBool,
    poller: Poller,
}

impl Signals {
    fn new() -> std::io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            stop: AtomicBool::new(false),
            handover: AtomicBool::new(false),
            poller: Poller::new()?,
        }))
    }

    /// Stops accepting; the thread removes the socket.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.poller.wake();
    }

    /// Stops accepting and keeps the socket, which the thread returns, for
    /// the next process.
    pub fn hand_over(&self) {
        self.handover.store(true, Ordering::Release);
        self.stop();
    }
}

/// The connections a listener serves now, by a number of their own.
pub type Connections = Arc<Mutex<std::collections::HashMap<u64, UnixStream>>>;

/// The connections open, in all and per person.
pub struct Slots {
    limits: Limits,
    counts: Mutex<(usize, std::collections::HashMap<String, usize>)>,
}

/// One connection's place, given back when it ends.
pub struct Slot {
    slots: Arc<Slots>,
    target: Arc<AtomicUsize>,
    owner: String,
}

impl Slots {
    /// The connections held in all, and the people holding any.
    pub fn held(&self) -> (usize, usize) {
        let counts = self.counts.lock().unwrap();
        (counts.0, counts.1.len())
    }

    pub fn new(limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            limits,
            counts: Mutex::default(),
        })
    }

    /// A place for a connection of `owner`'s on a target with `target`
    /// open, or none when the target, the person, or the proxy is full.
    pub fn take(self: &Arc<Self>, target: &Arc<AtomicUsize>, owner: &str) -> Option<Slot> {
        let mut counts = self.counts.lock().unwrap();
        let theirs = counts.1.get(owner).copied().unwrap_or(0);
        let limits = self.limits;
        if counts.0 >= limits.in_all
            || theirs >= limits.per_person
            || target.load(Ordering::Acquire) >= limits.per_target
        {
            return None;
        }
        counts.0 += 1;
        counts.1.insert(owner.to_owned(), theirs + 1);
        target.fetch_add(1, Ordering::AcqRel);
        Some(Slot {
            slots: self.clone(),
            target: target.clone(),
            owner: owner.to_owned(),
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.target.fetch_sub(1, Ordering::AcqRel);
        let mut counts = self.slots.counts.lock().unwrap();
        counts.0 -= 1;
        if let Some(theirs) = counts.1.get_mut(&self.owner) {
            *theirs -= 1;
            if *theirs == 0 {
                counts.1.remove(&self.owner);
            }
        }
    }
}

/// The uid and pid of a connection's peer, as the kernel recorded them.
#[cfg(target_os = "linux")]
pub fn peer_uid(stream: &UnixStream) -> Option<(u32, i32)> {
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most `length` bytes into `credentials`.
    let result = unsafe {
        libc::getsockopt(
            std::os::fd::AsRawFd::as_raw_fd(stream),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut credentials).cast(),
            &mut length,
        )
    };
    (result == 0).then_some((credentials.uid, credentials.pid))
}

/// The uid and pid of a connection's peer, as the kernel recorded them.
#[cfg(not(target_os = "linux"))]
pub fn peer_uid(stream: &UnixStream) -> Option<(u32, i32)> {
    let (pid, uid) = vendetta_protocol_rt::process::peer(stream).ok()?;
    Some((uid, pid as i32))
}

/// Whether a connection's peer is the target's uid.
pub fn admitted(stream: &UnixStream, uid: u32) -> Result<(), Option<(u32, i32)>> {
    match peer_uid(stream) {
        Some((peer, _)) if peer == uid => Ok(()),
        other => Err(other),
    }
}

/// The target's folder and its socket, made afresh, private: 0700 and 0600.
/// What tells targets apart is which folder is mounted where.
/// Makes a target's folder, and any folder missing above it, private.
pub fn make_folder(dir: &Path) -> Result<()> {
    let mut missing = Vec::new();
    let mut folder = dir;
    while !folder.exists() {
        missing.push(folder.to_path_buf());
        folder = folder.parent().context("The target folder has no parent")?;
    }
    for folder in missing.iter().rev() {
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(folder)
            .or_else(|error| if folder.is_dir() { Ok(()) } else { Err(error) })
            .with_context(|| format!("Make {}", folder.display()))?;
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Whether a target whose socket vanished may be served again: only while
/// the folder holding its folder is there. A sandbox removed takes that
/// folder; serving it again would make it anew under the removal, which then
/// finds it not empty. Remade by its name, it is there again.
pub fn serve_again(dir: &Path) -> bool {
    dir.parent().is_none_or(Path::exists)
}

pub fn bind(spot: &Spot, socket: &str) -> Result<(UnixListener, Inode)> {
    make_folder(&spot.dir)?;
    let path = spot.dir.join(socket);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()) => {
            std::fs::remove_file(&path)?
        }
        Ok(_) => anyhow::bail!("{} is not a socket", path.display()),
        Err(_) => {}
    }
    let listener =
        UnixListener::bind(&path).with_context(|| format!("Listen on {}", path.display()))?;
    let inode = vendetta_handover::socket_inode(&path);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok((listener, inode))
}

/// Removes `name` in a target's folder if it is a socket or a file there:
/// one this plugin left for a login the target no longer gets. A socket
/// someone listens on is another proxy's, and stays.
pub fn remove_stale(dir: &Path, name: &str) {
    let path = dir.join(name);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return;
    };
    let unused = || {
        vendetta_protocol_rt::bounded::try_connect(&path)
            .is_err_and(|error| error.kind() == ErrorKind::ConnectionRefused)
    };
    if meta.file_type().is_file()
        || (std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()) && unused())
    {
        let _ = std::fs::remove_file(&path);
    }
}

pub type Handler = Arc<dyn Fn(UnixStream) + Send + Sync>;

/// Serves `socket` in the target's folder: each connection of this
/// account, while its person's slots last, goes to `handler` on a thread of its own.
pub fn listen(
    spot: &Spot,
    socket: &str,
    slots: &Arc<Slots>,
    busy: Option<&'static str>,
    handler: Handler,
) -> Result<Listener> {
    let bound = bind(spot, socket)?;
    listen_existing(bound, spot, socket, slots, busy, handler)
}

/// Serves an already-bound `listener` (such as one handed over across a proxy
/// restart) in the target's folder.
pub fn listen_existing(
    (listener, inode): (UnixListener, Inode),
    spot: &Spot,
    socket: &str,
    slots: &Arc<Slots>,
    busy: Option<&'static str>,
    handler: Handler,
) -> Result<Listener> {
    let path = spot.dir.join(socket);
    if path.exists() {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    listener.set_nonblocking(true)?;
    let signals = Signals::new().context("Make a listener's poller")?;
    signals
        .poller
        .add(&listener, Event::readable(0), PollMode::Edge)
        .context("Watch a listener")?;
    let state = Listener {
        signals,
        connections: Arc::default(),
        open: Arc::new(AtomicUsize::new(0)),
        refused_ms: Arc::new(AtomicU64::new(0)),
        thread: None,
        path: path.clone(),
        inode,
    };
    let accepting = Accepting {
        id: spot.id.clone(),
        uid: spot.uid,
        owner: spot.owner.clone(),
        path,
        inode,
        handed: spot.handed,
        slots: slots.clone(),
        signals: state.signals.clone(),
        connections: state.connections.clone(),
        open: state.open.clone(),
        refused: state.refused_ms.clone(),
        busy,
        handler,
    };
    let thread = vendetta_instance::Builder::new()
        .name(format!("proxy {} {socket}", spot.id))
        .spawn(move || accept(listener, accepting))
        .context("Start a listener thread")?;
    Ok(Listener {
        thread: Some(thread),
        ..state
    })
}

/// A connection's error, logged unless it is only a client gone quiet.
pub fn quiet_error(id: &str, error: &anyhow::Error) {
    let text = format!("{error:#}");
    if !text.contains("timed out") && !text.contains("Resource temporarily unavailable") {
        eprintln!("{}: {id}: {text}", crate::program());
    }
}

/// What a listener thread needs.
pub struct Accepting {
    pub id: String,
    pub uid: u32,
    pub owner: String,
    pub path: PathBuf,
    pub inode: Inode,
    /// As [`Spot::handed`].
    pub handed: bool,
    pub slots: Arc<Slots>,
    /// Its poller watches `listener`, edge-triggered.
    pub signals: Arc<Signals>,
    pub connections: Connections,
    pub open: Arc<AtomicUsize>,
    pub refused: Arc<AtomicU64>,
    /// The JSON body of a 503 when full; with none, the connection is closed.
    pub busy: Option<&'static str>,
    pub handler: Handler,
}

/// Accepts until stopped, waiting on the socket's poller whenever the queue
/// is empty: it is edge-triggered, so each wait follows an accept that found
/// none.
pub fn accept(listener: UnixListener, accepting: Accepting) -> Option<UnixListener> {
    let Accepting {
        id,
        uid,
        owner,
        path,
        inode,
        handed,
        slots,
        signals,
        connections,
        open,
        refused,
        busy,
        handler,
    } = accepting;
    let mut next = 0u64;
    let mut events = Events::new();
    while !signals.stop.load(Ordering::Acquire) {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                signals.poller.wait(&mut events, None);
                continue;
            }
            Err(error) => {
                // Out of descriptors, say: tried again after a while, which a
                // connection arriving does not cut short, so the log gets a
                // line a while at most. Stopping does.
                eprintln!("{}: {id} accept: {error}", crate::program());
                let until = std::time::Instant::now() + ACCEPT_AGAIN;
                while !signals.stop.load(Ordering::Acquire) {
                    let left = until.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        break;
                    }
                    signals.poller.wait(&mut events, Some(left));
                }
                continue;
            }
        };
        let _ = stream.set_nonblocking(false);
        if let Err(peer) = admitted(&stream, uid) {
            let now = crate::now_ms();
            if refused.swap(now, Ordering::Relaxed) + REFUSED_FOR <= now {
                let (uid, pid) = peer.map_or((None, None), |(uid, pid)| (Some(uid), Some(pid)));
                eprintln!(
                    "{}: {id} refused a connection from uid {uid:?} pid {pid:?}",
                    crate::program()
                );
            }
            continue;
        }
        let Some(slot) = slots.take(&open, &owner) else {
            if let Some(body) = busy {
                let mut stream = stream;
                let _ = write!(
                    stream,
                    "HTTP/1.1 503 Service Unavailable\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
            continue;
        };
        next += 1;
        let number = next;
        if let Ok(clone) = stream.try_clone() {
            connections.lock().unwrap().insert(number, clone);
        }
        let handler = handler.clone();
        let served = connections.clone();
        let ending = signals.clone();
        let spawned = vendetta_instance::Builder::new()
            .name("proxy conn".into())
            .spawn(move || {
                let stream = if handed {
                    brought(&stream, number, &served, &ending)
                } else {
                    Some(stream)
                };
                if let Some(stream) = stream {
                    handler(stream);
                }
                // The list's clone is the connection's last descriptor: ended
                // and closed here, or the client never sees it end.
                if let Some(end) = served.lock().unwrap().remove(&number) {
                    let _ = end.shutdown(std::net::Shutdown::Both);
                }
                drop(slot);
            });
        if spawned.is_err() {
            connections.lock().unwrap().remove(&number);
            eprintln!(
                "{}: {id}: could not start a connection thread",
                crate::program()
            );
        }
    }
    signals.poller.delete(&listener);
    if signals.handover.load(Ordering::Acquire) {
        return Some(listener);
    }
    vendetta_handover::remove_socket_if_inode(&path, inode);
    None
}

/// The connection brought on `control`, put in its place among those served, so
/// stopping ends it too.
fn brought(
    control: &UnixStream,
    number: u64,
    served: &Connections,
    signals: &Signals,
) -> Option<UnixStream> {
    let client = vendetta_handover::take_connection(control).ok()?;
    served
        .lock()
        .unwrap()
        .insert(number, client.try_clone().ok()?);
    // Stopped before it was among them.
    let stopped = signals.stop.load(Ordering::Acquire) && !signals.handover.load(Ordering::Acquire);
    (!stopped).then_some(client)
}

pub fn stop_listener(listener: Listener) {
    listener.signals.stop();
    for (_, stream) in listener.connections.lock().unwrap().drain() {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    if let Some(thread) = listener.thread {
        let _ = thread.join();
    }
}

/// Stops accepting new connections on `listener` without shutting down active
/// connections or unlinking the socket file, returning the listening socket
/// and active-connection counters for handover and draining.
pub fn stop_listener_handover(
    listener: Listener,
) -> (Option<UnixListener>, Connections, Arc<AtomicUsize>) {
    listener.signals.hand_over();
    let unix_listener = listener
        .thread
        .and_then(|thread| thread.join().ok().flatten());
    (unix_listener, listener.connections, listener.open)
}

/// Connections served at once: per target, per person (all their targets
/// together), and in all, so no one can take every slot. Git's have their
/// own, smaller.
#[derive(Clone, Copy)]
pub struct Limits {
    pub per_target: usize,
    pub per_person: usize,
    pub in_all: usize,
}

pub const REFUSED_FOR: u64 = 3600 * 1000;

/// How long a listener waits after an accept fails before it tries again.
const ACCEPT_AGAIN: Duration = Duration::from_millis(200);

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};

    /// The process's open descriptors where this test is alone in it: under
    /// nextest, on Linux. Else none counted: `cargo test` (on a Mac)
    /// runs this crate's tests side by side in one process, whose descriptors
    /// move the count; the listener's own counts are checked there.
    fn open_files() -> usize {
        if cfg!(target_os = "linux") && vendetta_instance::var_os("NEXTEST").is_some() {
            std::fs::read_dir("/proc/self/fd").unwrap().count()
        } else {
            0
        }
    }

    /// Served connections leave no descriptor behind, whether the handler or
    /// the client ends them.
    #[test]
    fn connections_close_once_served() {
        let dir = tempfile::tempdir().unwrap();
        let spot = Spot {
            id: "test".into(),
            dir: dir.path().join("target"),
            inside: dir.path().join("target"),
            // SAFETY: getuid has no preconditions.
            uid: unsafe { libc::getuid() },
            owner: String::new(),
            handed: false,
        };
        let slots = Slots::new(Limits {
            per_target: 8,
            per_person: 8,
            in_all: 8,
        });
        let handler: Handler = Arc::new(|stream: UnixStream| {
            let mut line = String::new();
            let mut reader = BufReader::new(&stream);
            if reader.read_line(&mut line).is_ok() && line == "echo\n" {
                let _ = (&stream).write_all(b"ok\n");
            }
        });
        let listener = listen(&spot, "test.sock", &slots, None, handler).unwrap();
        let path = spot.dir.join("test.sock");
        let settle = |wanted: usize| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while (open_files() > wanted || listener.open.load(Ordering::Acquire) > 0)
                && std::time::Instant::now() < deadline
            {
                // sleep-ok: a step of the poll above, until descriptors settle.
                thread::sleep(Duration::from_millis(10));
            }
            open_files()
        };
        let baseline = settle(usize::MAX);
        for round in 0..200 {
            let mut client = UnixStream::connect(&path).unwrap();
            if round % 2 == 0 {
                // Served: the handler answers and the proxy ends it.
                client.write_all(b"echo\n").unwrap();
                let mut answer = String::new();
                client.read_to_string(&mut answer).unwrap();
                assert_eq!(answer, "ok\n");
            }
            // Otherwise the client goes away before asking.
        }
        assert_eq!(settle(baseline), baseline);
        assert!(listener.connections.lock().unwrap().is_empty());
        assert_eq!(slots.held(), (0, 0));
        stop_listener(listener);
    }

    fn spot(dir: &Path) -> Spot {
        Spot {
            id: "test".into(),
            dir: dir.join("target"),
            inside: dir.join("target"),
            // SAFETY: getuid has no preconditions.
            uid: unsafe { libc::getuid() },
            owner: String::new(),
            handed: false,
        }
    }

    #[test]
    fn a_handed_connection_is_served_in_place_of_the_one_that_brought_it() {
        let dir = tempfile::tempdir().unwrap();
        let spot = Spot {
            handed: true,
            ..spot(dir.path())
        };
        let slots = Slots::new(Limits {
            per_target: 8,
            per_person: 8,
            in_all: 8,
        });
        let listener = listen(&spot, "test.sock", &slots, None, echo()).unwrap();
        let hand = || {
            let (client, accepted) = UnixStream::pair().unwrap();
            let mut control = UnixStream::connect(spot.dir.join("test.sock")).unwrap();
            vendetta_handover::hand_connection(&control, &accepted).unwrap();
            let mut said = [0];
            control.read_exact(&mut said).unwrap();
            assert_eq!(said, [vendetta_handover::TAKEN]);
            client
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            client
        };
        let mut client = hand();
        client.write_all(b"echo\n").unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert_eq!(answer, "ok\n");
        // One still open ends with the socket.
        let mut open = hand();
        stop_listener(listener);
        assert_eq!(open.read(&mut [0; 8]).unwrap(), 0);
    }

    fn echo() -> Handler {
        Arc::new(|stream: UnixStream| {
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).is_ok() && line == "echo\n" {
                let _ = (&stream).write_all(b"ok\n");
            }
        })
    }

    /// Runs `f` on a thread of its own, and fails if it has not returned by
    /// `VENDETTA_TEST_LISTEN_MS`: a listener that blocks must still end.
    fn returns<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
        let wait = vendetta_protocol::deadline("LISTEN", Duration::from_secs(10));
        let (sent, got) = std::sync::mpsc::channel();
        thread::spawn(move || sent.send(f()));
        got.recv_timeout(wait).expect("it returned")
    }

    /// An idle listener waits on its socket alone, and stopping it wakes it:
    /// its thread ends and its socket is removed.
    #[test]
    fn stopping_wakes_an_idle_listener() {
        let dir = tempfile::tempdir().unwrap();
        let spot = spot(dir.path());
        let slots = Slots::new(Limits {
            per_target: 8,
            per_person: 8,
            in_all: 8,
        });
        let listener = listen(&spot, "test.sock", &slots, None, echo()).unwrap();
        let path = spot.dir.join("test.sock");
        // Served once, so the thread has accepted and gone back to waiting.
        let mut client = UnixStream::connect(&path).unwrap();
        client.write_all(b"echo\n").unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert_eq!(answer, "ok\n");
        returns(move || stop_listener(listener));
        assert!(!path.exists());
    }

    /// Handing over an idle listener wakes it too, and gives its socket back,
    /// still bound and still queued to.
    #[test]
    fn handing_over_wakes_an_idle_listener() {
        let dir = tempfile::tempdir().unwrap();
        let spot = spot(dir.path());
        let slots = Slots::new(Limits {
            per_target: 8,
            per_person: 8,
            in_all: 8,
        });
        let listener = listen(&spot, "test.sock", &slots, None, echo()).unwrap();
        let inode = listener.inode;
        let (unix, _, open) = returns(move || stop_listener_handover(listener));
        let unix = unix.expect("handover returns the listener");
        assert_eq!(open.load(Ordering::Acquire), 0);
        let path = spot.dir.join("test.sock");
        let mut queued = UnixStream::connect(&path).unwrap();
        queued.write_all(b"echo\n").unwrap();
        let next =
            listen_existing((unix, inode), &spot, "test.sock", &slots, None, echo()).unwrap();
        let mut answer = String::new();
        queued.read_to_string(&mut answer).unwrap();
        assert_eq!(answer, "ok\n");
        returns(move || stop_listener(next));
    }

    /// A stopping listener removes its own socket, never one another proxy
    /// bound at the path since.
    #[test]
    fn stopping_keeps_a_socket_another_proxy_bound() {
        let dir = tempfile::tempdir().unwrap();
        let spot = spot(dir.path());
        let slots = Slots::new(Limits {
            per_target: 8,
            per_person: 8,
            in_all: 8,
        });
        let listener = listen(&spot, "test.sock", &slots, None, echo()).unwrap();
        let _other = bind(&spot, "test.sock").unwrap();
        returns(move || stop_listener(listener));
        UnixStream::connect(spot.dir.join("test.sock")).unwrap();
    }

    #[test]
    fn a_socket_in_use_is_not_stale() {
        let dir = tempfile::tempdir().unwrap();
        let spot = spot(dir.path());
        let path = spot.dir.join("test.sock");
        let other = bind(&spot, "test.sock").unwrap();
        remove_stale(&spot.dir, "test.sock");
        UnixStream::connect(&path).unwrap();
        drop(other);
        remove_stale(&spot.dir, "test.sock");
        assert!(!path.exists());
    }

    /// A burst of connections queued at once is served whole: the listener
    /// takes every queued one before it waits again.
    #[test]
    fn many_connections_at_once_are_all_served() {
        const AT_ONCE: usize = 64;
        let dir = tempfile::tempdir().unwrap();
        let spot = spot(dir.path());
        let slots = Slots::new(Limits {
            per_target: AT_ONCE,
            per_person: AT_ONCE,
            in_all: AT_ONCE,
        });
        let listener = listen(&spot, "test.sock", &slots, None, echo()).unwrap();
        let path = spot.dir.join("test.sock");
        let start = Arc::new(std::sync::Barrier::new(AT_ONCE));
        let clients: Vec<_> = (0..AT_ONCE)
            .map(|_| {
                let (path, start) = (path.clone(), start.clone());
                thread::spawn(move || {
                    start.wait();
                    let mut client = UnixStream::connect(&path).unwrap();
                    client.write_all(b"echo\n").unwrap();
                    let mut answer = String::new();
                    client.read_to_string(&mut answer).unwrap();
                    answer
                })
            })
            .collect();
        let answers = returns(move || {
            clients
                .into_iter()
                .map(|client| client.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert!(answers.iter().all(|answer| answer == "ok\n"));
        returns(move || stop_listener(listener));
        assert_eq!(slots.held(), (0, 0));
    }

    #[test]
    fn handover_keeps_active_connections_and_passes_listener() {
        let dir = tempfile::tempdir().unwrap();
        let spot = Spot {
            id: "test".into(),
            dir: dir.path().join("target"),
            inside: dir.path().join("target"),
            // SAFETY: getuid has no preconditions.
            uid: unsafe { libc::getuid() },
            owner: String::new(),
            handed: false,
        };
        let slots = Slots::new(Limits {
            per_target: 8,
            per_person: 8,
            in_all: 8,
        });
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let handler: Handler = Arc::new(move |mut stream: UnixStream| {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
            let _ = stream.write_all(b"done\n");
        });
        let listener = listen(&spot, "test.sock", &slots, None, handler).unwrap();
        let path = spot.dir.join("test.sock");
        let mut active = UnixStream::connect(&path).unwrap();
        entered_rx.recv().unwrap();

        let inode = listener.inode;
        let (unix_listener, _conns, open) = stop_listener_handover(listener);
        let unix_listener = unix_listener.expect("handover returns listener");
        assert!(path.exists());
        assert_eq!(open.load(Ordering::Acquire), 1);

        // New client connects while listener is between accept threads.
        let mut queued = UnixStream::connect(&path).unwrap();
        let handler2: Handler = Arc::new(|mut stream: UnixStream| {
            let _ = stream.write_all(b"new\n");
        });
        let listener2 = listen_existing(
            (unix_listener, inode),
            &spot,
            "test.sock",
            &slots,
            None,
            handler2,
        )
        .unwrap();
        let mut got_new = String::new();
        queued.read_to_string(&mut got_new).unwrap();
        assert_eq!(got_new, "new\n");

        // Old connection finishes cleanly.
        release_tx.send(()).unwrap();
        let mut got_old = String::new();
        active.read_to_string(&mut got_old).unwrap();
        assert_eq!(got_old, "done\n");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while open.load(Ordering::Acquire) > 0 && std::time::Instant::now() < deadline {
            // sleep-ok: waiting for handler thread cleanup after EOF.
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(open.load(Ordering::Acquire), 0);
        stop_listener(listener2);
    }
    #[test]
    fn a_target_is_served_again_only_while_the_folder_holding_it_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let holder = dir.path().join("sandboxes/gitdemo");
        let target = holder.join("git");
        make_folder(&target).unwrap();
        assert!(serve_again(&target));
        // Its sandbox removed: serving it again would make the folder anew under the removal.
        std::fs::remove_dir_all(&holder).unwrap();
        assert!(!serve_again(&target));
        assert!(!holder.exists());
        // Remade by its name.
        std::fs::create_dir_all(&holder).unwrap();
        assert!(serve_again(&target));
    }
}
