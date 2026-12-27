//! What a command goes on running after the owner's interrupt (#1001). Claude lists the command's
//! processes, then ends those: one that starts in between, about 50 ms, is missed.
//!
//! From outside, a command the agent runs in the background looks the same, but Claude keeps its
//! output file for the agent to read and deletes a stopped one's. Whatever is in doubt stays.
use super::{Duration, HashMap, Instant, PathBuf, background_shells};
use vendetta_protocol_rt::process::{
    Pinned, descendant, descriptor, running_start, session, table,
};

/// How long Claude may take to end what it listed.
const ENDS: Duration = Duration::from_secs(5);
/// How long what it missed may take to end when told to.
const GRACE: Duration = Duration::from_secs(2);

/// One of Claude's shells as the interrupt found it.
pub(super) struct Shell {
    pid: u32,
    output: PathBuf,
    /// What ran in its session, by pid and start, the shell among them.
    before: HashMap<(u32, String), Pinned>,
}

/// The shells running under Claude `root`, before it hears of the interrupt.
pub(super) fn shells(root: u32) -> Vec<Shell> {
    background_shells(root)
        .into_iter()
        .filter_map(|(_, pid)| Shell::read(pid))
        .collect()
}

/// Ends what the interrupt's commands left running, once Claude ended the rest.
pub(super) fn end(shells: Vec<Shell>) {
    let until = Instant::now() + ENDS;
    for shell in shells {
        std::thread::spawn(move || vendetta_protocol_rt::child::end(shell.left(until), GRACE));
    }
}

/// The processes of session `id`, each pinned as the one that started then.
fn members(id: u32) -> HashMap<(u32, String), Pinned> {
    table()
        .into_keys()
        .filter(|pid| session(*pid) == Some(id))
        .filter_map(|pid| {
            let start = running_start(pid)?;
            let process = Pinned::pin(pid).ok()?;
            // Looked at once pinned: its pid may have become another's since.
            (session(pid) == Some(id) && running_start(pid)? == start)
                .then_some(((pid, start), process))
        })
        .collect()
}

fn gone(process: &Pinned, until: Instant) -> bool {
    let left = until.saturating_duration_since(Instant::now());
    process.wait(left).unwrap_or(false)
}

impl Shell {
    /// None for one with a process that left it already, as a daemon does: what
    /// that starts later could not be told from what Claude missed.
    fn read(pid: u32) -> Option<Self> {
        let output = descriptor(pid, 1)?;
        let before = members(pid);
        let own = |(member, start): &(u32, String)| {
            descendant(*member, pid) || running_start(*member).as_ref() != Some(start)
        };
        (before.keys().any(|(member, _)| *member == pid) && before.keys().all(own)).then_some(
            Self {
                pid,
                output,
                before,
            },
        )
    }

    /// What its session started since the interrupt and still runs, once all that ran before, the
    /// shell among it, is gone and Claude deleted its output; else nothing.
    fn left(self, until: Instant) -> HashMap<u32, Pinned> {
        if !self.before.values().all(|process| gone(process, until)) {
            return HashMap::new();
        }
        let left = members(self.pid);
        while !left.is_empty() && self.output.exists() {
            if Instant::now() >= until {
                return HashMap::new();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        left.into_iter()
            .map(|((pid, _), process)| (pid, process))
            .collect()
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::process::CommandExt,
        path::Path,
        process::{Child, Command},
    };

    const SOON: Duration = Duration::from_secs(10);

    fn until<T>(what: &str, look: impl Fn() -> Option<T>) -> T {
        let deadline = Instant::now() + SOON;
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A shell as Claude, this test process, runs one: a session of its own, its output in
    /// `tasks/<id>.output`.
    fn shell(dir: &Path, script: &str) -> (Child, PathBuf) {
        let output = dir.join("tasks/b1.output");
        fs::create_dir(dir.join("tasks")).unwrap();
        let mut command = Command::new("sh");
        command.arg("-c").arg(script).current_dir(dir);
        command.stdout(fs::File::create(&output).unwrap());
        // SAFETY: setsid is async-signal-safe.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            })
        };
        (command.spawn().unwrap(), output)
    }

    fn named(dir: &Path, file: &str) -> Pinned {
        until(file, || {
            let pid = fs::read_to_string(dir.join(file)).ok()?;
            Pinned::pin(pid.strip_suffix('\n')?.parse().ok()?).ok()
        })
    }

    /// Waits as the interrupt comes, then starts one that starts another.
    const MISSED: &str = "echo $$ > up; until [ -e go ]; do sleep 0.01; done; \
        sh -c 'sleep 60 & echo $! > inner; echo $$ > outer; wait' & wait";

    #[test]
    fn what_a_stopped_shell_started_since_ends_with_all_below_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut child, output) = shell(dir.path(), MISSED);
        named(dir.path(), "up");
        let found = shells(std::process::id());
        assert_eq!(found.len(), 1);
        fs::write(dir.path().join("go"), "").unwrap();
        let (outer, inner) = (named(dir.path(), "outer"), named(dir.path(), "inner"));
        end(found);
        child.kill().unwrap();
        child.wait().unwrap();
        fs::remove_file(output).unwrap();
        assert!(outer.wait(SOON).unwrap() && inner.wait(SOON).unwrap());
    }

    #[test]
    fn what_a_background_shell_started_stays() {
        let dir = tempfile::tempdir().unwrap();
        let (mut child, output) = shell(dir.path(), MISSED);
        named(dir.path(), "up");
        let shell = shells(std::process::id()).pop().unwrap();
        fs::write(dir.path().join("go"), "").unwrap();
        let (outer, inner) = (named(dir.path(), "outer"), named(dir.path(), "inner"));
        child.kill().unwrap();
        child.wait().unwrap();
        // It ended by itself: Claude keeps its output.
        let left = shell.left(Instant::now() + Duration::from_millis(100));
        assert!(output.exists() && left.is_empty());
        for process in [outer, inner] {
            process.kill().unwrap();
        }
    }

    #[test]
    fn a_shell_that_still_runs_keeps_what_it_starts() {
        let dir = tempfile::tempdir().unwrap();
        let (mut child, output) = shell(dir.path(), MISSED);
        named(dir.path(), "up");
        let shell = shells(std::process::id()).pop().unwrap();
        fs::write(dir.path().join("go"), "").unwrap();
        let (outer, inner) = (named(dir.path(), "outer"), named(dir.path(), "inner"));
        fs::remove_file(output).unwrap();
        let left = shell.left(Instant::now() + Duration::from_millis(100));
        assert!(left.is_empty());
        for process in [outer, inner] {
            process.kill().unwrap();
        }
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_shell_whose_daemon_runs_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let script = "(sleep 60 & echo $! > daemon); echo $$ > up; sleep 60";
        let (mut child, _) = shell(dir.path(), script);
        named(dir.path(), "up");
        let daemon = named(dir.path(), "daemon");
        assert!(shells(std::process::id()).is_empty());
        daemon.kill().unwrap();
        for process in members(child.id()).values() {
            process.kill().unwrap();
        }
        child.wait().unwrap();
    }
}
