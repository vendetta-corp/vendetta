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

    /// Ends it and all it started: told to first, killed after `grace`.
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

impl Drop for LastingChild {
    fn drop(&mut self) {
        if self.runs() {
            for process in self.stopped().values() {
                let _ = process.kill();
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// Those `held` that still run and every process that descends from them, each
/// stopped, so none starts another while the rest are looked for.
fn stopped(mut held: HashMap<u32, Pinned>) -> HashMap<u32, Pinned> {
    /// One that cannot be stopped, as another user's, may start more for ever, and one
    /// stuck in the kernel never stands still.
    const LONGEST: Duration = Duration::from_secs(5);
    let started = Instant::now();
    // Seen to stand still before the next is looked for: a table read sooner lacks what
    // it is just starting.
    let stop = |process: &Pinned| -> Result<()> {
        process.stop()?;
        while !process.stands_still() && started.elapsed() < LONGEST {
            std::thread::sleep(Duration::from_micros(100));
        }
        Ok(())
    };
    // The pid of one that is gone may be another's by now.
    held.retain(|_, process| {
        let stopped = stop(process).map_err(|error| error.raw_os_error());
        stopped != Err(Some(libc::ESRCH))
    });
    let hold = |held: &mut HashMap<u32, Pinned>, pid: u32, parent: u32| {
        let Ok(process) = Pinned::pin(pid) else {
            return false;
        };
        // Looked at once pinned: its pid may have become another's since.
        if info(pid).is_none_or(|(now, _)| now != parent) {
            return false;
        }
        let _ = stop(&process);
        held.insert(pid, process);
        true
    };
    loop {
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
                more |= hold(&mut held, pid, parent);
            }
            if !more {
                break;
            }
            any = true;
        }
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
        sync::mpsc,
    };

    const SOON: Duration = Duration::from_secs(10);

    /// A shell running `script`, once that has said `up`.
    fn sh(script: &str) -> (LastingChild, ChildStdin, ChildStdout) {
        let mut command = vendetta_instance::command("/bin/sh");
        command.args(["-c", script]);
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

    /// The process of the test below: told to end it does, and its fork takes long, with so
    /// many mappings to copy.
    #[test]
    #[ignore = "run by what_it_is_just_starting_ends_too"]
    fn a_slow_fork() {
        const MAPPINGS: usize = 40_000;
        extern "C" fn leave(_: libc::c_int) {
            // SAFETY: async-signal-safe.
            unsafe { libc::_exit(0) }
        }
        if vendetta_instance::var_os("VENDETTA_TEST_SLOW_FORK").is_none() {
            return;
        }
        // SAFETY: nothing else uses these pages, and past the fork only calls that are
        // async-signal-safe are made.
        unsafe {
            let handler = leave as extern "C" fn(libc::c_int);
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
            for each in (0..MAPPINGS).step_by(2) {
                assert_eq!(
                    libc::mprotect(all.byte_add(each * page), page, libc::PROT_READ),
                    0
                );
            }
            assert_eq!(libc::write(2, c"up\n".as_ptr().cast(), 3), 3);
            libc::fork();
            // One that a failing test leaves goes too.
            libc::alarm(60);
            loop {
                libc::pause();
            }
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
