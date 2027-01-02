//! The worker's side of the library's pipe (docs/skills-and-tools.md):
//! `coordinator/tools.sock` carries each connection of this worker's tools
//! plugin to the library, after its first line `{"to": "coordinator"}`, and
//! [`library`] opens the owner's pipe for the worker's own calls. Joined,
//! both go over the link to the coordinator, which joins them to the computer
//! that holds the library and writes who is calling before them; with no
//! coordinator, to this worker's own library plugin. Only bytes cross.
use anyhow::{Context, Result, ensure};
use std::{
    io::{ErrorKind, Read},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

/// The link's target a pipe to the fleet's library names, and its two
/// sockets: `provide` (which only this worker's tools plugin reaches) and
/// `library` (the owner's, opened by this worker alone).
const TARGET: &str = "tools:coordinator";
const PROVIDE: &str = "provide";
const LIBRARY: &str = "library";
const MAX_HEADER: usize = 512;

/// Where this worker's tools plugin reaches the library.
pub fn socket() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("coordinator/tools.sock")
}

/// Where this worker's library plugin takes the owner's library calls.
pub fn library_socket() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("tools/library.sock")
}

fn provide_socket() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("tools/provide.sock")
}

/// A stream to the library, for a call the owner decided on this worker: over
/// the link when joined, else to this worker's own plugin. The library
/// speaks after its `{"from": …}` line, which the coordinator writes for a
/// joined worker; here it is written for the plugin's.
pub fn library() -> Result<UnixStream> {
    use std::io::Write;
    if vendetta_base::enrollment::enrolled() {
        let link = vendetta_base::link::link()
            .filter(|link| !link.closed())
            .context("The coordinator is not reachable")?;
        let (near, far) = UnixStream::pair()?;
        link.open_pipe(TARGET, LIBRARY, far)?;
        return Ok(near);
    }
    let mut stream = UnixStream::connect(library_socket())
        .context("The library plugin is not running: it is on without a table, so check `vendetta library status` and that no [plugins.library] says enabled = false")?;
    stream.write_all(b"{\"from\":\"local\"}\n")?;
    Ok(stream)
}

struct Listening {
    stop: Arc<AtomicBool>,
    wake: Option<UnixStream>,
    thread: Option<thread::JoinHandle<Option<UnixListener>>>,
}

vendetta_instance::instance_local! {
    static SERVED: Mutex<Option<Listening>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static STOP_SERVING: AtomicBool = AtomicBool::new(false);
}
vendetta_instance::instance_local! {
    static SUPERVISION: Mutex<Option<vendetta_plugins::Supervision>> = Mutex::new(None);
}

/// The worker's supervision, which names the plugin that serves tools: the
/// only process `coordinator/tools.sock` takes. Until set, it takes none.
pub fn install(supervision: vendetta_plugins::Supervision) {
    *SUPERVISION.lock().unwrap() = Some(supervision);
}

/// Whether process `pid` of user `uid` is this worker's plugin that serves
/// tools (`shares_tools`), by its pid and start time.
fn admitted(supervision: Option<&vendetta_plugins::Supervision>, pid: u32, uid: u32) -> bool {
    // SAFETY: getuid has no failure mode.
    uid == unsafe { libc::getuid() }
        && supervision.is_some_and(|supervision| {
            supervision
                .supervised(pid)
                .is_some_and(|(_, manifest)| manifest.shares_tools)
        })
}

/// Adopts an existing `coordinator/tools.sock` listener across a worker restart.
pub fn adopt(listener: UnixListener) {
    if STOP_SERVING.load(Ordering::Acquire) {
        return;
    }
    let mut served = SERVED.lock().unwrap();
    if served.is_some() {
        return;
    }
    match spawn_accept(listener) {
        Ok(listening) => *served = Some(listening),
        Err(error) => eprintln!("Tools: adopt: {error:#}"),
    }
}

/// Stops accepting on `coordinator/tools.sock` and returns the open listener
/// without removing the socket file, for handover across a worker restart.
pub fn stop_for_handover() -> Option<UnixListener> {
    STOP_SERVING.store(true, Ordering::Release);
    let mut listening = SERVED.lock().unwrap().take()?;
    listening.stop.store(true, Ordering::Release);
    drop(listening.wake.take());
    listening
        .thread
        .take()
        .and_then(|thread| thread.join().ok().flatten())
}

/// Serves `coordinator/tools.sock`. Called on each pass of the link's thread.
pub fn sync() {
    if STOP_SERVING.load(Ordering::Acquire) {
        return;
    }
    let mut served = SERVED.lock().unwrap();
    if served.is_none() {
        match bind() {
            Ok(listening) => *served = Some(listening),
            Err(error) => eprintln!("Tools: {error:#}"),
        }
    }
}

fn spawn_accept(listener: UnixListener) -> Result<Listening> {
    listener.set_nonblocking(true)?;
    let (wake_r, wake_w) = UnixStream::pair().context("Create fleet tools wakeup")?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread = {
        let stop = stop.clone();
        vendetta_instance::Builder::new()
            .name("tools pipe".into())
            .spawn(move || accept(listener, &wake_r, &stop))
            .context("Start the fleet tools' thread")?
    };
    Ok(Listening {
        stop,
        wake: Some(wake_w),
        thread: Some(thread),
    })
}

fn bind() -> Result<Listening> {
    let path = socket();
    let parent = path.parent().context("A socket has a folder")?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    if let Ok(metadata) = std::fs::symlink_metadata(&path) {
        ensure!(
            metadata.file_type().is_socket(),
            "{} is not a socket",
            path.display()
        );
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path).with_context(|| format!("Bind {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    spawn_accept(listener)
}

/// One line of at most [`MAX_HEADER`] bytes, read a byte at a time.
fn header(stream: &mut UnixStream) -> Result<serde_json::Value> {
    // The whole line by one deadline, however slowly it trickles.
    let mut within = vendetta_protocol_rt::bounded::Within::new(
        &*stream,
        std::time::Instant::now() + Duration::from_secs(10),
    );
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        ensure!(within.read(&mut byte)? == 1, "The connection ended early");
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        ensure!(line.len() <= MAX_HEADER, "The first line is too long");
    }
    Ok(serde_json::from_slice(&line)?)
}

/// Carries each connection to the library, or ends it while there is no way
/// there.
fn accept(listener: UnixListener, wake: &UnixStream, stop: &AtomicBool) -> Option<UnixListener> {
    let listen_fd = listener.as_raw_fd();
    let wake_fd = wake.as_raw_fd();
    while !stop.load(Ordering::Acquire) {
        let mut stream = match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                stream
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                let mut fds = [
                    libc::pollfd {
                        fd: listen_fd,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: wake_fd,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                // SAFETY: two valid pollfds.
                unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
                continue;
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        // This worker's tools plugin only: no other plugin, and no other
        // process of the account, an agent included, reaches the library.
        let supervision = SUPERVISION.lock().unwrap().clone();
        let ours = vendetta_protocol_rt::process::peer(&stream)
            .is_ok_and(|(pid, uid)| admitted(supervision.as_ref(), pid, uid));
        if !ours {
            continue;
        }
        let spawned = vendetta_instance::Builder::new()
            .name("tools connect".into())
            .spawn(move || {
                // The one thing a process of this account may ask for here.
                match header(&mut stream) {
                    Ok(header) if header["to"] == "coordinator" => {}
                    _ => return,
                }
                if let Err(error) = carry(stream) {
                    eprintln!("Tools: to the library: {error:#}");
                }
            });
        if let Err(error) = spawned {
            eprintln!("Tools: {error}");
        }
    }
    Some(listener)
}

/// `asker`'s bytes to the library and back.
fn carry(asker: UnixStream) -> Result<()> {
    if vendetta_base::enrollment::enrolled() {
        let Some(link) = vendetta_base::link::link().filter(|link| !link.closed()) else {
            return Ok(());
        };
        return link.open_pipe(TARGET, PROVIDE, asker);
    }
    // Not running yet, or turned off: the asker tries again.
    let Ok(mut library) = UnixStream::connect(provide_socket()) else {
        return Ok(());
    };
    std::io::Write::write_all(&mut library, b"{\"from\":\"local\"}\n")?;
    let (mut from, mut to) = (asker.try_clone()?, library.try_clone()?);
    let forth = vendetta_instance::Builder::new()
        .name("tools forth".into())
        .spawn(move || {
            let _ = std::io::copy(&mut from, &mut to);
            let _ = to.shutdown(std::net::Shutdown::Write);
        })?;
    let (mut from, mut to) = (library, asker);
    let _ = std::io::copy(&mut from, &mut to);
    // The library's end is over: nothing more of the asker's is read.
    let _ = to.shutdown(std::net::Shutdown::Both);
    let _ = forth.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the supervised plugin that serves tools: another plugin the worker
    /// supervises, or any process before supervision is known, is refused.
    #[test]
    fn only_the_tools_plugin_reaches_the_coordinators_tools() {
        let pid = std::process::id();
        let start = vendetta_protocol_rt::process::process_start(pid);
        // SAFETY: getuid has no failure mode.
        let uid = unsafe { libc::getuid() };
        assert!(!admitted(None, pid, uid));
        let supervision = vendetta_plugins::Supervision::default();
        assert!(!admitted(Some(&supervision), pid, uid));
        supervision.trust(
            "other",
            vendetta_plugins::Manifest::default(),
            pid,
            start.clone(),
        );
        assert!(!admitted(Some(&supervision), pid, uid));
        let tools = vendetta_plugins::Manifest {
            shares_tools: true,
            ..Default::default()
        };
        supervision.trust("tools", tools, pid, start);
        assert!(admitted(Some(&supervision), pid, uid));
        assert!(!admitted(Some(&supervision), pid, uid + 1));
    }
}
