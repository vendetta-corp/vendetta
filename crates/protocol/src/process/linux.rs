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
        // Never retried, even when the call reports an interruption.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                libc::SIGTERM,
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
    stat(pid)?.into_iter().nth(19)
}

/// The boot time in `/proc/stat` plus the start's clock ticks.
pub fn started_ms(start: &str) -> Option<i64> {
    static BOOT: std::sync::OnceLock<Option<i64>> = std::sync::OnceLock::new();
    let boot = (*BOOT.get_or_init(|| {
        fs::read_to_string("/proc/stat")
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("btime ")?.trim().parse().ok())
    }))?;
    // SAFETY: sysconf only reads a configuration value.
    let hertz: i64 = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let ticks: i64 = start.parse().ok()?;
    (hertz > 0).then(|| boot * 1000 + ticks * 1000 / hertz)
}

/// The fields after the command name in `stat`.
fn stat(pid: u32) -> Option<Vec<String>> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, tail) = stat.rsplit_once(')')?;
    Some(tail.split_whitespace().map(str::to_owned).collect())
}

pub fn zombie(pid: u32) -> bool {
    stat(pid)
        .is_some_and(|fields| matches!(fields.first().map(String::as_str), Some("Z" | "X" | "x")))
}

/// `tty_nr` names the controlling terminal, 0 for none.
pub fn terminal(pid: u32) -> bool {
    stat(pid).is_some_and(|fields| fields.get(4).is_some_and(|tty| tty != "0"))
}

pub fn controlling_terminal(pid: u32) -> Option<u64> {
    stat(pid)?
        .get(4)?
        .parse::<i64>()
        .ok()
        .filter(|tty| *tty != 0)
        .map(|tty| tty as u64)
}

/// The kernel names a pseudo-terminal's master by the index of its
/// `/dev/pts` entry, in `tty-index` of the holder's `fdinfo`.
pub fn terminal_holders(pid: u32) -> Vec<u32> {
    let Some(device) = controlling_terminal(pid) else {
        return Vec::new();
    };
    let Some(index) = pts_index(device) else {
        return Vec::new();
    };
    let wanted = format!("tty-index:\t{index}");
    // Whoever made the terminal's session, its leader's parent, holds it as
    // a rule: asked first, so most callers cost no scan of every process.
    let likely = stat(pid)
        .and_then(|fields| fields.get(3)?.parse::<u32>().ok())
        .and_then(|leader| stat(leader)?.get(1)?.parse::<u32>().ok())
        .filter(|parent| *parent > 1);
    if let Some(holder) = likely.filter(|holder| holds(*holder, &wanted)) {
        return vec![holder];
    }
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|holder| holds(*holder, &wanted))
        .collect()
}

/// Whether `holder` has open the pseudo-terminal master `wanted` names.
fn holds(holder: u32, wanted: &str) -> bool {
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
    })
}

/// The `/dev/pts` entry whose device is `device`.
fn pts_index(device: u64) -> Option<u32> {
    fs::read_dir("/dev/pts")
        .ok()?
        .flatten()
        .find(|entry| fs::metadata(entry.path()).is_ok_and(|meta| meta.rdev() == device))
        .and_then(|entry| entry.file_name().to_str()?.parse().ok())
}

/// In its terminal's foreground process group: `pgrp` equals `tpgid`, with a
/// terminal (`tty_nr`).
pub fn foreground(pid: u32) -> Option<bool> {
    let fields = stat(pid)?;
    Some(fields.len() > 5 && fields[2] == fields[5] && fields[4] != "0")
}

pub fn boot_id() -> Option<String> {
    Some(
        fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()?
            .trim()
            .to_owned(),
    )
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
        else {
            continue;
        };
        path.clear();
        let _ = std::fmt::Write::write_fmt(&mut path, format_args!("/proc/{pid}/stat"));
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

/// `pid (comm) state ppid ...`. Processes may retitle comm with spaces (such
/// as `agent daemon broker`); the first word names the program.
pub fn info(pid: u32) -> Option<(u32, String)> {
    parse_info(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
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
    let depth = |path: String| {
        fs::read_to_string(path)
            .ok()
            .as_deref()
            .and_then(pid_namespace_depth)
    };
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
    if let (Some(ours), Some(theirs)) = (our_depth, depth(format!("/proc/{pid}/status")))
        && ours != theirs
    {
        return false;
    }
    match (our_namespace, namespace(format!("/proc/{pid}/ns/pid"))) {
        (Some(ours), Some(theirs)) => ours == theirs,
        _ => true,
    }
}

/// Only absence proves death; a failed read for any other reason does not.
pub fn alive(pid: u32) -> bool {
    !matches!(
        fs::metadata(format!("/proc/{pid}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

pub fn command_line(pid: u32) -> Option<Vec<u8>> {
    fs::read(format!("/proc/{pid}/cmdline")).ok()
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
    use super::*;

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
        if std::env::var_os("VENDETTA_TEST_NON_DUMPABLE").is_some() {
            // SAFETY: PR_SET_DUMPABLE takes integer arguments and reads no memory.
            unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) };
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    #[test]
    fn a_non_dumpable_process_shares_our_pid_namespace() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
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
}
