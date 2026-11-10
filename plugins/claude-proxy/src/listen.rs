//! One socket per target, served to the target's uid alone (`SO_PEERCRED`),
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
    pub uid: u32,
}

/// One socket of a target, with its connections.
pub struct Listener {
    pub stop: Arc<AtomicBool>,
    pub connections: Arc<Mutex<Vec<UnixStream>>>,
    pub open: Arc<AtomicUsize>,
    pub refused_ms: Arc<AtomicU64>,
    pub thread: Option<thread::JoinHandle<()>>,
}

/// The connections open, in all and per uid.
pub struct Slots {
    limits: Limits,
    counts: Mutex<(usize, std::collections::HashMap<u32, usize>)>,
}

/// One connection's place, given back when it ends.
pub struct Slot {
    slots: Arc<Slots>,
    target: Arc<AtomicUsize>,
    uid: u32,
}

impl Slots {
    /// The connections held in all, and the uids holding any.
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

    /// A place for a connection of `uid` on a target with `target` open, or
    /// none when the target, the uid, or the proxy is full.
    pub fn take(self: &Arc<Self>, target: &Arc<AtomicUsize>, uid: u32) -> Option<Slot> {
        let mut counts = self.counts.lock().unwrap();
        let of_uid = counts.1.get(&uid).copied().unwrap_or(0);
        let limits = self.limits;
        if counts.0 >= limits.in_all
            || of_uid >= limits.per_uid
            || target.load(Ordering::Acquire) >= limits.per_target
        {
            return None;
        }
        counts.0 += 1;
        counts.1.insert(uid, of_uid + 1);
        target.fetch_add(1, Ordering::AcqRel);
        Some(Slot {
            slots: self.clone(),
            target: target.clone(),
            uid,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.target.fetch_sub(1, Ordering::AcqRel);
        let mut counts = self.slots.counts.lock().unwrap();
        counts.0 -= 1;
        if let Some(of_uid) = counts.1.get_mut(&self.uid) {
            *of_uid -= 1;
            if *of_uid == 0 {
                counts.1.remove(&self.uid);
            }
        }
    }
}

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

/// Whether a connection's peer is the target's uid.
pub fn admitted(stream: &UnixStream, uid: u32) -> Result<(), Option<(u32, i32)>> {
    match peer_uid(stream) {
        Some((peer, _)) if peer == uid => Ok(()),
        other => Err(other),
    }
}

/// The target's folder and its socket, made afresh: 0700 and 0600 for the
/// admin's own targets; 2750 and 0660 under an instance's folder, whose group
/// and setgid bit each new folder takes from the one above. Those folders are
/// never chmodded: the admin is not in the instance's group, and the kernel
/// clears setgid on such a chmod, which would hand everything below the
/// admin's own group and shut the instance out.
pub fn bind(spot: &Spot, my_uid: u32, socket: &str) -> Result<UnixListener> {
    use std::os::unix::fs::MetadataExt;
    let own = spot.uid == my_uid;
    let mut missing = Vec::new();
    let mut folder = spot.dir.as_path();
    while !folder.exists() {
        missing.push(folder.to_path_buf());
        folder = folder.parent().context("The target folder has no parent")?;
    }
    let group = std::fs::metadata(folder)?.gid();
    for folder in missing.iter().rev() {
        std::fs::DirBuilder::new()
            .mode(if own { 0o700 } else { 0o750 })
            .create(folder)
            .with_context(|| format!("Make {}", folder.display()))?;
        if own {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    if !own {
        let meta = std::fs::metadata(&spot.dir)?;
        anyhow::ensure!(
            meta.gid() == group && meta.mode() & 0o2050 == 0o2050,
            "{} must be setgid and group-readable in the instance's group ({group})",
            spot.dir.display()
        );
    }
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
    std::fs::set_permissions(
        &path,
        std::fs::Permissions::from_mode(if own { 0o600 } else { 0o660 }),
    )?;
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

/// The target's `gitconfig`, replaced whole: readable by the target's group
/// in an instance's folder, private in the admin's own.
pub fn write_gitconfig(spot: &Spot, hosts: &[String], own: bool) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let text = crate::git::gitconfig(hosts, &spot.inside.join(crate::git::SOCKET));
    let mode = if own { 0o600 } else { 0o640 };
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

/// Serves `socket` in the target's folder: each connection of the target's
/// uid, while its slots last, goes to `handler` on a thread of its own.
pub fn listen(
    spot: &Spot,
    socket: &'static str,
    slots: &Arc<Slots>,
    my_uid: u32,
    busy: Option<&'static str>,
    handler: Handler,
) -> Result<Listener> {
    let listener = bind(spot, my_uid, socket)?;
    let state = Listener {
        stop: Arc::new(AtomicBool::new(false)),
        connections: Arc::new(Mutex::new(Vec::new())),
        open: Arc::new(AtomicUsize::new(0)),
        refused_ms: Arc::new(AtomicU64::new(0)),
        thread: None,
    };
    let accepting = Accepting {
        id: spot.id.clone(),
        uid: spot.uid,
        path: spot.dir.join(socket),
        slots: slots.clone(),
        stop: state.stop.clone(),
        connections: state.connections.clone(),
        open: state.open.clone(),
        refused: state.refused_ms.clone(),
        busy,
        handler,
    };
    let thread = thread::Builder::new()
        .name(format!("claude-proxy {} {socket}", spot.id))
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
        eprintln!("muxscope-claude-proxy: {id}: {text}");
    }
}

/// What a listener thread needs.
pub struct Accepting {
    pub id: String,
    pub uid: u32,
    pub path: PathBuf,
    pub slots: Arc<Slots>,
    pub stop: Arc<AtomicBool>,
    pub connections: Arc<Mutex<Vec<UnixStream>>>,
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
        path,
        slots,
        stop,
        connections,
        open,
        refused,
        busy,
        handler,
    } = accepting;
    while !stop.load(Ordering::Acquire) {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            Err(error) => {
                eprintln!("muxscope-claude-proxy: {id} accept: {error}");
                thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        let _ = stream.set_nonblocking(false);
        if let Err(peer) = admitted(&stream, uid) {
            let now = crate::token::now_ms();
            if refused.swap(now, Ordering::Relaxed) + REFUSED_FOR <= now {
                let (uid, pid) = peer.map_or((None, None), |(uid, pid)| (Some(uid), Some(pid)));
                eprintln!(
                    "muxscope-claude-proxy: {id} refused a connection from uid {uid:?} pid {pid:?}"
                );
            }
            continue;
        }
        let Some(slot) = slots.take(&open, uid) else {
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
        if let Ok(clone) = stream.try_clone() {
            let mut list = connections.lock().unwrap();
            list.retain(|stream| peer_uid(stream).is_some() && stream.peer_addr().is_ok());
            list.push(clone);
        }
        let handler = handler.clone();
        let spawned = thread::Builder::new()
            .name("claude-proxy conn".into())
            .spawn(move || {
                // Ended here once served: the list above holds a clone.
                let end = stream.try_clone();
                handler(stream);
                if let Ok(end) = end {
                    let _ = end.shutdown(std::net::Shutdown::Both);
                }
                drop(slot);
            });
        if spawned.is_err() {
            eprintln!("muxscope-claude-proxy: {id}: could not start a connection thread");
        }
    }
    let _ = std::fs::remove_file(path);
}

pub fn stop_listener(listener: Listener) {
    listener.stop.store(true, Ordering::Release);
    for stream in listener.connections.lock().unwrap().drain(..) {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    if let Some(thread) = listener.thread {
        let _ = thread.join();
    }
}

/// Connections served at once: per target, per uid (an instance's targets all
/// admit its one uid), and in all, so no uid can take every slot. Git's have
/// their own, smaller.
#[derive(Clone, Copy)]
pub struct Limits {
    pub per_target: usize,
    pub per_uid: usize,
    pub in_all: usize,
}

pub const REFUSED_FOR: u64 = 3600 * 1000;
