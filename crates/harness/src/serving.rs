//! Which background shells serve: the shell's own command holds a listening
//! TCP socket, steadily.
//!
//! A background shell is a server ([`crate::status::Background::serving`]),
//! which does not keep its session working, when a listening TCP socket is held
//! by the shell or a process at most [`MAX_DEPTH`] levels below it: its own
//! command and what that starts directly (`python3 -m http.server`, `npm run
//! dev` → sh → node, `cargo run` → its binary). A listener deeper down, under
//! another program (a test run's worker, a build's helper), and a Unix or UDP
//! socket (an ssh control master, an agent) leave it work. A harness that runs
//! commands with no shell of their own names the commands instead, which stand
//! one level below the shell there would be ([`commands_listeners`]). [`Judge`] decides
//! only once a reading held [`SETTLE`], so a job whose listeners come and go
//! does not flap. Read bounded, from `/proc` on Linux and `libproc` on macOS;
//! elsewhere nothing serves, so every shell counts as work.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

/// The most processes of one tree read.
const MAX_PROCESSES: usize = 256;
/// The most descriptors of one tree read.
const MAX_DESCRIPTORS: usize = 4096;
/// How far below the shell a listener counts: its command (1), what that runs
/// (2, `npm` → `node`), and one more (3, a dev server's forked child).
pub const MAX_DEPTH: usize = 3;
/// How long a reading holds before the judgment follows it.
pub const SETTLE: Duration = Duration::from_secs(5);

/// The listening TCP sockets, by inode (macOS: the kernel's socket handle), held by the shell `pid` or a process
/// at most [`MAX_DEPTH`] levels below it.
pub fn listeners(pid: u32) -> HashSet<u64> {
    imp::listeners(&tree(&[pid], MAX_DEPTH, children))
}

/// [`listeners`] of a background shell its harness runs itself, from the
/// `commands` it runs: the shell's own children, had it a process.
pub fn commands_listeners(commands: &[u32]) -> HashSet<u64> {
    imp::listeners(&tree(commands, MAX_DEPTH - 1, children))
}

/// The TCP ports each of `pids` itself listens on.
pub fn ports(pids: &[u32]) -> HashMap<u32, HashSet<u16>> {
    imp::ports(pids)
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
    /// One of a shell judged a server before, as by an earlier worker.
    pub fn server() -> Self {
        Self {
            serving: true,
            ..Self::default()
        }
    }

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
    listening_ports(tcp).into_keys().collect()
}

/// The listening sockets of a namespace's `/proc/net/tcp` tables: each
/// one's port by its inode.
fn listening_ports(tcp: &[&str]) -> HashMap<u64, u16> {
    let mut ports = HashMap::new();
    for table in tcp {
        for row in rows(table) {
            if row.len() > 9
                && row[3] == "0A"
                && let Some(inode) = row[9].parse::<u64>().ok().filter(|inode| *inode != 0)
                && let Some(port) = row[1]
                    .rsplit_once(':')
                    .and_then(|(_, port)| u16::from_str_radix(port, 16).ok())
            {
                ports.insert(inode, port);
            }
        }
    }
    ports
}

/// `roots` and their descendants at most `levels` below them, at most
/// [`MAX_PROCESSES`], each process's children read by `children`.
fn tree(roots: &[u32], levels: usize, children: impl Fn(u32) -> Vec<u32>) -> Vec<u32> {
    let mut seen = roots[..roots.len().min(MAX_PROCESSES)].to_vec();
    let mut queue: VecDeque<_> = seen.iter().map(|pid| (*pid, 0)).collect();
    while let Some((next, depth)) = queue.pop_front() {
        if depth >= levels {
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

/// A socket's handle when it is a listening TCP socket, from the fields
/// macOS's `socket_info` gives: its family, protocol, and options.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn listening_tcp(family: i32, protocol: i32, options: i16, handle: u64) -> Option<u64> {
    /// `AF_INET`, `AF_INET6` (30 on macOS), `IPPROTO_TCP`, `SO_ACCEPTCONN`.
    const INET: i32 = 2;
    const INET6: i32 = 30;
    const TCP: i32 = 6;
    const ACCEPTING: i16 = 0x0002;
    ((family == INET || family == INET6)
        && protocol == TCP
        && options & ACCEPTING != 0
        && handle != 0)
        .then_some(handle)
}

#[cfg(target_os = "linux")]
mod imp {
    use super::MAX_DESCRIPTORS;
    use std::collections::{HashMap, HashSet};
    use std::fs;
    use std::path::PathBuf;

    /// The most threads of one process whose children are read.
    const MAX_THREADS: usize = 256;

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

    /// The listening sockets of `pid`'s network namespace.
    fn listening(pid: u32) -> HashMap<u64, u16> {
        let table =
            |name: &str| fs::read_to_string(format!("/proc/{pid}/net/{name}")).unwrap_or_default();
        let (tcp, tcp6) = (table("tcp"), table("tcp6"));
        super::listening_ports(&[&tcp, &tcp6])
    }

    pub fn listeners(pids: &[u32]) -> HashSet<u64> {
        let mut held = sockets(pids);
        if held.is_empty() {
            return held;
        }
        // One shell's processes share a namespace; the first may have ended.
        let alive = |pid: &&u32| fs::exists(format!("/proc/{pid}/net/tcp")).unwrap_or_default();
        let listening = pids
            .iter()
            .find(alive)
            .map(|pid| listening(*pid))
            .unwrap_or_default();
        held.retain(|inode| listening.contains_key(inode));
        held
    }

    pub fn ports(pids: &[u32]) -> HashMap<u32, HashSet<u16>> {
        // One read of a namespace's tables, thousands of rows, answers for all
        // of its processes.
        let mut tables: HashMap<PathBuf, HashMap<u64, u16>> = HashMap::new();
        let mut ports = |pid: u32| {
            let held = sockets(&[pid]);
            if held.is_empty() {
                return HashSet::new();
            }
            let Ok(namespace) = fs::read_link(format!("/proc/{pid}/ns/net")) else {
                return HashSet::new();
            };
            let listening = tables.entry(namespace).or_insert_with(|| listening(pid));
            held.iter()
                .filter_map(|inode| listening.get(inode).copied())
                .collect()
        };
        pids.iter().map(|pid| (*pid, ports(*pid))).collect()
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{MAX_DESCRIPTORS, MAX_PROCESSES, listening_tcp};
    use std::collections::{HashMap, HashSet};
    use std::ffi::c_int;
    use std::{mem, ptr};

    /// `struct proc_fileinfo` from `<sys/proc_info.h>`, which `libc` does not carry.
    #[allow(dead_code)]
    #[repr(C)]
    struct FileInfo {
        open_flags: u32,
        status: u32,
        offset: libc::off_t,
        kind: i32,
        guard_flags: u32,
    }

    /// The start of `struct socket_fdinfo`: its file, then `socket_info` up to
    /// its `in_sockinfo`'s ports. The kernel writes the whole struct, so it reads into
    /// [`SOCKET_BUFFER`] bytes.
    #[allow(dead_code)]
    #[repr(C)]
    struct SocketPrefix {
        file: FileInfo,
        stat: libc::vinfo_stat,
        handle: u64,
        pcb: u64,
        socket_type: c_int,
        protocol: c_int,
        family: c_int,
        options: i16,
        /// `soi_linger` to `soi_timeo`, then `soi_error`.
        queue: [i16; 7],
        oob_mark: u32,
        /// `soi_rcv` and `soi_snd`.
        buffers: [u32; 12],
        info: c_int,
        reserved: u32,
        foreign_port: c_int,
        /// In network byte order.
        local_port: c_int,
    }

    const _: () = assert!(mem::offset_of!(SocketPrefix, handle) == 160);
    const _: () = assert!(mem::offset_of!(SocketPrefix, options) == 188);
    const _: () = assert!(mem::offset_of!(SocketPrefix, info) == 256);
    const _: () = assert!(mem::offset_of!(SocketPrefix, local_port) == 268);

    /// More than `sizeof(struct socket_fdinfo)` (792 bytes).
    const SOCKET_BUFFER: usize = 2048;
    const PROC_PIDFDSOCKETINFO: c_int = 3;

    pub fn children(pid: u32) -> Vec<u32> {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return Vec::new();
        };
        let mut pids = vec![0 as c_int; MAX_PROCESSES];
        let bytes = (pids.len() * mem::size_of::<c_int>()) as c_int;
        // SAFETY: the kernel writes at most `bytes` into the vector and
        // returns how many pids it wrote.
        let count = unsafe { libc::proc_listchildpids(pid, pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(count.clamp(0, MAX_PROCESSES as c_int) as usize);
        pids.into_iter()
            .filter(|child| *child > 0)
            .map(|child| child as u32)
            .collect()
    }

    /// Process `pid`'s socket descriptors among its first `room`, and how
    /// many descriptors were read.
    fn socket_fds(pid: u32, room: usize) -> (usize, Vec<c_int>) {
        let size = mem::size_of::<libc::proc_fdinfo>();
        let mut fds: Vec<libc::proc_fdinfo> = (0..room)
            .map(|_| libc::proc_fdinfo {
                proc_fd: 0,
                proc_fdtype: 0,
            })
            .collect();
        // SAFETY: the kernel writes at most the vector's size in bytes into it.
        let written = unsafe {
            libc::proc_pidinfo(
                pid as c_int,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                (fds.len() * size) as c_int,
            )
        };
        fds.truncate(written.max(0) as usize / size);
        let sockets = fds
            .iter()
            .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32)
            .map(|fd| fd.proc_fd)
            .collect();
        (fds.len(), sockets)
    }

    /// The handle and port of descriptor `fd` when it is a listening TCP socket.
    fn listening(pid: u32, fd: c_int) -> Option<(u64, u16)> {
        let mut buffer = [0_u64; SOCKET_BUFFER / 8];
        // SAFETY: the kernel writes at most SOCKET_BUFFER bytes into the buffer.
        let written = unsafe {
            libc::proc_pidfdinfo(
                pid as c_int,
                fd,
                PROC_PIDFDSOCKETINFO,
                buffer.as_mut_ptr().cast(),
                SOCKET_BUFFER as c_int,
            )
        };
        if written < mem::size_of::<SocketPrefix>() as c_int {
            return None;
        }
        // SAFETY: the buffer is 8-aligned and holds at least a SocketPrefix
        // the kernel wrote, all of whose fields are plain integers.
        let socket = unsafe { ptr::read(buffer.as_ptr().cast::<SocketPrefix>()) };
        listening_tcp(
            socket.family,
            socket.protocol,
            socket.options,
            socket.handle,
        )
        .map(|handle| (handle, u16::from_be(socket.local_port as u16)))
    }

    pub fn listeners(pids: &[u32]) -> HashSet<u64> {
        let mut held = HashSet::new();
        let mut room = MAX_DESCRIPTORS;
        for &pid in pids {
            if room == 0 {
                break;
            }
            let (read, sockets) = socket_fds(pid, room);
            room = room.saturating_sub(read.max(1));
            held.extend(
                sockets
                    .into_iter()
                    .filter_map(|fd| listening(pid, fd))
                    .map(|(handle, _)| handle),
            );
        }
        held
    }

    pub fn ports(pids: &[u32]) -> HashMap<u32, HashSet<u16>> {
        let ports = |pid: u32| {
            let (_, sockets) = socket_fds(pid, MAX_DESCRIPTORS);
            let listening = sockets.into_iter().filter_map(|fd| listening(pid, fd));
            listening.map(|(_, port)| port).collect()
        };
        pids.iter().map(|pid| (*pid, ports(*pid))).collect()
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod imp {
    use std::collections::{HashMap, HashSet};
    pub fn children(_pid: u32) -> Vec<u32> {
        Vec::new()
    }
    pub fn listeners(_pids: &[u32]) -> HashSet<u64> {
        HashSet::new()
    }
    pub fn ports(_pids: &[u32]) -> HashMap<u32, HashSet<u16>> {
        HashMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_listens_on_its_own_ports_alone() {
        let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = first.local_addr().unwrap().port();
        let (own, parent) = (std::process::id(), std::os::unix::process::parent_id());
        let listening = ports(&[parent, own]);
        assert!(listening[&own].contains(&port));
        assert!(!listening[&parent].contains(&port));
        drop(first);
        assert!(!ports(&[own])[&own].contains(&port));
    }

    #[test]
    fn listening_sockets_are_read_from_the_tcp_tables() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   \
            0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 101 1 0 100 0 0 10 0\n   \
            1: 0100007F:9C40 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 102 1 0 20 4 30 10 -1\n";
        assert_eq!(listening(&[tcp]), HashSet::from([101]));
    }

    #[test]
    fn macos_sockets_listen_when_tcp_and_accepting() {
        // AF_INET6 TCP with SO_ACCEPTCONN among other options.
        assert_eq!(listening_tcp(30, 6, 0x0006, 7), Some(7));
        assert_eq!(listening_tcp(2, 6, 0x0002, 8), Some(8));
        // Connected TCP, a Unix listener, UDP, and an unnamed socket.
        assert_eq!(listening_tcp(2, 6, 0x0004, 9), None);
        assert_eq!(listening_tcp(1, 0, 0x0002, 10), None);
        assert_eq!(listening_tcp(2, 17, 0x0002, 11), None);
        assert_eq!(listening_tcp(2, 6, 0x0002, 0), None);
    }

    #[test]
    fn the_tree_stops_at_its_depth_and_size() {
        // 1 → 2 → 3 → 4 → 5: the shell and three levels below it.
        let chain = |pid: u32| if pid < 5 { vec![pid + 1] } else { Vec::new() };
        assert_eq!(tree(&[1], MAX_DEPTH, chain), [1, 2, 3, 4]);
        // The same processes, told by the shell's command.
        assert_eq!(tree(&[2], MAX_DEPTH - 1, chain), [2, 3, 4]);
        // A process with more children than MAX_PROCESSES.
        let wide = |pid: u32| {
            if pid == 1 {
                (2..1000).collect()
            } else {
                Vec::new()
            }
        };
        assert_eq!(tree(&[1], MAX_DEPTH, wide).len(), MAX_PROCESSES);
        let many: Vec<u32> = (1..1000).collect();
        assert_eq!(tree(&many, MAX_DEPTH, |_| Vec::new()).len(), MAX_PROCESSES);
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
        // One judged a server before is one at once, and work once none is held for SETTLE.
        let mut known = Judge::server();
        assert!(known.read(&set(&[3]), at(0)));
        let mut gone = Judge::server();
        assert!(gone.read(&set(&[]), at(0)));
        assert!(!gone.read(&set(&[]), at(5)));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mod live {
        use super::super::*;
        use std::io::{BufRead, BufReader};
        use std::process::{Child, Stdio};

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
            let mut child = vendetta_instance::command("sh")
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
                let _ = vendetta_instance::command("kill")
                    .arg("-9")
                    .arg(pid.to_string())
                    .status();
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
            // Told by the shell's commands, as a harness with no shell process names them: the
            // same verdicts, one listening four levels below the shell included.
            let near = shell(&run(3, "tcp"));
            let far = shell(&run(4, "tcp"));
            let told = [&top, &dev, &deep, &plain, &unix, &near, &far].map(|shell| {
                let commands = commands_listeners(&children(shell.id()));
                assert_eq!(commands, listeners(shell.id()));
                !commands.is_empty()
            });
            for child in [top, dev, deep, plain, unix, near, far] {
                stop(child);
            }
            assert_eq!(
                read,
                [true, true, false, false, false],
                "top, sh → node, deep, plain, unix"
            );
            assert_eq!(told, [true, true, false, false, false, true, false]);
        }
    }
}
