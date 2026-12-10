//! The guest agent's side of [`crate::guest`]: one connection runs one
//! command, as the hello's user, after its token matched; its output and exit
//! go back as frames. `vendetta-guest` serves it on vsock; tests over a Unix
//! socket pair.

use crate::guest::{Frame, Hello, MAX_FRAME};
use anyhow::{Context, Result, bail};
use std::{
    ffi::CString,
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

/// The longest hello line.
const MAX_HELLO: usize = 1 << 20;
/// How long output may still come after the command exited.
const DRAIN: Duration = Duration::from_millis(500);
/// From hanging up on a command whose host went away to killing it.
const HANGUP_GRACE: Duration = Duration::from_secs(5);
const DEFAULT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

pub struct Agent {
    pub token: String,
    /// Every command's environment before its user's and its own: the
    /// image's, then the seed's, as a container's exec gets.
    pub env: Vec<(String, String)>,
}

/// The frames going back, and whether the last was sent.
struct Out {
    stream: UnixStream,
    done: bool,
}

type Shared = Arc<Mutex<Out>>;

fn send(out: &Shared, frame: &Frame) -> bool {
    let mut out = out.lock().unwrap_or_else(|p| p.into_inner());
    if out.done {
        return false;
    }
    frame.write(&mut out.stream).is_ok()
}

fn finish(out: &Shared, frame: &Frame) {
    let mut out = out.lock().unwrap_or_else(|p| p.into_inner());
    if !out.done {
        let _ = frame.write(&mut out.stream);
        out.done = true;
        let _ = out.stream.flush();
        let _ = out.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// A user as the passwd file has them.
struct User {
    name: CString,
    uid: u32,
    gid: u32,
    home: String,
    shell: String,
}

fn user(name: &str) -> Result<User> {
    let c_name = CString::new(name)?;
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; 16 << 10];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let code = unsafe {
        libc::getpwnam_r(
            c_name.as_ptr(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    if code != 0 || found.is_null() {
        bail!("no such user {name}");
    }
    let text = |pointer: *const libc::c_char| {
        if pointer.is_null() {
            String::new()
        } else {
            unsafe { std::ffi::CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned()
        }
    };
    Ok(User {
        name: c_name,
        uid: entry.pw_uid,
        gid: entry.pw_gid,
        home: text(entry.pw_dir),
        shell: text(entry.pw_shell),
    })
}

/// A user's ids and home folder, as the passwd file has them.
pub fn user_ids(name: &str) -> Result<(u32, u32, String)> {
    let user = user(name)?;
    Ok((user.uid, user.gid, user.home))
}

/// Equal in time whatever the bytes.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

impl Agent {
    /// Serves one connection to its end.
    pub fn handle(&self, stream: UnixStream) -> Result<()> {
        let mut reader = BufReader::new(stream.try_clone()?);
        let out: Shared = Arc::new(Mutex::new(Out {
            stream,
            done: false,
        }));
        let mut line = Vec::new();
        (&mut reader)
            .take(MAX_HELLO as u64)
            .read_until(b'\n', &mut line)?;
        let hello: Hello = match serde_json::from_slice(&line) {
            Ok(hello) => hello,
            Err(_) => {
                finish(&out, &Frame::Error("a malformed hello".into()));
                return Ok(());
            }
        };
        if self.token.is_empty() || !same(&hello.token, &self.token) {
            finish(&out, &Frame::Error("token".into()));
            return Ok(());
        }
        if let Err(error) = self.run(&hello, reader, &out) {
            finish(&out, &Frame::Error(format!("{error:#}")));
        }
        Ok(())
    }

    fn run(&self, hello: &Hello, reader: BufReader<UnixStream>, out: &Shared) -> Result<()> {
        let Some(program) = hello.command.first() else {
            bail!("no command");
        };
        let user = user(hello.user.as_deref().unwrap_or("root"))?;
        let mut command = vendetta_instance::command(program);
        command.args(&hello.command[1..]).env_clear();
        command.env("PATH", DEFAULT_PATH);
        for (key, value) in &self.env {
            command.env(key, value);
        }
        let name = user.name.to_string_lossy().into_owned();
        command
            .env("HOME", &user.home)
            .env("USER", &name)
            .env("LOGNAME", &name)
            .env(
                "SHELL",
                if user.shell.is_empty() {
                    "/bin/sh"
                } else {
                    &user.shell
                },
            );
        if let Some(tty) = &hello.tty {
            for (key, value) in &tty.env {
                command.env(key, value);
            }
        }
        for (key, value) in &hello.env {
            command.env(key, value);
        }
        command.current_dir(hello.workdir.as_deref().unwrap_or(&user.home));
        let switch = unsafe { libc::geteuid() } != user.uid;
        let (uid, gid, name) = (user.uid, user.gid, user.name.clone());
        let tty = hello.tty.is_some();
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if tty && libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if switch
                    && (libc::initgroups(name.as_ptr(), gid) != 0
                        || libc::setgid(gid) != 0
                        || libc::setuid(uid) != 0)
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut sources: Vec<(Box<dyn Read + Send>, bool)> = Vec::new();
        // Where stdin frames go, and the terminal resizes go.
        let input: Box<dyn Write + Send>;
        let mut master: Option<Arc<OwnedFd>> = None;
        let mut child = if let Some(size) = &hello.tty {
            let (main, secondary) = openpty(size.rows, size.cols)?;
            for stdio in 0..3 {
                let fd = secondary.try_clone()?;
                match stdio {
                    0 => command.stdin(Stdio::from(fd)),
                    1 => command.stdout(Stdio::from(fd)),
                    _ => command.stderr(Stdio::from(fd)),
                };
            }
            let child = command.spawn();
            drop(secondary);
            let child = child.with_context(|| format!("starting {program}"))?;
            let main = Arc::new(main);
            sources.push((Box::new(std::fs::File::from(main.try_clone()?)), false));
            input = Box::new(std::fs::File::from(main.try_clone()?));
            master = Some(main);
            child
        } else {
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = command
                .spawn()
                .with_context(|| format!("starting {program}"))?;
            sources.push((Box::new(child.stdout.take().context("stdout")?), false));
            sources.push((Box::new(child.stderr.take().context("stderr")?), true));
            input = Box::new(child.stdin.take().context("stdin")?);
            child
        };
        let pid = child.id() as libc::pid_t;
        let exited = Arc::new(AtomicBool::new(false));
        {
            let exited = exited.clone();
            let master = master.clone();
            vendetta_instance::spawn(move || pump_input(reader, input, master, pid, exited));
        }
        let (ended, endings) = mpsc::channel();
        let readers = sources.len();
        for (mut source, error) in sources {
            let out = out.clone();
            let ended = ended.clone();
            vendetta_instance::spawn(move || {
                let mut buffer = vec![0u8; MAX_FRAME];
                loop {
                    match source.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let bytes = buffer[..n].to_vec();
                            let frame = if error {
                                Frame::Stderr(bytes)
                            } else {
                                Frame::Stdout(bytes)
                            };
                            if !send(&out, &frame) {
                                break;
                            }
                        }
                    }
                }
                let _ = ended.send(());
            });
        }
        drop(ended);
        let status = child.wait()?;
        exited.store(true, Ordering::SeqCst);
        // A terminal ends once no process holds it; a daemon the command left
        // may hold it, or its pipes, for good.
        drop(master);
        let deadline = std::time::Instant::now() + DRAIN;
        for _ in 0..readers {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if endings.recv_timeout(left).is_err() {
                break;
            }
        }
        use std::os::unix::process::ExitStatusExt;
        let code = status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal))
            .unwrap_or(255);
        finish(out, &Frame::Exit(code));
        Ok(())
    }
}

/// Host → command: its input, the end of it, and the terminal's sizes. When
/// the host goes away first, the command's session is hung up on, then killed.
fn pump_input(
    mut reader: BufReader<UnixStream>,
    input: Box<dyn Write + Send>,
    master: Option<Arc<OwnedFd>>,
    pid: libc::pid_t,
    exited: Arc<AtomicBool>,
) {
    let mut input = Some(input);
    loop {
        match Frame::read(&mut reader) {
            Ok(Some(Frame::Stdin(bytes))) => {
                if let Some(sink) = input.as_mut()
                    && sink.write_all(&bytes).and_then(|_| sink.flush()).is_err()
                {
                    input = None;
                }
            }
            Ok(Some(Frame::StdinEnd)) => {
                // A terminal has no end of its own: its holders see EOF at ^D.
                if master.is_some() {
                    if let Some(sink) = input.as_mut() {
                        let _ = sink.write_all(&[4]);
                    }
                } else {
                    input = None;
                }
            }
            Ok(Some(Frame::Resize { rows, cols })) => {
                if let Some(master) = &master {
                    let size = libc::winsize {
                        ws_row: rows,
                        ws_col: cols,
                        ws_xpixel: 0,
                        ws_ypixel: 0,
                    };
                    unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
                }
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    drop(input);
    if exited.load(Ordering::SeqCst) {
        return;
    }
    unsafe { libc::kill(-pid, libc::SIGHUP) };
    let deadline = std::time::Instant::now() + HANGUP_GRACE;
    while std::time::Instant::now() < deadline {
        if exited.load(Ordering::SeqCst) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe { libc::kill(-pid, libc::SIGKILL) };
}

fn openpty(rows: u16, cols: u16) -> Result<(OwnedFd, OwnedFd)> {
    let size = libc::winsize {
        ws_row: if rows == 0 { 24 } else { rows },
        ws_col: if cols == 0 { 80 } else { cols },
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let (mut main, mut secondary) = (-1, -1);
    if unsafe {
        libc::openpty(
            &mut main,
            &mut secondary,
            std::ptr::null_mut(),
            std::ptr::null(),
            &size,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error()).context("openpty");
    }
    let (main, secondary) =
        unsafe { (OwnedFd::from_raw_fd(main), OwnedFd::from_raw_fd(secondary)) };
    for fd in [&main, &secondary] {
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    Ok((main, secondary))
}

/// Listens on vsock `port` of every CID.
pub fn listen_vsock(port: u32) -> Result<OwnedFd> {
    let fd = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error()).context("vsock socket");
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut address: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
    address.svm_family = libc::AF_VSOCK as libc::sa_family_t;
    address.svm_port = port;
    address.svm_cid = libc::VMADDR_CID_ANY;
    if unsafe {
        libc::bind(
            fd.as_raw_fd(),
            (&address as *const libc::sockaddr_vm).cast(),
            std::mem::size_of::<libc::sockaddr_vm>() as libc::socklen_t,
        )
    } != 0
        || unsafe { libc::listen(fd.as_raw_fd(), 64) } != 0
    {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("vsock port {port}"));
    }
    Ok(fd)
}
