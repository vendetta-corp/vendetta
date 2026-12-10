//! The guest agent's wire: how the host runs a command inside a VM over
//! vsock. `vendetta-guest` (root inside, vsock port [`PORT`] only) serves it;
//! [`exec`] is the host's side, behind `vendetta-provision-{vm,microvm} exec`,
//! the argv of every `exec_command` (the link, attach panes, shells, copies).
//!
//! A connection is one command: the host sends one JSON line, [`Hello`], then
//! both sides send [`Frame`]s until the agent sends `Exit` or `Error` and
//! closes. The token is the seed's; a wrong one is closed with `Error` before
//! anything runs. Kernel vsock is reachable from every local user, hence it.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    os::{
        fd::{FromRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

/// The agent's vsock port.
pub const PORT: u32 = 1024;
/// The most one frame carries.
pub const MAX_FRAME: usize = 64 << 10;

/// How the host reaches a VM's vsock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dial {
    /// Kernel vhost-vsock (QEMU): `AF_VSOCK` to the guest's CID.
    Kernel { cid: u32 },
    /// Hybrid vsock (Cloud Hypervisor, Firecracker): the VMM's Unix socket,
    /// then `CONNECT PORT\n`, answered `OK HOSTPORT\n`.
    Hybrid { socket: PathBuf },
}

/// A terminal for the command: its variables and first size.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tty {
    pub env: Vec<(String, String)>,
    pub rows: u16,
    pub cols: u16,
}

/// The connection's first line.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub token: String,
    /// `root` unless named: the image user is `agent`.
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub workdir: Option<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    pub command: Vec<String>,
    #[serde(default)]
    pub tty: Option<Tty>,
}

impl std::fmt::Debug for Hello {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hello")
            .field("token", &"<redacted>")
            .field("user", &self.user)
            .field("workdir", &self.workdir)
            .field("command", &self.command)
            .field("tty", &self.tty)
            .finish()
    }
}

/// After the hello: a kind byte, a big-endian u32 length, the payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frame {
    /// Host → guest: the command's input.
    Stdin(Vec<u8>),
    /// Host → guest: input ended.
    StdinEnd,
    /// Host → guest: the terminal's new rows and columns.
    Resize {
        rows: u16,
        cols: u16,
    },
    /// Guest → host. On a terminal, everything is `Stdout`.
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    /// Guest → host, last: its exit code (128 + the signal when killed).
    Exit(i32),
    /// Guest → host, last: why it did not run (`token`, `no such user`, …).
    Error(String),
}

const STDIN: u8 = 0;
const STDIN_END: u8 = 1;
const RESIZE: u8 = 2;
const STDOUT: u8 = 3;
const STDERR: u8 = 4;
const EXIT: u8 = 5;
const ERROR: u8 = 6;

impl Frame {
    pub fn write(&self, out: &mut impl Write) -> Result<()> {
        let (kind, payload): (u8, std::borrow::Cow<[u8]>) = match self {
            Self::Stdin(bytes) => (STDIN, bytes.into()),
            Self::StdinEnd => (STDIN_END, (&[][..]).into()),
            Self::Resize { rows, cols } => {
                let mut bytes = rows.to_be_bytes().to_vec();
                bytes.extend(cols.to_be_bytes());
                (RESIZE, bytes.into())
            }
            Self::Stdout(bytes) => (STDOUT, bytes.into()),
            Self::Stderr(bytes) => (STDERR, bytes.into()),
            Self::Exit(code) => (EXIT, code.to_be_bytes().to_vec().into()),
            Self::Error(text) => (ERROR, text.as_bytes().into()),
        };
        ensure!(payload.len() <= MAX_FRAME, "A frame past {MAX_FRAME} bytes");
        out.write_all(&[kind])?;
        out.write_all(&(payload.len() as u32).to_be_bytes())?;
        out.write_all(&payload)?;
        Ok(())
    }

    /// The next frame; `None` at a clean end between frames.
    pub fn read(input: &mut impl Read) -> Result<Option<Self>> {
        let mut kind = [0u8; 1];
        if input.read(&mut kind)? == 0 {
            return Ok(None);
        }
        let mut length = [0u8; 4];
        input.read_exact(&mut length)?;
        let length = u32::from_be_bytes(length) as usize;
        ensure!(length <= MAX_FRAME, "A frame past {MAX_FRAME} bytes");
        let mut payload = vec![0u8; length];
        input.read_exact(&mut payload)?;
        let fixed = |n: usize| -> Result<()> {
            ensure!(payload.len() == n, "A malformed frame");
            Ok(())
        };
        Ok(Some(match kind[0] {
            STDIN => Self::Stdin(payload),
            STDIN_END => Self::StdinEnd,
            RESIZE => {
                fixed(4)?;
                Self::Resize {
                    rows: u16::from_be_bytes([payload[0], payload[1]]),
                    cols: u16::from_be_bytes([payload[2], payload[3]]),
                }
            }
            STDOUT => Self::Stdout(payload),
            STDERR => Self::Stderr(payload),
            EXIT => {
                fixed(4)?;
                Self::Exit(i32::from_be_bytes([
                    payload[0], payload[1], payload[2], payload[3],
                ]))
            }
            ERROR => Self::Error(String::from_utf8_lossy(&payload).into_owned()),
            other => bail!("An unknown frame kind {other}"),
        }))
    }
}

/// Runs `hello`'s command in the VM `dial` reaches, joined to this process's
/// stdio (and its terminal's size when `tty`); its exit code.
pub fn exec(dial: &Dial, hello: &Hello) -> Result<i32> {
    let stream = connect(dial)?;
    let mut hello = hello.clone();
    let terminal = hello.tty.is_some() && unsafe { libc::isatty(0) } == 1;
    if let Some(tty) = &mut hello.tty
        && (tty.rows == 0 || tty.cols == 0)
    {
        let (rows, cols) = window_size().unwrap_or((24, 80));
        tty.rows = rows;
        tty.cols = cols;
    }
    let _raw = if terminal {
        Some(RawMode::enter(0)?)
    } else {
        None
    };
    let resizes = if terminal { Some(winches()?) } else { None };
    session(
        stream,
        &hello,
        std::io::stdin(),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
        resizes,
    )
}

/// Runs `true` in the VM until it answers or `timeout` passes: how a
/// provisioner waits for a boot.
pub fn wait_ready(dial: &Dial, token: &str, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let hello = Hello {
        token: token.to_owned(),
        user: None,
        workdir: None,
        env: vec![],
        command: vec!["true".into()],
        tty: None,
    };
    loop {
        let tried = connect(dial).and_then(|stream| {
            session(
                stream,
                &hello,
                std::io::empty(),
                &mut std::io::sink(),
                &mut std::io::sink(),
                None,
            )
        });
        match tried {
            Ok(0) => return Ok(()),
            Ok(code) => bail!("The guest agent ran true: exit {code}"),
            Err(error) if Instant::now() >= deadline => {
                return Err(error.context("The guest agent did not answer in time"));
            }
            // A wrong token stays wrong.
            Err(error) if error.to_string() == "token" => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// A connection to the agent: kernel vsock or a VMM's hybrid socket.
pub fn connect(dial: &Dial) -> Result<UnixStream> {
    match dial {
        Dial::Kernel { cid } => kernel(*cid),
        Dial::Hybrid { socket } => {
            let mut stream = UnixStream::connect(socket)
                .with_context(|| format!("Connecting to {}", socket.display()))?;
            stream.write_all(format!("CONNECT {PORT}\n").as_bytes())?;
            let mut line = Vec::new();
            let mut byte = [0u8; 1];
            while line.len() < 64 {
                if stream.read(&mut byte)? == 0 {
                    bail!("The VM closed vsock port {PORT}: its agent is not up");
                }
                if byte[0] == b'\n' {
                    break;
                }
                line.push(byte[0]);
            }
            ensure!(
                line.starts_with(b"OK "),
                "The VM refused vsock port {PORT}: {}",
                String::from_utf8_lossy(&line)
            );
            Ok(stream)
        }
    }
}

/// Kernel vsock to `cid`'s agent: Linux's vhost-vsock (QEMU).
#[cfg(target_os = "linux")]
fn kernel(cid: u32) -> Result<UnixStream> {
    use std::os::fd::AsRawFd;
    let fd = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    ensure!(fd >= 0, "vsock: {}", std::io::Error::last_os_error());
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut address: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
    address.svm_family = libc::AF_VSOCK as libc::sa_family_t;
    address.svm_port = PORT;
    address.svm_cid = cid;
    let connected = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&address as *const libc::sockaddr_vm).cast(),
            std::mem::size_of::<libc::sockaddr_vm>() as libc::socklen_t,
        )
    };
    ensure!(
        connected == 0,
        "vsock {cid}:{PORT}: {}",
        std::io::Error::last_os_error()
    );
    Ok(UnixStream::from(fd))
}

#[cfg(not(target_os = "linux"))]
fn kernel(_cid: u32) -> Result<UnixStream> {
    bail!("Kernel vsock is Linux's")
}

/// One command over `stream`: `input` to its stdin, its output to `out` and
/// `err`, each terminal size `resizes` gives sent on; its exit code.
pub fn session(
    stream: UnixStream,
    hello: &Hello,
    mut input: impl Read + Send + 'static,
    out: &mut impl Write,
    err: &mut impl Write,
    resizes: Option<mpsc::Receiver<(u16, u16)>>,
) -> Result<i32> {
    let mut line = serde_json::to_vec(hello)?;
    line.push(b'\n');
    let writer = Arc::new(Mutex::new(stream.try_clone()?));
    writer
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .write_all(&line)?;
    {
        let writer = writer.clone();
        vendetta_instance::spawn(move || {
            let mut buffer = vec![0u8; MAX_FRAME];
            loop {
                let frame = match input.read(&mut buffer) {
                    Ok(0) | Err(_) => Frame::StdinEnd,
                    Ok(n) => Frame::Stdin(buffer[..n].to_vec()),
                };
                let end = frame == Frame::StdinEnd;
                let mut stream = writer.lock().unwrap_or_else(|p| p.into_inner());
                if frame.write(&mut *stream).is_err() || end {
                    break;
                }
            }
        });
    }
    if let Some(resizes) = resizes {
        let writer = writer.clone();
        vendetta_instance::spawn(move || {
            for (rows, cols) in resizes {
                let mut stream = writer.lock().unwrap_or_else(|p| p.into_inner());
                if (Frame::Resize { rows, cols }).write(&mut *stream).is_err() {
                    break;
                }
            }
        });
    }
    let mut reader = std::io::BufReader::new(stream);
    loop {
        match Frame::read(&mut reader)? {
            Some(Frame::Stdout(bytes)) => {
                out.write_all(&bytes)?;
                out.flush()?;
            }
            Some(Frame::Stderr(bytes)) => {
                err.write_all(&bytes)?;
                err.flush()?;
            }
            Some(Frame::Exit(code)) => return Ok(code),
            Some(Frame::Error(text)) => bail!("{text}"),
            Some(_) => {}
            None => bail!("The guest agent closed the connection"),
        }
    }
}

fn window_size() -> Option<(u16, u16)> {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    for fd in [0, 1, 2] {
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut size) } == 0 && size.ws_row > 0 {
            return Some((size.ws_row, size.ws_col));
        }
    }
    None
}

/// This terminal's sizes as it is resized (SIGWINCH).
fn winches() -> Result<mpsc::Receiver<(u16, u16)>> {
    static PIPE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
    extern "C" fn on_winch(_: libc::c_int) {
        let fd = PIPE.load(std::sync::atomic::Ordering::Relaxed);
        if fd >= 0 {
            unsafe { libc::write(fd, [0u8].as_ptr().cast(), 1) };
        }
    }
    let mut fds = [0; 2];
    ensure!(
        unsafe { libc::pipe(fds.as_mut_ptr()) } == 0,
        "pipe: {}",
        std::io::Error::last_os_error()
    );
    for fd in fds {
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    PIPE.store(fds[1], std::sync::atomic::Ordering::Relaxed);
    unsafe {
        libc::signal(
            libc::SIGWINCH,
            on_winch as extern "C" fn(libc::c_int) as libc::sighandler_t,
        )
    };
    let mut wakes = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fds[0]) });
    let (send, receive) = mpsc::channel();
    vendetta_instance::spawn(move || {
        let mut byte = [0u8; 64];
        while wakes.read(&mut byte).is_ok_and(|n| n > 0) {
            if let Some(size) = window_size()
                && send.send(size).is_err()
            {
                break;
            }
        }
    });
    Ok(receive)
}

/// This terminal in raw mode until dropped.
struct RawMode {
    fd: i32,
    saved: libc::termios,
}

impl RawMode {
    fn enter(fd: i32) -> Result<Self> {
        let mut saved: libc::termios = unsafe { std::mem::zeroed() };
        ensure!(
            unsafe { libc::tcgetattr(fd, &mut saved) } == 0,
            "tcgetattr: {}",
            std::io::Error::last_os_error()
        );
        let mut raw = saved;
        unsafe { libc::cfmakeraw(&mut raw) };
        ensure!(
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) } == 0,
            "tcsetattr: {}",
            std::io::Error::last_os_error()
        );
        Ok(Self { fd, saved })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.saved) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_read_back_as_written_and_end_cleanly() {
        let frames = [
            Frame::Stdin(b"hi\0\xff".to_vec()),
            Frame::StdinEnd,
            Frame::Resize {
                rows: 50,
                cols: 200,
            },
            Frame::Stdout(vec![]),
            Frame::Stderr(b"oops".to_vec()),
            Frame::Exit(-1),
            Frame::Error("token".into()),
        ];
        let mut wire = Vec::new();
        for frame in &frames {
            frame.write(&mut wire).unwrap();
        }
        let mut input = wire.as_slice();
        for frame in &frames {
            assert_eq!(Frame::read(&mut input).unwrap().as_ref(), Some(frame));
        }
        assert_eq!(Frame::read(&mut input).unwrap(), None);
    }

    #[test]
    fn oversized_and_truncated_frames_are_refused() {
        let mut wire = vec![STDOUT];
        wire.extend(((MAX_FRAME + 1) as u32).to_be_bytes());
        assert!(Frame::read(&mut wire.as_slice()).is_err());
        let mut short = Vec::new();
        Frame::Stdout(b"abcdef".to_vec()).write(&mut short).unwrap();
        short.truncate(7);
        assert!(Frame::read(&mut short.as_slice()).is_err());
    }

    #[test]
    fn a_hello_never_prints_its_token() {
        let hello = Hello {
            token: "TOPSECRET".into(),
            user: None,
            workdir: None,
            env: vec![],
            command: vec!["true".into()],
            tty: None,
        };
        assert!(!format!("{hello:?}").contains("TOPSECRET"));
    }
}
