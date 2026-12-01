//! Which background shells serve: the shell's own command holds a listening
//! TCP socket, steadily.
//!
//! A background shell is a server ([`crate::status::Background::serving`]),
//! which does not keep its session working, when a listening TCP socket is held
//! by the shell or a process at most [`MAX_DEPTH`] levels below it: its own
//! command and what that starts directly (`python3 -m http.server`, `npm run
//! dev` → sh → node, `cargo run` → its binary). A listener deeper down, under
//! another program (a test run's worker, a build's helper), and a Unix or UDP
//! socket (an ssh control master, an agent) leave it work. [`Judge`] decides
//! only once a reading held [`SETTLE`], so a job whose listeners come and go
//! does not flap. Read from `/proc`, bounded; elsewhere nothing serves, so
//! every shell counts as work.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// The most processes of one tree read.
const MAX_PROCESSES: usize = 256;
/// The most threads of one process whose children are read.
const MAX_THREADS: usize = 256;
/// The most descriptors of one tree read.
const MAX_DESCRIPTORS: usize = 4096;
/// How far below the shell a listener counts: its command (1), what that runs
/// (2, `npm` → `node`), and one more (3, a dev server's forked child).
pub const MAX_DEPTH: usize = 3;
/// How long a reading holds before the judgment follows it.
pub const SETTLE: Duration = Duration::from_secs(5);

/// The listening TCP sockets, by inode, held by the shell `pid` or a process
/// at most [`MAX_DEPTH`] levels below it.
pub fn listeners(pid: u32) -> HashSet<u64> {
    imp::listeners(pid)
}

/// The child processes of `pid`.
pub fn children(pid: u32) -> Vec<u32> {
    imp::children(pid)
}

/// Whether one background shell serves, judged from its readings of
/// [`listeners`] over time: a server once one listening socket has been held
/// [`SETTLE`], work again once none has been seen for as long.
#[derive(Debug, Default)]
pub struct Judge {
    /// The listeners held now, each since it was first seen.
    held: HashMap<u64, Instant>,
    /// Since when no listener has been held, while judged a server.
    none_since: Option<Instant>,
    serving: bool,
}

impl Judge {
    /// Takes a reading; whether the shell serves.
    pub fn read(&mut self, listeners: &HashSet<u64>, now: Instant) -> bool {
        self.held.retain(|inode, _| listeners.contains(inode));
        for inode in listeners {
            self.held.entry(*inode).or_insert(now);
        }
        if self.serving {
            if self.held.is_empty() {
                let since = *self.none_since.get_or_insert(now);
                if now.duration_since(since) >= SETTLE {
                    self.serving = false;
                    self.none_since = None;
                }
            } else {
                self.none_since = None;
            }
        } else if self
            .held
            .values()
            .any(|since| now.duration_since(*since) >= SETTLE)
        {
            self.serving = true;
        }
        self.serving
    }

    pub fn serving(&self) -> bool {
        self.serving
    }
}

/// A `/proc/net` table's rows, its header skipped, split into fields.
fn rows(table: &str) -> Vec<Vec<&str>> {
    table
        .lines()
        .skip(1)
        .map(|line| line.split_whitespace().collect())
        .collect()
}

/// The listening sockets' inodes in a namespace's `/proc/net/tcp` tables.
pub fn listening(tcp: &[&str]) -> HashSet<u64> {
    let mut inodes = HashSet::new();
    for table in tcp {
        for row in rows(table) {
            if row.len() > 9 && row[3] == "0A" {
                inodes.extend(row[9].parse::<u64>().ok().filter(|inode| *inode != 0));
            }
        }
    }
    inodes
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{MAX_DEPTH, MAX_DESCRIPTORS, MAX_PROCESSES, MAX_THREADS};
    use std::collections::{HashSet, VecDeque};
    use std::fs;

    pub fn children(pid: u32) -> Vec<u32> {
        let Ok(threads) = fs::read_dir(format!("/proc/{pid}/task")) else {
            return Vec::new();
        };
        let mut children = Vec::new();
        for thread in threads.flatten().take(MAX_THREADS) {
            if let Ok(text) = fs::read_to_string(thread.path().join("children")) {
                children.extend(
                    text.split_whitespace()
                        .filter_map(|pid| pid.parse::<u32>().ok()),
                );
            }
        }
        children
    }

    /// `pid` and its descendants at most [`MAX_DEPTH`] levels below it.
    fn tree(pid: u32) -> Vec<u32> {
        let mut seen = vec![pid];
        let mut queue = VecDeque::from([(pid, 0)]);
        while let Some((next, depth)) = queue.pop_front() {
            if depth >= MAX_DEPTH {
                continue;
            }
            for child in children(next) {
                if seen.len() >= MAX_PROCESSES {
                    return seen;
                }
                if !seen.contains(&child) {
                    seen.push(child);
                    queue.push_back((child, depth + 1));
                }
            }
        }
        seen
    }

    fn sockets(pids: &[u32]) -> HashSet<u64> {
        let mut inodes = HashSet::new();
        let mut read = 0;
        for pid in pids {
            let Ok(descriptors) = fs::read_dir(format!("/proc/{pid}/fd")) else {
                continue;
            };
            for descriptor in descriptors.flatten() {
                read += 1;
                if read > MAX_DESCRIPTORS {
                    return inodes;
                }
                let Ok(target) = fs::read_link(descriptor.path()) else {
                    continue;
                };
                let target = target.to_string_lossy();
                if let Some(inode) = target
                    .strip_prefix("socket:[")
                    .and_then(|rest| rest.strip_suffix(']'))
                    .and_then(|inode| inode.parse().ok())
                {
                    inodes.insert(inode);
                }
            }
        }
        inodes
    }

    pub fn listeners(pid: u32) -> HashSet<u64> {
        let mut held = sockets(&tree(pid));
        if held.is_empty() {
            return held;
        }
        let table =
            |name: &str| fs::read_to_string(format!("/proc/{pid}/net/{name}")).unwrap_or_default();
        let (tcp, tcp6) = (table("tcp"), table("tcp6"));
        let listening = super::listening(&[&tcp, &tcp6]);
        held.retain(|inode| listening.contains(inode));
        held
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::collections::HashSet;
    pub fn children(_pid: u32) -> Vec<u32> {
        Vec::new()
    }
    pub fn listeners(_pid: u32) -> HashSet<u64> {
        HashSet::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_sockets_are_read_from_the_tcp_tables() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   \
            0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 101 1 0 100 0 0 10 0\n   \
            1: 0100007F:9C40 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 102 1 0 20 4 30 10 -1\n";
        assert_eq!(listening(&[tcp]), HashSet::from([101]));
    }

    #[test]
    fn a_shell_serves_once_a_listener_holds_and_works_once_none_has_for_as_long() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let set = |inodes: &[u64]| inodes.iter().copied().collect::<HashSet<u64>>();
        let mut judge = Judge::default();
        // A listener new: work until it held SETTLE.
        assert!(!judge.read(&set(&[1]), at(0)));
        assert!(!judge.read(&set(&[1]), at(4)));
        assert!(judge.read(&set(&[1]), at(5)));
        // A restart (nodemon, a reload) drops it briefly and opens another: still a server.
        assert!(judge.read(&set(&[]), at(6)));
        assert!(judge.read(&set(&[2]), at(8)));
        // None for SETTLE: work again.
        assert!(judge.read(&set(&[]), at(9)));
        assert!(judge.read(&set(&[]), at(13)));
        assert!(!judge.read(&set(&[]), at(14)));
        // Listeners that come and go, each shorter than SETTLE (a test run's): work throughout.
        let mut churn = Judge::default();
        for (second, inode) in (0..30).map(|s| (s, 100 + s / 3)) {
            assert!(!churn.read(&set(&[inode]), at(second)), "{second}");
        }
    }

    #[cfg(target_os = "linux")]
    mod live {
        use super::super::*;
        use std::io::{BufRead, BufReader};
        use std::process::{Child, Command, Stdio};

        /// The listener at the bottom of a chain of `depth` Python processes: each
        /// runs the next as its child, the last binds `socket` and prints "ready".
        const CHAIN: &str = r#"
import socket, subprocess, sys, time
depth, kind = int(sys.argv[1]), sys.argv[2]
if depth > 1:
    sys.exit(subprocess.call([sys.executable, __file__, str(depth - 1), kind]))
if kind == "tcp":
    s = socket.socket(); s.bind(("127.0.0.1", 0)); s.listen()
elif kind == "unix":
    s = socket.socket(socket.AF_UNIX); s.bind(sys.argv[3]); s.listen()
print("ready", flush=True)
time.sleep(30)
"#;

        /// A shell running `command` as its child, not exec'd, once the chain under
        /// it printed that it is ready.
        fn shell(command: &str) -> Child {
            let mut child = Command::new("sh")
                .arg("-c")
                .arg(format!("{command}; true"))
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut line = String::new();
            BufReader::new(child.stdout.as_mut().unwrap())
                .read_line(&mut line)
                .unwrap();
            assert_eq!(line.trim(), "ready");
            child
        }

        /// Ends the shell's tree: only processes this test started.
        fn stop(mut child: Child) {
            let mut queue = vec![child.id()];
            let mut all = Vec::new();
            while let Some(pid) = queue.pop() {
                let below = children(pid);
                queue.extend(&below);
                all.extend(below);
            }
            for pid in all {
                let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
            }
            let _ = child.kill();
            let _ = child.wait();
        }

        #[test]
        fn a_listener_counts_only_near_the_shells_own_command() {
            let dir = tempfile::tempdir().unwrap();
            let chain = dir.path().join("chain.py");
            std::fs::write(&chain, CHAIN).unwrap();
            let run = |depth: usize, kind: &str| {
                format!(
                    "python3 {} {depth} {kind} {}/s{depth}.sock",
                    chain.display(),
                    dir.path().display()
                )
            };
            // `python3 -m http.server`: the shell's command listens.
            let top = shell(&run(1, "tcp"));
            // `npm run dev` → sh → node: a launcher, a shell, then the server.
            let dev = shell(&format!(
                "python3 -c 'import subprocess, sys; sys.exit(subprocess.call([\"sh\", \"-c\", sys.argv[1] + \"; true\"]))' '{}'",
                run(1, "tcp")
            ));
            // A test run: its worker listens five programs down.
            let deep = shell(&run(5, "tcp"));
            // A plain long command, and a Unix listener (an ssh control master).
            let plain = shell(&run(1, "none"));
            let unix = shell(&run(1, "unix"));
            let read =
                [&top, &dev, &deep, &plain, &unix].map(|shell| !listeners(shell.id()).is_empty());
            for child in [top, dev, deep, plain, unix] {
                stop(child);
            }
            assert_eq!(
                read,
                [true, true, false, false, false],
                "top, sh → node, deep, plain, unix"
            );
        }
    }
}
