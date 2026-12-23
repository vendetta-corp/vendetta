//! A program whose work counts without the process that started it: a sandbox
//! made, files copied, a login refreshed.
use crate::process::{Pinned, info, table};
use std::{
    collections::HashMap,
    io::Result,
    ops::{Deref, DerefMut},
    process::{Child, Command, ExitStatus},
    time::{Duration, Instant},
};

/// The most that a search for descendants takes, and the wait for a killed child.
const LONGEST: Duration = Duration::from_secs(5);

/// A child that goes on when this process ends, as that may at any time: cut
/// then, it would leave its work half done. Dropped while it runs, as past
/// its time limit, it ends with every process that descends from it. One that
/// does not any more stays, in whatever group: a daemon it started, such as
/// git's credential cache or a shared ssh connection, serves others too.
pub struct LastingChild(Child);

impl Deref for LastingChild {
    type Target = Child;

    fn deref(&self) -> &Child {
        &self.0
    }
}

impl DerefMut for LastingChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}

impl LastingChild {
    pub fn spawn(command: &mut Command) -> Result<Self> {
        command.spawn().map(Self)
    }

    /// Its exit, or `None` when it still runs at `deadline`.
    pub fn wait_until(&mut self, deadline: Instant) -> Result<Option<ExitStatus>> {
        vendetta_child::until(deadline, || self.0.try_wait())
    }

    fn runs(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }

    /// Ends it and all it started: told to first, killed after `grace`. Takes `grace` and
    /// four times [`LONGEST`], 20 s, at most: a caller's heartbeat allows for it.
    pub fn end(mut self, grace: Duration) {
        if !self.runs() {
            return;
        }
        // Held from before it is told: what it leaves as it ends is no descendant.
        let started = self.stopped();
        for process in started.values() {
            let _ = process.terminate();
            let _ = process.resume();
        }
        let _ = self.wait_until(Instant::now() + grace);
        // Looked for again: those that go on may have started others since.
        for process in stopped(started).values() {
            let _ = process.kill();
        }
    }

    fn stopped(&self) -> HashMap<u32, Pinned> {
        let root = self.0.id();
        stopped(Pinned::pin(root).map(|it| (root, it)).into_iter().collect())
    }
}

/// Takes twice [`LONGEST`], 10 s, at most.
impl Drop for LastingChild {
    fn drop(&mut self) {
        if self.runs() {
            for process in self.stopped().values() {
                let _ = process.kill();
            }
            let _ = self.0.kill();
            // One stuck in the kernel ends only when that lets it.
            let _ = self.wait_until(Instant::now() + LONGEST);
        }
    }
}

/// Those `held` that still run and every process that descends from them, each
/// stopped, so none starts another while the rest are looked for.
fn stopped(mut held: HashMap<u32, Pinned>) -> HashMap<u32, Pinned> {
    /// How long all are waited for to stand still, in one search: one stuck in the kernel
    /// never does.
    const STILL: Duration = Duration::from_secs(1);
    let started = Instant::now();
    let mut patience = STILL;
    // Told to stop, and not seen to stand still yet.
    let mut moving = Vec::new();
    // The pid of one that is gone may be another's by now.
    held.retain(|pid, process| match process.stop() {
        Ok(()) => {
            moving.push(*pid);
            true
        }
        Err(error) => error.raw_os_error() != Some(libc::ESRCH),
    });
    let hold = |held: &mut HashMap<u32, Pinned>, moving: &mut Vec<u32>, pid: u32, parent: u32| {
        let Ok(process) = Pinned::pin(pid) else {
            return false;
        };
        // Looked at once pinned: its pid may have become another's since.
        if info(pid).is_none_or(|(now, _)| now != parent) {
            return false;
        }
        if process.stop().is_ok() {
            moving.push(pid);
        }
        held.insert(pid, process);
        true
    };
    loop {
        // A table read before they stand still lacks what one is just starting.
        let since = Instant::now();
        loop {
            moving.retain(|pid| !held[pid].stands_still());
            if moving.is_empty() || since.elapsed() >= patience {
                break;
            }
            std::thread::sleep(Duration::from_micros(100));
        }
        patience = patience.saturating_sub(since.elapsed());
        let table = table();
        let mut any = false;
        loop {
            let new: Vec<_> = table
                .iter()
                .map(|(pid, (parent, _))| (*pid, *parent))
                .filter(|(pid, parent)| !held.contains_key(pid) && held.contains_key(parent))
                .collect();
            let mut more = false;
            for (pid, parent) in new {
                more |= hold(&mut held, &mut moving, pid, parent);
            }
            if !more {
                break;
            }
            any = true;
        }
        // One that cannot be stopped, as another user's, may start more for ever.
        if !any || started.elapsed() > LONGEST {
            return held;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        process::{ChildStdin, ChildStdout, Stdio},
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
    };

    const SOON: Duration = Duration::from_secs(10);

    /// A shell running `script`, once that has said `up`.
    fn sh(script: &str) -> (LastingChild, ChildStdin, ChildStdout) {
        let mut command = vendetta_instance::command("/bin/sh");
        command.args(["-c", script]);
        up(command)
    }

    /// `command`, once it has said `up`.
    fn up(mut command: Command) -> (LastingChild, ChildStdin, ChildStdout) {
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = LastingChild::spawn(&mut command).unwrap();
        let (stdin, mut stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let mut up = [0; 3];
        stdout.read_exact(&mut up).unwrap();
        assert_eq!(&up, b"up\n");
        (child, stdin, stdout)
    }

    /// The rest of the output, once nothing holds it open any more.
    fn rest(mut output: impl Read + Send + 'static) -> String {
        let (sender, read) = mpsc::channel();
        std::thread::spawn(move || {
            let mut said = String::new();
            let _ = output.read_to_string(&mut said);
            let _ = sender.send(said);
        });
        read.recv_timeout(SOON).expect("something was left running")
    }

    #[test]
    fn all_that_descends_from_it_ends_with_it() {
        // Its input stays open, so only the end of a process closes the output.
        let nested = "exec 3<&0; (cat <&3 & wait) & echo up; wait";
        let (child, _stdin, stdout) = sh(nested);
        drop(child);
        assert_eq!(rest(stdout), "");

        let (child, _stdin, stdout) = sh(nested);
        child.end(SOON);
        assert_eq!(rest(stdout), "");
    }

    #[test]
    fn one_that_keeps_starting_others_leaves_none() {
        let (child, _stdin, stdout) =
            sh("exec 3<&0; i=0; while :; do cat <&3 & i=$((i+1)); [ $i = 5 ] && echo up; done");
        drop(child);
        assert_eq!(rest(stdout), "");
    }

    #[test]
    fn what_ignores_being_told_is_killed() {
        let (child, _stdin, stdout) =
            sh("trap '' TERM; exec 3<&0; (cat <&3; cat <&3) & echo up; wait; wait");
        child.end(Duration::from_millis(20));
        assert_eq!(rest(stdout), "");
    }

    #[test]
    fn what_is_started_after_it_was_told_is_killed() {
        // Told to end, this starts another and goes on.
        let goes_on = "trap 'cat <&3 &' TERM; cat <&3 & echo up; while :; do wait; done";
        for script in [
            format!("exec 3<&0; {goes_on}"),
            // And here what started that one ends.
            format!("exec 3<&0; trap 'sleep 0.2; exit' TERM; ({goes_on}) & wait"),
        ] {
            let (child, _stdin, stdout) = sh(&script);
            child.end(Duration::from_millis(400));
            assert_eq!(rest(stdout), "", "{script}");
        }
    }

    /// The process of the test below: its fork takes long, with so many mappings to copy, and
    /// told to end meanwhile it does once that is done. What it started goes on.
    #[test]
    #[ignore = "run by what_it_is_just_starting_ends_too"]
    fn a_slow_fork() {
        const MAPPINGS: usize = 20_000;
        static TOLD: AtomicBool = AtomicBool::new(false);
        extern "C" fn told(_: libc::c_int) {
            TOLD.store(true, Ordering::Relaxed);
        }
        if vendetta_instance::var_os("VENDETTA_TEST_SLOW_FORK").is_none() {
            return;
        }
        // SAFETY: nothing else uses these pages, and past the fork only calls that are
        // async-signal-safe are made.
        unsafe {
            let handler = told as extern "C" fn(libc::c_int);
            libc::signal(libc::SIGTERM, handler as libc::sighandler_t);
            let page = libc::sysconf(libc::_SC_PAGESIZE) as usize;
            let all = libc::mmap(
                std::ptr::null_mut(),
                MAPPINGS * page,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            assert_ne!(all, libc::MAP_FAILED);
            // Each splits off two, until the system allows no more.
            let _ = (0..MAPPINGS)
                .step_by(2)
                .all(|each| libc::mprotect(all.byte_add(each * page), page, libc::PROT_READ) == 0);
            assert_eq!(libc::write(2, c"up\n".as_ptr().cast(), 3), 3);
            let started = libc::fork() == 0;
            // One that a failing test leaves goes too.
            libc::alarm(60);
            while started || !TOLD.load(Ordering::Relaxed) {
                libc::usleep(1000);
            }
            libc::_exit(0);
        }
    }

    #[test]
    fn what_it_is_just_starting_ends_too() {
        for tell in [false, true] {
            let mut command = vendetta_instance::command(std::env::current_exe().unwrap());
            command.args(["--ignored", "--exact", "lasting::tests::a_slow_fork"]);
            command.env("VENDETTA_TEST_SLOW_FORK", "1");
            command.stdout(Stdio::null()).stderr(Stdio::piped());
            let mut child = LastingChild::spawn(&mut command).unwrap();
            let mut stderr = child.stderr.take().unwrap();
            let mut up = [0; 3];
            stderr.read_exact(&mut up).unwrap();
            assert_eq!(&up, b"up\n");
            if tell {
                child.end(SOON);
            } else {
                drop(child);
            }
            assert_eq!(rest(stderr), "", "told: {tell}");
        }
    }

    /// The process of the test below: waits in the kernel for a child that opens a FIFO
    /// before it runs its program.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run by one_stuck_in_the_kernel_lets_no_other_get_away"]
    fn a_stuck_spawn() {
        use std::os::unix::ffi::OsStringExt;
        let Some(fifo) = vendetta_instance::var_os("VENDETTA_TEST_STUCK_ON") else {
            return;
        };
        let fifo = std::ffi::CString::new(fifo.into_vec()).unwrap();
        let program = c"/bin/true".as_ptr();
        let argv = [program.cast_mut(), std::ptr::null_mut()];
        let mut pid = 0;
        // SAFETY: each pointer is to a value of this function's, or null where that may be.
        unsafe {
            let mut actions = std::mem::zeroed();
            libc::posix_spawn_file_actions_init(&mut actions);
            libc::posix_spawn_file_actions_addopen(
                &mut actions,
                0,
                fifo.as_ptr(),
                libc::O_RDONLY,
                0,
            );
            let (argv, env) = (argv.as_ptr(), argv[1..].as_ptr());
            libc::posix_spawn(&mut pid, program, &actions, std::ptr::null(), argv, env);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn one_stuck_in_the_kernel_lets_no_other_get_away() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        for tell in [false, true] {
            let stuck = "\"$0\" --ignored --exact lasting::tests::a_stuck_spawn >/dev/null &";
            let mut command = vendetta_instance::command("/bin/sh");
            command.arg("-c").arg(format!(
                "[ -p \"$VENDETTA_TEST_STUCK_ON\" ] || mkfifo \"$VENDETTA_TEST_STUCK_ON\"
                 {stuck} {stuck} {stuck}
                 echo up; read -r go; exec 3<&0
                 (while :; do cat <&3 & sleep 0.01; done) &
                 echo on; wait"
            ));
            command.arg(std::env::current_exe().unwrap());
            command.env("VENDETTA_TEST_STUCK_ON", &fifo);
            let (child, mut stdin, mut stdout) = up(command);
            // Each of the three has its child, and so waits for it.
            let end = Instant::now() + SOON;
            loop {
                let table = table();
                let parent = |pid: &u32| table.get(pid).map(|(parent, _)| *parent);
                let waiting = table.keys().filter_map(|pid| parent(&parent(pid)?));
                if waiting.filter(|root| *root == child.id()).count() == 3 {
                    break;
                }
                assert!(Instant::now() < end, "they never got stuck");
                std::thread::yield_now();
            }
            stdin.write_all(b"go\n").unwrap();
            let mut on = [0; 3];
            stdout.read_exact(&mut on).unwrap();
            assert_eq!(&on, b"on\n");
            if tell {
                child.end(SOON);
            } else {
                drop(child);
            }
            assert_eq!(rest(stdout), "", "told: {tell}");
        }
    }

    /// In its group still, as git's credential cache is, but nobody's child.
    #[test]
    fn a_daemon_it_started_stays() {
        let daemon = "exec 3<&0; (sh -c 'read -r line <&3; echo \"$line\"' &); ";
        for tell in [false, true] {
            // Its middle shell is gone, and so the daemon another's, once `up` is said.
            let (child, mut stdin, stdout) = sh(&format!("{daemon} echo up; cat >&2"));
            if tell {
                child.end(SOON);
            } else {
                drop(child);
            }
            stdin.write_all(b"served\n").unwrap();
            drop(stdin);
            assert_eq!(rest(stdout), "served\n", "told: {tell}");
        }
    }
}
