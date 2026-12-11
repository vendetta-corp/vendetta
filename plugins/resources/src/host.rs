//! This host's sampler: CPU, load, memory, and network every 2 s; disks,
//! agents, processes, and a history point every 10 s. Every read is one
//! bounded file or a `statvfs`, in the plugin's watched loop.

use crate::{
    sample::{self, Ticks, Used},
    snapshot::{Disk, HISTORY, History, Snapshot, Usage},
};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    time::Instant,
};

/// An agent this worker lists: its process, title, and project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub pid: u32,
    pub title: String,
    pub project: String,
}

/// The busiest agents and process groups the page lists.
pub const AGENTS: usize = 8;
pub const PROCESSES: usize = 5;
/// Free space two reads of one pool may differ by, written between them.
const SAME_POOL: u64 = 256 * 1024 * 1024;
/// The most processes of one agent's scope read for its memory.
const SCOPE_PROCESSES: usize = 512;

/// Running sums for the 10 s history point being made.
#[derive(Default)]
struct Bucket {
    cpu: (f64, u32),
    memory: (f64, u32),
    rx: (f64, u32),
    tx: (f64, u32),
}

impl Bucket {
    fn add(sum: &mut (f64, u32), value: Option<f64>) {
        if let Some(value) = value {
            sum.0 += value;
            sum.1 += 1;
        }
    }

    fn mean(sum: (f64, u32)) -> Option<f64> {
        (sum.1 > 0).then(|| sum.0 / f64::from(sum.1))
    }
}

#[derive(Default)]
struct Ring {
    cpu: VecDeque<Option<f64>>,
    memory: VecDeque<Option<f64>>,
    rx: VecDeque<Option<f64>>,
    tx: VecDeque<Option<f64>>,
}

impl Ring {
    fn push(&mut self, bucket: &Bucket) {
        for (ring, sum) in [
            (&mut self.cpu, bucket.cpu),
            (&mut self.memory, bucket.memory),
            (&mut self.rx, bucket.rx),
            (&mut self.tx, bucket.tx),
        ] {
            ring.push_back(Bucket::mean(sum));
            while ring.len() > HISTORY {
                ring.pop_front();
            }
        }
    }

    fn history(&self) -> History {
        History {
            cpu: self.cpu.iter().copied().collect(),
            memory: self.memory.iter().copied().collect(),
            rx: self.rx.iter().copied().collect(),
            tx: self.tx.iter().copied().collect(),
        }
    }
}

pub struct Host {
    proc: PathBuf,
    cgroup: PathBuf,
    /// Where container runtimes keep their storage, checked for its filesystem.
    storage: Vec<PathBuf>,
    ticks: Option<(Ticks, Vec<Ticks>)>,
    network: Option<((u64, u64), Instant)>,
    bucket: Bucket,
    /// The last 10 s of CPU, for the nav entry.
    recent: VecDeque<f64>,
    ring: Ring,
    agents_before: HashMap<String, (u64, Instant)>,
    processes_before: HashMap<u32, (u64, String)>,
    processes_at: Option<Instant>,
    page_size: u64,
    clock_ticks: u64,
    pub snapshot: Snapshot,
}

impl Host {
    pub fn new(name: String) -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut storage = vec![
            PathBuf::from("/var/lib/docker"),
            PathBuf::from("/var/lib/containers/storage"),
        ];
        if let Some(home) = &home {
            storage.push(home.join(".local/share/containers/storage"));
            storage.push(home.join(".local/share/docker"));
        }
        // SAFETY: sysconf reads a constant of the system's.
        let (page_size, clock_ticks) = unsafe {
            (
                libc::sysconf(libc::_SC_PAGESIZE),
                libc::sysconf(libc::_SC_CLK_TCK),
            )
        };
        Self {
            snapshot: Snapshot {
                name,
                supported: cfg!(target_os = "linux"),
                os: std::env::consts::OS.into(),
                ..Snapshot::default()
            },
            proc: PathBuf::from("/proc"),
            cgroup: sample::cgroup_root(),
            storage,
            ticks: None,
            network: None,
            bucket: Bucket::default(),
            recent: VecDeque::new(),
            ring: Ring::default(),
            agents_before: HashMap::new(),
            processes_before: HashMap::new(),
            processes_at: None,
            page_size: page_size.max(1) as u64,
            clock_ticks: clock_ticks.max(1) as u64,
        }
    }

    fn read(&self, name: &str) -> Option<String> {
        sample::read(self.proc.join(name))
    }

    /// The 2 s sample: CPU, load, uptime, memory, network.
    pub fn sample(&mut self) {
        if !self.snapshot.supported {
            return;
        }
        let snapshot = &mut self.snapshot;
        if let Some(stat) = sample::read(self.proc.join("stat")) {
            let (all, cores) = sample::cpu_ticks(&stat);
            if let Some(all) = all {
                if let Some((before, before_cores)) = &self.ticks {
                    snapshot.cpu = all.busy_since(*before);
                    if before_cores.len() == cores.len() {
                        snapshot.per_core = cores
                            .iter()
                            .zip(before_cores)
                            .map(|(now, then)| now.busy_since(*then).unwrap_or(0.0))
                            .collect();
                    }
                }
                snapshot.cores = cores.len() as u32;
                self.ticks = Some((all, cores));
            }
        }
        if let Some(load) = sample::read(self.proc.join("loadavg")).and_then(|t| sample::load(&t)) {
            snapshot.load = load;
        }
        if let Some(up) = sample::read(self.proc.join("uptime")).and_then(|t| sample::uptime(&t)) {
            snapshot.uptime_s = up;
        }
        if let Some((memory, swap)) =
            sample::read(self.proc.join("meminfo")).and_then(|t| sample::memory(&t))
        {
            snapshot.memory = Some(memory);
            snapshot.swap = Some(swap);
        }
        if let Some(dev) = sample::read(self.proc.join("net/dev")) {
            let now = Instant::now();
            let bytes = sample::network(&dev, sample::physical_interface);
            if let Some(((rx, tx), then)) = self.network {
                let seconds = now.duration_since(then).as_secs_f64().max(0.001);
                snapshot.rx = Some(bytes.0.saturating_sub(rx) as f64 / seconds);
                snapshot.tx = Some(bytes.1.saturating_sub(tx) as f64 / seconds);
            }
            self.network = Some((bytes, now));
        }
        if let Some(cpu) = snapshot.cpu {
            self.recent.push_back(cpu);
            while self.recent.len() > 5 {
                self.recent.pop_front();
            }
            snapshot.cpu_avg = Some(self.recent.iter().sum::<f64>() / self.recent.len() as f64);
        }
        Bucket::add(&mut self.bucket.cpu, snapshot.cpu);
        Bucket::add(&mut self.bucket.memory, snapshot.memory.map(Used::share));
        Bucket::add(&mut self.bucket.rx, snapshot.rx);
        Bucket::add(&mut self.bucket.tx, snapshot.tx);
    }

    /// The 10 s pass: a history point, disks, agents, processes.
    pub fn slow(&mut self, agents: Option<&[Agent]>) {
        if !self.snapshot.supported {
            return;
        }
        self.ring.push(&std::mem::take(&mut self.bucket));
        self.snapshot.history = self.ring.history();
        self.snapshot.disks = self.disks();
        if let Some(agents) = agents {
            self.snapshot.agents = Some(self.agents(agents));
        }
        self.snapshot.processes = self.processes();
    }

    /// `/`, `/home`, and the runtimes' storage, once per filesystem, each
    /// named by its mount point.
    fn disks(&self) -> Vec<Disk> {
        let mounts = self.read("self/mounts").unwrap_or_default();
        let mut disks: Vec<(u64, Disk)> = Vec::new();
        let wanted = [PathBuf::from("/"), PathBuf::from("/home")]
            .into_iter()
            .map(|path| (path, false))
            .chain(self.storage.iter().map(|path| (path.clone(), true)));
        for (path, containers) in wanted {
            if !path.exists() {
                continue;
            }
            let Some((free, total, device)) = sample::filesystem(&path) else {
                continue;
            };
            if total == 0 {
                continue;
            }
            // One filesystem: the same device, or one pool's subvolumes (btrfs
            // gives each its own device), which share its size and free space.
            if let Some((_, disk)) = disks.iter_mut().find(|(d, disk)| {
                *d == device || (disk.total == total && disk.free.abs_diff(free) < SAME_POOL)
            }) {
                disk.containers |= containers;
                continue;
            }
            disks.push((
                device,
                Disk {
                    mount: mount_point(&path, &mounts),
                    free,
                    total,
                    containers,
                },
            ));
        }
        disks.into_iter().map(|(_, disk)| disk).collect()
    }

    /// Each agent's scope's CPU and memory; an agent in no scope is left out.
    fn agents(&mut self, agents: &[Agent]) -> Vec<Usage> {
        let now = Instant::now();
        let cores = f64::from(self.snapshot.cores.max(1));
        let mut seen = HashMap::new();
        let mut rows = Vec::new();
        for agent in agents {
            let Some(cgroup) = self.read(&format!("{}/cgroup", agent.pid)) else {
                continue;
            };
            let Some(scope) = sample::cgroup_path(&cgroup).and_then(sample::agent_scope) else {
                continue;
            };
            let folder = self.cgroup.join(scope.trim_start_matches('/'));
            let Some(usec) =
                sample::read(folder.join("cpu.stat")).and_then(|t| sample::cgroup_cpu_usec(&t))
            else {
                continue;
            };
            // Resident memory of its processes, as the process table counts it:
            // `memory.current` leaves out what each charged before the move.
            let memory = self.resident(&folder);
            let cpu = self
                .agents_before
                .get(scope)
                .map(|(before, then)| {
                    let seconds = now.duration_since(*then).as_secs_f64().max(0.001);
                    usec.saturating_sub(*before) as f64 / 1e6 / seconds / cores
                })
                .unwrap_or(0.0);
            seen.insert(scope.to_owned(), (usec, now));
            rows.push(Usage {
                name: agent.title.clone(),
                project: agent.project.clone(),
                cpu: cpu.clamp(0.0, 1.0),
                memory,
            });
        }
        self.agents_before = seen;
        busiest(rows, AGENTS)
    }

    /// The resident bytes of a cgroup's processes, at most [`SCOPE_PROCESSES`] of them.
    fn resident(&self, folder: &Path) -> u64 {
        let procs = sample::read(folder.join("cgroup.procs")).unwrap_or_default();
        procs
            .lines()
            .take(SCOPE_PROCESSES)
            .filter_map(|pid| sample::read(self.proc.join(pid.trim()).join("statm")))
            .filter_map(|statm| sample::statm_resident(&statm))
            .map(|pages| pages * self.page_size)
            .sum()
    }

    /// The busiest process groups by name, from every `/proc/PID/stat`.
    fn processes(&mut self) -> Vec<Usage> {
        let now = Instant::now();
        let seconds = self
            .processes_at
            .map(|then| now.duration_since(then).as_secs_f64().max(0.001));
        let cores = f64::from(self.snapshot.cores.max(1));
        let mut seen = HashMap::new();
        let mut groups: HashMap<String, Usage> = HashMap::new();
        for entry in std::fs::read_dir(&self.proc)
            .into_iter()
            .flatten()
            .flatten()
        {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            let Some(stat) = sample::read(entry.path().join("stat"))
                .and_then(|text| sample::process_stat(&text))
            else {
                continue;
            };
            let cpu = match (seconds, self.processes_before.get(&pid)) {
                (Some(seconds), Some((before, name))) if *name == stat.name => {
                    stat.ticks.saturating_sub(*before) as f64
                        / self.clock_ticks as f64
                        / seconds
                        / cores
                }
                _ => 0.0,
            };
            let group = groups.entry(stat.name.clone()).or_insert_with(|| Usage {
                name: stat.name.clone(),
                ..Usage::default()
            });
            group.cpu += cpu;
            group.memory += stat.rss_pages * self.page_size;
            seen.insert(pid, (stat.ticks, stat.name));
        }
        self.processes_before = seen;
        self.processes_at = Some(now);
        if seconds.is_none() {
            return Vec::new();
        }
        busiest(groups.into_values().collect(), PROCESSES)
    }
}

/// The `limit` busiest by CPU, then memory, then name.
fn busiest(mut rows: Vec<Usage>, limit: usize) -> Vec<Usage> {
    rows.sort_by(|a, b| {
        b.cpu
            .total_cmp(&a.cpu)
            .then(b.memory.cmp(&a.memory))
            .then(a.name.cmp(&b.name))
    });
    rows.truncate(limit);
    rows
}

/// The mount point a path is on: the longest mount in `/proc/self/mounts`
/// that holds it.
pub fn mount_point(path: &Path, mounts: &str) -> String {
    mounts
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        // Spaces in a mount point are written \040.
        .map(|mount| mount.replace("\\040", " "))
        .filter(|mount| path.starts_with(mount))
        .max_by_key(String::len)
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_named_by_the_mount_holding_it() {
        let mounts = "/dev/nvme1n1p2 / btrfs rw 0 0\n\
            /dev/nvme1n1p2 /home btrfs rw 0 0\n\
            tmpfs /tmp tmpfs rw 0 0\n\
            /dev/sdb1 /mnt/big\\040disk ext4 rw 0 0\n";
        assert_eq!(
            mount_point(Path::new("/home/me/.local/share"), mounts),
            "/home"
        );
        assert_eq!(mount_point(Path::new("/var/lib/docker"), mounts), "/");
        assert_eq!(
            mount_point(Path::new("/mnt/big disk/x"), mounts),
            "/mnt/big disk"
        );
        assert_eq!(mount_point(Path::new("/x"), ""), "/x");
    }

    #[test]
    fn the_busiest_come_first_and_are_cut() {
        let usage = |name: &str, cpu: f64, memory: u64| Usage {
            name: name.into(),
            project: String::new(),
            cpu,
            memory,
        };
        let rows = busiest(
            vec![usage("a", 0.1, 5), usage("b", 0.3, 1), usage("c", 0.1, 9)],
            2,
        );
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["b", "c"]);
    }

    #[test]
    fn this_host_reads_its_own_figures() {
        if !cfg!(target_os = "linux") {
            return;
        }
        let mut host = Host::new("here".into());
        host.sample();
        host.slow(Some(&[]));
        // Until the CPU's clock ticks on, so the next sample has time between.
        let total = || {
            sample::cpu_ticks(&std::fs::read_to_string("/proc/stat").unwrap())
                .0
                .unwrap()
                .total
        };
        let first = total();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while total() == first {
            assert!(
                std::time::Instant::now() < deadline,
                "the CPU ticks stood still"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        host.sample();
        host.slow(Some(&[]));
        let s = &host.snapshot;
        assert!(s.cores > 0);
        assert!(s.cpu.is_some());
        assert!(s.memory.is_some_and(|m| m.total > 0));
        assert!(s.disks.iter().any(|d| d.mount == "/"));
        let mounts: Vec<&str> = s.disks.iter().map(|d| d.mount.as_str()).collect();
        eprintln!("disks: {mounts:?}");
        assert!(
            !s.disks
                .windows(2)
                .any(|w| w[0].total == w[1].total && w[0].free == w[1].free),
            "one pool listed twice: {mounts:?}"
        );
        assert_eq!(s.history.cpu.len(), 2);
        assert_eq!(s.agents, Some(Vec::new()));
        assert!(!s.processes.is_empty());
    }
}
