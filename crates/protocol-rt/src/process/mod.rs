//! What Vendetta learns about processes from the kernel: Linux's `/proc`,
//! or macOS's `proc_pidinfo` and `sysctl`. A process is identified by its
//! pid and start time together, within one boot; a pid alone is never
//! trusted.
use anyhow::Result;
use std::{collections::HashMap, fs::File, io::Read, os::unix::net::UnixStream, path::PathBuf};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;

/// The most of a process's environment ever read.
pub const MAX_ENVIRONMENT: usize = 256 * 1024;

/// When a process started, as the kernel records it: one integer, empty when
/// it is gone. Equal only for the same process within one boot.
pub fn process_start(pid: u32) -> String {
    imp::start(pid).unwrap_or_default()
}

/// This boot and each pid's [`process_start`], as `{boot, starts: {PID: START}}`:
/// what `vendetta process-identity` prints for a harness extension that cannot
/// read the kernel's process data itself, as on macOS.
pub fn identity(pids: &[u32]) -> serde_json::Value {
    let starts: serde_json::Map<String, serde_json::Value> = pids
        .iter()
        .map(|pid| (pid.to_string(), process_start(*pid).into()))
        .collect();
    serde_json::json!({"boot": boot_id(), "starts": starts})
}

/// When a process with this [`process_start`] started, in milliseconds since
/// the Unix epoch; `None` when the kernel's clock cannot place it.
pub fn started_ms(start: &str) -> Option<i64> {
    imp::started_ms(start)
}

/// Its [`process_start`] while it runs, empty once it is a [`zombie`]; `None`
/// when the kernel's data on it cannot be read.
pub fn running_start(pid: u32) -> Option<String> {
    imp::running_start(pid)
}

#[cfg(feature = "test-hooks")]
std::thread_local! {
    static OPENS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one open of a process's kernel data on this thread.
fn opened() {
    #[cfg(feature = "test-hooks")]
    OPENS.with(|opens| opens.set(opens.get() + 1));
}

/// The opens of processes' `/proc` files this thread has made, on macOS its
/// questions to the kernel about one process: what tests and benches hold a read's cost to.
#[cfg(feature = "test-hooks")]
pub fn opens() -> u64 {
    OPENS.with(std::cell::Cell::get)
}

#[cfg(feature = "test-hooks")]
static HIDDEN: std::sync::OnceLock<std::collections::HashSet<u32>> = std::sync::OnceLock::new();

/// Leaves the processes that already ran before this one, but for its
/// ancestors, out of every process table from now on, as a container's own PID
/// namespace does: a test's scans cost the same however much the host runs.
/// Nothing this process starts is left out: only what started before it is.
#[cfg(all(feature = "test-hooks", target_os = "linux"))]
pub fn hide_older() {
    HIDDEN.get_or_init(|| {
        let me = std::process::id();
        // Pids start over at the kernel's highest: the start time says who is older.
        let started = |pid| process_start(pid).parse::<u64>().ok();
        let mine = started(me);
        let mut older: std::collections::HashSet<u32> = imp::pids()
            .filter(|pid| started(*pid).zip(mine).is_some_and(|(at, mine)| at < mine))
            .collect();
        let mut ancestor = Some(me);
        while let Some(pid) = ancestor {
            older.remove(&pid);
            ancestor = info(pid)
                .map(|(parent, _)| parent)
                .filter(|parent| *parent > 0);
        }
        older
    });
}

/// Whether [`hide_older`] leaves `pid` out.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn hidden(pid: u32) -> bool {
    #[cfg(feature = "test-hooks")]
    return HIDDEN.get().is_some_and(|hidden| hidden.contains(&pid));
    #[cfg(not(feature = "test-hooks"))]
    {
        let _ = pid;
        false
    }
}

/// Whether a process has ended and waits for its parent to reap it; on
/// macOS also one still exiting, its memory and files not all released.
pub fn zombie(pid: u32) -> bool {
    imp::zombie(pid)
}

/// Whether process `pid` is stopped by a signal, as Ctrl+Z does.
pub fn suspended(pid: u32) -> bool {
    imp::suspended(pid)
}

/// Whether process `pid` runs no more, stopped or ended: a fork it was in the
/// middle of when it was told to stop is over.
pub(crate) fn halted(pid: u32) -> bool {
    imp::halted(pid)
}

/// The process group in front of `pid`'s controlling terminal, its leader's
/// pid; `None` when it has no terminal or is gone.
pub fn foreground_group(pid: u32) -> Option<u32> {
    imp::foreground_group(pid)
}

/// Whether a process has a controlling terminal.
pub fn terminal(pid: u32) -> bool {
    imp::terminal(pid)
}

/// Start time (when running, empty on zombie) and controlling terminal in one read.
pub fn start_and_terminal(pid: u32) -> (String, bool) {
    imp::start_and_terminal(pid)
}

/// A terminal as one process sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Terminal {
    pub device: u64,
    /// The device file system its file is in: each container has its own,
    /// whose pseudo-terminals have the device numbers of the host's. `None`
    /// when unknown, and on macOS, which has one.
    pub files: Option<u64>,
}

/// A process's controlling terminal; `None` when it has none or is gone.
pub fn controlling_terminal(pid: u32) -> Option<Terminal> {
    imp::controlling_terminal(pid)
}

/// The terminal on a process's standard input, which a tmux client draws in,
/// whether or not it is its controlling terminal; `None` when that is no
/// device, or cannot be read.
pub fn input_terminal(pid: u32) -> Option<Terminal> {
    if descriptor(pid, 0)? == std::path::Path::new("/dev/tty") {
        return controlling_terminal(pid);
    }
    imp::input_terminal(pid)
}

/// The processes holding the other end of pseudo-terminal `terminal`, which
/// `pid` is on: the terminal, multiplexer, or `sshd` that draws it. Empty
/// when none can be found.
pub fn terminal_holders(pid: u32, terminal: Terminal) -> Vec<u32> {
    imp::terminal_holders(pid, terminal)
}

/// What made a process's terminal session: its session leader's parent, or
/// the leader itself where init started or adopted it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionMaker {
    /// A process outside this PID namespace, as the runtime that enters a
    /// container from its host.
    Outside,
    Process {
        pid: u32,
        /// Its real user, when it can be read.
        user: Option<u32>,
        /// Whether it is on a terminal other than the session's, as `sudo`
        /// is and a login service is not.
        terminal: bool,
    },
}

/// What made `pid`'s terminal session; `None` when that process has ended or
/// is unknown, and on macOS, whose [`terminal_holders`] names it.
pub fn session_maker(pid: u32) -> Option<SessionMaker> {
    imp::session_maker(pid)
}

/// The paths of the Unix sockets `pid` listens on, as each was bound and
/// resolved against its working directory when relative, whether or not the
/// file is still there; `None` when that cannot be read, as on macOS.
pub fn listening_paths(pid: u32) -> Option<Vec<PathBuf>> {
    imp::listening_paths(pid)
}

/// Where the ssh connection that made a process's terminal session comes
/// from, as `sshd` set it up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SshClient {
    /// From another host, or a network namespace this one cannot see.
    Remote,
    /// From this host: the `ssh` process holding its end, when found.
    Local(Option<u32>),
}

/// When `pid`'s terminal session is one a root `sshd` made: where its
/// connection comes from, by the `SSH_CONNECTION` sshd gave the session's
/// leader and this network namespace's TCP sockets. `None` for any other
/// session (and on macOS, whose `terminal_holders` names sshd).
pub fn ssh_client(pid: u32) -> Option<SshClient> {
    imp::ssh_client(pid)
}

/// Whether a process is in its terminal's foreground process group; `None`
/// when it is gone.
pub fn foreground(pid: u32) -> Option<bool> {
    imp::foreground(pid)
}

/// This boot's identity, empty when the kernel does not say.
pub fn boot_id() -> &'static str {
    static BOOT: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| imp::boot_id().unwrap_or_default());
    &BOOT
}

/// Every process: its parent and its name, the start of its program's name
/// as the kernel keeps it.
pub fn table() -> HashMap<u32, (u32, String)> {
    imp::table()
}

/// Every process of every user, for a reader of macOS's own per-process calls.
#[cfg(target_os = "macos")]
pub fn pids() -> Vec<u32> {
    imp::pids()
}

/// A process table kept from one read to the next, for a caller that reads
/// it again and again (discovery): every pid is listed each time, so a new
/// process is always read, while one already known, older than
/// [`SETTLED_TABLE`], with its parent still there, and no shell or wrapper
/// (which exec agents in place), keeps what it was read as; `fresh` pids,
/// and every process each [`WHOLE_TABLE`], are read again.
/// What only discovery needs: authorization reads [`table`] whole.
#[derive(Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub struct Table {
    kept: HashMap<u32, (u32, String, u64)>,
    whole_at: Option<std::time::Instant>,
}

/// How old a process must be for a [`Table`] to keep it: one that renames
/// itself or execs does so as it starts.
pub const SETTLED_TABLE: std::time::Duration = std::time::Duration::from_secs(10);
/// How often a [`Table`] reads every process again: a long-lived process
/// that execs something else is seen within it.
pub const WHOLE_TABLE: std::time::Duration = std::time::Duration::from_secs(10);

impl Table {
    pub fn read(&mut self, fresh: &[u32]) -> HashMap<u32, (u32, String)> {
        imp::read_table(self, fresh)
    }
}

/// One process's parent and name.
pub fn info(pid: u32) -> Option<(u32, String)> {
    imp::info(pid)
}

/// This process's effective user.
pub fn uid() -> u32 {
    // SAFETY: geteuid has no failure mode and reads no memory.
    unsafe { libc::geteuid() }
}

/// The user a process runs as.
pub fn owner(pid: u32) -> Option<u32> {
    imp::owner(pid)
}

/// Whether a process shares this one's PID namespace, as one in a container
/// does not: its `NSpid` depth, and its namespace link where it is readable.
/// A hidden link (a non-dumpable process) never reads as another namespace.
/// macOS has no PID namespaces.
pub fn same_pid_namespace(pid: u32) -> bool {
    imp::same_pid_namespace(pid)
}

/// Whether a process with this pid exists, whoever runs it. Only its absence
/// proves it gone.
pub fn alive(pid: u32) -> bool {
    imp::alive(pid)
}

/// A process's arguments, each ending in NUL, as Linux's `cmdline` has them.
pub fn command_line(pid: u32) -> Option<Vec<u8>> {
    imp::command_line(pid)
}

/// A process's environment, `NAME=value` entries each ending in NUL, at most
/// [`MAX_ENVIRONMENT`] bytes.
pub fn environment(pid: u32) -> Option<Vec<u8>> {
    imp::environment(pid)
}

/// The variables of a process's environment a terminal places it by.
pub const TERMINAL_VARIABLES: [&str; 4] = ["TMUX", "TMUX_PANE", "KITTY_PID", "KITTY_WINDOW_ID"];

/// `pid`'s [`TERMINAL_VARIABLES`], as `NAME=value`: where it runs, kept
/// so it can still be placed once it has exited.
pub fn terminal_variables(pid: u32) -> Vec<String> {
    let environment = environment(pid).unwrap_or_default();
    environment
        .split(|byte| *byte == 0)
        .filter_map(|entry| std::str::from_utf8(entry).ok())
        .filter(|entry| {
            entry
                .split_once('=')
                .is_some_and(|(name, _)| TERMINAL_VARIABLES.contains(&name))
        })
        .map(str::to_owned)
        .collect()
}

/// Variable `name` among `NAME=value` `entries`.
pub fn variable<'a>(entries: &'a [String], name: &str) -> Option<&'a str> {
    entries
        .iter()
        .find_map(|entry| entry.strip_prefix(name)?.strip_prefix('='))
}

/// A process's working directory.
pub fn cwd(pid: u32) -> Option<PathBuf> {
    imp::cwd(pid)
}

/// The program a process runs.
pub fn executable(pid: u32) -> Option<PathBuf> {
    imp::executable(pid)
}

/// The program file a process runs, where the kernel can still name it after
/// a reinstall replaced it.
pub fn program(pid: u32) -> Option<std::fs::Metadata> {
    imp::program(pid)
}

/// The files a process has open.
pub fn open_files(pid: u32) -> Vec<PathBuf> {
    imp::open_files(pid)
}

/// What a process's descriptor `fd` names, such as its terminal for 0.
pub fn descriptor(pid: u32, fd: u32) -> Option<PathBuf> {
    imp::descriptor(pid, fd)
}

/// The pid and user of a connected Unix socket's peer, as the kernel
/// recorded them.
pub fn peer(stream: &UnixStream) -> Result<(u32, u32)> {
    imp::peer(stream)
}

/// A path naming the directory open as `directory`, through which names
/// inside it resolve. On Linux it goes through the descriptor itself, so a
/// directory renamed or replaced meanwhile cannot redirect them; macOS can
/// only give the directory's current path.
pub fn anchored(directory: &impl std::os::fd::AsRawFd) -> std::io::Result<PathBuf> {
    imp::anchored(directory.as_raw_fd())
}

/// One exact process, held so that a signal never reaches another process
/// that later takes its pid, and so that its exit can be awaited.
pub struct Pinned(imp::Pinned);

impl Pinned {
    /// Pin the process now running as `pid`.
    pub fn pin(pid: u32) -> std::io::Result<Self> {
        imp::Pinned::pin(pid).map(Self)
    }

    /// Send SIGTERM to the pinned process alone, never its process group.
    pub fn terminate(&self) -> std::io::Result<()> {
        self.0.terminate()
    }

    /// Send SIGKILL to the pinned process alone: a force stop.
    pub fn kill(&self) -> std::io::Result<()> {
        self.0.kill()
    }

    /// Stop the pinned process where it is, until [`Pinned::resume`].
    pub(crate) fn stop(&self) -> std::io::Result<()> {
        self.0.signal(libc::SIGSTOP)
    }

    pub(crate) fn resume(&self) -> std::io::Result<()> {
        self.0.signal(libc::SIGCONT)
    }

    /// Wait up to `timeout` for the pinned process to exit: `true` once it
    /// has.
    pub fn wait(&self, timeout: std::time::Duration) -> std::io::Result<bool> {
        self.0.wait(timeout)
    }
}

/// A random version 4 UUID, in lowercase.
pub fn uuid() -> Result<String> {
    let mut bytes = [0_u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// `socket,pid` of a tmux server extended with its process start time and the
/// boot, or empty when either is unknown.
pub fn server_identity(server: &str) -> String {
    let Some(pid) = server
        .rsplit_once(',')
        .and_then(|(_, pid)| pid.parse::<u32>().ok())
    else {
        return String::new();
    };
    let start = process_start(pid);
    if start.is_empty() || boot_id().is_empty() {
        String::new()
    } else {
        format!("{server},{start},{}", boot_id())
    }
}

/// The session of process `pid`, named by the pid of the process that made it, also once that is gone.
pub fn session(pid: u32) -> Option<u32> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: getsid only reads the kernel's process table.
    u32::try_from(unsafe { libc::getsid(pid) }).ok()
}

/// Whether `ancestor` is `pid` or one of its parents.
pub fn descendant(mut pid: u32, ancestor: u32) -> bool {
    if ancestor == 0 {
        return false;
    }
    for _ in 0..64 {
        if pid == ancestor {
            return true;
        }
        let parent = info(pid).map(|(parent, _)| parent);
        let Some(parent) = parent.filter(|parent| *parent > 0 && *parent != pid) else {
            return false;
        };
        pid = parent;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn a_processs_start_is_known_to_a_clock_tick() {
        let now = || {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            now.unwrap().as_millis() as i64
        };
        let before = now();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let after = now();
        let started = started_ms(&process_start(child.id())).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        // Both the tick and the clocks read for the boot time are cut, not rounded.
        assert!(
            (before - 20..=after + 2).contains(&started),
            "{before} {started} {after}"
        );
    }

    #[test]
    fn a_pinned_process_stays_ended_however_often_it_is_asked() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pinned = Pinned::pin(child.id()).unwrap();
        assert!(!pinned.wait(std::time::Duration::ZERO).unwrap());
        child.kill().unwrap();
        child.wait().unwrap();
        for _ in 0..3 {
            assert!(pinned.wait(std::time::Duration::from_secs(5)).unwrap());
        }
        let refused = pinned.terminate().unwrap_err();
        assert_eq!(refused.raw_os_error(), Some(libc::ESRCH));
    }

    #[test]
    fn a_process_is_suspended_from_its_stop_signal_until_it_is_continued() {
        let mut child = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let signal = |signal| {
            // SAFETY: this test's own child, not reaped yet.
            assert_eq!(unsafe { libc::kill(pid as libc::pid_t, signal) }, 0);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while suspended(pid) != (signal == libc::SIGSTOP) {
                assert!(std::time::Instant::now() < deadline, "signal {signal}");
                std::thread::yield_now();
            }
        };
        assert!(!suspended(pid));
        signal(libc::SIGSTOP);
        signal(libc::SIGCONT);
        drop(child.stdin.take());
        child.wait().unwrap();
        assert!(!suspended(pid));
    }

    #[test]
    fn a_running_start_is_the_start_until_it_ends_unreaped() {
        // On macOS `ps` is root's by setuid, so it is read as another user's is.
        let mut other = std::process::Command::new("ps")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !zombie(other.id()) {
            assert!(std::time::Instant::now() < deadline, "ps never ended");
            std::thread::yield_now();
        }
        assert_eq!(running_start(other.id()).as_deref(), Some(""));
        assert!(table().contains_key(&other.id()));
        other.wait().unwrap();
        assert!(!zombie(other.id()));

        let mut child = std::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        assert!(!process_start(pid).is_empty());
        assert_eq!(running_start(pid), Some(process_start(pid)));
        assert!(!zombie(pid));
        drop(child.stdin.take());
        // Ended, not yet reaped: wait until its state says so.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !zombie(pid) {
            assert!(std::time::Instant::now() < deadline, "cat never ended");
            std::thread::yield_now();
        }
        assert_eq!(running_start(pid).as_deref(), Some(""));
        child.wait().unwrap();
    }

    /// What a copy of this test binary runs as the process whose program a
    /// test replaces or names.
    #[test]
    #[ignore = "run by the tests of a program's name"]
    fn sleeper_for_a_replaced_program() {
        if vendetta_instance::var_os("VENDETTA_TEST_SLEEPER").is_some() {
            // sleep-ok: a stand-in process that idles until the test kills it.
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    }

    /// A process whose program file a reinstall replaced names it with
    /// " (deleted)" after, as Linux does, on macOS too.
    #[test]
    fn a_replaced_program_reads_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("program");
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let mut child = vendetta_instance::command(&program)
            .args(["--ignored", "--exact", "--test-threads=1"])
            .arg("process::tests::sleeper_for_a_replaced_program")
            .env("VENDETTA_TEST_SLEEPER", "1")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let before = executable(child.id());
        let fresh = dir.path().join("fresh");
        std::fs::copy(&program, &fresh).unwrap();
        std::fs::rename(&fresh, &program).unwrap();
        let after = executable(child.id());
        let _ = child.kill();
        let _ = child.wait();
        let program = std::fs::canonicalize(&program).unwrap();
        let before = before.map(|path| std::fs::canonicalize(path).unwrap());
        assert_eq!(before.as_deref(), Some(program.as_path()));
        let mut deleted = program.into_os_string();
        deleted.push(" (deleted)");
        assert_eq!(after.map(PathBuf::into_os_string), Some(deleted));
    }

    /// A program with two hard links keeps the name it was started under,
    /// whichever of them is looked at.
    #[test]
    fn a_hard_linked_program_keeps_the_name_it_was_started_by() {
        let dir = tempfile::tempdir().unwrap();
        let folder = std::fs::canonicalize(dir.path()).unwrap();
        let [program, other] = ["program", "other"].map(|name| folder.join(name));
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        std::fs::hard_link(&program, &other).unwrap();
        for started in [program.as_path(), std::path::Path::new("./program")] {
            let mut child = vendetta_instance::command(started)
                .args(["--ignored", "--exact", "--test-threads=1"])
                .arg("process::tests::sleeper_for_a_replaced_program")
                .env("VENDETTA_TEST_SLEEPER", "1")
                .current_dir(&folder)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let named = [&other, &program, &other].map(|link| {
                std::fs::read(link).unwrap();
                executable(child.id())
            });
            let _ = child.kill();
            let _ = child.wait();
            assert_eq!(named, [(); 3].map(|()| Some(program.clone())));
        }
    }

    /// What `vendetta process-identity` prints: this boot, and each pid's start,
    /// empty for one gone.
    #[test]
    fn identity_names_the_boot_and_each_start() {
        let me = std::process::id();
        let mut child = vendetta_instance::command("true").spawn().unwrap();
        let gone = child.id();
        child.wait().unwrap();
        let identity = identity(&[me, gone]);
        assert_eq!(identity["boot"], boot_id());
        assert!(!boot_id().is_empty());
        assert_eq!(identity["starts"][me.to_string()], process_start(me));
        assert!(!process_start(me).is_empty());
        assert_eq!(identity["starts"][gone.to_string()], "");
        #[cfg(target_os = "linux")]
        {
            let stat = std::fs::read_to_string(format!("/proc/{me}/stat")).unwrap();
            let start = stat[stat.rfind(')').unwrap() + 1..]
                .split_whitespace()
                .nth(19)
                .unwrap();
            assert_eq!(identity["starts"][me.to_string()], start);
        }
    }

    /// A child on a pseudo-terminal this test holds the master of, as its
    /// controlling terminal; one with none.
    #[test]
    fn a_terminal_is_held_by_whoever_opened_its_master() {
        use std::os::unix::process::CommandExt;
        let (mut master, mut slave) = (0, 0);
        // SAFETY: openpty writes two descriptors this test then owns.
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        // SAFETY: the master is this test's; the child must not hold it too.
        unsafe { libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC) };
        let mut command = vendetta_instance::command("sleep");
        command.arg("30");
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() < 0 || libc::ioctl(slave, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().unwrap();
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while controlling_terminal(pid).is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(controlling_terminal(pid).is_some());
        let shown = controlling_terminal(pid).unwrap();
        assert_eq!(terminal_holders(pid, shown), vec![std::process::id()]);
        #[cfg(target_os = "linux")]
        assert_eq!(
            session_maker(pid),
            Some(SessionMaker::Process {
                pid: std::process::id(),
                user: Some(uid()),
                terminal: terminal(std::process::id()),
            })
        );
        let _ = child.kill();
        let _ = child.wait();
        let mut detached = vendetta_instance::command("sleep");
        detached.arg("30");
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            detached.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut detached = detached.spawn().unwrap();
        assert_eq!(controlling_terminal(detached.id()), None);
        // Found by the terminal alone where it is not the process's own.
        #[cfg(target_os = "linux")]
        assert_eq!(
            terminal_holders(detached.id(), shown),
            vec![std::process::id()]
        );
        #[cfg(not(target_os = "linux"))]
        assert!(terminal_holders(detached.id(), shown).is_empty());
        let _ = detached.kill();
        let _ = detached.wait();
        // SAFETY: both descriptors are this test's.
        unsafe {
            libc::close(master);
            libc::close(slave);
        }
    }

    #[test]
    fn this_process_is_seen_as_the_kernel_records_it() {
        let pid = std::process::id();
        assert!(!process_start(pid).is_empty());
        assert_eq!(process_start(pid), process_start(pid));
        assert!(!boot_id().is_empty());
        // This test process started moments ago.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let age = now - started_ms(&process_start(pid)).unwrap();
        assert!((-2_000..3_600_000).contains(&age), "{age}");
        assert_eq!(owner(pid), Some(uid()));
        assert!(alive(pid));
        // Pids no process can have, as tests use for gone processes.
        assert!(!alive(u32::MAX) && !alive(u32::MAX - 2) && process_start(u32::MAX).is_empty());
        let (parent, _) = info(pid).unwrap();
        assert_eq!(table().get(&pid).map(|(parent, _)| *parent), Some(parent));
        assert_eq!(cwd(pid), std::env::current_dir().ok());
        assert_eq!(
            executable(pid).and_then(|path| path.canonicalize().ok()),
            std::env::current_exe()
                .ok()
                .and_then(|path| path.canonicalize().ok())
        );
        let arguments = command_line(pid).unwrap();
        assert!(arguments.ends_with(b"\0"));
        let first = arguments.split(|byte| *byte == 0).next().unwrap();
        assert!(!first.is_empty());
        let environment = environment(pid).unwrap();
        assert!(
            environment
                .split(|byte| *byte == 0)
                .any(|entry| entry.starts_with(b"PATH="))
        );
    }

    #[test]
    fn a_child_is_named_and_its_files_and_end_are_seen() {
        let directory = tempfile::tempdir().unwrap();
        let held = directory.path().join("held");
        std::fs::write(&held, "").unwrap();
        let mut child = vendetta_instance::command("sh")
            .arg("-c")
            .arg("exec 3<\"$1\"; exec sleep 30")
            .arg("sh")
            .arg(&held)
            .current_dir(directory.path())
            .spawn()
            .unwrap();
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while info(pid).is_none_or(|(_, name)| name != "sleep") {
            assert!(std::time::Instant::now() < deadline, "{:?}", info(pid));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(info(pid).unwrap().0, std::process::id());
        let held = held.canonicalize().unwrap();
        assert!(
            open_files(pid)
                .iter()
                .any(|path| path.canonicalize().ok().as_ref() == Some(&held)),
            "{:?}",
            open_files(pid)
        );
        assert_eq!(
            cwd(pid).and_then(|path| path.canonicalize().ok()),
            directory.path().canonicalize().ok()
        );
        let arguments = command_line(pid).unwrap();
        assert!(
            arguments
                .split(|byte| *byte == 0)
                .any(|argument| argument == b"30")
        );
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(!alive(pid));
        assert!(process_start(pid).is_empty());
    }

    #[test]
    fn a_socket_peer_is_this_process() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("socket");
        let listener = UnixListener::bind(&path).unwrap();
        let _client = UnixStream::connect(&path).unwrap();
        let (server, _) = listener.accept().unwrap();
        assert_eq!(peer(&server).unwrap(), (std::process::id(), uid()));
    }

    #[test]
    fn uuids_are_random_version_four() {
        let (first, second) = (uuid().unwrap(), uuid().unwrap());
        assert_ne!(first, second);
        assert_eq!(first.len(), 36);
        assert_eq!(&first[14..15], "4");
        assert!("89ab".contains(&first[19..20]));
        assert!(
            first
                .chars()
                .all(|c| c == '-' || c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }
}
