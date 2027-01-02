//! Passing open descriptors and state across process restarts over a private
//! Unix domain socket (`SCM_RIGHTS`).
use anyhow::{Context, Result, ensure};
use std::{
    io::{ErrorKind, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_META: usize = 16 * 1024 * 1024;
const MAX_FDS: usize = 4096;
const BATCH: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const ACK: u8 = 1;

/// What a taker answers [`hand_connection`] with once it has the connection.
pub const TAKEN: u8 = 0x06;

/// Hands `client`, a connection accepted here, to the server of `control`,
/// which serves it from then on ([`take_connection`]). Keep `client` until
/// `control` is readable: [`TAKEN`] says it is the server's, anything else, or
/// its end, that the server never touched it.
pub fn hand_connection(control: &UnixStream, client: &UnixStream) -> Result<()> {
    send_fds(control, &[], &[client.as_raw_fd()])
}

/// The connection [`hand_connection`] gave on `control`, this process's once
/// it is told so.
pub fn take_connection(control: &UnixStream) -> Result<UnixStream> {
    let (_, mut fds) = recv_fds(control)?;
    ensure!(fds.len() == 1, "One connection is handed at a time");
    let client = UnixStream::from(fds.remove(0));
    client.set_nonblocking(false)?;
    let mut control = control;
    control.write_all(&[TAKEN])?;
    Ok(client)
}

/// Sends `meta` and `fds` over `stream` in bounded `SCM_RIGHTS` batches.
pub fn send_fds(stream: &UnixStream, meta: &[u8], fds: &[RawFd]) -> Result<()> {
    ensure!(meta.len() <= MAX_META, "Handover metadata is too large");
    ensure!(fds.len() <= MAX_FDS, "Too many handover descriptors");
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let mut header = [0u8; 8];
    header[..4].copy_from_slice(&(meta.len() as u32).to_le_bytes());
    header[4..8].copy_from_slice(&(fds.len() as u32).to_le_bytes());
    let mut writer = stream;
    writer.write_all(&header)?;
    writer.write_all(meta)?;
    for chunk in fds.chunks(BATCH) {
        send_batch(stream, chunk)?;
    }
    Ok(())
}

/// Receives metadata and `OwnedFd`s sent by [`send_fds`].
pub fn recv_fds(stream: &UnixStream) -> Result<(Vec<u8>, Vec<OwnedFd>)> {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let mut header = [0u8; 8];
    let mut reader = stream;
    reader.read_exact(&mut header)?;
    let meta_len = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
    let fd_count = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    ensure!(meta_len <= MAX_META, "Handover metadata is too large");
    ensure!(fd_count <= MAX_FDS, "Too many handover descriptors");
    let mut meta = vec![0u8; meta_len];
    reader.read_exact(&mut meta)?;
    let mut fds = Vec::with_capacity(fd_count);
    while fds.len() < fd_count {
        let want = (fd_count - fds.len()).min(BATCH);
        fds.extend(recv_batch(stream, want)?);
    }
    Ok((meta, fds))
}

fn send_batch(stream: &UnixStream, fds: &[RawFd]) -> Result<()> {
    let payload_bytes = std::mem::size_of_val(fds);
    // SAFETY: `CMSG_SPACE` has no memory preconditions.
    let space = unsafe { libc::CMSG_SPACE(payload_bytes as u32) } as usize;
    let mut control = vec![0u8; space];
    let mut marker = [ACK];
    let mut iov = libc::iovec {
        iov_base: marker.as_mut_ptr().cast(),
        iov_len: marker.len(),
    };
    // SAFETY: a zeroed msghdr is valid; every pointer outlives `sendmsg`.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = control.len() as _;
    // SAFETY: `control` has room for one `SCM_RIGHTS` header with `fds.len()` descriptors.
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(payload_bytes as u32) as _;
        std::ptr::copy_nonoverlapping(
            fds.as_ptr(),
            libc::CMSG_DATA(header).cast::<RawFd>(),
            fds.len(),
        );
    }
    loop {
        // SAFETY: `message` and its pointed-to buffers are valid for the call.
        let sent = unsafe { libc::sendmsg(stream.as_raw_fd(), &message, 0) };
        if sent < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(error).context("sendmsg handover descriptors");
        }
        ensure!(sent == 1, "Short sendmsg on handover descriptor batch");
        return Ok(());
    }
}

fn recv_batch(stream: &UnixStream, expected: usize) -> Result<Vec<OwnedFd>> {
    let payload_bytes = expected * std::mem::size_of::<RawFd>();
    // SAFETY: `CMSG_SPACE` has no memory preconditions.
    let space = unsafe { libc::CMSG_SPACE(payload_bytes as u32) } as usize;
    let mut control = vec![0u8; space];
    let mut marker = [0u8; 1];
    let mut iov = libc::iovec {
        iov_base: marker.as_mut_ptr().cast(),
        iov_len: marker.len(),
    };
    // SAFETY: a zeroed msghdr is valid; buffers outlive `recvmsg`.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = control.len() as _;
    #[cfg(target_os = "linux")]
    let flags = libc::MSG_CMSG_CLOEXEC;
    #[cfg(not(target_os = "linux"))]
    let flags = 0;
    let read = loop {
        // SAFETY: `message` and its buffers are valid for the call.
        let read = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut message, flags) };
        if read < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(error).context("recvmsg handover descriptors");
        }
        break read;
    };
    ensure!(read == 1, "Unexpected EOF receiving handover descriptors");
    ensure!(
        message.msg_flags & libc::MSG_CTRUNC == 0,
        "Truncated handover control message"
    );
    // SAFETY: the kernel populated `message.msg_control` up to `message.msg_controllen`.
    let received = unsafe {
        let mut out = Vec::with_capacity(expected);
        let mut header = libc::CMSG_FIRSTHDR(&message);
        while !header.is_null() {
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let data_len = ((*header).cmsg_len as usize)
                    .saturating_sub(libc::CMSG_DATA(header) as usize - header as usize);
                let count = data_len / std::mem::size_of::<RawFd>();
                let ptr = libc::CMSG_DATA(header).cast::<RawFd>();
                for index in 0..count {
                    let raw = std::ptr::read_unaligned(ptr.add(index));
                    #[cfg(not(target_os = "linux"))]
                    libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC);
                    out.push(OwnedFd::from_raw_fd(raw));
                }
            }
            header = libc::CMSG_NXTHDR(&message, header);
        }
        out
    };
    ensure!(
        received.len() == expected,
        "Expected {expected} handover descriptors, got {}",
        received.len()
    );
    Ok(received)
}

/// Binds a private `0600` Unix listener at `path`, removing any stale socket there.
pub fn bind_handover(path: &Path) -> Result<UnixListener> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .with_context(|| format!("Make {}", parent.display()))?;
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        ensure!(
            meta.file_type().is_socket(),
            "{} is not a socket",
            path.display()
        );
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path).with_context(|| format!("Bind {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn connect_handover_once(path: &Path) -> Result<Option<(Vec<u8>, Vec<OwnedFd>)>> {
    let stream = match UnixStream::connect(path) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error).with_context(|| format!("Connect {}", path.display())),
    };
    let (_, uid) = vendetta_protocol_rt::process::peer(&stream)?;
    ensure!(
        uid == vendetta_protocol_rt::process::uid(),
        "Handover peer uid mismatch"
    );
    let (meta, fds) = recv_fds(&stream)?;
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let mut writer = &stream;
    let _ = writer.write_all(&[ACK]);
    Ok(Some((meta, fds)))
}

/// Connects to `path` if a handover listener is serving it, receives its
/// metadata and descriptors, and acknowledges receipt. Returns `Ok(None)` when
/// no handover socket is waiting; retries once if a present socket fails.
pub fn connect_handover(path: &Path) -> Result<Option<(Vec<u8>, Vec<OwnedFd>)>> {
    match connect_handover_once(path) {
        Err(_) => {
            std::thread::sleep(Duration::from_millis(50));
            connect_handover_once(path)
        }
        other => other,
    }
}

/// The handover socket path of the login proxy that runs as `plugin`.
pub fn login_proxy_socket(plugin: &str) -> PathBuf {
    let name = if plugin == "shared-logins" {
        "h-sl.sock"
    } else {
        "h-cp.sock"
    };
    vendetta_protocol_rt::state_directory().join(name)
}

fn inode(path: &Path) -> Option<(u64, u64)> {
    std::fs::symlink_metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

/// Verifies `stream`'s peer uid, sends `meta` and `fds`, and waits for the
/// receiver's `ACK` byte. Returns `true` only when `ACK` was received.
pub fn send_to_peer(stream: &UnixStream, meta: &[u8], fds: &[RawFd]) -> bool {
    let _ = stream.set_nonblocking(false);
    if !vendetta_protocol_rt::process::peer(stream)
        .is_ok_and(|(_, uid)| uid == vendetta_protocol_rt::process::uid())
    {
        return false;
    }
    if send_fds(stream, meta, fds).is_err() {
        return false;
    }
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let mut ack = [0u8; 1];
    let mut reader = stream;
    reader.read_exact(&mut ack).is_ok() && ack[0] == ACK
}

/// Accepts at most one valid handover peer within `timeout` on `listener`,
/// sends `meta` and `fds` to it, and checks its `ACK` without removing
/// `listener`'s socket path. Returns `Ok(true)` if handed over.
pub fn try_serve_handover(
    listener: &UnixListener,
    meta: &[u8],
    fds: &[RawFd],
    timeout: Duration,
    stop: Option<&AtomicBool>,
) -> Result<bool> {
    serve_within(listener, meta, fds, timeout, stop, None)
}

/// [`try_serve_handover`], with `timeout` counted from `owner`'s exit: while
/// the process that handed the descriptors over still runs (its stop held up
/// by a slow call), the grace has not begun, up to [`OWNER_MAX`].
fn serve_within(
    listener: &UnixListener,
    meta: &[u8],
    fds: &[RawFd],
    timeout: Duration,
    stop: Option<&AtomicBool>,
    owner: Option<&vendetta_protocol_rt::process::Pinned>,
) -> Result<bool> {
    listener.set_nonblocking(true)?;
    let started = Instant::now();
    let owner_max = vendetta_protocol::deadline("HANDOVER_OWNER", OWNER_MAX);
    let mut deadline = started + timeout;
    loop {
        if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Ok(false);
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if send_to_peer(&stream, meta, fds) {
                    return Ok(true);
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                let now = Instant::now();
                if now.saturating_duration_since(started) < owner_max
                    && owner
                        .is_some_and(|owner| owner.wait(Duration::ZERO).is_ok_and(|ended| !ended))
                {
                    deadline = now + timeout;
                }
                if now >= deadline {
                    return Ok(false);
                }
                let remaining = deadline
                    .saturating_duration_since(now)
                    .min(Duration::from_millis(50));
                let mut pfd = libc::pollfd {
                    fd: listener.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid pollfd.
                unsafe { libc::poll(&raw mut pfd, 1, remaining.as_millis() as i32) };
            }
            Err(error) => return Err(error).context("Accept handover"),
        }
    }
}

/// Waits up to `timeout` on `listener` for a new instance of the same user,
/// counted from `owner`'s exit when given, sends `meta` and `fds`, and removes
/// `path` if it still points to `listener`. Returns `true` if handed over.
pub fn serve_handover(
    listener: UnixListener,
    path: &Path,
    meta: &[u8],
    fds: &[RawFd],
    timeout: Duration,
    stop: Option<&AtomicBool>,
    owner: Option<&vendetta_protocol_rt::process::Pinned>,
) -> Result<bool> {
    let bound_inode = inode(path);
    let handed_over = serve_within(&listener, meta, fds, timeout, stop, owner);
    let _ = remove_if_same(path, bound_inode);
    handed_over
}

fn remove_if_same(path: &Path, expected: Option<(u64, u64)>) -> std::io::Result<()> {
    if expected.is_some() && inode(path) == expected {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Removes `path` only if its `(dev, ino)` matches `expected`.
pub fn remove_socket_if_inode(path: &Path, expected: Option<(u64, u64)>) {
    let _ = remove_if_same(path, expected);
}

/// Returns the `(dev, ino)` of `path` if it exists.
pub fn socket_inode(path: &Path) -> Option<(u64, u64)> {
    inode(path)
}

/// Spawns `vendetta proxy-handover` in its own systemd scope (Linux) or
/// session (macOS) to hold `meta` and `fds` at `socket_path` until a restarted
fn build_holder_command(
    executable: &Path,
    socket_path: &Path,
    xfer_path: &Path,
    timeout: Duration,
    scoped: bool,
) -> std::process::Command {
    let mut command = vendetta_instance::command(executable);
    command
        .arg("proxy-handover")
        .arg("--socket")
        .arg(socket_path)
        .arg("--transfer")
        .arg(xfer_path)
        .arg("--timeout-ms")
        .arg(timeout.as_millis().to_string());
    let mut command = if scoped {
        vendetta_instance::own_unit(command, "proxy-handover")
    } else {
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
    // SAFETY: pre_exec creates a new session so non-systemd supervisors (such as
    // macOS launchd) and fallback plain spawns do not share the parent's group.
    unsafe {
        command.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
    command
}

fn spawn_holder_attempt(
    mut command: std::process::Command,
    xfer: &UnixListener,
    meta: &[u8],
    fds: &[RawFd],
) -> Result<()> {
    let mut child = command.spawn().context("Start handover holder")?;
    let attempt = (|| -> Result<()> {
        let me = vendetta_protocol_rt::process::uid();
        let deadline = Instant::now() + IO_TIMEOUT;
        let stream = loop {
            match xfer.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    if vendetta_protocol_rt::process::peer(&stream).is_ok_and(|(_, uid)| uid == me)
                    {
                        break stream;
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if let Ok(Some(status)) = child.try_wait() {
                        anyhow::bail!("Handover holder exited before accepting ({status})");
                    }
                    ensure!(
                        Instant::now() < deadline,
                        "Timed out waiting for handover holder"
                    );
                    let remaining = deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(50));
                    let mut pfd = libc::pollfd {
                        fd: xfer.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // SAFETY: one valid pollfd.
                    unsafe { libc::poll(&raw mut pfd, 1, remaining.as_millis() as i32) };
                }
                Err(error) => return Err(error).context("Accept handover holder"),
            }
        };
        send_fds(&stream, meta, fds)?;
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let mut ack = [0u8; 1];
        (&stream)
            .read_exact(&mut ack)
            .context("Handover holder did not acknowledge")?;
        ensure!(ack[0] == ACK, "Unexpected handover holder ack");
        Ok(())
    })();
    if let Err(error) = attempt {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    // Reap would block on the holder, which outlives us; letting init reap it
    // or exiting right after spawn leaves no wait on the caller.
    std::mem::forget(child);
    Ok(())
}

/// process picks them up or `timeout` expires. Returns once the holder has
/// received all descriptors and bound `socket_path`.
pub fn spawn_holder(
    socket_path: &Path,
    timeout: Duration,
    meta: &[u8],
    fds: &[RawFd],
) -> Result<()> {
    static NEXT_XFER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = NEXT_XFER.fetch_add(1, Ordering::Relaxed);
    let xfer_path = socket_path
        .parent()
        .unwrap_or_else(|| Path::new("/tmp"))
        .join(format!("x-{}-{seq}.sock", std::process::id()));
    let xfer = bind_handover(&xfer_path)?;
    let _ = xfer.set_nonblocking(true);
    let current = std::env::current_exe()?;
    let text = current.to_string_lossy();
    let executable = PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(&text));
    let scoped = vendetta_instance::scopes_work();
    let result = match spawn_holder_attempt(
        build_holder_command(&executable, socket_path, &xfer_path, timeout, scoped),
        &xfer,
        meta,
        fds,
    ) {
        Err(error) if scoped => {
            eprintln!("Handover holder scoped spawn failed ({error:#}); falling back to plain");
            spawn_holder_attempt(
                build_holder_command(&executable, socket_path, &xfer_path, timeout, false),
                &xfer,
                meta,
                fds,
            )
        }
        other => other,
    };
    let _ = std::fs::remove_file(&xfer_path);
    result
}

static HOLDER_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_holder_stop(_: i32) {
    HOLDER_STOP.store(true, Ordering::Release);
}

/// Entry point of `vendetta proxy-handover`: receives descriptors from
/// `transfer_path`, binds `socket_path`, acknowledges to its parent, and serves
/// them until picked up, signaled, or `timeout` after that parent has exited.
pub fn run_holder(socket_path: &Path, transfer_path: &Path, timeout: Duration) -> Result<()> {
    // SAFETY: signal handler only stores to an atomic flag.
    unsafe {
        libc::signal(
            libc::SIGTERM,
            on_holder_stop as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGINT,
            on_holder_stop as *const () as libc::sighandler_t,
        );
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    let stream = UnixStream::connect(transfer_path)
        .with_context(|| format!("Connect {}", transfer_path.display()))?;
    let (pid, uid) = vendetta_protocol_rt::process::peer(&stream)?;
    ensure!(
        uid == vendetta_protocol_rt::process::uid(),
        "Transfer peer uid mismatch"
    );
    // The process handing over waits on the ACK below, so this pins it: the
    // grace starts once it has exited, however long its own stop takes.
    let owner = vendetta_protocol_rt::process::Pinned::pin(pid).ok();
    let (meta, fds) = recv_fds(&stream)?;
    let listener = bind_handover(socket_path)?;
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    (&stream).write_all(&[ACK])?;
    drop(stream);
    let raw_fds: Vec<RawFd> = fds.iter().map(AsRawFd::as_raw_fd).collect();
    let _ = serve_handover(
        listener,
        socket_path,
        &meta,
        &raw_fds,
        timeout,
        Some(&HOLDER_STOP),
        owner.as_ref(),
    )?;
    drop(fds);
    Ok(())
}

/// The longest a holder waits on the process that handed over to exit before
/// its grace starts anyway.
pub const OWNER_MAX: Duration = Duration::from_secs(120);

/// How long a handover socket waits for a restarted process by default.
pub fn grace() -> Duration {
    vendetta_protocol::deadline("HANDOVER", Duration::from_secs(15))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_and_recv_many_descriptors_across_batches() {
        let (left, right) = UnixStream::pair().unwrap();
        let count = BATCH * 2 + 7;
        let mut pipes = Vec::with_capacity(count);
        for _ in 0..count {
            pipes.push(std::io::pipe().unwrap());
        }
        let raw_readers: Vec<RawFd> = pipes.iter().map(|(r, _)| r.as_raw_fd()).collect();
        let meta = b"hello-handover-meta";
        let sender = std::thread::spawn(move || send_fds(&left, meta, &raw_readers).unwrap());
        let (got_meta, got_fds) = recv_fds(&right).unwrap();
        sender.join().unwrap();
        assert_eq!(got_meta, meta);
        assert_eq!(got_fds.len(), count);
        for ((orig_r, mut w), fd) in pipes.into_iter().zip(got_fds) {
            drop(orig_r);
            w.write_all(b"ok").unwrap();
            let mut buf = [0u8; 2];
            std::fs::File::from(fd).read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"ok");
        }
    }

    #[test]
    fn serve_and_connect_handover_transfers_listener_and_cleans_socket() {
        let dir = tempfile::tempdir().unwrap();
        let target_sock = dir.path().join("target.sock");
        let handover_sock = dir.path().join("handover.sock");
        let target_listener = UnixListener::bind(&target_sock).unwrap();
        let client = UnixStream::connect(&target_sock).unwrap();
        let handover_listener = bind_handover(&handover_sock).unwrap();
        let raw = [target_listener.as_raw_fd()];
        let serve_path = handover_sock.clone();
        let server = std::thread::spawn(move || {
            serve_handover(
                handover_listener,
                &serve_path,
                b"claude.sock",
                &raw,
                Duration::from_secs(5),
                None,
                None,
            )
            .unwrap()
        });
        // Wait until `serve_handover` is listening (bound already).
        let (meta, mut fds) = loop {
            if let Some(got) = connect_handover(&handover_sock).unwrap() {
                break got;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(server.join().unwrap());
        assert_eq!(meta, b"claude.sock");
        assert_eq!(fds.len(), 1);
        assert!(!handover_sock.exists());
        drop(target_listener);
        let adopted = UnixListener::from(fds.pop().unwrap());
        let (mut accepted, _) = adopted.accept().unwrap();
        (&client).write_all(b"ping").unwrap();
        let mut buf = [0u8; 4];
        accepted.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ping");
    }

    #[test]
    fn serve_handover_times_out_and_removes_socket() {
        let dir = tempfile::tempdir().unwrap();
        let handover_sock = dir.path().join("timeout.sock");
        let listener = bind_handover(&handover_sock).unwrap();
        assert!(handover_sock.exists());
        let handed = serve_handover(
            listener,
            &handover_sock,
            b"",
            &[],
            Duration::from_millis(50),
            None,
            None,
        )
        .unwrap();
        assert!(!handed);
        assert!(!handover_sock.exists());
        assert!(connect_handover(&handover_sock).unwrap().is_none());
    }

    #[test]
    fn the_grace_starts_once_the_process_that_handed_over_has_exited() {
        let dir = tempfile::tempdir().unwrap();
        let grace = Duration::from_millis(100);
        let mut owner = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pinned = vendetta_protocol_rt::process::Pinned::pin(owner.id()).unwrap();
        // Its stop held up past the grace: the descriptors are still held.
        let held = dir.path().join("held.sock");
        let listener = bind_handover(&held).unwrap();
        let path = held.clone();
        let server = std::thread::spawn(move || {
            serve_handover(listener, &path, b"kept", &[], grace, None, Some(&pinned)).unwrap()
        });
        // sleep-ok: the holder must not let go within a window past its grace.
        std::thread::sleep(grace * 4);
        let (meta, _) = connect_handover(&held).unwrap().expect("handed over");
        assert_eq!(meta, b"kept");
        assert!(server.join().unwrap());
        // Once it has exited, the grace runs out as without one.
        let pinned = vendetta_protocol_rt::process::Pinned::pin(owner.id()).unwrap();
        owner.kill().unwrap();
        owner.wait().unwrap();
        let ended = dir.path().join("ended.sock");
        let listener = bind_handover(&ended).unwrap();
        let started = Instant::now();
        let handed =
            serve_handover(listener, &ended, b"", &[], grace, None, Some(&pinned)).unwrap();
        assert!(!handed);
        assert!(started.elapsed() < grace * 10);
        assert!(!ended.exists());
    }

    #[test]
    fn connect_handover_retries_once_when_first_attempt_fails() {
        let dir = tempfile::tempdir().unwrap();
        let handover_sock = dir.path().join("retry.sock");
        let target_sock = dir.path().join("target.sock");
        let target_listener = UnixListener::bind(&target_sock).unwrap();
        let listener = bind_handover(&handover_sock).unwrap();
        let raw = target_listener.as_raw_fd();
        let server = std::thread::spawn(move || {
            // Drop the first connection immediately without sending fds, then
            // accept and fulfill the retry.
            let (first, _) = listener.accept().unwrap();
            drop(first);
            let (second, _) = listener.accept().unwrap();
            send_fds(&second, b"ok", &[raw]).unwrap();
            let mut ack = [0u8; 1];
            (&second).read_exact(&mut ack).unwrap();
        });
        let got = connect_handover(&handover_sock).unwrap().unwrap();
        assert_eq!(got.0, b"ok");
        assert_eq!(got.1.len(), 1);
        server.join().unwrap();
    }

    #[test]
    fn try_serve_handover_rejects_bad_or_missing_ack_and_accepts_real_ack() {
        let dir = tempfile::tempdir().unwrap();
        let handover_sock = dir.path().join("ack-check.sock");
        let target_sock = dir.path().join("target.sock");
        let target_listener = UnixListener::bind(&target_sock).unwrap();
        let listener = bind_handover(&handover_sock).unwrap();
        let raw = target_listener.as_raw_fd();
        let path_for_server = handover_sock.clone();
        let server = std::thread::spawn(move || {
            let handed = try_serve_handover(
                &listener,
                b"claude.sock",
                &[raw],
                Duration::from_secs(5),
                None,
            )
            .unwrap();
            assert!(handed);
            assert!(path_for_server.exists());
        });

        // 1) Wrong ack byte must not count as handed over.
        let bad = loop {
            match UnixStream::connect(&handover_sock) {
                Ok(stream) => break stream,
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        let (meta, fds) = recv_fds(&bad).unwrap();
        assert_eq!(meta, b"claude.sock");
        assert_eq!(fds.len(), 1);
        (&bad).write_all(&[0u8]).unwrap();
        drop(fds);
        drop(bad);

        // 2) Closing before sending ack must not count as handed over.
        let eof = UnixStream::connect(&handover_sock).unwrap();
        let (_meta, fds) = recv_fds(&eof).unwrap();
        drop(fds);
        drop(eof);

        // 3) Valid connect_handover (sends ACK) completes handover.
        let (meta, fds) = connect_handover(&handover_sock).unwrap().unwrap();
        assert_eq!(meta, b"claude.sock");
        assert_eq!(fds.len(), 1);
        server.join().unwrap();
    }
}
