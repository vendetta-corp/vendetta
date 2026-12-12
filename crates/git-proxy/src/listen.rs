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
}

/// One socket of a target, with its connections.
pub struct Listener {
    pub stop: Arc<AtomicBool>,
    /// The connections being served, each removed once it ends, so stopping
    /// can end them all.
    pub connections: Connections,
    pub open: Arc<AtomicUsize>,
    pub refused_ms: Arc<AtomicU64>,
    pub thread: Option<thread::JoinHandle<()>>,
    /// Its socket's path.
    pub path: PathBuf,
}

impl Listener {
    /// Whether its socket is still there: a target's folder removed and made
    /// again, as a sandbox project removed and remade by its name, takes it,
    /// and the target is then served again.
    pub fn present(&self) -> bool {
        std::fs::symlink_metadata(&self.path)
            .is_ok_and(|meta| std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()))
    }
}

/// The connections a listener serves now, by a number of their own.
pub type Connections = Arc<Mutex<std::collections::HashMap<u64, UnixStream>>>;

/// The open-files limit raised to its hard limit, so a burst of connections
/// is not refused at a low soft limit.
pub fn raise_open_files() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes one rlimit into `limit`; setrlimit reads it.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < ceiling(&limit)
        {
            limit.rlim_cur = ceiling(&limit);
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                eprintln!(
                    "{}: could not raise the open-files limit: {}",
                    crate::program(),
                    std::io::Error::last_os_error()
                );
            }
        }
    }
}

/// The highest soft limit: the hard one, which on macOS is at most
/// `OPEN_MAX` (`<sys/syslimits.h>`), since it refuses an unlimited one.
fn ceiling(limit: &libc::rlimit) -> libc::rlim_t {
    #[cfg(target_os = "macos")]
    return limit.rlim_max.min(10_240);
    #[cfg(not(target_os = "macos"))]
    limit.rlim_max
}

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
    let (pid, uid) = vendetta_protocol::process::peer(stream).ok()?;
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

pub fn bind(spot: &Spot, socket: &str) -> Result<UnixListener> {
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
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Removes `name` in a target's folder if it is a socket or a file there:
/// one this plugin left for a login the target no longer gets.
pub fn remove_stale(dir: &Path, name: &str) {
    if let Ok(meta) = std::fs::symlink_metadata(dir.join(name))
        && (meta.file_type().is_file()
            || std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()))
    {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

/// The target's `gitconfig`, replaced whole, private.
pub fn write_gitconfig(spot: &Spot, hosts: &[String]) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let text = crate::git::gitconfig(hosts, &spot.inside.join(crate::git::SOCKET));
    let mode = 0o600;
    let temporary = spot.dir.join(".gitconfig.tmp");
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)
        .with_context(|| format!("Write {}", temporary.display()))?;
    file.write_all(text.as_bytes())?;
    drop(file);
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&temporary, spot.dir.join(crate::git::CONFIG))?;
    Ok(())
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
    let listener = bind(spot, socket)?;
    let state = Listener {
        stop: Arc::new(AtomicBool::new(false)),
        connections: Arc::default(),
        open: Arc::new(AtomicUsize::new(0)),
        refused_ms: Arc::new(AtomicU64::new(0)),
        thread: None,
        path: spot.dir.join(socket),
    };
    let accepting = Accepting {
        id: spot.id.clone(),
        uid: spot.uid,
        owner: spot.owner.clone(),
        path: spot.dir.join(socket),
        slots: slots.clone(),
        stop: state.stop.clone(),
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
    pub slots: Arc<Slots>,
    pub stop: Arc<AtomicBool>,
    pub connections: Connections,
    pub open: Arc<AtomicUsize>,
    pub refused: Arc<AtomicU64>,
    /// The JSON body of a 503 when full; with none, the connection is closed.
    pub busy: Option<&'static str>,
    pub handler: Handler,
}

pub fn accept(listener: UnixListener, accepting: Accepting) {
    let Accepting {
        id,
        uid,
        owner,
        path,
        slots,
        stop,
        connections,
        open,
        refused,
        busy,
        handler,
    } = accepting;
    let mut next = 0u64;
    while !stop.load(Ordering::Acquire) {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            Err(error) => {
                eprintln!("{}: {id} accept: {error}", crate::program());
                thread::sleep(Duration::from_millis(200));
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
        let spawned = vendetta_instance::Builder::new()
            .name("proxy conn".into())
            .spawn(move || {
                handler(stream);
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
    let _ = std::fs::remove_file(path);
}

pub fn stop_listener(listener: Listener) {
    listener.stop.store(true, Ordering::Release);
    for (_, stream) in listener.connections.lock().unwrap().drain() {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    if let Some(thread) = listener.thread {
        let _ = thread.join();
    }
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
}
