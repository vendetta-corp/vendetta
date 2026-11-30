//! `[launch.scope]`: each agent Vendetta starts runs in its own systemd user scope
//! with its limits, and the worker stops a scope once its agent has exited, so
//! what the agent left behind, `setsid` daemons too, goes with it. The scope's
//! first process writes its pid to `$STATE/agent-scopes/UNIT` before it execs
//! the agent: the scope's agent is that pid while it is still in the scope.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub(crate) enabled: bool,
    /// systemd's `CPUWeight` (1–10000; the desktop's apps have 100).
    pub(crate) cpu_weight: u32,
    /// systemd's `IOWeight` (1–10000).
    pub(crate) io_weight: u32,
    /// The most processes and threads at once.
    pub(crate) tasks_max: u32,
    /// Above this the kernel reclaims the agent's memory hard: bytes with
    /// K, M, G or T, a percentage of the machine's memory, or "infinity".
    pub(crate) memory_high: String,
    /// The kernel kills inside the scope past this.
    pub(crate) memory_max: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            cpu_weight: 50,
            io_weight: 50,
            tasks_max: 4096,
            memory_high: "20%".into(),
            memory_max: "30%".into(),
        }
    }
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    ensure!(
        (1..=10_000).contains(&settings.cpu_weight) && (1..=10_000).contains(&settings.io_weight),
        "launch.scope weights must be 1–10000"
    );
    ensure!(
        settings.tasks_max >= 16,
        "launch.scope.tasks_max must be at least 16"
    );
    for (name, value) in [
        ("memory_high", &settings.memory_high),
        ("memory_max", &settings.memory_max),
    ] {
        ensure!(
            memory(value),
            "launch.scope.{name} must be bytes with K, M, G or T, a percentage, or \"infinity\""
        );
    }
    Ok(())
}

fn memory(value: &str) -> bool {
    if value == "infinity" {
        return true;
    }
    if let Some(percent) = value.strip_suffix('%') {
        return percent
            .parse::<f64>()
            .is_ok_and(|percent| percent > 0.0 && percent <= 100.0)
            && percent
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.');
    }
    let digits = value.trim_end_matches(['K', 'M', 'G', 'T']);
    value.len() - digits.len() <= 1
        && !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && digits.parse::<u64>().is_ok_and(|bytes| bytes > 0)
}

static CONFIGURATION: crate::config::Live<Settings> = crate::config::Live::new();

/// Set at startup, and again when the worker reloads its config. Until then
/// (unit tests) launches run bare.
pub(crate) fn configure(settings: &Settings) {
    CONFIGURATION.set(settings.clone());
}

/// The scopes' names: this state folder's, so an owned test worker never
/// stops the owner's agents' scopes, nor theirs it.
fn prefix() -> String {
    // FNV-1a: stable across builds, unlike `DefaultHasher`.
    let path = vendetta_protocol::state_directory();
    let hash = path
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("vendetta-agent-{:08x}-", hash as u32)
}

fn unit() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    format!(
        "{}{}-{nanos:08x}-{}.scope",
        prefix(),
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    )
}

fn properties(settings: &Settings) -> Vec<String> {
    vec![
        format!("CPUWeight={}", settings.cpu_weight),
        format!("IOWeight={}", settings.io_weight),
        format!("TasksMax={}", settings.tasks_max),
        format!("MemoryHigh={}", settings.memory_high),
        format!("MemoryMax={}", settings.memory_max),
        // What ignores SIGTERM when the scope stops is killed after this.
        "TimeoutStopSec=10s".into(),
    ]
}

/// `systemd-run` placing what follows in a new scope `unit` with `settings`'
/// limits, then `sh` writing its pid to `marker`. Both exec the command, so the
/// agent keeps the pane's process and that pid.
fn scoped(
    program: &Path,
    unit: &str,
    marker: &Path,
    settings: &Settings,
    command: &[&str],
) -> Vec<String> {
    let mut out = vec![
        program.display().to_string(),
        "--user".into(),
        "--scope".into(),
        "--quiet".into(),
        "--collect".into(),
        format!("--slice={SLICE}"),
        format!("--unit={unit}"),
        "--description=Vendetta agent".into(),
        // The agent's arguments are its own: never `$VAR`-expanded.
        "--expand-environment=no".into(),
    ];
    for property in properties(settings) {
        out.extend(["-p".into(), property]);
    }
    out.extend([
        "--".into(),
        "/bin/sh".into(),
        "-c".into(),
        r#"read -r pid rest < /proc/self/stat && echo "$pid" > "$0" && exec "$@""#.into(),
        marker.display().to_string(),
    ]);
    out.extend(command.iter().map(|arg| (*arg).to_owned()));
    out
}

/// Where each scope's first process writes its pid.
fn markers() -> PathBuf {
    vendetta_protocol::state_directory().join("agent-scopes")
}

const SLICE: &str = "app.slice";

/// `command` in its own scope, or unchanged when scopes are off or systemd's
/// user manager cannot make one; that is logged.
pub(crate) fn wrap(command: &[&str]) -> Vec<String> {
    let bare = || command.iter().map(|arg| (*arg).to_owned()).collect();
    let Some(settings) = CONFIGURATION.get() else {
        return bare();
    };
    // macOS has no systemd: nothing to say.
    if !settings.enabled || !cfg!(target_os = "linux") {
        return bare();
    }
    match available(settings) {
        Ok(program) => {
            let unit = unit();
            scoped(&program, &unit, &markers().join(&unit), settings, command)
        }
        Err(reason) => {
            eprintln!("Agent starts without its own systemd scope: {reason}");
            bare()
        }
    }
}

/// `systemd-run`, once a probe made a scope with these limits: a launch must
/// never die on a scope it cannot get. A success is remembered per limits; a
/// failure is probed again at the next launch.
#[cfg(target_os = "linux")]
fn available(settings: &Settings) -> Result<PathBuf, String> {
    type Probed = Option<(Vec<String>, Result<PathBuf, String>)>;
    static PROBED: std::sync::Mutex<Probed> = std::sync::Mutex::new(None);
    let properties = properties(settings);
    let mut probed = PROBED.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some((seen, result)) = probed.as_ref()
        && *seen == properties
    {
        return result.clone();
    }
    let result = probe(settings);
    if result.is_ok() {
        *probed = Some((properties, result.clone()));
    }
    result
}

#[cfg(not(target_os = "linux"))]
fn available(_: &Settings) -> Result<PathBuf, String> {
    Err("systemd scopes are Linux's".into())
}

#[cfg(target_os = "linux")]
fn probe(settings: &Settings) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let program = std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|directory| directory.join("systemd-run"))
                .find(|candidate| candidate.is_file())
        })
        .ok_or("systemd-run is not installed")?;
    let folder = markers();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(|error| format!("cannot make {}: {error}", folder.display()))?;
    let unit = unit();
    let marker = folder.join(&unit);
    let argv = scoped(&program, &unit, &marker, settings, &["true"]);
    let mut probe = Command::new(&argv[0]);
    probe
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let result = bounded(&mut probe, PROBE_LIMIT);
    let _ = std::fs::remove_file(&marker);
    match result {
        Ok(true) => Ok(program),
        Ok(false) => Err("systemd's user manager refused a scope".into()),
        Err(error) => Err(format!("systemd's user manager did not answer: {error:#}")),
    }
}

const PROBE_LIMIT: Duration = Duration::from_secs(5);

/// Run `command` to its end, killing it past `limit`: whether it succeeded.
fn bounded(command: &mut Command, limit: Duration) -> Result<bool> {
    let mut child = command.spawn()?;
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("timed out after {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

const SWEEP: Duration = Duration::from_secs(5);
/// A marker whose scope is not there (never made, or gone) is removed after this.
const STALE: Duration = Duration::from_secs(60);

/// The worker's sweep: every few seconds, stop each of its scopes whose
/// agent has exited.
#[cfg(target_os = "linux")]
pub(crate) fn start() -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("agent-scopes".into())
        .spawn(|| {
            let heartbeat =
                vendetta_protocol::Heartbeat::new("Agent scopes", Duration::from_secs(60));
            let every = crate::worker::timer("SCOPE_SWEEP", SWEEP);
            let mut stopping = std::collections::BTreeSet::new();
            loop {
                heartbeat.beat();
                if let Some(base) = slice_folder() {
                    sweep(&base, &markers(), &prefix(), &mut stopping, stop);
                }
                std::thread::sleep(every);
            }
        })
        .map(drop)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn start() -> std::io::Result<()> {
    Ok(())
}

/// The cgroup folder of the user manager's `app.slice`, where the scopes are.
#[cfg(target_os = "linux")]
fn slice_folder() -> Option<PathBuf> {
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let folder = PathBuf::from(format!(
        "/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/{SLICE}"
    ));
    folder.is_dir().then_some(folder)
}

/// Whether `pid` is a process in the cgroup named `unit`.
fn inside(pid: u32, unit: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/cgroup")).is_ok_and(|groups| {
        groups
            .lines()
            .filter_map(|line| line.strip_prefix("0::"))
            .any(|path| path.rsplit('/').next() == Some(unit))
    })
}

/// One pass over `base`'s scopes named `prefix`…: stop each whose marked
/// agent is no longer in it, and remove markers of scopes long gone.
fn sweep(
    base: &Path,
    markers: &Path,
    prefix: &str,
    stopping: &mut std::collections::BTreeSet<String>,
    mut stop: impl FnMut(&str),
) {
    let mut present = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(prefix) || !name.ends_with(".scope") {
            continue;
        }
        let left = std::fs::read_to_string(entry.path().join("cgroup.procs"))
            .unwrap_or_default()
            .lines()
            .count();
        if left == 0 {
            continue;
        }
        present.insert(name.clone());
        // No marker yet: the scope's first process has still to write it.
        let Some(root) = std::fs::read_to_string(markers.join(&name))
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
        else {
            continue;
        };
        if inside(root, &name) {
            continue;
        }
        if stopping.insert(name.clone()) {
            eprintln!(
                "Agent scopes: {name}'s agent has exited; stopping {left} process(es) it left"
            );
        }
        stop(&name);
    }
    stopping.retain(|name| present.contains(name));
    for entry in std::fs::read_dir(markers).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age > STALE));
        if name.starts_with(prefix) && !present.contains(&name) && old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn stop(unit: &str) {
    let mut command = Command::new("systemctl");
    command
        .args(["--user", "stop", "--no-block", unit])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Err(error) = bounded(&mut command, PROBE_LIMIT) {
        eprintln!("Agent scopes: could not stop {unit}: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_bad_limits_are_refused() {
        validate(&Settings::default()).unwrap();
        for value in ["8G", "512M", "1073741824", "35%", "12.5%", "infinity"] {
            assert!(memory(value), "{value}");
        }
        for value in ["", "8GB", "0", "%", "120%", "-1G", "8 G", "lots"] {
            assert!(!memory(value), "{value}");
        }
        let weight = Settings {
            cpu_weight: 0,
            ..Settings::default()
        };
        assert!(validate(&weight).is_err());
        let tasks = Settings {
            tasks_max: 1,
            ..Settings::default()
        };
        assert!(validate(&tasks).is_err());
    }

    #[test]
    fn a_scoped_launch_execs_the_command_under_the_limits() {
        let argv = scoped(
            Path::new("/usr/bin/systemd-run"),
            "vendetta-agent-x-1.scope",
            Path::new("/state/agent-scopes/vendetta-agent-x-1.scope"),
            &Settings::default(),
            &["env", "--", "A=1", "claude", "--x"],
        );
        let at = argv.iter().position(|arg| arg == "--").unwrap();
        assert_eq!(
            &argv[at + 1..],
            [
                "/bin/sh",
                "-c",
                r#"read -r pid rest < /proc/self/stat && echo "$pid" > "$0" && exec "$@""#,
                "/state/agent-scopes/vendetta-agent-x-1.scope",
                "env",
                "--",
                "A=1",
                "claude",
                "--x"
            ]
        );
        for expected in [
            "--user",
            "--scope",
            "--unit=vendetta-agent-x-1.scope",
            "MemoryMax=30%",
            "MemoryHigh=20%",
            "TasksMax=4096",
            "CPUWeight=50",
            "IOWeight=50",
        ] {
            assert!(argv[..at].iter().any(|arg| arg == expected), "{expected}");
        }
    }

    #[test]
    fn unconfigured_launches_run_bare() {
        assert_eq!(wrap(&["claude", "--x"]), ["claude", "--x"]);
    }

    #[test]
    fn a_sweep_stops_only_its_own_scopes_whose_agent_left() {
        let base = tempfile::tempdir().unwrap();
        let markers = tempfile::tempdir().unwrap();
        let me = std::process::id();
        let scope = |name: &str, pids: &[u32], root: Option<u32>| {
            let folder = base.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            let procs: String = pids.iter().map(|pid| format!("{pid}\n")).collect();
            std::fs::write(folder.join("cgroup.procs"), procs).unwrap();
            if let Some(root) = root {
                std::fs::write(markers.path().join(name), format!("{root}\n")).unwrap();
            }
        };
        // This process is in none of these: each marked agent has left.
        scope("vendetta-agent-t-gone.scope", &[me], Some(me));
        scope("vendetta-agent-t-unmarked.scope", &[me], None);
        scope("vendetta-agent-other-gone.scope", &[me], Some(me));
        scope("vendetta-agent-t-empty.scope", &[], Some(me));
        std::fs::write(markers.path().join("vendetta-agent-t-stray.scope"), "1").unwrap();
        let mut stopping = Default::default();
        let mut stopped = Vec::new();
        for _ in 0..2 {
            sweep(
                base.path(),
                markers.path(),
                "vendetta-agent-t-",
                &mut stopping,
                |unit: &str| stopped.push(unit.to_owned()),
            );
        }
        // Stopped again on each pass until systemd has removed it.
        assert_eq!(
            stopped,
            ["vendetta-agent-t-gone.scope", "vendetta-agent-t-gone.scope"]
        );
        assert_eq!(
            stopping.iter().collect::<Vec<_>>(),
            ["vendetta-agent-t-gone.scope"]
        );
        // A fresh stray marker stays; only old ones go.
        assert!(markers.path().join("vendetta-agent-t-stray.scope").exists());
    }

    #[test]
    fn a_process_is_inside_only_its_own_cgroup() {
        let me = std::process::id();
        let own = std::fs::read_to_string("/proc/self/cgroup").unwrap();
        let own = own
            .lines()
            .find_map(|line| line.strip_prefix("0::"))
            .and_then(|path| path.rsplit('/').next())
            .unwrap()
            .to_owned();
        assert!(inside(me, &own));
        assert!(!inside(me, "vendetta-agent-t-gone.scope"));
        assert!(!inside(u32::MAX, &own));
    }
}
