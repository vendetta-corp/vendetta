//! A program run within bounds: ended with everything it started when it is
//! dropped, fails, runs past its time, or this process ends, and its output
//! read without blocking. Killing a program alone leaves its children: a `git
//! fetch` its `git-upload-pack` or `ssh`, a wrapper the program it wraps.
use anyhow::{Result, anyhow, bail, ensure};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use std::{
    collections::BTreeSet,
    io::{ErrorKind, Read, Write},
    ops::{ControlFlow, Deref, DerefMut},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

/// A child of use only to this process, as a read is, in a process group of
/// its own. That is killed, and the child reaped, when this is dropped before
/// the child ended, when the child fails, and when this process ends, however
/// it does. What a child that succeeded left running stays: a daemon it
/// started on purpose. So does what left the group for one of its own.
pub struct OwnedChild {
    child: Child,
    ended: Option<ExitStatus>,
    /// Told to end: its group goes however it exits.
    ending: bool,
}

/// Its pipes and pid. It is waited for only through [`OwnedChild`], which ends
/// its group before its pid can be another's.
impl Deref for OwnedChild {
    type Target = Child;

    fn deref(&self) -> &Child {
        &self.child
    }
}

impl DerefMut for OwnedChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

impl OwnedChild {
    pub fn spawn(command: &mut Command) -> std::io::Result<Self> {
        let child = command.process_group(0).spawn()?;
        watch('+', child.id());
        Ok(Self {
            child,
            ended: None,
            ending: false,
        })
    }

    fn group(&self) -> Option<Pid> {
        Pid::from_raw(self.child.id() as i32)
    }

    fn signal(&self, signal: Signal) {
        if self.ended.is_none()
            && let Some(group) = self.group()
        {
            let _ = kill_process_group(group, signal);
        }
    }

    /// Its exit, once it has ended.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        self.reap(WaitIdOptions::NOHANG)
    }

    /// Its exit, however long it takes.
    pub fn wait(&mut self) -> std::io::Result<ExitStatus> {
        loop {
            match self.reap(WaitIdOptions::empty()) {
                Ok(Some(status)) => return Ok(status),
                Err(error) if error.kind() != ErrorKind::Interrupted => return Err(error),
                _ => {}
            }
        }
    }

    fn reap(&mut self, how: WaitIdOptions) -> std::io::Result<Option<ExitStatus>> {
        if self.ended.is_none() {
            let Some(pid) = self.group() else {
                return Ok(None);
            };
            let Some(success) = look(pid, how)? else {
                return Ok(None);
            };
            if self.ending || !success {
                self.signal(Signal::KILL);
            }
            watch('-', self.child.id());
            self.ended = Some(self.child.wait()?);
        }
        Ok(self.ended)
    }

    /// Its exit, or `None` when it still runs at `deadline`: dropped then, it
    /// is ended.
    pub fn wait_until(&mut self, deadline: Instant) -> std::io::Result<Option<ExitStatus>> {
        until(deadline, || self.try_wait())
    }

    /// Ends it and all it started, that too if it ended itself unseen: told to
    /// first, killed after `grace`.
    pub fn end(mut self, grace: Duration) {
        self.ending = true;
        self.signal(Signal::TERM);
        let _ = self.wait_until(Instant::now() + grace);
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if matches!(self.try_wait(), Ok(None)) {
            self.ending = true;
            self.signal(Signal::KILL);
            // Alone too: one that moved to another group must not hold up the wait.
            let _ = self.child.kill();
            let _ = self.wait();
        }
    }
}

/// Whether the child `pid` succeeded, once it ended. It is left unreaped, so its
/// pid, and with it its group's, is still its own.
fn look(pid: Pid, how: WaitIdOptions) -> std::io::Result<Option<bool>> {
    let how = how | WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    let ended = waitid(WaitId::Pid(pid), how)?;
    Ok(ended.map(|status| status.exit_status() == Some(0)))
}

/// Whether `child`, not waited for yet, succeeded, once it ended: its group can
/// still be signalled then.
pub fn exited(child: &Child) -> std::io::Result<Option<bool>> {
    match Pid::from_raw(child.id() as i32) {
        Some(pid) => look(pid, WaitIdOptions::NOHANG),
        None => Ok(None),
    }
}

/// What `exit` gives, or `None` when it still gives nothing at `deadline`. Asked
/// after a millisecond, and ever less often.
pub fn until(
    deadline: Instant,
    mut exit: impl FnMut() -> std::io::Result<Option<ExitStatus>>,
) -> std::io::Result<Option<ExitStatus>> {
    let started = Instant::now();
    loop {
        if let Some(status) = exit()? {
            return Ok(Some(status));
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        let look = (now - started) / 8;
        let look = look.clamp(Duration::from_millis(1), Duration::from_millis(200));
        thread::sleep(look.min(deadline - now));
    }
}

/// Reads `+ GROUP` and `- GROUP` lines until its input closes, then kills the
/// groups still named. In the background of a shell that ends at once: nobody's
/// child then, it leaves no zombie, not even in a process that replaced itself.
const WATCH: &str = r#"exec 3<&0
{ groups=' '
while read -r sign group; do
  case $sign in
    +) groups="$groups$group " ;;
    -) case $groups in
      *" $group "*) groups="${groups%%" $group "*} ${groups#*" $group "}" ;;
    esac ;;
  esac
done
for group in $groups; do kill -9 "-$group"; done; } <&3 3<&- &"#;

/// The groups running, and the input of the watcher that is told of them.
struct Watched {
    groups: BTreeSet<u32>,
    watcher: Option<ChildStdin>,
    /// The watcher's own group.
    #[cfg(test)]
    own: u32,
}

static WATCHED: Mutex<Watched> = Mutex::new(Watched {
    groups: BTreeSet::new(),
    watcher: None,
    #[cfg(test)]
    own: 0,
});

/// Tells this process's watcher that `group` runs (`+`) or ended (`-`). The
/// watcher, a shell started with the first group and in none of them, ends
/// those that run once this process is gone: only then does its input close,
/// a SIGKILL included, which no code here would live to see. (A parent death
/// signal reaches the program alone, not what it started, and Linux sends it
/// when the thread that started the program ends.) Were the watcher gone, a new
/// one is told of every group.
fn watch(sign: char, group: u32) {
    let mut watched = WATCHED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if sign == '+' {
        watched.groups.insert(group);
    } else {
        watched.groups.remove(&group);
    }
    let tell = |watcher: &mut ChildStdin, lines: String| watcher.write_all(lines.as_bytes());
    let told = watched
        .watcher
        .as_mut()
        .is_some_and(|watcher| tell(watcher, format!("{sign} {group}\n")).is_ok());
    if told || watched.groups.is_empty() {
        return;
    }
    watched.watcher = None;
    let Ok(mut shell) = vendetta_instance::command("/bin/sh")
        .args(["-c", WATCH, "vendetta-watch"])
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
    else {
        return;
    };
    #[cfg(test)]
    {
        watched.own = shell.id();
    }
    let watcher = shell.stdin.take();
    let _ = shell.wait();
    let lines = watched.groups.iter().map(|group| format!("+ {group}\n"));
    let lines = lines.collect();
    watched.watcher = watcher.and_then(|mut watcher| {
        tell(&mut watcher, lines).ok()?;
        Some(watcher)
    });
}

/// Makes `pipe` nonblocking, else fails with `error`.
pub fn nonblocking(pipe: &impl AsRawFd, error: &'static str) -> Result<()> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
        error
    );
    Ok(())
}

/// Waits until `pipe` has output or ended, or `most` has passed.
fn readable(pipe: &impl AsRawFd, most: Duration) {
    let mut waited = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // Rounded up: a wait under a millisecond must not spin.
    let most = most.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32;
    // SAFETY: one valid pollfd.
    unsafe { libc::poll(&raw mut waited, 1, most) };
}

/// What a [`pump`] says when reading fails, when waiting fails, and when the
/// program exits unsuccessfully.
pub struct Failures {
    pub read: &'static str,
    pub wait: &'static str,
    pub exit: &'static str,
}

/// How a [`pump`] reads: its chunk size, and the longest it waits for output
/// before it asks again whether it may go on.
pub struct Pace {
    pub chunk: usize,
    pub idle: Duration,
}

/// Reads `stdout`, nonblocking, until the program exits successfully and the
/// pipe ends; with no `stdout`, until it exits. `running` is checked before
/// each read; `take` gets each chunk and may stop early with a value. No wait
/// passes `deadline`.
pub fn pump<T>(
    child: &mut OwnedChild,
    mut stdout: Option<&mut ChildStdout>,
    pace: Pace,
    deadline: Instant,
    failures: Failures,
    mut running: impl FnMut() -> Result<()>,
    mut take: impl FnMut(&[u8]) -> Result<ControlFlow<T>>,
) -> Result<Option<T>> {
    let mut buffer = vec![0u8; pace.chunk];
    let mut eof = stdout.is_none();
    let mut status = None;
    loop {
        running()?;
        let mut progressed = false;
        if let Some(pipe) = stdout.as_mut().filter(|_| !eof) {
            match pipe.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(count) => {
                    if let ControlFlow::Break(value) = take(&buffer[..count])? {
                        return Ok(Some(value));
                    }
                    progressed = true;
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => bail!(failures.read),
            }
        }
        if status.is_none() {
            status = child.try_wait().map_err(|_| anyhow!(failures.wait))?;
        }
        if let Some(status) = status {
            ensure!(status.success(), failures.exit);
            if eof {
                return Ok(None);
            }
        }
        if !progressed {
            let idle = pace
                .idle
                .min(deadline.saturating_duration_since(Instant::now()));
            match stdout.as_ref().filter(|_| !eof) {
                Some(pipe) => readable(*pipe, idle),
                None => thread::sleep(idle),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell whose script starts `cat` on its own input, which so runs until the
    /// test closes that, or it is killed: its output says which, as both hold it.
    fn sh(script: &str) -> OwnedChild {
        let mut command = vendetta_instance::command("/bin/sh");
        command.args(["-c", script]);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        OwnedChild::spawn(&mut command).unwrap()
    }

    const STARTS: &str = "exec 3<&0; cat <&3 & echo up; ";

    /// Once the script has started its child.
    fn up(stdout: &mut ChildStdout) {
        let mut line = [0; 3];
        stdout.read_exact(&mut line).unwrap();
        assert_eq!(&line, b"up\n");
    }

    /// Whether every process of the script is gone within `most`.
    fn gone(stdout: &mut ChildStdout, most: Duration) -> bool {
        readable(stdout, most);
        nonblocking(stdout, "no pipe").unwrap();
        matches!(stdout.read(&mut [0; 1]), Ok(0))
    }

    const SOON: Duration = Duration::from_secs(10);

    #[test]
    fn what_it_started_ends_with_it() {
        let mut child = sh(&format!("{STARTS} wait"));
        let (_stdin, mut stdout) = (child.stdin.take(), child.stdout.take().unwrap());
        up(&mut stdout);
        drop(child);
        assert!(gone(&mut stdout, SOON), "left by a drop");

        let mut child = sh(&format!("{STARTS} wait"));
        let (_stdin, mut stdout) = (child.stdin.take(), child.stdout.take().unwrap());
        up(&mut stdout);
        assert!(child.wait_until(Instant::now()).unwrap().is_none());
        child.end(SOON);
        assert!(gone(&mut stdout, SOON), "left past its time");

        let mut child = sh(&format!("{STARTS} exit 3"));
        let (_stdin, mut stdout) = (child.stdin.take(), child.stdout.take().unwrap());
        assert_eq!(child.wait().unwrap().code(), Some(3));
        up(&mut stdout);
        assert!(gone(&mut stdout, SOON), "left by a failure");
        assert_eq!(child.try_wait().unwrap().unwrap().code(), Some(3));
    }

    #[test]
    fn one_that_ignores_being_told_is_killed() {
        let mut child = sh("trap '' TERM; echo up; cat; cat");
        let (_stdin, mut stdout) = (child.stdin.take(), child.stdout.take().unwrap());
        up(&mut stdout);
        child.end(Duration::from_millis(20));
        assert!(gone(&mut stdout, SOON));
    }

    #[test]
    fn one_that_exits_well_when_told_leaves_nothing() {
        let mut child =
            sh("trap 'exit 0' TERM; exec 3<&0; (trap '' TERM; cat <&3) & echo up; wait");
        let (_stdin, mut stdout) = (child.stdin.take(), child.stdout.take().unwrap());
        up(&mut stdout);
        child.end(SOON);
        assert!(gone(&mut stdout, SOON));
    }

    /// Its group's signal misses it, and its input stays open: only the test's end
    /// would end it.
    #[test]
    fn one_that_left_its_group_holds_up_nothing() {
        let mut command = vendetta_instance::command("cat");
        command.stdin(Stdio::piped()).stdout(Stdio::null());
        // SAFETY: both calls are async-signal-safe.
        unsafe {
            command.pre_exec(|| match libc::setpgid(0, libc::getpgid(libc::getppid())) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            });
        }
        let mut child = OwnedChild::spawn(&mut command).unwrap();
        let _stdin = child.stdin.take();
        let (sender, dropped) = std::sync::mpsc::channel();
        thread::spawn(move || {
            drop(child);
            let _ = sender.send(());
        });
        assert!(dropped.recv_timeout(SOON).is_ok(), "the drop waits for it");
    }

    #[test]
    fn what_a_success_left_stays() {
        let mut child = sh(STARTS);
        let (stdin, mut stdout) = (child.stdin.take(), child.stdout.take().unwrap());
        up(&mut stdout);
        assert!(child.wait().unwrap().success());
        drop(child);
        assert!(!gone(&mut stdout, Duration::from_millis(50)));
        drop(stdin);
        assert!(gone(&mut stdout, SOON));
    }

    /// The process that is killed: a copy of this test binary, which runs only this.
    #[test]
    #[ignore = "run by what_it_started_ends_with_this_process"]
    fn an_owner_to_kill() {
        let Some(watcher) = vendetta_instance::var_os("VENDETTA_TEST_CHILD_OWNER") else {
            return;
        };
        let own = |script: &str| {
            let mut command = vendetta_instance::command("/bin/sh");
            command.args(["-c", script]);
            OwnedChild::spawn(&mut command).unwrap()
        };
        // One that ended first, which the watcher forgets.
        assert!(own("exit 0").wait().unwrap().success());
        // By a thread that ends while it runs.
        let mut child = thread::spawn(move || own("exec 3<&0; cat <&3 & wait"))
            .join()
            .unwrap();
        if watcher == "killed" {
            let watched = WATCHED.lock().unwrap();
            let own = Pid::from_raw(watched.own as i32).unwrap();
            kill_process_group(own, Signal::KILL).unwrap();
            // An empty line names no group. A write fails once nobody reads any more, as
            // it does for the next group's.
            let mut input = watched.watcher.as_ref().unwrap();
            let until = Instant::now() + SOON;
            while input.write_all(b"\n").is_ok() {
                assert!(Instant::now() < until, "a killed watcher still reads");
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(own("exit 0").wait().unwrap().success());
        eprintln!("up");
        let _ = child.wait();
    }

    #[test]
    fn what_it_started_ends_with_this_process() {
        for watcher in ["alive", "killed"] {
            // Held here: closed, it would end what the owner started without its watcher.
            let (input, _held) = std::io::pipe().unwrap();
            let mut owner = vendetta_instance::command(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "--nocapture"])
                .arg("tests::an_owner_to_kill")
                .env("VENDETTA_TEST_CHILD_OWNER", watcher)
                .stdin(input)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stderr = owner.stderr.take().unwrap();
            let mut line = [0; 3];
            stderr.read_exact(&mut line).unwrap();
            assert_eq!(&line, b"up\n");
            nonblocking(&stderr, "no pipe").unwrap();
            readable(&stderr, Duration::from_millis(50));
            assert_eq!(
                stderr.read(&mut line).unwrap_err().kind(),
                ErrorKind::WouldBlock
            );
            owner.kill().unwrap();
            owner.wait().unwrap();
            readable(&stderr, SOON);
            let left = stderr.read(&mut line).ok();
            assert_eq!(left, Some(0), "left by its owner, its watcher {watcher}");
        }
    }

    /// As a process that replaces itself never waits for the one it had.
    #[test]
    fn the_watcher_is_nobodys_child() {
        let mut child = sh("read -r line");
        // SAFETY: a zeroed siginfo_t is a valid one, which waitid only writes to.
        let children = || unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let how = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
            libc::waitid(libc::P_ALL, 0, &raw mut info, how)
        };
        assert_eq!(children(), 0);
        child.stdin.take();
        child.wait().unwrap();
        assert_eq!(children(), -1, "a child besides the one waited for");
    }

    #[test]
    fn output_is_read_as_it_arrives() {
        // More than any pipe holds, with one idle wait longer than the test may take.
        let mut command = Command::new("head");
        command
            .args(["-c", "33554432", "/dev/zero"])
            .stdout(Stdio::piped());
        let mut child = OwnedChild::spawn(&mut command).unwrap();
        let mut stdout = child.stdout.take().unwrap();
        nonblocking(&stdout, "nonblocking").unwrap();
        let started = Instant::now();
        let mut read = 0;
        pump(
            &mut child,
            Some(&mut stdout),
            Pace {
                chunk: 32 * 1024,
                idle: Duration::from_secs(60),
            },
            started + Duration::from_secs(60),
            Failures {
                read: "read",
                wait: "wait",
                exit: "exit",
            },
            || Ok(()),
            |chunk| {
                read += chunk.len();
                Ok(if read < 32 * 1024 * 1024 {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                })
            },
        )
        .unwrap();
        assert_eq!(read, 32 * 1024 * 1024);
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}
