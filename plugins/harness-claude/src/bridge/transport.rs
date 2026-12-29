//! Private Unix sockets, bounded framing, and HTTP control helpers for the Claude Mod bridge.

use super::{BODY_LIMIT, COMMANDS_LIMIT, EXTERNAL_LIMIT, IO_TIME, parent, private_dir, uid};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SocketOwner {
    pub(super) root: u32,
    pub(super) root_start: String,
    pub(super) helper: u32,
    pub(super) helper_start: String,
    pub(super) uid: u32,
    pub(super) dev: u64,
    pub(super) ino: u64,
}

pub(super) fn same_private_socket(meta: &fs::Metadata, owner: &SocketOwner) -> bool {
    meta.file_type().is_socket()
        && meta.uid() == owner.uid
        && meta.mode() & 0o777 == 0o600
        && meta.dev() == owner.dev
        && meta.ino() == owner.ino
}

pub(super) fn lifetime_gone(pid: u32, start: &str) -> Result<bool> {
    ensure!(
        pid > 1 && !start.is_empty() && start.bytes().all(|byte| byte.is_ascii_digit()),
        "Invalid helper lifetime"
    );
    let actual = vendetta_protocol_rt::process::process_start(pid);
    if actual.is_empty() {
        ensure!(
            !vendetta_protocol_rt::process::alive(pid),
            "Unknown helper lifetime"
        );
        return Ok(true);
    }
    Ok(actual != start || vendetta_protocol_rt::process::zombie(pid))
}

/// How long a helper waits for the one it replaces to exit.
pub(super) const RETIRE_TIME: Duration = Duration::from_secs(2);

/// Ends helper `pid`, started at `start`, another direct child of this root:
/// pinned first, so the signal reaches that exact process or none.
pub(super) fn retire(pid: u32, start: &str, root: u32) -> Result<()> {
    ensure!(pid != std::process::id(), "Socket owned by this helper");
    let pinned = vendetta_protocol_rt::process::Pinned::pin(pid)?;
    ensure!(
        vendetta_protocol_rt::process::process_start(pid) == start
            && parent(pid)? == root
            && vendetta_protocol_rt::process::owner(pid) == Some(uid()),
        "Socket owner is not this root's helper"
    );
    pinned.terminate()?;
    ensure!(
        pinned.wait(RETIRE_TIME)?,
        "The replaced helper did not exit"
    );
    Ok(())
}

/// Removes what a helper killed as it bound `path` left: its socket, its note missing or
/// half written. One just made may be a live helper's, and is left to it.
fn reclaim_unfinished(path: &Path, socket: Option<&fs::Metadata>) -> Result<()> {
    let provenance = path.with_extension("owner");
    let note = fs::symlink_metadata(&provenance).ok();
    ensure!(
        note.as_ref().is_none_or(fs::Metadata::is_file),
        "Unsafe socket provenance"
    );
    for meta in socket.iter().copied().chain(&note) {
        ensure!(
            meta.uid() == uid()
                && meta
                    .modified()?
                    .elapsed()
                    .is_ok_and(|age| age > RETIRE_TIME),
            "A helper may still be starting"
        );
    }
    if let Some(socket) = socket {
        ensure!(socket.file_type().is_socket(), "Unsafe socket");
        match vendetta_protocol_rt::bounded::connect(path, Instant::now() + IO_TIME) {
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => (),
            _ => bail!("Unfinished socket still accepts connections or has unknown state"),
        }
        let now = fs::symlink_metadata(path)?;
        ensure!(
            now.dev() == socket.dev() && now.ino() == socket.ino(),
            "Socket replaced during recovery"
        );
        fs::remove_file(path)?;
    }
    if note.is_some() {
        fs::remove_file(provenance)?;
    }
    Ok(())
}

pub(super) fn reclaim_socket(path: &Path, root: u32, root_start: &str) -> Result<()> {
    reclaim_owned_socket(path, root, root_start, None)
}

pub(super) fn reclaim_owned_socket(
    path: &Path,
    root: u32,
    root_start: &str,
    helper: Option<(u32, &str)>,
) -> Result<()> {
    private_dir(path.parent().context("Missing socket directory")?)?;
    let socket = match fs::symlink_metadata(path) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let provenance = path.with_extension("owner");
    // Never follow a replacement symlink or block on a FIFO.
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&provenance)
    {
        Ok(file) => file,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && socket.is_none()
                && fs::symlink_metadata(&provenance)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(());
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && helper.is_none() => {
            return reclaim_unfinished(path, socket.as_ref());
        }
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == uid() && meta.mode() & 0o777 == 0o600 && meta.len() <= 4096,
        "Unsafe socket provenance"
    );
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "Oversized socket provenance");
    let owner: SocketOwner = match serde_json::from_slice(&bytes) {
        Err(error) if error.is_eof() && helper.is_none() => {
            return reclaim_unfinished(path, socket.as_ref());
        }
        owner => owner?,
    };
    ensure!(
        owner.root == root && owner.root_start == root_start && owner.uid == uid(),
        "Socket root mismatch"
    );
    ensure!(
        helper.is_none_or(|(pid, start)| owner.helper == pid && owner.helper_start == start),
        "Companion socket helper mismatch"
    );
    // Only the Mod Claude runs now starts a helper: a live one before it is a
    // reloaded Mod's, whose reports have stopped. It goes, so the session's
    // state keeps coming without waiting for Claude to drop the old Mod.
    // A helper retired here is proven gone by its pinned exit: asked again
    // at once, macOS knows nothing of a process between its exit and its
    // zombie, yet still finds its pid.
    let gone = if helper.is_none() && !lifetime_gone(owner.helper, &owner.helper_start)? {
        retire(owner.helper, &owner.helper_start, root)?;
        true
    } else {
        lifetime_gone(owner.helper, &owner.helper_start)?
    };
    ensure!(gone, "Socket owner is not provably stale");
    if let Some(socket) = &socket {
        ensure!(
            same_private_socket(socket, &owner),
            "Socket identity mismatch"
        );
        match vendetta_protocol_rt::bounded::connect(path, Instant::now() + IO_TIME) {
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => (),
            _ => bail!("Stale socket still accepts connections or has unknown state"),
        }
        ensure!(
            same_private_socket(&fs::symlink_metadata(path)?, &owner),
            "Socket replaced during recovery"
        );
    } else {
        ensure!(
            fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
            "Socket appeared during orphan recovery"
        );
    }
    // Recover the dead helper's control endpoint before discarding the external
    // endpoint's provenance, which is our only authoritative link to that helper.
    if helper.is_none()
        && path
            .file_name()
            .is_some_and(|name| name == format!("claude-{root}-{root_start}.sock").as_str())
    {
        let control = path
            .parent()
            .context("Missing socket directory")?
            .join(format!(
                "claude-control-{}-{}.sock",
                owner.helper, owner.helper_start
            ));
        reclaim_owned_socket(
            &control,
            root,
            root_start,
            Some((owner.helper, &owner.helper_start)),
        )?;
    }
    let current = fs::symlink_metadata(&provenance)?;
    ensure!(
        current.dev() == meta.dev()
            && current.ino() == meta.ino()
            && current.is_file()
            && current.uid() == owner.uid
            && current.mode() & 0o777 == 0o600,
        "Socket provenance replaced"
    );
    if socket.is_some() {
        ensure!(
            same_private_socket(&fs::symlink_metadata(path)?, &owner),
            "Socket replaced during companion recovery"
        );
        fs::remove_file(path)?;
    }
    fs::remove_file(provenance)?;
    Ok(())
}

pub(super) struct Socket {
    pub(super) listener: UnixListener,
    pub(super) path: PathBuf,
    pub(super) dev: u64,
    pub(super) ino: u64,
    pub(super) owner_inode: Option<(u64, u64)>,
}
impl Socket {
    pub(super) fn bind(
        path: PathBuf,
        root: u32,
        root_start: &str,
        helper_start: &str,
    ) -> Result<Self> {
        reclaim_socket(&path, root, root_start)?;
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let meta = fs::symlink_metadata(&path)?;
        listener.set_nonblocking(true)?;
        let mut socket = Self {
            listener,
            path,
            dev: meta.dev(),
            ino: meta.ino(),
            owner_inode: None,
        };
        // Whole or not there: a helper may be killed at any moment, and the next one reads it.
        let note = serde_json::to_vec(&SocketOwner {
            root,
            root_start: root_start.into(),
            helper: std::process::id(),
            helper_start: helper_start.into(),
            uid: uid(),
            dev: socket.dev,
            ino: socket.ino,
        })?;
        let written = socket
            .path
            .with_extension(format!("owner-{}", std::process::id()));
        let _ = fs::remove_file(&written);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&written)?;
        file.write_all(&note)?;
        let meta = file.metadata()?;
        let linked = fs::hard_link(&written, socket.path.with_extension("owner"));
        let _ = fs::remove_file(&written);
        linked?;
        socket.owner_inode = Some((meta.dev(), meta.ino()));
        Ok(socket)
    }
}
impl Drop for Socket {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|m| {
            m.dev() == self.dev
                && m.ino() == self.ino
                && m.uid() == uid()
                && m.file_type().is_socket()
        }) {
            let _ = fs::remove_file(&self.path);
            let provenance = self.path.with_extension("owner");
            if fs::symlink_metadata(&provenance).is_ok_and(|m| {
                self.owner_inode == Some((m.dev(), m.ino())) && m.uid() == uid() && m.is_file()
            }) {
                let _ = fs::remove_file(provenance);
            }
        }
    }
}
pub(super) fn read_line(reader: &mut impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut byte = [0];
    while bytes.len() < limit {
        ensure!(reader.read(&mut byte)? == 1, "Truncated frame");
        if byte[0] == b'\n' {
            return Ok(bytes);
        }
        bytes.push(byte[0]);
    }
    bail!("Frame exceeds limit")
}
// A fixed wall-clock deadline applies across every read, including trickled bytes.
pub(super) struct DeadlineReader<'a, R> {
    pub(super) reader: &'a mut R,
    pub(super) deadline: Instant,
}
impl<R: Read + AsRawFd> Read for DeadlineReader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        #[repr(C)]
        struct PollFd {
            fd: i32,
            events: i16,
            revents: i16,
        }
        unsafe extern "C" {
            fn poll(fds: *mut PollFd, count: std::ffi::c_ulong, timeout: i32) -> i32;
        }
        let Some(remaining) = self.deadline.checked_duration_since(Instant::now()) else {
            return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
        };
        let mut fd = PollFd {
            fd: self.reader.as_raw_fd(),
            events: 1,
            revents: 0,
        };
        let result = unsafe {
            poll(
                &mut fd,
                1,
                remaining.as_millis().min(i32::MAX as u128) as i32,
            )
        };
        if result < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if result == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
        }
        self.reader.read(bytes)
    }
}
pub(super) struct DeadlineWriter<'a> {
    pub(super) stream: &'a mut UnixStream,
    pub(super) deadline: Instant,
}
impl Write for DeadlineWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let remaining = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::TimedOut))?;
        self.stream.set_write_timeout(Some(remaining))?;
        self.stream.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub(super) fn http(stream: &mut UnixStream) -> Result<(String, Vec<u8>)> {
    let deadline = Instant::now() + IO_TIME;
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        ensure!(
            header.len() < 8192 && Instant::now() < deadline,
            "HTTP header exceeds limit"
        );
        stream.set_read_timeout(Some(
            deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1)),
        ))?;
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        header.push(byte[0]);
    }
    let header = std::str::from_utf8(&header)?;
    let mut lines = header.split("\r\n");
    let request = lines.next().context("Missing HTTP request")?;
    let fields: Vec<_> = request.split(' ').collect();
    ensure!(
        fields.len() == 3
            && fields[0] == "POST"
            && fields[2] == "HTTP/1.1"
            && matches!(
                fields[1],
                "/state" | "/poll" | "/settle" | "/commands" | "/delivery" | "/row" | "/decision"
            ),
        "Invalid HTTP request"
    );
    let mut length = None;
    for line in lines.filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').context("Invalid HTTP header")?;
        ensure!(
            !name.eq_ignore_ascii_case("transfer-encoding"),
            "Chunked framing prohibited"
        );
        if name.eq_ignore_ascii_case("content-length") {
            ensure!(
                length.is_none()
                    && !value.trim().is_empty()
                    && value.trim().bytes().all(|b| b.is_ascii_digit()),
                "Invalid content length"
            );
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let length = length.context("Content length required")?;
    ensure!(length <= BODY_LIMIT, "HTTP body exceeds limit");
    let mut body = vec![0; length];
    stream.set_read_timeout(Some(
        deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1)),
    ))?;
    DeadlineReader {
        reader: stream,
        deadline,
    }
    .read_exact(&mut body)?;
    Ok((fields[1].to_owned(), body))
}
/// Whether something waits to be read on `stream`: from a peer that has sent all
/// it had to, that it closed.
pub(super) fn readable(stream: &UnixStream) -> bool {
    let mut byte = [0];
    // SAFETY: the kernel writes at most one byte into `byte`.
    let read = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            byte.as_mut_ptr().cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    read >= 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock
}
pub(super) fn respond_http(stream: &mut UnixStream, result: Result<Value>) {
    let (status, value) = match result {
        Ok(value) => ("200 OK", value),
        Err(_) => ("400 Bad Request", json!({"v":1,"ok":false})),
    };
    if let Ok(body) = serde_json::to_vec(&value) {
        let mut writer = DeadlineWriter {
            stream,
            deadline: Instant::now() + IO_TIME,
        };
        let _ = write!(writer, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).and_then(|_| writer.write_all(&body));
    }
}
pub(super) fn respond_external(stream: &mut UnixStream, value: &Value) {
    // A block's text may be escaped to several times its length.
    let long = value.get("commands").is_some() || value.get("blocks").is_some();
    let limit = if long { COMMANDS_LIMIT } else { EXTERNAL_LIMIT };
    if let Ok(mut body) = serde_json::to_vec(value) {
        if body.len() >= limit {
            return;
        }
        body.push(b'\n');
        let _ = DeadlineWriter {
            stream,
            deadline: Instant::now() + IO_TIME,
        }
        .write_all(&body);
    }
}
