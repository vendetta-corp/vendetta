//! OSC 7501 program status in tmux, which drops the sequence: each pane's
//! output is piped (`pipe-pane -O`) to `vendetta-terminal-tmux tap`, which hands
//! the pipe to this plugin over a socket and exits once it is taken, so one
//! process reads every pane. A pane already piped elsewhere is left alone; this plugin's
//! pipes close with it. The server pipes each new pane itself, from hooks
//! ([`HOOKS`]); panes are listed when a pipe arrives for one not listed yet or
//! closes, when the server changes, and every [`BACKSTOP`] for what no hook saw.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeSet, HashMap},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::Condvar,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vendetta_plugin_rt::terminating;
use vendetta_protocol::pane::ProgramStatus;
use vendetta_protocol_rt::{Heartbeat, QUIET};
use vendetta_terminal::program::{Programs, Terminal};
use vendetta_tmux::Tmux;

/// How often the server is checked for a restart, without running tmux.
const SERVER_EVERY: Duration = Duration::from_secs(1);
/// How often panes are listed when nothing asked for it.
const BACKSTOP: Duration = Duration::from_secs(30);
/// The hooks by which the server pipes a new pane as it makes it.
const HOOKS: [&str; 3] = [
    "after-new-session[112]",
    "after-new-window[112]",
    "after-split-window[112]",
];
/// How long a pipe asked for may take to arrive before it is asked again.
const PIPE_WAIT: Duration = Duration::from_secs(10);
/// How long a tap stays for the plugin to take its pipe.
const TAP_WAIT: Duration = Duration::from_secs(5);
/// The most read from a pane at once.
const CHUNK: usize = 16 * 1024;

/// One piped pane.
struct Tap {
    pipe: OwnedFd,
    pane_pid: u32,
    terminal: Terminal,
}

/// Every piped pane's records, by pane ID.
pub struct Taps {
    taps: Mutex<HashMap<String, Tap>>,
    /// Panes asked to pipe and when, until their pipe arrives.
    asked: Mutex<HashMap<String, Instant>>,
    /// Each pane's first process, as last listed.
    pane_pids: Mutex<HashMap<String, u32>>,
    /// Pipes an earlier terminal left, read once the server is known.
    left: Mutex<Option<BTreeSet<String>>>,
    /// What [`Piped`] last wrote.
    written: Mutex<Option<Piped>>,
    /// Set when the panes should be listed now: a pipe came for a pane not
    /// listed yet, or one closed.
    wake: (Mutex<bool>, Condvar),
    /// Ends the reader's wait, for a pipe that came since.
    added: Added,
}

/// A socket the reader polls beside the pipes, and the end that wakes it.
struct Added {
    heard: UnixStream,
    tell: UnixStream,
}

impl Added {
    fn new() -> Result<Self> {
        let (heard, tell) = UnixStream::pair()?;
        heard.set_nonblocking(true)?;
        tell.set_nonblocking(true)?;
        Ok(Self { heard, tell })
    }
}

impl Programs for Taps {
    fn status(&self, pane: &str, _pane_pid: u32) -> Option<ProgramStatus> {
        self.taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_mut(pane)?
            .terminal
            .status()
    }
}

/// Where taps hand their pipes to this plugin: beside the terminals' sockets,
/// never named like one, as every Vendetta process probes those (#269).
pub fn socket() -> Result<PathBuf> {
    Ok(vendetta_terminal::rpc::shared_socket("tmux")?.with_extension("taps"))
}

/// Read every pane of `tmux`'s server until the plugin ends.
pub fn start(tmux: Tmux) -> Result<Arc<Taps>> {
    let path = socket()?;
    let directory = path.parent().context("Invalid taps socket")?;
    std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
        .create(directory)?;
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).context("Could not bind the taps socket")?;
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    let taps = Arc::new(Taps::new()?);
    let accepting = taps.clone();
    std::thread::Builder::new()
        .name("taps-accept".into())
        .spawn(move || {
            // Said once until it changes: whatever connects may retry.
            let mut said = String::new();
            for stream in listener.incoming().flatten() {
                let refused = match accepting.accept(&stream) {
                    Ok(()) => String::new(),
                    Err(error) => format!("{error:#}"),
                };
                if !refused.is_empty() && refused != said {
                    eprintln!("vendetta-terminal-tmux: tap refused: {refused}");
                }
                said = refused;
            }
        })?;
    let reading = taps.clone();
    std::thread::Builder::new()
        .name("taps-read".into())
        .spawn(move || reading.read())?;
    let piping = taps.clone();
    let program = std::env::current_exe()?;
    std::thread::Builder::new()
        .name("taps-pipe".into())
        .spawn(move || piping.pipe(&tmux, &program, &path))?;
    Ok(taps)
}

impl Taps {
    fn new() -> Result<Self> {
        Ok(Self {
            taps: Mutex::default(),
            asked: Mutex::default(),
            pane_pids: Mutex::default(),
            left: Mutex::default(),
            written: Mutex::default(),
            wake: Default::default(),
            added: Added::new()?,
        })
    }

    /// A tap's pane ID and pipe.
    fn accept(&self, stream: &UnixStream) -> Result<()> {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let (pane, pipe) = receive(stream)?;
        ensure!(
            pane.strip_prefix('%')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
            "Invalid pane {pane:?}"
        );
        let pane_pid = self
            .pane_pids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&pane)
            .copied();
        if pane_pid.is_none() {
            self.wake();
        }
        let pane_pid = pane_pid.unwrap_or(0);
        set_nonblocking(&pipe)?;
        self.asked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&pane);
        self.taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                pane,
                Tap {
                    pipe,
                    pane_pid,
                    terminal: Terminal::default(),
                },
            );
        // Full, it already wakes the reader.
        let _ = (&self.added.tell).write(&[1]);
        Ok(())
    }

    /// Read every pipe as output arrives; a closed one goes.
    fn read(&self) {
        let heartbeat = Heartbeat::new("Program taps", Duration::from_secs(120));
        let mut buffer = vec![0_u8; CHUNK];
        while !terminating() {
            heartbeat.beat();
            let mut polled: Vec<(String, libc::pollfd)> = self
                .taps
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .iter()
                .map(|(pane, tap)| {
                    let poll = libc::pollfd {
                        fd: tap.pipe.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    (pane.clone(), poll)
                })
                .collect();
            let mut fds: Vec<libc::pollfd> = polled.iter().map(|(_, poll)| *poll).collect();
            fds.push(libc::pollfd {
                fd: self.added.heard.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
            // SAFETY: `fds` is a valid array of `fds.len()` pollfds; the taps
            // they name stay open until this thread removes them below.
            let ready = unsafe {
                libc::poll(
                    fds.as_mut_ptr(),
                    fds.len() as libc::nfds_t,
                    QUIET.as_millis() as i32,
                )
            };
            if ready <= 0 {
                continue;
            }
            // A pipe that came is polled from the next turn on.
            while matches!((&self.added.heard).read(&mut buffer), Ok(read) if read > 0) {}
            for ((_, poll), fd) in polled.iter_mut().zip(&fds) {
                poll.revents = fd.revents;
            }
            let mut taps = self
                .taps
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (pane, poll) in polled.into_iter().filter(|(_, poll)| poll.revents != 0) {
                let Some(tap) = taps.get_mut(&pane) else {
                    continue;
                };
                if tap.pipe.as_raw_fd() != poll.fd {
                    continue;
                }
                let mut closed = false;
                loop {
                    match read_some(&tap.pipe, &mut buffer) {
                        Ok(0) => {
                            closed = true;
                            break;
                        }
                        Ok(read) => tap.terminal.feed(&buffer[..read], tap.pane_pid),
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => {
                            closed = true;
                            break;
                        }
                    }
                }
                if closed {
                    taps.remove(&pane);
                    self.wake();
                }
            }
        }
    }

    /// Lists the panes at the next chance.
    fn wake(&self) {
        let (woken, bell) = &self.wake;
        *woken
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
        bell.notify_one();
    }

    /// Waits up to `timeout` for [`Taps::wake`]; whether it came.
    fn woken(&self, timeout: Duration) -> bool {
        let (woken, bell) = &self.wake;
        let guard = woken
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (mut guard, _) = bell
            .wait_timeout_while(guard, timeout, |woken| !*woken)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *guard)
    }

    /// Pipe each pane not piped yet: the server's hooks pipe new panes, and
    /// panes are listed as [`Taps::wake`], a new server, or [`BACKSTOP`] ask.
    fn pipe(&self, tmux: &Tmux, program: &Path, socket: &Path) {
        let heartbeat = Heartbeat::new("Program pipes", Duration::from_secs(120));
        let mut reported = String::new();
        let mut hooked: Option<String> = None;
        let mut listed: Option<Instant> = None;
        let mut woken = true;
        while !terminating() {
            heartbeat.beat();
            let result = (|| -> Result<()> {
                if !tmux.server_running()? {
                    hooked = None;
                    return Ok(());
                }
                let server = tmux.server_key()?;
                let again = hooked.as_deref() != Some(server.as_str());
                // Without hooks, the backstop still pipes new panes.
                let hooks = if again {
                    hooked = Some(server.clone());
                    hook(tmux, program, socket)
                } else {
                    Ok(())
                };
                if again || woken || listed.is_none_or(|at| at.elapsed() >= BACKSTOP) {
                    listed = Some(Instant::now());
                    self.pipe_new(tmux, &server, program, socket)?;
                }
                hooks
            })();
            let message = match result {
                Ok(()) => String::new(),
                Err(error) => format!("{error:#}"),
            };
            if !message.is_empty() && message != reported {
                eprintln!("vendetta-terminal-tmux: program status: {message}");
            }
            reported = message;
            woken = self.woken(SERVER_EVERY);
        }
    }

    fn pipe_new(&self, tmux: &Tmux, server: &str, program: &Path, socket: &Path) -> Result<()> {
        let server = server.to_owned();
        let listed = tmux.call(&[
            "list-panes",
            "-a",
            "-F",
            "#{pane_id}\t#{pane_pid}\t#{pane_pipe}\t#{pane_dead}",
        ])?;
        // An earlier terminal's pipes, which tmux keeps until each pane next writes.
        let mut left = self
            .left
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let left = left.get_or_insert_with(|| {
            let kept = Piped::read();
            if kept.server == server {
                kept.panes
            } else {
                BTreeSet::new()
            }
        });
        let mut panes = HashMap::new();
        let mut unpiped = Vec::new();
        for line in listed.lines() {
            let fields: Vec<_> = line.split('\t').collect();
            let [pane, pid, piped, dead] = fields[..] else {
                continue;
            };
            panes.insert(pane.to_owned(), pid.parse::<u32>().unwrap_or(0));
            if dead != "0" {
                continue;
            }
            if piped == "0" {
                unpiped.push(pane.to_owned());
            } else if left.remove(pane) {
                let _ = tmux.call(&["pipe-pane", "-t", pane]);
                unpiped.push(pane.to_owned());
            }
        }
        left.retain(|pane| panes.contains_key(pane));
        {
            let mut taps = self
                .taps
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            taps.retain(|pane, _| panes.contains_key(pane));
            for (pane, tap) in taps.iter_mut() {
                tap.pane_pid = panes[pane];
            }
        }
        let mut asked = self
            .asked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        asked.retain(|pane, at| panes.contains_key(pane) && at.elapsed() < PIPE_WAIT);
        let command = tap_command(program, socket)?;
        for pane in unpiped {
            if asked.contains_key(&pane) {
                continue;
            }
            // Its pipe was ours and closed, or the owner's own pipe ended.
            self.taps
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&pane);
            asked.insert(pane.clone(), Instant::now());
            let _ = pipe_pane(tmux, &pane, &command);
        }
        // What a terminal after this one closes: the pipes this one holds or asked for.
        let ours: BTreeSet<String> = self
            .taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .chain(asked.keys())
            .chain(left.iter())
            .cloned()
            .collect();
        drop(asked);
        let piped = Piped {
            server,
            panes: ours,
        };
        let mut written = self
            .written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if written.as_ref() != Some(&piped) {
            piped.write()?;
            *written = Some(piped);
        }
        *self
            .pane_pids
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = panes;
        Ok(())
    }

    /// Close this terminal's pipes, and its hooks, as it ends.
    pub fn close(&self, tmux: &Tmux) {
        unhook(tmux);
        let panes: Vec<String> = self
            .taps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain()
            .map(|(pane, _)| pane)
            .collect();
        for pane in panes {
            let _ = tmux.call(&["pipe-pane", "-t", &pane]);
        }
        let _ = std::fs::remove_file(Piped::path());
    }
}

/// The panes whose pipes a terminal holds, kept in the state directory so the
/// next terminal closes those a killed one left. A pane option would do, but
/// setting one redraws every client of the server.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Piped {
    /// The tmux server's lifetime they belong to.
    server: String,
    panes: BTreeSet<String>,
}

impl Piped {
    fn path() -> PathBuf {
        vendetta_protocol_rt::state_directory().join("tmux/program-pipes.json")
    }

    fn read() -> Self {
        std::fs::read(Self::path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn write(&self) -> Result<()> {
        let path = Self::path();
        std::fs::create_dir_all(path.parent().context("Invalid state directory")?)?;
        let scratch = path.with_extension("tmp");
        std::fs::write(&scratch, serde_json::to_vec(self)?)?;
        std::fs::rename(scratch, path)?;
        Ok(())
    }
}

/// Pipes a pane's output to `command`. `-o`: only while the pane has no pipe,
/// never replacing the owner's.
fn pipe_pane(tmux: &Tmux, pane: &str, command: &str) -> Result<String> {
    tmux.call(&["pipe-pane", "-O", "-o", "-t", pane, command])
}

/// Has the server pipe each pane it makes from now on, as [`Taps::pipe_new`] does.
fn hook(tmux: &Tmux, program: &Path, socket: &Path) -> Result<()> {
    // Its paths hold no quote ([`tap_command`]), and `-o` never replaces a pipe.
    let command = format!("pipe-pane -O -o '{}'", tap_command(program, socket)?);
    for name in HOOKS {
        tmux.call(&["set-hook", "-g", name, &command])?;
    }
    Ok(())
}

/// Takes this plugin's hooks out of the server.
pub fn unhook(tmux: &Tmux) {
    if tmux.server_running().unwrap_or(false) {
        for name in HOOKS {
            let _ = tmux.call(&["set-hook", "-gu", name]);
        }
    }
}

/// The shell command tmux runs for a pane's pipe. tmux names the pane itself: it
/// passes the command through strftime first, and macOS's drops the `%` of `%0`.
fn tap_command(program: &Path, socket: &Path) -> Result<String> {
    let word = |path: &Path| -> Result<String> {
        let text = path.to_str().context("Non-UTF8 path")?;
        ensure!(
            text.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/._+-@".contains(&b)),
            "A path tmux cannot run: {text}"
        );
        Ok(text.to_owned())
    };
    Ok(format!(
        "exec {} tap {} #{{pane_id}}",
        word(program)?,
        word(socket)?
    ))
}

fn read_some(fd: &OwnedFd, buffer: &mut [u8]) -> std::io::Result<usize> {
    // SAFETY: reads into a buffer this function borrows mutably.
    let read = unsafe { libc::read(fd.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
    if read < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(read as usize)
}

fn set_nonblocking(fd: &OwnedFd) -> Result<()> {
    // SAFETY: fcntl on a descriptor this process owns.
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    ensure!(flags >= 0, "fcntl failed");
    // SAFETY: as above.
    let set = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) };
    ensure!(set >= 0, "fcntl failed");
    Ok(())
}

/// `vendetta-terminal-tmux tap SOCKET PANE`, tmux's pipe for a pane: hands its
/// standard input, the pane's output, to the plugin, and ends once it is taken.
pub fn tap(socket: &str, pane: &str) -> Result<()> {
    let stream = UnixStream::connect(socket).context("The tmux terminal is not running")?;
    hand_over(&stream, pane, 0)
}

/// Sends the pane's pipe and stays until the plugin has it and hangs up, for
/// [`TAP_WAIT`] at most: macOS ends the socketpair tmux gives a tap when the last
/// process holding it leaves, even with the descriptor on its way.
fn hand_over(stream: &UnixStream, pane: &str, pipe: i32) -> Result<()> {
    // Before it is sent: macOS refuses a timeout once the other end has closed.
    stream.set_read_timeout(Some(TAP_WAIT))?;
    send(stream, pane.as_bytes(), pipe)?;
    let _ = std::io::Read::read(&mut &*stream, &mut [0]);
    Ok(())
}

fn send(stream: &UnixStream, data: &[u8], fd: i32) -> Result<()> {
    let mut space = vec![0_u8; unsafe { libc::CMSG_SPACE(size_of::<i32>() as u32) } as usize];
    let mut iov = libc::iovec {
        iov_base: data.as_ptr() as *mut _,
        iov_len: data.len(),
    };
    // SAFETY: a zeroed msghdr is valid; every pointer set below outlives the call.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = space.as_mut_ptr().cast();
    message.msg_controllen = space.len() as _;
    // SAFETY: the control buffer holds one header with room for one descriptor.
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(size_of::<i32>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(header).cast::<i32>(), fd);
    }
    // SAFETY: `message` is fully initialised above.
    let sent = unsafe { libc::sendmsg(stream.as_raw_fd(), &message, 0) };
    ensure!(sent >= 0, "sendmsg: {}", std::io::Error::last_os_error());
    Ok(())
}

/// A pane ID and the descriptor sent with it.
fn receive(stream: &UnixStream) -> Result<(String, OwnedFd)> {
    let mut data = [0_u8; 32];
    let mut space = vec![0_u8; unsafe { libc::CMSG_SPACE(size_of::<i32>() as u32) } as usize];
    let mut iov = libc::iovec {
        iov_base: data.as_mut_ptr().cast(),
        iov_len: data.len(),
    };
    // SAFETY: as in `send`.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = space.as_mut_ptr().cast();
    message.msg_controllen = space.len() as _;
    // SAFETY: `message` points at buffers that live through the call.
    #[cfg(target_os = "linux")]
    let flags = libc::MSG_CMSG_CLOEXEC;
    #[cfg(not(target_os = "linux"))]
    let flags = 0;
    let read = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut message, flags) };
    ensure!(read >= 0, "recvmsg: {}", std::io::Error::last_os_error());
    // SAFETY: the kernel filled the control buffer `message` describes.
    let fd = unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        if header.is_null()
            || (*header).cmsg_level != libc::SOL_SOCKET
            || (*header).cmsg_type != libc::SCM_RIGHTS
        {
            bail!("No descriptor sent");
        }
        std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<i32>())
    };
    // SAFETY: SCM_RIGHTS gave this process a new descriptor it alone owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // Elsewhere recvmsg cannot mark it close-on-exec as it arrives.
    #[cfg(not(target_os = "linux"))]
    // SAFETY: `fd` is open and owned here.
    unsafe {
        libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
    }
    let pane = String::from_utf8(data[..read as usize].to_vec())?;
    Ok((pane, fd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_descriptor_and_its_pane_cross_the_socket() {
        let (left, right) = UnixStream::pair().unwrap();
        let (reader, writer) = std::io::pipe().unwrap();
        send(&left, b"%7", reader.as_raw_fd()).unwrap();
        let (pane, fd) = receive(&right).unwrap();
        assert_eq!(pane, "%7");
        drop(reader);
        std::io::Write::write_all(&mut &writer, b"hi").unwrap();
        let mut got = [0_u8; 2];
        std::io::Read::read_exact(&mut std::fs::File::from(fd), &mut got).unwrap();
        assert_eq!(&got, b"hi");
    }

    #[test]
    fn a_tap_stays_until_its_pipe_is_taken_and_what_the_pane_writes_then_arrives() {
        let (tap, plugin) = UnixStream::pair().unwrap();
        // tmux gives a tap one end of a socketpair, not a pipe.
        let (mut pane, input) = UnixStream::pair().unwrap();
        let (left, leaving) = std::sync::mpsc::channel();
        let tap = std::thread::spawn(move || {
            hand_over(&tap, "%7", input.as_raw_fd()).unwrap();
            drop((input, tap));
            left.send(()).unwrap();
        });
        leaving
            .recv_timeout(Duration::from_millis(200))
            .expect_err("the tap left before its pipe was taken");
        let taps = Taps::new().unwrap();
        taps.accept(&plugin).unwrap();
        drop(plugin);
        leaving
            .recv_timeout(TAP_WAIT / 2)
            .expect("the tap stayed on after its pipe was taken");
        tap.join().unwrap();
        std::io::Write::write_all(&mut pane, b"hello").unwrap();
        let taps = taps.taps.lock().unwrap();
        let mut got = [0; 16];
        let read = read_some(&taps["%7"].pipe, &mut got).unwrap();
        assert_eq!(&got[..read], b"hello");
    }

    #[test]
    fn a_pipe_that_comes_while_the_reader_waits_is_read_at_once() {
        let taps = Arc::new(Taps::new().unwrap());
        let reading = taps.clone();
        // Left waiting: it ends with the process, as in the plugin.
        std::thread::spawn(move || reading.read());
        let (tap, plugin) = UnixStream::pair().unwrap();
        let (mut pane, input) = UnixStream::pair().unwrap();
        let tap = std::thread::spawn(move || hand_over(&tap, "%7", input.as_raw_fd()).unwrap());
        // No pipe yet: it waits for one, QUIET long.
        taps.accept(&plugin).unwrap();
        drop(plugin);
        tap.join().unwrap();
        // It asked for its pane, which is not listed.
        assert!(taps.woken(Duration::ZERO));
        // A pipe is dropped as the reader finds it closed.
        pane.write_all(b"hello").unwrap();
        drop(pane);
        assert!(taps.woken(QUIET / 3), "the reader never saw the pipe close");
    }

    #[test]
    fn a_pane_already_open_is_piped_under_its_own_id() {
        let directory = tempfile::tempdir().unwrap();
        let (server, fifo) = (directory.path().join("s"), directory.path().join("f"));
        let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: a valid path, ended by a NUL.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let tmux = Tmux::exact(&server);
        let started = tmux
            .command()
            .args(["-f", "/dev/null", "new-session", "-d", "sleep 30"])
            .status();
        assert!(started.unwrap().success());
        let (said, says) = std::sync::mpsc::channel();
        let told = fifo.clone();
        // Left waiting if no tap runs: it ends with the process.
        std::thread::spawn(move || said.send(std::fs::read_to_string(told)));
        // The tap's stand-in says what it was run with.
        let command = tap_command(Path::new("/bin/echo"), Path::new("/x.taps")).unwrap();
        let result = tmux
            .call(&["list-panes", "-a", "-F", "#{pane_id}"])
            .and_then(|pane| {
                let pane = pane.trim().to_owned();
                pipe_pane(&tmux, &pane, &format!("{command} > {}", fifo.display()))?;
                Ok((pane, says.recv_timeout(Duration::from_secs(20))??))
            });
        let _ = tmux.call(&["kill-server"]);
        let (pane, ran) = result.unwrap();
        assert!(pane.starts_with('%'), "{pane}");
        assert_eq!(ran, format!("tap /x.taps {pane}\n"));
    }

    #[test]
    fn the_taps_socket_is_not_one_terminal_discovery_probes() {
        let path = socket().unwrap();
        assert_eq!(path.extension().unwrap(), "taps");
        let terminal = vendetta_terminal::rpc::shared_socket("tmux").unwrap();
        assert_eq!(path.parent(), terminal.parent());
    }

    #[test]
    fn the_tap_command_refuses_paths_a_shell_would_split() {
        let socket = Path::new("/run/user/1/vendetta/terminals/x-tmux.taps");
        assert_eq!(
            tap_command(Path::new("/usr/bin/vendetta-terminal-tmux"), socket).unwrap(),
            "exec /usr/bin/vendetta-terminal-tmux tap /run/user/1/vendetta/terminals/x-tmux.taps #{pane_id}"
        );
        assert!(tap_command(Path::new("/tmp/a b/x"), socket).is_err());
        assert!(tap_command(Path::new("/tmp/#{x}"), socket).is_err());
    }
}
