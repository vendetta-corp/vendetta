//! Reading this host: parsers over the text of `/proc` and cgroup v2 files,
//! each a pure function so the tests feed them fixtures, and the readers that
//! give them each file, bounded to what the parse needs.

use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// The most of one `/proc` or cgroup file read: every file here is far smaller,
/// `/proc/stat` on a large machine included.
const MAX_FILE: u64 = 256 * 1024;

/// A file's text, at most [`MAX_FILE`] bytes; none when it cannot be read.
pub fn read(path: impl AsRef<Path>) -> Option<String> {
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_FILE)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// CPU time in clock ticks: busy and all, for one `cpu` line of `/proc/stat`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ticks {
    pub busy: u64,
    pub total: u64,
}

impl Ticks {
    /// The busy share between `earlier` and this, 0 to 1; none without time between.
    pub fn busy_since(self, earlier: Ticks) -> Option<f64> {
        let total = self.total.checked_sub(earlier.total)?;
        let busy = self.busy.checked_sub(earlier.busy)?;
        (total > 0).then(|| (busy as f64 / total as f64).clamp(0.0, 1.0))
    }
}

/// `/proc/stat`'s `cpu` line, then each core's in order.
pub fn cpu_ticks(stat: &str) -> (Option<Ticks>, Vec<Ticks>) {
    let mut all = None;
    let mut cores = Vec::new();
    for line in stat.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else { continue };
        if !name.starts_with("cpu") {
            continue;
        }
        let values: Vec<u64> = parts.filter_map(|v| v.parse().ok()).collect();
        if values.len() < 4 {
            continue;
        }
        // user nice system idle iowait irq softirq steal (guest is in user).
        let idle = values[3] + values.get(4).copied().unwrap_or(0);
        let total: u64 = values.iter().take(8).sum();
        let ticks = Ticks {
            busy: total.saturating_sub(idle),
            total,
        };
        if name == "cpu" {
            all = Some(ticks);
        } else {
            cores.push(ticks);
        }
    }
    (all, cores)
}

/// `/proc/loadavg`'s three averages.
pub fn load(text: &str) -> Option<[f64; 3]> {
    let mut parts = text.split_whitespace().map(|v| v.parse::<f64>().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

/// `/proc/uptime`'s seconds.
pub fn uptime(text: &str) -> Option<u64> {
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    Some(seconds as u64)
}

/// Used and total bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Used {
    pub used: u64,
    pub total: u64,
}

impl Used {
    pub fn share(self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (self.used as f64 / self.total as f64).clamp(0.0, 1.0)
        }
    }
}

/// Memory (total less what is available) and swap from `/proc/meminfo`.
pub fn memory(text: &str) -> Option<(Used, Used)> {
    let fields: HashMap<&str, u64> = text
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let kib: u64 = rest.split_whitespace().next()?.parse().ok()?;
            Some((name, kib * 1024))
        })
        .collect();
    let total = *fields.get("MemTotal")?;
    let available = *fields.get("MemAvailable")?;
    let swap_total = fields.get("SwapTotal").copied().unwrap_or(0);
    let swap_free = fields.get("SwapFree").copied().unwrap_or(0);
    Some((
        Used {
            used: total.saturating_sub(available),
            total,
        },
        Used {
            used: swap_total.saturating_sub(swap_free),
            total: swap_total,
        },
    ))
}

/// Bytes received and sent so far by the interfaces `physical` keeps, from `/proc/net/dev`.
pub fn network(text: &str, physical: impl Fn(&str) -> bool) -> (u64, u64) {
    text.lines()
        .skip(2)
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let name = name.trim();
            if !physical(name) {
                return None;
            }
            let values: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|v| v.parse().ok())
                .collect();
            Some((*values.first()?, *values.get(8)?))
        })
        .fold((0, 0), |(rx, tx), (r, t)| (rx + r, tx + t))
}

/// Whether an interface is a real one: it has a device behind it, and is no
/// bridge, tunnel, or container pair, whatever its driver says.
pub fn physical_interface(name: &str) -> bool {
    const VIRTUAL: &[&str] = &[
        "lo",
        "veth",
        "br-",
        "docker",
        "virbr",
        "podman",
        "cni",
        "flannel",
        "tun",
        "tap",
        "wg",
        "tailscale",
        "vnet",
        "zt",
    ];
    !VIRTUAL.iter().any(|prefix| name.starts_with(prefix))
        && Path::new("/sys/class/net")
            .join(name)
            .join("device")
            .exists()
}

/// One process's figures from `/proc/PID/stat`: its name, CPU ticks so far,
/// and resident pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessStat {
    pub name: String,
    pub ticks: u64,
    pub rss_pages: u64,
}

pub fn process_stat(text: &str) -> Option<ProcessStat> {
    // The name is in parentheses and may hold spaces or parentheses itself.
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let name = text.get(open + 1..close)?.to_owned();
    let rest: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    // After the name: state is field 3, utime 14, stime 15, rss 24.
    let field = |n: usize| rest.get(n - 3).and_then(|v| v.parse::<u64>().ok());
    Some(ProcessStat {
        name,
        ticks: field(14)? + field(15)?,
        rss_pages: field(24)?,
    })
}

/// Resident pages from `/proc/PID/statm`, its second figure.
pub fn statm_resident(text: &str) -> Option<u64> {
    text.split_whitespace().nth(1)?.parse().ok()
}

/// The cgroup v2 path a process runs in, from `/proc/PID/cgroup`.
pub fn cgroup_path(text: &str) -> Option<&str> {
    text.lines().find_map(|line| line.strip_prefix("0::"))
}

/// The agent scope a cgroup path is in: the `vendetta-agent-*.scope` part of
/// its path, as far as it.
pub fn agent_scope(path: &str) -> Option<&str> {
    let start = path.find("/vendetta-agent-")?;
    let end = path[start..].find(".scope")? + start + ".scope".len();
    Some(&path[..end])
}

/// `cpu.stat`'s `usage_usec`.
pub fn cgroup_cpu_usec(text: &str) -> Option<u64> {
    text.lines()
        .find_map(|line| line.strip_prefix("usage_usec "))?
        .trim()
        .parse()
        .ok()
}

/// Where the cgroup v2 tree is mounted.
pub fn cgroup_root() -> PathBuf {
    PathBuf::from("/sys/fs/cgroup")
}

/// A filesystem's free and total bytes, and its device, by `statvfs`.
#[cfg(unix)]
pub fn filesystem(path: &Path) -> Option<(u64, u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `name` is a NUL-terminated path and `stat` a valid out pointer.
    if unsafe { libc::statvfs(name.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let block = stat.f_frsize as u64;
    let device = std::fs::metadata(path)
        .ok()
        .map(|m| std::os::unix::fs::MetadataExt::dev(&m))?;
    Some((
        stat.f_bavail as u64 * block,
        stat.f_blocks as u64 * block,
        device,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "cpu  100 0 50 800 50 0 0 0 0 0\n\
        cpu0 60 0 30 400 10 0 0 0 0 0\n\
        cpu1 40 0 20 400 40 0 0 0 0 0\n\
        intr 1 2 3\nctxt 99\n";

    #[test]
    fn cpu_lines_give_busy_and_total_ticks_without_iowait_as_busy() {
        let (all, cores) = cpu_ticks(STAT);
        assert_eq!(
            all,
            Some(Ticks {
                busy: 150,
                total: 1000
            })
        );
        assert_eq!(cores.len(), 2);
        assert_eq!(
            cores[1],
            Ticks {
                busy: 60,
                total: 500
            }
        );
        let later = Ticks {
            busy: 250,
            total: 1200,
        };
        assert_eq!(later.busy_since(all.unwrap()), Some(0.5));
        assert_eq!(all.unwrap().busy_since(all.unwrap()), None);
        // A counter that went back (a hotplugged core) reads as nothing.
        assert_eq!(all.unwrap().busy_since(later), None);
    }

    #[test]
    fn loadavg_uptime_and_meminfo_parse() {
        assert_eq!(load("1.20 0.90 0.80 2/1234 5678\n"), Some([1.2, 0.9, 0.8]));
        assert_eq!(load("garbage"), None);
        assert_eq!(uptime("273600.51 1000000.00\n"), Some(273_600));
        let meminfo = "MemTotal:       32000000 kB\nMemFree:  1000 kB\n\
            MemAvailable:   12000000 kB\nSwapTotal: 8000000 kB\nSwapFree: 6000000 kB\n";
        let (mem, swap) = memory(meminfo).unwrap();
        assert_eq!(mem.used, 20_000_000 * 1024);
        assert_eq!(mem.total, 32_000_000 * 1024);
        assert!((mem.share() - 0.625).abs() < 1e-9);
        assert_eq!(swap.used, 2_000_000 * 1024);
        assert_eq!(memory("MemTotal: 1 kB\n"), None);
        assert_eq!(Used::default().share(), 0.0);
    }

    #[test]
    fn network_sums_the_physical_interfaces_only() {
        let dev = "Inter-|   Receive |  Transmit\n face |bytes packets ...\n\
            lo: 500 5 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n\
            enp5s0: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n\
            wlan0: 300 3 0 0 0 0 0 0 400 4 0 0 0 0 0 0\n\
            veth12: 9999 1 0 0 0 0 0 0 9999 1 0 0 0 0 0 0\n";
        let kept = |name: &str| name == "enp5s0" || name == "wlan0";
        assert_eq!(network(dev, kept), (1300, 2400));
        assert!(!physical_interface("lo"));
        assert!(!physical_interface("veth1234"));
        assert!(!physical_interface("tailscale0"));
    }

    #[test]
    fn a_process_name_may_hold_spaces_and_parentheses() {
        let stat = "4242 (Web Content (x)) S 1 2 3 0 -1 0 0 0 0 0 150 50 0 0 20 0 30 0 \
            1000 123456789 2048 18446744073709551615";
        assert_eq!(
            process_stat(stat),
            Some(ProcessStat {
                name: "Web Content (x)".into(),
                ticks: 200,
                rss_pages: 2048
            })
        );
        assert_eq!(process_stat("4242 (short) S 1"), None);
    }

    #[test]
    fn an_agent_scope_is_found_in_its_cgroup_path_and_read() {
        let cgroup = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/\
            vendetta-agent-0000abcd-42-1234.scope\n";
        let path = cgroup_path(cgroup).unwrap();
        assert_eq!(
            agent_scope(path),
            Some(
                "/user.slice/user-1000.slice/user@1000.service/app.slice/\
                vendetta-agent-0000abcd-42-1234.scope"
            )
        );
        // A process deeper inside, as a test the agent ran, is the agent's.
        assert!(agent_scope(&format!("{path}/sub")).is_some());
        assert_eq!(
            agent_scope("/user.slice/user-1000.slice/session-2.scope"),
            None
        );
        assert_eq!(
            cgroup_cpu_usec("usage_usec 123456\nuser_usec 100000\nsystem_usec 23456\n"),
            Some(123_456)
        );
        assert_eq!(statm_resident("12345 678 90 1 0 2 0\n"), Some(678));
        assert_eq!(statm_resident("12345"), None);
    }
}
