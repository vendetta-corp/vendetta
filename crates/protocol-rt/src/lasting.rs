//! A program whose work counts without the process that started it: a sandbox
//! made, files copied, a login refreshed.
use crate::process::{Pinned, halted, info, table};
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

/// Ends `held` and every process that descends from them: told to first, killed after `grace`.
pub fn end(held: HashMap<u32, Pinned>, grace: Duration) {
    let started = stopped(held);
    for process in started.values() {
        let _ = process.terminate();
        let _ = process.resume();
    }
    let until = Instant::now() + grace;
    for process in started.values() {
        let _ = process.wait(until.saturating_duration_since(Instant::now()));
    }
    // Looked for again: those that go on may have started others since.
    for process in stopped(started).values() {
        let _ = process.kill();
    }
}

/// Those `held` that still run and every process that descends from them, each
/// stopped, so none starts another while the rest are looked for.
fn stopped(mut held: HashMap<u32, Pinned>) -> HashMap<u32, Pinned> {
    /// One that cannot be stopped, as another user's, may start more for ever, and one
    /// that waits for a disk may not stop.
    const LONGEST: Duration = Duration::from_secs(5);
    /// Past that, for the levels below, none of which is waited for any more.
    const REST: Duration = Duration::from_secs(1);
    let longest = vendetta_protocol::deadline("LASTING_STOP", LONGEST);
    let started = Instant::now();
    // The pid of one that is gone may be another's by now.
    held.retain(|_, process| {
        let stopped = process.stop().map_err(|error| error.raw_os_error());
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
        let _ = process.stop();
        held.insert(pid, process);
        true
    };
    loop {
        // One told to stop first ends the fork it is in: a table read before that lacks the child.
        while started.elapsed() <= longest
            && held
                .iter()
                .any(|(pid, process)| process.stop().is_ok() && !halted(*pid))
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        // One level at a time: a process that waits for its child's exec, as after a vfork,
        // stops only once that child, not stopped before it, went that far.
        let new: Vec<_> = table()
            .into_iter()
            .map(|(pid, (parent, _))| (pid, parent))
            .filter(|(pid, parent)| !held.contains_key(pid) && held.contains_key(parent))
            .collect();
        let mut any = false;
        for (pid, parent) in new {
            any |= hold(&mut held, pid, parent);
        }
        if !any || started.elapsed() > longest + REST {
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
    fn rest(mut stdout: ChildStdout) -> String {
        let (sender, read) = mpsc::channel();
        std::thread::spawn(move || {
            let mut said = String::new();
            let _ = stdout.read_to_string(&mut said);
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

    const FORKS: &str = "VENDETTA_TEST_LASTING_FORKS";

    /// The child of the next test: with much memory, so that its fork takes long.
    #[test]
    fn forks() {
        if std::env::var_os(FORKS).is_none() {
            return;
        }
        const SIZE: usize = 128 << 20;
        // SAFETY: a mapping of its own, written within its size; the fork makes async-signal-safe
        // calls alone.
        unsafe {
            let (access, how) = (
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
            );
            let memory = libc::mmap(std::ptr::null_mut(), SIZE, access, how, -1, 0);
            assert_ne!(memory, libc::MAP_FAILED);
            #[cfg(target_os = "linux")]
            libc::madvise(memory, SIZE, libc::MADV_NOHUGEPAGE);
            for at in (0..SIZE).step_by(4096) {
                memory.cast::<u8>().add(at).write_volatile(1);
            }
            println!("up");
            libc::fork();
            loop {
                libc::pause();
            }
        }
    }

    /// This program running its test `name` alone, once that has said `up`.
    fn this(name: &str) -> (LastingChild, ChildStdin, ChildStdout) {
        let (_, tests) = module_path!().split_once("::").unwrap();
        let mut command = vendetta_instance::command(std::env::current_exe().unwrap());
        command
            .args([&format!("{tests}::{name}"), "--exact", "--nocapture"])
            .env(FORKS, "1");
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = LastingChild::spawn(&mut command).unwrap();
        let (stdin, mut stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let mut said = Vec::new();
        while !said.ends_with(b"up\n") {
            let mut byte = [0];
            stdout.read_exact(&mut byte).unwrap();
            said.extend(byte);
        }
        (child, stdin, stdout)
    }

    /// Told to stop in the middle of a fork, it starts the other one still.
    #[test]
    fn one_it_is_just_starting_ends_with_it() {
        for _ in 0..5 {
            let (child, _stdin, stdout) = this("forks");
            drop(child);
            assert_eq!(rest(stdout), "");
        }
    }

    /// The child of the next test: its own child waits, as after a vfork, for one that runs
    /// another program once a line comes.
    #[cfg(target_os = "linux")]
    #[test]
    fn vforks() {
        if std::env::var_os(FORKS).is_none() {
            return;
        }
        let program = [c"/bin/sleep".as_ptr(), c"60".as_ptr(), std::ptr::null()];
        // SAFETY: without CLONE_VM each has memory of its own, and after the fork makes
        // async-signal-safe calls alone.
        unsafe {
            if libc::fork() == 0
                && libc::syscall(
                    libc::SYS_clone,
                    libc::CLONE_VFORK | libc::SIGCHLD,
                    0,
                    0,
                    0,
                    0,
                ) == 0
            {
                let mut byte = 0u8;
                libc::write(1, c"up\n".as_ptr().cast(), 3);
                libc::read(0, (&raw mut byte).cast(), 1);
                libc::execv(program[0], program.as_ptr());
                libc::_exit(1);
            }
            loop {
                libc::pause();
            }
        }
    }

    /// The child of the next test: one of its children waits for good, as after a vfork, for an
    /// exec that never comes; the other has a child and a grandchild.
    #[cfg(target_os = "linux")]
    #[test]
    fn unstoppable() {
        if std::env::var_os(FORKS).is_none() {
            return;
        }
        // SAFETY: as in `vforks`; the pipe is this test's own.
        unsafe {
            let (mut pipe, mut byte) = ([0; 2], 0u8);
            assert_eq!(libc::pipe(pipe.as_mut_ptr()), 0);
            if libc::fork() == 0 {
                if libc::syscall(
                    libc::SYS_clone,
                    libc::CLONE_VFORK | libc::SIGCHLD,
                    0,
                    0,
                    0,
                    0,
                ) == 0
                {
                    libc::write(pipe[1], c"x".as_ptr().cast(), 1);
                }
            } else {
                libc::read(pipe[0], (&raw mut byte).cast(), 1);
                if libc::fork() == 0 && libc::fork() == 0 && libc::fork() == 0 {
                    libc::write(1, c"up\n".as_ptr().cast(), 3);
                }
            }
            // None outlives a failed test for long.
            libc::alarm(60);
            loop {
                libc::pause();
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn all_beside_one_that_cannot_stop_end_too() {
        // SAFETY: each test runs in a process of its own, set before its threads.
        unsafe { std::env::set_var("VENDETTA_TEST_LASTING_STOP_MS", "200") };
        let (child, _stdin, stdout) = this("unstoppable");
        drop(child);
        assert_eq!(rest(stdout), "");
    }

    /// The one that waits cannot stop before the other's exec, which must stay free to come.
    #[cfg(target_os = "linux")]
    #[test]
    fn one_that_waits_for_its_childs_exec_ends_at_once() {
        let (child, mut stdin, stdout) = this("vforks");
        let root = child.id();
        let (waits, _) = table()
            .into_iter()
            .find(|(_, (parent, _))| *parent == root)
            .unwrap();
        let ending = std::thread::spawn(move || {
            let began = Instant::now();
            drop(child);
            began.elapsed()
        });
        // Its stop is pending as long as it waits.
        let told = || {
            let status = std::fs::read_to_string(format!("/proc/{waits}/status")).unwrap();
            let pending = status.lines().find_map(|it| it.strip_prefix("ShdPnd:"));
            let pending = u64::from_str_radix(pending.unwrap().trim(), 16).unwrap();
            pending & (1 << (libc::SIGSTOP - 1)) != 0
        };
        let deadline = Instant::now() + SOON;
        while !told() {
            assert!(Instant::now() < deadline, "it was never told to stop");
            std::thread::sleep(Duration::from_millis(1));
        }
        stdin.write_all(b"\n").unwrap();
        assert_eq!(rest(stdout), "");
        let took = ending.join().unwrap();
        assert!(took < Duration::from_secs(5), "{took:?}");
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
