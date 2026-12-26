//! Processes as Linux's `/proc` shows them.
use anyhow::{Result, ensure};
use std::{
    collections::HashMap,
    fs, io,
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::fs::MetadataExt,
        unix::net::UnixStream,
    },
    path::PathBuf,
    time::{Duration, Instant},
};

/// A pidfd: it names one process for as long as it is open.
pub struct Pinned(OwnedFd);

impl Pinned {
    pub fn pin(pid: u32) -> io::Result<Self> {
        let pid = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
        // pidfd_open atomically sets CLOEXEC and never signals the target.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // This newly opened descriptor has one owner on every return path.
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd as i32) }))
    }

    pub fn terminate(&self) -> io::Result<()> {
        self.signal(libc::SIGTERM)
    }

    /// SIGKILL to this process alone: a force stop.
    pub fn kill(&self) -> io::Result<()> {
        self.signal(libc::SIGKILL)
    }

    pub fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        // Never retried, even when the call reports an interruption.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// The pidfd reads as ready once the process has exited, and hangs up
    /// once it has been reaped.
    pub fn wait(&self, timeout: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + timeout;
        let mut fd = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let milliseconds = remaining.as_millis().min(i32::MAX as u128) as i32;
            let result = unsafe { libc::poll(&mut fd, 1, milliseconds) };
            if result < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if result == 0 {
                return Ok(false);
            }
            if fd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                return Err(io::Error::other("The process's exit could not be observed"));
            }
            return Ok(fd.revents & (libc::POLLIN | libc::POLLHUP) != 0);
        }
    }
}

/// The start time, in clock ticks after boot: the 22nd field of `stat`.
pub fn start(pid: u32) -> Option<String> {
    with_stat(pid, |fields| fields.get(START).map(|s| (*s).to_owned())).flatten()
}

/// Where `stat`'s start time is among the fields after the command name.
const START: usize = 19;

/// The boot time plus the start's clock ticks. `/proc/stat` has the boot time in whole seconds
/// only.
pub fn started_ms(start: &str) -> Option<i64> {
    static BOOT: std::sync::OnceLock<Option<i64>> = std::sync::OnceLock::new();
    let boot = (*BOOT
        .get_or_init(|| Some(clock_ms(libc::CLOCK_REALTIME)? - clock_ms(libc::CLOCK_BOOTTIME)?)))?;
    // SAFETY: sysconf only reads a configuration value.
    let hertz: i64 = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let ticks: i64 = start.parse().ok()?;
    (hertz > 0).then(|| boot + ticks * 1000 / hertz)
}

fn clock_ms(clock: libc::clockid_t) -> Option<i64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the kernel writes the time into a valid timespec.
    let read = unsafe { libc::clock_gettime(clock, &raw mut time) } == 0;
    read.then(|| time.tv_sec * 1000 + time.tv_nsec / 1_000_000)
}

/// A small `/proc` file whole, in one buffer: `fs::read_to_string` asks its
/// size, which `/proc` reports as 0, then reads it 32 bytes and up, several
/// calls each, and listings read thousands.
fn read_small(path: &str) -> Option<String> {
    super::opened();
    let mut text = String::with_capacity(4096);
    fs::File::open(path).ok()?.read_to_string(&mut text).ok()?;
    Some(text)
}

/// Parses the fields after the command name in `/proc/{pid}/stat` into a
/// stack slice with no heap allocations.
fn with_stat<T>(pid: u32, read: impl FnOnce(&[&str]) -> T) -> Option<T> {
    use std::fmt::Write as _;
    super::opened();
    let mut path = String::with_capacity(32);
    let _ = write!(&mut path, "/proc/{pid}/stat");
    let mut file = fs::File::open(&path).ok()?;
    let mut buffer = [0u8; 4096];
    let mut length = 0;
    while length < buffer.len() {
        match file.read(&mut buffer[length..]) {
            Ok(0) => break,
            Ok(bytes) => length += bytes,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    let text = std::str::from_utf8(&buffer[..length]).ok()?;
    let (_, tail) = text.rsplit_once(')')?;
    let mut fields = [""; 24];
    let mut count = 0;
    for field in tail.split_whitespace().take(fields.len()) {
        fields[count] = field;
        count += 1;
    }
    Some(read(&fields[..count]))
}

/// Its start while it runs, empty once it has ended and waits to be reaped;
/// `None` when its `stat` cannot be read: one read for both.
pub fn running_start(pid: u32) -> Option<String> {
    with_stat(pid, |fields| {
        if ended(fields) {
            return Some(String::new());
        }
        fields.get(START).map(|s| (*s).to_owned())
    })
    .flatten()
}

pub fn zombie(pid: u32) -> bool {
    with_stat(pid, ended).unwrap_or(false)
}

/// Stopped by a signal, as Ctrl+Z does, until it is continued.
pub fn suspended(pid: u32) -> bool {
    with_stat(pid, |fields| fields.first() == Some(&"T")).unwrap_or(false)
}

/// Whether every thread of it is stopped or ended.
pub fn halted(pid: u32) -> bool {
    let Ok(threads) = fs::read_dir(format!("/proc/{pid}/task")) else {
        return true;
    };
    threads.flatten().all(|thread| {
        let stat = thread.path().join("stat");
        let state = stat.to_str().and_then(read_small);
        // A name may hold a bracket.
        let state = state.as_deref().and_then(|stat| stat.rsplit_once(") "));
        state.is_none_or(|(_, rest)| rest.starts_with(['T', 't', 'Z', 'X', 'x']))
    })
}

/// `stat`'s state says it ended: a zombie, or dead.
fn ended(fields: &[&str]) -> bool {
    matches!(fields.first().copied(), Some("Z" | "X" | "x"))
}

/// `tty_nr` names the controlling terminal, 0 for none.
pub fn terminal(pid: u32) -> bool {
    with_stat(pid, |fields| fields.get(4).is_some_and(|tty| *tty != "0")).unwrap_or(false)
}

/// Start time (empty on zombie or missing process) and `terminal` in one `/proc/pid/stat` read.
pub fn start_and_terminal(pid: u32) -> (String, bool) {
    with_stat(pid, |fields| {
        let start = if ended(fields) {
            String::new()
        } else {
            fields
                .get(START)
                .map(|s| (*s).to_owned())
                .unwrap_or_default()
        };
        let has_tty = fields.get(4).is_some_and(|tty| *tty != "0");
        (start, has_tty)
    })
    .unwrap_or_default()
}

pub fn controlling_terminal(pid: u32) -> Option<super::Terminal> {
    let device = with_stat(pid, |fields| {
        fields
            .get(4)?
            .parse::<i64>()
            .ok()
            .filter(|tty| *tty != 0)
            .map(|tty| tty as u64)
    })
    .flatten()?;
    Some(super::Terminal {
        device,
        files: terminal_files(pid, device),
    })
}

pub fn input_terminal(pid: u32) -> Option<super::Terminal> {
    use std::os::unix::fs::FileTypeExt;
    // Through the descriptor itself, whatever its path names here.
    fs::metadata(format!("/proc/{pid}/fd/0"))
        .ok()
        .filter(|input| input.file_type().is_char_device())
        .map(|input| super::Terminal {
            device: input.rdev(),
            files: Some(input.dev()),
        })
}

pub fn session_maker(pid: u32) -> Option<super::SessionMaker> {
    let leader = with_stat(pid, |fields| fields.get(3)?.parse::<u32>().ok()).flatten()?;
    Some(maker_of(leader, info(leader)?.0, real_uid, terminal))
}

/// What made the session `leader` leads, from its `parent`, the `user` of a
/// process and whether it is on a `terminal`.
fn maker_of(
    leader: u32,
    parent: u32,
    user: impl Fn(u32) -> Option<u32>,
    terminal: impl Fn(u32) -> bool,
) -> super::SessionMaker {
    match parent {
        0 => super::SessionMaker::Outside,
        // It starts services and adopts any orphan, so it says nothing of who
        // made the session: the leader itself does, as a console's `login`
        // that stays its leader. Its terminal is the session's.
        1 => super::SessionMaker::Process {
            pid: leader,
            user: user(leader),
            terminal: false,
        },
        maker => super::SessionMaker::Process {
            pid: maker,
            user: user(maker),
            terminal: terminal(maker),
        },
    }
}

/// The kernel names a pseudo-terminal's master by the index of its
/// `/dev/pts` entry, in `tty-index` of the holder's `fdinfo`. Each container
/// has a device file system of its own, numbered from 0 as well, so the
/// master must be of the terminal's.
pub fn terminal_holders(pid: u32, terminal: super::Terminal) -> Vec<u32> {
    let (Some(index), Some(files)) = (pts_index(terminal.device), terminal.files) else {
        return Vec::new();
    };
    let wanted = format!("tty-index:\t{index}");
    // Whoever made the terminal's session, its leader's parent, holds it as
    // a rule: asked first, so most callers cost no scan of every process.
    let likely = with_stat(pid, |fields| fields.get(3)?.parse::<u32>().ok())
        .flatten()
        .and_then(|leader| with_stat(leader, |fields| fields.get(1)?.parse::<u32>().ok()).flatten())
        .filter(|parent| *parent > 1);
    if let Some(holder) = likely.filter(|holder| holds(*holder, &wanted, files)) {
        return vec![holder];
    }
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|holder| holds(*holder, &wanted, files))
        .collect()
}

/// From `pid`'s own network namespace's socket table, so a server in another
/// one is read too.
pub fn listening_paths(pid: u32) -> Option<Vec<PathBuf>> {
    /// `__SO_ACCEPTCON` in a socket's flags: it listens.
    const LISTENING: u32 = 1 << 16;
    let table = fs::read_to_string(format!("/proc/{pid}/net/unix")).ok()?;
    // Num RefCount Protocol Flags Type St Inode Path; the path, last, may hold spaces.
    let bound: HashMap<String, &str> = table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().take(7).collect();
            let (flags, inode) = (fields.get(3)?, fields.get(6)?);
            (u32::from_str_radix(flags, 16).ok()? & LISTENING != 0).then_some(())?;
            let path = line.split_once(&format!(" {inode} "))?.1;
            Some((format!("socket:[{inode}]"), path))
        })
        .collect();
    let cwd = fs::read_link(format!("/proc/{pid}/cwd")).ok();
    let descriptors = fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    Some(
        descriptors
            .flatten()
            .filter_map(|descriptor| fs::read_link(descriptor.path()).ok())
            .filter_map(|target| bound.get(target.to_str()?).copied())
            // An abstract socket's name starts with `@`: no file.
            .filter(|path| !path.starts_with('@'))
            .filter_map(|path| {
                let path = PathBuf::from(path);
                if path.is_absolute() {
                    Some(path)
                } else {
                    cwd.as_ref().map(|cwd| cwd.join(path))
                }
            })
            .collect(),
    )
}

fn file_system(path: &str) -> Option<u64> {
    fs::metadata(path).ok().map(|found| found.dev())
}

/// The device file system terminal `device`, which `pid` is on, is in: of
/// its standard streams, else of the `/dev/pts` it sees, else of this
/// process's.
fn terminal_files(pid: u32, device: u64) -> Option<u64> {
    (0..3)
        .filter_map(|stream| fs::metadata(format!("/proc/{pid}/fd/{stream}")).ok())
        .find(|stream| stream.rdev() == device)
        .map(|stream| stream.dev())
        .or_else(|| file_system(&format!("/proc/{pid}/root/dev/pts")))
        .or_else(|| file_system("/dev/pts"))
}

/// A `/dev`: the file systems its `ptmx` and its `pts` are in.
type Devices = (Option<u64>, Option<u64>);

/// Whether a master whose file is in file system `master` is of a terminal in
/// `files`: opened as that file system's own `ptmx`, or as the `ptmx` beside
/// it, in the holder's `/dev` when it is of there, else in this process's.
fn master_of(master: u64, holder: Devices, own: Devices, files: u64) -> bool {
    master == files
        || [holder, own]
            .into_iter()
            .find(|(ptmx, _)| *ptmx == Some(master))
            .is_some_and(|(_, pts)| pts == Some(files))
}

fn devices(root: &str) -> Devices {
    (
        file_system(&format!("{root}/dev/ptmx")),
        file_system(&format!("{root}/dev/pts")),
    )
}

/// Whether `holder` has open the pseudo-terminal master `wanted` names, of a
/// terminal in device file system `files`.
fn holds(holder: u32, wanted: &str, files: u64) -> bool {
    let Ok(descriptors) = fs::read_dir(format!("/proc/{holder}/fd")) else {
        return false;
    };
    descriptors.flatten().any(|descriptor| {
        let master = fs::read_link(descriptor.path()).is_ok_and(|target| {
            target == std::path::Path::new("/dev/ptmx")
                || target == std::path::Path::new("/dev/pts/ptmx")
        });
        master
            && fs::read_to_string(format!(
                "/proc/{holder}/fdinfo/{}",
                descriptor.file_name().to_string_lossy()
            ))
            .is_ok_and(|info| info.lines().any(|line| line == wanted))
            && fs::metadata(descriptor.path()).is_ok_and(|opened| {
                master_of(
                    opened.dev(),
                    devices(&format!("/proc/{holder}/root")),
                    devices(""),
                    files,
                )
            })
    })
}

/// The index of pseudo-terminal `device` in its own device file system, its
/// minor number; `None` for any other device.
fn pts_index(device: u64) -> Option<u32> {
    /// `UNIX98_PTY_SLAVE_MAJOR`, of every `/dev/pts` entry.
    const PTS: u32 = 136;
    (libc::major(device) == PTS).then(|| libc::minor(device))
}

pub fn ssh_client(pid: u32) -> Option<super::SshClient> {
    let leader: u32 = with_stat(pid, |fields| fields.get(3)?.parse().ok()).flatten()?;
    let (parent, _) = info(leader)?;
    if !made_by_sshd(parent, |pid| {
        Some((info(pid)?.0, comm(pid)?, real_uid(pid)?))
    }) {
        return None;
    }
    let environment = environment(leader)?;
    let connection = environment
        .split(|byte| *byte == 0)
        .find_map(|entry| entry.strip_prefix(b"SSH_CONNECTION="))?;
    let (client, server) = ssh_connection(std::str::from_utf8(connection).ok()?)?;
    let tables = ["/proc/net/tcp", "/proc/net/tcp6"]
        .map(|path| fs::read_to_string(path).unwrap_or_default());
    let Some(inode) = tables
        .iter()
        .flat_map(|table| table.lines().skip(1))
        .find_map(|line| tcp_socket(line, client, server))
    else {
        return Some(super::SshClient::Remote);
    };
    Some(super::SshClient::Local(socket_holder(inode)))
}

/// Whether `parent`, the session leader's parent, is an `sshd` process
/// whose chain of `sshd` ancestors reaches one root runs: the privileged
/// part no user's process can stand in for. `process` gives a pid's parent,
/// name, and real user.
fn made_by_sshd(parent: u32, process: impl Fn(u32) -> Option<(u32, String, u32)>) -> bool {
    let mut current = parent;
    for _ in 0..4 {
        let Some((next, name, uid)) = process(current) else {
            return false;
        };
        if !name.starts_with("sshd") {
            return false;
        }
        if uid == 0 {
            return true;
        }
        if next <= 1 {
            return false;
        }
        current = next;
    }
    false
}

fn comm(pid: u32) -> Option<String> {
    Some(
        read_small(&format!("/proc/{pid}/comm"))?
            .trim_end()
            .to_owned(),
    )
}

/// The real user in `status`, readable for every process.
fn real_uid(pid: u32) -> Option<u32> {
    read_small(&format!("/proc/{pid}/status"))?
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

type Endpoint = (std::net::IpAddr, u16);

/// `SSH_CONNECTION`'s client and server ends: `CLIENT PORT SERVER PORT`.
fn ssh_connection(value: &str) -> Option<(Endpoint, Endpoint)> {
    let mut words = value.split_whitespace();
    let mut endpoint =
        || -> Option<Endpoint> { Some((words.next()?.parse().ok()?, words.next()?.parse().ok()?)) };
    Some((endpoint()?, endpoint()?))
}

/// The inode of the socket a `/proc/net/tcp{,6}` line names, when its local
/// end is `local` and its remote end `remote`.
fn tcp_socket(line: &str, local: Endpoint, remote: Endpoint) -> Option<u64> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let same = |field: &str, wanted: Endpoint| {
        tcp_endpoint(field).is_some_and(|(ip, port)| port == wanted.1 && same_ip(ip, wanted.0))
    };
    (fields.len() > 9 && same(fields[1], local) && same(fields[2], remote))
        .then(|| fields[9].parse().ok())
        .flatten()
}

fn same_ip(a: std::net::IpAddr, b: std::net::IpAddr) -> bool {
    a.to_canonical() == b.to_canonical()
}

/// A `/proc/net/tcp` address, `HEX:PORT`: the address as the kernel stores
/// it, in 32-bit words of host order.
fn tcp_endpoint(field: &str) -> Option<Endpoint> {
    let (address, port) = field.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let words: Vec<u32> = (0..address.len() / 8)
        .map(|index| u32::from_str_radix(address.get(index * 8..index * 8 + 8)?, 16).ok())
        .collect::<Option<_>>()?;
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let ip = match bytes.len() {
        4 => std::net::IpAddr::from(<[u8; 4]>::try_from(bytes).ok()?),
        16 => std::net::IpAddr::from(<[u8; 16]>::try_from(bytes).ok()?),
        _ => return None,
    };
    Some((ip, port))
}

/// The process that has socket `inode` open, among those this user may read.
fn socket_holder(inode: u64) -> Option<u32> {
    let wanted = PathBuf::from(format!("socket:[{inode}]"));
    fs::read_dir("/proc")
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .find(|pid| {
            fs::read_dir(format!("/proc/{pid}/fd")).is_ok_and(|descriptors| {
                descriptors.flatten().any(|descriptor| {
                    fs::read_link(descriptor.path()).is_ok_and(|target| target == wanted)
                })
            })
        })
}

/// In its terminal's foreground process group: `pgrp` equals `tpgid`, with a
/// terminal (`tty_nr`).
pub fn foreground(pid: u32) -> Option<bool> {
    with_stat(pid, |fields| {
        fields.len() > 5 && fields[2] == fields[5] && fields[4] != "0"
    })
}

pub fn foreground_group(pid: u32) -> Option<u32> {
    with_stat(pid, |fields| {
        if fields.get(4).is_none_or(|tty| *tty == "0") {
            return None;
        }
        fields
            .get(5)?
            .parse::<i64>()
            .ok()
            .and_then(|group| u32::try_from(group).ok())
            .filter(|group| *group > 0)
    })
    .flatten()
}

pub fn boot_id() -> Option<String> {
    Some(
        fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()?
            .trim()
            .to_owned(),
    )
}

/// Every process listed now.
#[cfg(feature = "test-hooks")]
pub fn pids() -> impl Iterator<Item = u32> {
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
}

pub fn table() -> HashMap<u32, (u32, String)> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return HashMap::new();
    };
    // Every scan reads all of `/proc`: one buffer and no size probe per file
    // make it a third cheaper than reading each into a new string.
    let mut table = HashMap::with_capacity(2048);
    let mut path = String::with_capacity(32);
    let mut buffer = [0u8; 4096];
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
            .filter(|pid| !super::hidden(*pid))
        else {
            continue;
        };
        path.clear();
        let _ = std::fmt::Write::write_fmt(&mut path, format_args!("/proc/{pid}/stat"));
        super::opened();
        let Ok(mut file) = fs::File::open(&path) else {
            continue;
        };
        let mut length = 0;
        while length < buffer.len() {
            match file.read(&mut buffer[length..]) {
                Ok(0) => break,
                Ok(read) => {
                    length += read;
                    // The kernel writes the line whole: no read for the end.
                    if buffer[length - 1] == b'\n' {
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        if let Some(info) = std::str::from_utf8(&buffer[..length])
            .ok()
            .and_then(parse_info)
        {
            table.insert(pid, info);
        }
    }
    table
}

/// One `/proc/PID/stat` into `buffer`, whole: parent, name, and start in
/// clock ticks since boot.
fn read_stat(pid: u32, path: &mut String, buffer: &mut [u8; 4096]) -> Option<(u32, String, u64)> {
    path.clear();
    let _ = std::fmt::Write::write_fmt(path, format_args!("/proc/{pid}/stat"));
    super::opened();
    let mut file = fs::File::open(&*path).ok()?;
    let mut length = 0;
    while length < buffer.len() {
        match file.read(&mut buffer[length..]) {
            Ok(0) => break,
            Ok(read) => {
                length += read;
                if buffer[length - 1] == b'\n' {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    let line = std::str::from_utf8(&buffer[..length]).ok()?;
    let (parent, name) = parse_info(line)?;
    let start = line
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    Some((parent, name, start))
}

/// See [`super::Table`].
pub fn read_table(table: &mut super::Table, fresh: &[u32]) -> HashMap<u32, (u32, String)> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return HashMap::new();
    };
    // Sorted for its lookups: a hashed set of every pid, built each scan,
    // cost as much as reading the settled processes it skips.
    let mut pids: Vec<u32> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|pid| !super::hidden(*pid))
        .collect();
    pids.sort_unstable();
    let whole = table
        .whole_at
        .is_none_or(|at| at.elapsed() >= super::WHOLE_TABLE);
    if whole {
        table.whole_at = Some(Instant::now());
    }
    // SAFETY: sysconf only reads a configuration value.
    let hertz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).unwrap_or(100);
    let now = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|uptime| uptime.split_whitespace().next()?.parse::<f64>().ok())
        .map(|seconds| (seconds * hertz as f64) as u64);
    let settled = super::SETTLED_TABLE.as_secs() * hertz;
    let mut path = String::with_capacity(32);
    let mut buffer = [0u8; 4096];
    let mut kept = HashMap::with_capacity(pids.len());
    for &pid in &pids {
        let known = table.kept.get(&pid).filter(|(parent, name, start)| {
            !whole
                && !fresh.contains(&pid)
                // What execs another program in place: a launch into a pane
                // replaces its shell with the agent, so a shell is read each time.
                && !vendetta_protocol::pane::is_shell(name)
                && !matches!(name.as_str(), "env" | "sudo" | "doas" | "nohup" | "script")
                && now.is_some_and(|now| now.saturating_sub(*start) >= settled)
                && (*parent == 0 || pids.binary_search(parent).is_ok())
        });
        let entry = match known {
            Some(entry) => entry.clone(),
            None => match read_stat(pid, &mut path, &mut buffer) {
                Some(entry) => entry,
                None => continue,
            },
        };
        kept.insert(pid, entry);
    }
    let listed = kept
        .iter()
        .map(|(&pid, (parent, name, _))| (pid, (*parent, name.clone())))
        .collect();
    table.kept = kept;
    listed
}

/// `pid (comm) state ppid ...`. Processes may retitle comm with spaces (such
/// as `agent daemon broker`); the first word names the program.
pub fn info(pid: u32) -> Option<(u32, String)> {
    parse_info(&read_small(&format!("/proc/{pid}/stat"))?)
}

fn parse_info(stat: &str) -> Option<(u32, String)> {
    let (head, tail) = stat.rsplit_once(')')?;
    let (_, comm) = head.split_once('(')?;
    let parent = tail.split_whitespace().nth(1)?.parse().ok()?;
    Some((parent, comm.split_whitespace().next()?.to_owned()))
}

pub fn owner(pid: u32) -> Option<u32> {
    fs::metadata(format!("/proc/{pid}"))
        .ok()
        .map(|meta| meta.uid())
}

/// How deep a process's PID namespace is: the fields of `NSpid` in its
/// world-readable status, which a non-dumpable process keeps readable.
fn pid_namespace_depth(status: &str) -> Option<usize> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("NSpid:"))?;
    let depth = line.split_whitespace().count();
    (depth > 0).then_some(depth)
}

/// Another PID namespace when `NSpid` is deeper or shallower than ours, or
/// when both namespace links are readable and differ. A link a process
/// hides, as a non-dumpable one does, proves nothing.
pub fn same_pid_namespace(pid: u32) -> bool {
    let depth = |path: String| read_small(&path).as_deref().and_then(pid_namespace_depth);
    let namespace = |path: String| fs::metadata(path).ok().map(|meta| (meta.dev(), meta.ino()));
    // This process's own never change: read once.
    type Namespace = (Option<usize>, Option<(u64, u64)>);
    static OURS: std::sync::OnceLock<Namespace> = std::sync::OnceLock::new();
    let (our_depth, our_namespace) = *OURS.get_or_init(|| {
        (
            depth("/proc/self/status".to_owned()),
            namespace("/proc/self/ns/pid".to_owned()),
        )
    });
    // Both links readable decide it at one stat; `status` is read only for
    // a process that hides its link.
    if let (Some(ours), Some(theirs)) = (our_namespace, namespace(format!("/proc/{pid}/ns/pid"))) {
        return ours == theirs;
    }
    !matches!((our_depth, depth(format!("/proc/{pid}/status"))),
        (Some(ours), Some(theirs)) if ours != theirs)
}

/// Only absence proves death; a failed read for any other reason does not.
pub fn alive(pid: u32) -> bool {
    !matches!(
        fs::metadata(format!("/proc/{pid}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

pub fn command_line(pid: u32) -> Option<Vec<u8>> {
    // As `read_small`: most command lines fit one read.
    let mut line = Vec::with_capacity(4096);
    fs::File::open(format!("/proc/{pid}/cmdline"))
        .ok()?
        .read_to_end(&mut line)
        .ok()?;
    Some(line)
}

pub fn environment(pid: u32) -> Option<Vec<u8>> {
    // Room for most environments at once: grown from empty, one is ~20 reads.
    let mut environment = Vec::with_capacity(64 * 1024);
    fs::File::open(format!("/proc/{pid}/environ"))
        .ok()?
        .take(super::MAX_ENVIRONMENT as u64)
        .read_to_end(&mut environment)
        .ok()?;
    Some(environment)
}

pub fn cwd(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

pub fn executable(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// The running file itself, even after a new one replaced it at its path.
pub fn program(pid: u32) -> Option<fs::Metadata> {
    fs::metadata(format!("/proc/{pid}/exe")).ok()
}

pub fn open_files(pid: u32) -> Vec<PathBuf> {
    fs::read_dir(format!("/proc/{pid}/fd"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|fd| fs::read_link(fd.path()).ok())
        .collect()
}

pub fn anchored(fd: i32) -> io::Result<PathBuf> {
    Ok(PathBuf::from(format!("/proc/self/fd/{fd}")))
}

pub fn descriptor(pid: u32, fd: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/fd/{fd}")).ok()
}

pub fn peer(stream: &UnixStream) -> Result<(u32, u32)> {
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SO_PEERCRED on a connected AF_UNIX stream; the kernel writes at most
    // the supplied length into our own buffer.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    };
    ensure!(
        result == 0 && length as usize == std::mem::size_of::<libc::ucred>() && credentials.pid > 0,
        "The socket's peer is unknown"
    );
    Ok((credentials.pid as u32, credentials.uid))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_session_is_made_by_its_leaders_parent_or_by_a_leader_init_started() {
        use crate::process::SessionMaker;
        // 20: root's `login`; 30: this user's; 40: root's `sudo`, on a
        // terminal; 50: gone.
        let of = |leader, parent| {
            super::maker_of(
                leader,
                parent,
                |pid| match pid {
                    20 | 40 => Some(0),
                    30 => Some(1000),
                    _ => None,
                },
                |pid| pid != 21,
            )
        };
        let process = |pid, user, terminal| SessionMaker::Process {
            pid,
            user,
            terminal,
        };
        // Entered from outside this PID namespace, whoever leads it.
        assert_eq!(of(30, 0), SessionMaker::Outside);
        assert_eq!(of(20, 0), SessionMaker::Outside);
        // Init's child: the leader, whose terminal is the session's own.
        assert_eq!(of(20, 1), process(20, Some(0), false));
        assert_eq!(of(30, 1), process(30, Some(1000), false));
        assert_eq!(of(50, 1), process(50, None, false));
        // Any other parent, on a terminal of its own or not.
        assert_eq!(of(30, 40), process(40, Some(0), true));
        assert_eq!(of(30, 21), process(21, None, false));
    }

    #[test]
    fn a_pseudo_terminals_index_is_its_devices() {
        for index in [0, 7, 255, 256, 282, 70_000] {
            assert_eq!(super::pts_index(libc::makedev(136, index)), Some(index));
        }
        // A console, a serial line, and /dev/tty.
        for (major, minor) in [(4, 1), (4, 64), (5, 0)] {
            assert_eq!(super::pts_index(libc::makedev(major, minor)), None);
        }
    }

    #[test]
    fn a_master_is_of_the_terminals_own_device_file_system() {
        // This host's /dev (9) and /dev/pts (29); a container's /dev/pts (70),
        // whose ptmx is in it.
        let (host, container) = ((Some(9), Some(29)), (Some(70), Some(70)));
        let of = |master, holder, files| super::master_of(master, holder, host, files);
        assert!(of(9, host, 29), "this host's, for its own terminal");
        assert!(of(29, host, 29), "opened as /dev/pts/ptmx");
        assert!(!of(70, container, 29), "a container's of the same index");
        assert!(of(70, container, 70), "for that container's terminal");
        assert!(!of(9, host, 70));
        // Another /dev/pts beside the same /dev, and a master handed to a
        // process that sees another /dev.
        assert!(!of(9, (Some(9), Some(80)), 29));
        assert!(of(9, (Some(9), Some(80)), 80));
        assert!(of(9, container, 29));
        assert!(!of(9, (None, None), 70));
    }

    #[test]
    fn a_listening_socket_names_its_path_after_the_file_is_removed() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("listening.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let connected = std::os::unix::net::UnixStream::connect(&path).unwrap();
        let paths = || super::listening_paths(std::process::id()).unwrap();
        assert!(paths().contains(&path), "{:?}", paths());
        fs::remove_file(&path).unwrap();
        assert!(paths().contains(&path), "{:?}", paths());
        drop((listener, connected));
        assert!(!paths().contains(&path), "{:?}", paths());
    }

    #[test]
    fn a_kept_table_reads_new_processes_at_once_and_forgets_ended_ones() {
        let mut table = super::super::Table::default();
        let first = read_table(&mut table, &[]);
        assert!(first.contains_key(&std::process::id()));
        let mut child = vendetta_instance::command("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        // Not a whole read: the new pid is read all the same, with its parent.
        let second = read_table(&mut table, &[]);
        assert_eq!(
            second
                .get(&pid)
                .map(|(parent, name)| (*parent, name.as_str())),
            Some((std::process::id(), "sleep"))
        );
        assert_eq!(
            read_table(&mut table, &[pid])
                .get(&pid)
                .map(|(_, name)| name.as_str()),
            Some("sleep")
        );
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!read_table(&mut table, &[]).contains_key(&pid));
        // A shell is read each time, settled or not: it may exec an agent.
        let mut table = super::super::Table::default();
        read_table(&mut table, &[]);
        let shell = vendetta_instance::command("sh")
            .args(["-c", "sleep 0.2; exec sleep 30"])
            .spawn()
            .unwrap();
        let mut shell = shell;
        assert_eq!(
            read_table(&mut table, &[])
                .get(&shell.id())
                .map(|(_, n)| n.clone())
                .as_deref(),
            Some("sh")
        );
        // Read again once it has exec'd: its new name shows.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let named = |table: &mut super::super::Table| {
            read_table(table, &[])
                .get(&shell.id())
                .map(|(_, n)| n.clone())
        };
        while named(&mut table).as_deref() != Some("sleep") {
            assert!(
                std::time::Instant::now() < deadline,
                "the exec'd shell never read as sleep"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        shell.kill().unwrap();
        shell.wait().unwrap();
    }
    use super::*;

    #[test]
    fn a_loopback_connection_is_found_with_its_holder() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let Ok(listener) = std::net::TcpListener::bind(address) else {
                continue;
            };
            let server = listener.local_addr().unwrap();
            let stream = std::net::TcpStream::connect(server).unwrap();
            let client = stream.local_addr().unwrap();
            let value = format!(
                "{} {} {} {}",
                client.ip(),
                client.port(),
                server.ip(),
                server.port()
            );
            let (local, remote) = ssh_connection(&value).unwrap();
            let tables = ["/proc/net/tcp", "/proc/net/tcp6"]
                .map(|path| fs::read_to_string(path).unwrap_or_default());
            let inode = tables
                .iter()
                .flat_map(|table| table.lines().skip(1))
                .find_map(|line| tcp_socket(line, local, remote))
                .unwrap_or_else(|| panic!("{value} is not in the tables"));
            assert_eq!(socket_holder(inode), Some(std::process::id()));
            // The server's end is not the client's.
            assert!(
                tables
                    .iter()
                    .flat_map(|table| table.lines().skip(1))
                    .find_map(|line| tcp_socket(line, remote, (remote.0, 1)))
                    .is_none()
            );
        }
    }

    #[test]
    fn ssh_connection_reads_both_ends() {
        let (client, server) = ssh_connection("10.0.2.2 40412 10.0.2.15 22").unwrap();
        assert_eq!(client, ("10.0.2.2".parse().unwrap(), 40412));
        assert_eq!(server, ("10.0.2.15".parse().unwrap(), 22));
        assert!(ssh_connection("10.0.2.2 40412").is_none());
        assert!(ssh_connection("").is_none());
    }

    #[test]
    fn only_a_root_sshd_chain_makes_an_ssh_session() {
        // 10: root sshd listener; 11: root monitor; 12: the user's sshd-session.
        let table = |pid: u32| match pid {
            10 => Some((1, "sshd".to_owned(), 0)),
            11 => Some((10, "sshd-session".to_owned(), 0)),
            12 => Some((11, "sshd-session".to_owned(), 1000)),
            // A user's process named sshd under init, and one under it.
            20 => Some((1, "sshd".to_owned(), 1000)),
            21 => Some((20, "sshd".to_owned(), 1000)),
            30 => Some((12, "bash".to_owned(), 1000)),
            _ => None,
        };
        assert!(made_by_sshd(12, table));
        assert!(made_by_sshd(11, table));
        assert!(!made_by_sshd(21, table));
        assert!(!made_by_sshd(20, table));
        assert!(!made_by_sshd(30, table));
        assert!(!made_by_sshd(99, table));
    }

    #[test]
    fn pid_namespace_depth_counts_nspid_fields() {
        assert_eq!(
            pid_namespace_depth("Name:\tx\nNSpid:\t3040994\t170\n"),
            Some(2)
        );
        assert_eq!(pid_namespace_depth("NSpid:\t42\n"), Some(1));
        assert_eq!(pid_namespace_depth("NSpid:\n"), None);
        assert_eq!(pid_namespace_depth("Name:\tx\n"), None);
    }

    /// Not a test: a process that makes itself non-dumpable, as Codex's
    /// release builds do, then idles until killed.
    #[test]
    #[ignore]
    fn non_dumpable_until_killed() {
        if vendetta_instance::var_os("VENDETTA_TEST_NON_DUMPABLE").is_some() {
            // SAFETY: PR_SET_DUMPABLE takes integer arguments and reads no memory.
            unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
            // sleep-ok: a stand-in process that idles until the test kills it.
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    #[test]
    fn a_non_dumpable_process_shares_our_pid_namespace() {
        let mut child = vendetta_instance::command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "process::imp::tests::non_dumpable_until_killed",
                "--ignored",
            ])
            .env("VENDETTA_TEST_NON_DUMPABLE", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let deadline = Instant::now() + Duration::from_secs(10);
        // Its namespace link turns unreadable once it is non-dumpable.
        while fs::metadata(format!("/proc/{pid}/ns/pid")).is_ok() {
            assert!(
                Instant::now() < deadline,
                "the child never became non-dumpable"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let same = same_pid_namespace(pid);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(same, "a non-dumpable process read as another PID namespace");
    }

    #[test]
    fn process_names_are_their_first_word() {
        assert_eq!(
            parse_info("42 (omp daemon (x)) S 7 42 42 0 -1"),
            Some((7, "omp".into()))
        );
        assert_eq!(parse_info("42 (codex) S"), None);
    }

    #[test]
    fn stat_reads_start_state_and_terminal_without_vec_allocations() {
        let pid = std::process::id();
        let raw = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let (_, tail) = raw.rsplit_once(')').unwrap();
        let expected: Vec<&str> = tail.split_whitespace().collect();
        let parsed = start(pid).unwrap();
        assert_eq!(parsed, expected[START]);
        assert_eq!(running_start(pid).as_deref(), Some(expected[START]));
        assert!(!zombie(pid));
        assert_eq!(terminal(pid), expected[4] != "0");
        assert_eq!(
            foreground(pid),
            Some(expected[2] == expected[5] && expected[4] != "0")
        );
    }
}
