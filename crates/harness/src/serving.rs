//! Which background shells serve: a process tree holding a listening socket.
//!
//! A background shell whose process tree holds a listening socket (TCP or UDP
//! listening, or a listening Unix socket) is a server, which does not keep its
//! session working ([`crate::status::Background::serving`]). Read from `/proc`,
//! bounded; elsewhere nothing serves, so every shell counts as work.

use std::collections::HashSet;

/// The most processes of one tree read.
const MAX_PROCESSES: usize = 256;
/// The most threads of one process whose children are read.
const MAX_THREADS: usize = 256;
/// The most descriptors of one tree read.
const MAX_DESCRIPTORS: usize = 4096;

/// Whether the process tree of `pid`, itself and its descendants, holds a
/// listening socket.
pub fn serves(pid: u32) -> bool {
    imp::serves(pid)
}

/// The child processes of `pid`.
pub fn children(pid: u32) -> Vec<u32> {
    imp::children(pid)
}

/// A `/proc/net` table's rows, its header skipped, split into fields.
fn rows(table: &str) -> Vec<Vec<&str>> {
    table
        .lines()
        .skip(1)
        .map(|line| line.split_whitespace().collect())
        .collect()
}

/// The listening sockets' inodes in a namespace's `/proc/net` tables: TCP in
/// LISTEN, UDP bound with no peer, and Unix sockets accepting connections.
pub fn listening(tcp: &[&str], udp: &[&str], unix: &str) -> HashSet<u64> {
    let mut inodes = HashSet::new();
    for table in tcp {
        for row in rows(table) {
            if row.len() > 9 && row[3] == "0A" {
                inodes.extend(row[9].parse::<u64>().ok().filter(|inode| *inode != 0));
            }
        }
    }
    for table in udp {
        for row in rows(table) {
            // Bound and unconnected: a peer-less socket in TCP_CLOSE.
            if row.len() > 9 && row[3] == "07" && row[2].ends_with(":0000") {
                inodes.extend(row[9].parse::<u64>().ok().filter(|inode| *inode != 0));
            }
        }
    }
    for row in rows(unix) {
        // __SO_ACCEPTCON: listen() was called on it.
        let accepting = row
            .get(3)
            .and_then(|flags| u32::from_str_radix(flags, 16).ok())
            .is_some_and(|flags| flags & 0x0001_0000 != 0);
        if accepting && row.len() > 6 {
            inodes.extend(row[6].parse::<u64>().ok().filter(|inode| *inode != 0));
        }
    }
    inodes
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{MAX_DESCRIPTORS, MAX_PROCESSES, MAX_THREADS};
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

    fn tree(pid: u32) -> Vec<u32> {
        let mut seen = vec![pid];
        let mut queue = VecDeque::from([pid]);
        while let Some(next) = queue.pop_front() {
            for child in children(next) {
                if seen.len() >= MAX_PROCESSES {
                    return seen;
                }
                if !seen.contains(&child) {
                    seen.push(child);
                    queue.push_back(child);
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

    pub fn serves(pid: u32) -> bool {
        let held = sockets(&tree(pid));
        if held.is_empty() {
            return false;
        }
        let table =
            |name: &str| fs::read_to_string(format!("/proc/{pid}/net/{name}")).unwrap_or_default();
        let (tcp, tcp6, udp, udp6, unix) = (
            table("tcp"),
            table("tcp6"),
            table("udp"),
            table("udp6"),
            table("unix"),
        );
        !super::listening(&[&tcp, &tcp6], &[&udp, &udp6], &unix).is_disjoint(&held)
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    pub fn children(_pid: u32) -> Vec<u32> {
        Vec::new()
    }
    pub fn serves(_pid: u32) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_sockets_are_read_from_the_net_tables() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   \
            0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 101 1 0 100 0 0 10 0\n   \
            1: 0100007F:9C40 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 102 1 0 20 4 30 10 -1\n";
        let udp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n  \
            0: 00000000:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 201 2 0 0\n  \
            1: 0100007F:D431 0100007F:0035 01 00000000:00000000 00:00000000 00000000  1000        0 202 2 0 0\n";
        let unix = "Num       RefCount Protocol Flags    Type St Inode Path\n\
            0000000000000000: 00000002 00000000 00010000 0001 01 301 /run/user/1000/serve.sock\n\
            0000000000000000: 00000003 00000000 00000000 0001 03 302 /run/user/1000/serve.sock\n";
        let inodes = listening(&[tcp], &[udp], unix);
        assert_eq!(inodes, HashSet::from([101, 201, 301]));
    }

    #[cfg(target_os = "linux")]
    mod live {
        use super::super::*;
        use std::io::{BufRead, BufReader};
        use std::process::{Child, Command, Stdio};

        /// A shell running `script` under Python (its child, not exec'd), once
        /// it printed that it is ready.
        fn shell(script: &str) -> Child {
            let mut child = Command::new("sh")
                .arg("-c")
                .arg(format!("python3 -c '{script}'; true"))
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

        fn stop(mut child: Child) {
            // Its Python first: only processes this test started.
            for pid in children(child.id()) {
                let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
            }
            let _ = child.kill();
            let _ = child.wait();
        }

        #[test]
        fn a_shell_whose_tree_listens_serves_and_a_plain_command_does_not() {
            let plain = shell("import time; print(\"ready\", flush=True); time.sleep(30)");
            let tcp = shell(
                "import socket, time; s = socket.socket(); s.bind((\"127.0.0.1\", 0)); s.listen(); \
                 print(\"ready\", flush=True); time.sleep(30)",
            );
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("serve.sock");
            let unix = shell(&format!(
                "import socket, time; s = socket.socket(socket.AF_UNIX); s.bind(\"{}\"); s.listen(); \
                 print(\"ready\", flush=True); time.sleep(30)",
                path.display()
            ));
            let (plain_serves, tcp_serves, unix_serves) =
                (serves(plain.id()), serves(tcp.id()), serves(unix.id()));
            stop(plain);
            stop(tcp);
            stop(unix);
            assert!(!plain_serves, "a plain long command read as a server");
            assert!(
                tcp_serves,
                "a shell whose child listens on TCP read as no server"
            );
            assert!(
                unix_serves,
                "a shell whose child listens on a Unix socket read as no server"
            );
        }
    }
}
