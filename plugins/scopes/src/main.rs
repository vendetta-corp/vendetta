//! Agent scopes, supervised by the worker: each agent process the worker tells
//! of (`agent_started`) moves, with what it has started so far, into a transient
//! systemd user scope with `[plugins.scopes]`' limits, and when it exits
//! (`agent_exited`) the scope stops, taking what it left behind, `setsid`
//! daemons too. The command an agent runs is never changed: its process moves
//! once started. Scopes are named for the worker's state directory, so a test
//! worker's never touch the owner's. Without systemd's user manager (macOS, or
//! none running) it says so once and does nothing.
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashSet,
    os::unix::process::CommandExt,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use vendetta_plugin_rt::checked_table;
use vendetta_protocol::{AgentLifecycle, Event, Topic};
use vendetta_protocol_rt::{Client, Heartbeat, process};

/// The longest one call to systemd may take.
const CALL_LIMIT: Duration = Duration::from_secs(5);
/// How often scopes whose agent is gone are looked for, in case an exit went
/// unheard (this plugin restarting, a resync).
const SWEEP: Duration = Duration::from_secs(60);
/// The slice a scope goes in when its agent's own cannot be read.
const SLICE: &str = "app.slice";

/// Each agent in a systemd user scope of its own, with CPU, IO, task, and memory limits.
#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// An agent's share of CPU time, systemd's `CPUWeight`: 1 to 10000; the
    /// desktop's apps have 100.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 1, max = 10000))]
    cpu_weight: u64,
    /// An agent's share of disk IO, systemd's `IOWeight`: 1 to 10000.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 1, max = 10000))]
    io_weight: u64,
    /// The most processes and threads an agent runs at once, at least 16.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 16))]
    tasks_max: u64,
    /// Above this the kernel reclaims the agent's memory hard: bytes with K,
    /// M, G or T, a percentage of the host's memory, or "infinity".
    memory_high: String,
    /// Past this the kernel kills processes in the agent's scope: bytes with K,
    /// M, G or T, a percentage of the host's memory, or "infinity".
    memory_max: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            _enabled: None,
            cpu_weight: 50,
            io_weight: 50,
            tasks_max: 4096,
            memory_high: "20%".into(),
            memory_max: "30%".into(),
        }
    }
}

/// The limits in bytes and counts, as systemd takes them.
#[derive(Debug, PartialEq)]
struct Limits {
    cpu_weight: u64,
    io_weight: u64,
    tasks_max: u64,
    memory_high: u64,
    memory_max: u64,
}

impl Settings {
    fn limits(&self, total: u64) -> Result<Limits> {
        ensure!(
            (1..=10_000).contains(&self.cpu_weight) && (1..=10_000).contains(&self.io_weight),
            "plugins.scopes weights must be 1–10000"
        );
        ensure!(
            self.tasks_max >= 16,
            "plugins.scopes.tasks_max must be at least 16"
        );
        let memory = |name: &str, value: &str| {
            bytes(value, total).ok_or_else(|| {
                anyhow::anyhow!(
                    "plugins.scopes.{name} must be bytes with K, M, G or T, a percentage, or \"infinity\""
                )
            })
        };
        Ok(Limits {
            cpu_weight: self.cpu_weight,
            io_weight: self.io_weight,
            tasks_max: self.tasks_max,
            memory_high: memory("memory_high", &self.memory_high)?,
            memory_max: memory("memory_max", &self.memory_max)?,
        })
    }
}

/// A memory limit in bytes: `infinity`, a percentage of `total`, or bytes
/// with an optional K, M, G or T (powers of 1024, as systemd reads them).
fn bytes(value: &str, total: u64) -> Option<u64> {
    if value == "infinity" {
        return Some(u64::MAX);
    }
    if let Some(percent) = value.strip_suffix('%') {
        if !percent
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            return None;
        }
        let percent: f64 = percent.parse().ok()?;
        return (percent > 0.0 && percent <= 100.0 && total > 0)
            .then_some((total as f64 * percent / 100.0) as u64);
    }
    let (digits, shift) = match value.as_bytes().last()? {
        b'K' => (&value[..value.len() - 1], 10),
        b'M' => (&value[..value.len() - 1], 20),
        b'G' => (&value[..value.len() - 1], 30),
        b'T' => (&value[..value.len() - 1], 40),
        _ => (value, 0),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number: u64 = digits.parse().ok()?;
    (number > 0)
        .then(|| number.checked_mul(1 << shift))
        .flatten()
}

/// The host's memory in bytes, from `/proc/meminfo`.
fn total_memory() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|info| {
            info.lines()
                .find_map(|line| line.strip_prefix("MemTotal:"))?
                .trim()
                .strip_suffix("kB")?
                .trim()
                .parse::<u64>()
                .ok()
        })
        .map_or(0, |kilobytes| kilobytes * 1024)
}

/// The start of every scope name of this state directory's worker.
fn prefix() -> String {
    // FNV-1a: stable across builds, unlike `DefaultHasher`.
    let path = vendetta_protocol_rt::state_directory();
    let hash = path
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("vendetta-agent-{:08x}-", hash as u32)
}

/// The scope of the agent process `pid` started at `start`.
fn unit(prefix: &str, pid: u32, start: &str) -> String {
    format!("{prefix}{pid}-{start}.scope")
}

/// The process a scope of `prefix` is named for.
fn agent_of<'a>(prefix: &str, unit: &'a str) -> Option<(u32, &'a str)> {
    let (pid, start) = unit
        .strip_prefix(prefix)?
        .strip_suffix(".scope")?
        .split_once('-')?;
    Some((pid.parse().ok()?, start))
}

/// The innermost slice of the user manager's that `pid` runs in, from its
/// `/proc/PID/cgroup`: a scope stays where its agent was, so a test's agents
/// keep the tests' slice and its limits.
fn slice_of(cgroup: &str) -> Option<&str> {
    let path = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?;
    let (_, inside) = path.split_once(".service/")?;
    inside
        .split('/')
        .take_while(|part| part.ends_with(".slice"))
        .last()
}

/// Whether `pid` runs in scope `unit`; a process gone counts as in.
fn in_unit(pid: u32, unit: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
        .map(|cgroup| {
            cgroup
                .lines()
                .any(|line| line.ends_with(&format!("/{unit}")))
        })
        .unwrap_or(true)
}

/// Moves `pids` into the running scope `unit`.
fn attach(unit: &str, pids: &[u32]) -> Result<()> {
    let mut arguments: Vec<String> = [
        "--user",
        "call",
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "AttachProcessesToUnit",
        "ssau",
        unit,
        "",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    arguments.push(pids.len().to_string());
    arguments.extend(pids.iter().map(u32::to_string));
    let output = bounded(Command::new("busctl").args(&arguments))?;
    ensure!(output.status.success(), "{}", failure(&output));
    Ok(())
}

/// `pid` and every process below it.
fn tree(pid: u32) -> Vec<u32> {
    let table = process::table();
    let mut found = vec![pid];
    let mut seen: HashSet<u32> = HashSet::from([pid]);
    let mut index = 0;
    while index < found.len() {
        let parent = found[index];
        for (child, (ppid, _)) in &table {
            if *ppid == parent && seen.insert(*child) {
                found.push(*child);
            }
        }
        index += 1;
    }
    found
}

/// Runs `command`, killed past [`CALL_LIMIT`] or when this plugin dies.
fn bounded(command: &mut Command) -> Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let parent = std::process::id() as i32;
    unsafe {
        command.pre_exec(move || {
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::other("vendetta-scopes exited"));
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    let deadline = Instant::now() + CALL_LIMIT;
    loop {
        if child.try_wait()?.is_some() {
            return Ok(child.wait_with_output()?);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!(
                "{:?} took longer than {CALL_LIMIT:?}",
                command.get_program()
            );
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn failure(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().to_owned()
}

/// Whether systemd's user manager answers.
fn available() -> bool {
    cfg!(target_os = "linux")
        && bounded(Command::new("busctl").args([
            "--user",
            "get-property",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "Version",
        ]))
        .is_ok_and(|output| output.status.success())
}

/// Whether systemd refused `unit` as loaded already: the agent has its scope.
fn already_scoped(error: &str, unit: &str) -> bool {
    error.contains(&format!("Unit {unit} was already loaded"))
}

struct Scopes {
    prefix: String,
    limits: Limits,
}

impl Scopes {
    /// Moves the agent and what it runs into its own scope; one it already
    /// has stays.
    fn start(&self, agent: &AgentLifecycle) {
        if process::process_start(agent.pid) != agent.start_time {
            return;
        }
        let unit = unit(&self.prefix, agent.pid, &agent.start_time);
        // A child that exits meanwhile fails the whole call: then the agent alone.
        let result = self
            .create(&unit, agent, &tree(agent.pid))
            .or_else(|_| self.create(&unit, agent, &[agent.pid]));
        // A child forked while the scope was made began in the old cgroup:
        // attach what of the tree is still outside, until none is.
        if result.is_ok() {
            for _ in 0..5 {
                let outside: Vec<u32> = tree(agent.pid)
                    .into_iter()
                    .filter(|pid| !in_unit(*pid, &unit))
                    .collect();
                if outside.is_empty() {
                    break;
                }
                // One that exits meanwhile fails the call: the next pass skips it.
                let _ = attach(&unit, &outside);
            }
        }
        // Its own unit loaded already: a restarted plugin hears of it again.
        if let Err(error) = result
            && !already_scoped(&format!("{error:#}"), &unit)
        {
            eprintln!(
                "vendetta-scopes: {} agent {} stays outside a scope: {error:#}",
                agent.provider, agent.pid
            );
        }
    }

    fn create(&self, unit: &str, agent: &AgentLifecycle, pids: &[u32]) -> Result<()> {
        let limits = &self.limits;
        let mut arguments: Vec<String> = [
            "--user",
            "call",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "StartTransientUnit",
            "ssa(sv)a(sa(sv))",
            unit,
            "fail",
            "9",
            "Description",
            "s",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        arguments.push(format!("Vendetta {} agent {}", agent.provider, agent.pid));
        let cgroup =
            std::fs::read_to_string(format!("/proc/{}/cgroup", agent.pid)).unwrap_or_default();
        let slice = slice_of(&cgroup).unwrap_or(SLICE);
        arguments.extend(["Slice".into(), "s".into(), slice.into()]);
        arguments.extend(["PIDs".into(), "au".into(), pids.len().to_string()]);
        arguments.extend(pids.iter().map(u32::to_string));
        for (name, value) in [
            ("CPUWeight", limits.cpu_weight),
            ("IOWeight", limits.io_weight),
            ("TasksMax", limits.tasks_max),
            ("MemoryHigh", limits.memory_high),
            ("MemoryMax", limits.memory_max),
            // What ignores SIGTERM when the scope stops is killed after this.
            ("TimeoutStopUSec", 10_000_000),
        ] {
            arguments.extend([name.into(), "t".into(), value.to_string()]);
        }
        arguments.push("0".into());
        let output = bounded(Command::new("busctl").args(&arguments))?;
        let error = failure(&output);
        ensure!(
            output.status.success() || error.contains("already exists"),
            "{error}"
        );
        Ok(())
    }

    /// Stops the scope: what is left in it gets SIGTERM, then SIGKILL.
    fn stop(&self, unit: &str) {
        if !unit.starts_with(&self.prefix) {
            return;
        }
        if let Ok(output) =
            bounded(Command::new("systemctl").args(["--user", "stop", "--no-block", unit]))
            && !output.status.success()
        {
            let error = failure(&output);
            if !error.contains("not loaded") {
                eprintln!("vendetta-scopes: stopping {unit}: {error}");
            }
        }
    }

    /// Stops each scope of this worker's whose agent is gone.
    fn sweep(&self) {
        let pattern = format!("{}*", self.prefix);
        let Ok(output) = bounded(Command::new("systemctl").args([
            "--user",
            "list-units",
            "--plain",
            "--no-legend",
            "--type=scope",
            &pattern,
        ])) else {
            return;
        };
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let Some(unit) = line.split_whitespace().next() else {
                continue;
            };
            if let Some((pid, start)) = agent_of(&self.prefix, unit)
                && process::process_start(pid) != start
            {
                self.stop(unit);
            }
        }
    }

    /// Events were lost: every listed agent of this host gets its scope.
    fn resync(&self, client: &Client) -> Result<()> {
        let listing = client.call("list_agents", json!({}))?;
        for agent in listing["agents"].as_array().into_iter().flatten() {
            let Some(key) = agent["process_key"].as_str() else {
                continue;
            };
            let Some((_, provider, pid, start)) = vendetta_protocol::process_identity(key) else {
                continue;
            };
            self.start(&AgentLifecycle {
                pid,
                start_time: start.to_owned(),
                process_key: key.to_owned(),
                provider: provider.to_owned(),
                ..AgentLifecycle::default()
            });
        }
        self.sweep();
        Ok(())
    }
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-scopes", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-scopes",
        env!("CARGO_PKG_VERSION"),
        "Each agent in its own systemd user scope with limits; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let memory = total_memory();
    let check = |settings: &Settings| settings.limits(memory).map(drop);
    let limits = checked_table(explicit.as_deref(), "scopes", check)?
        .settings
        .unwrap_or_default()
        .limits(memory)?;
    let client = Client::from_env("scopes")?;
    let heartbeat = Heartbeat::new("agent scopes", Duration::from_secs(120));
    if !available() {
        eprintln!(
            "vendetta-scopes: systemd's user manager does not answer here; agents run without scopes"
        );
        client.call("report_health", json!({"state": "unavailable"}))?;
        while heartbeat.running(&client)? {
            thread::sleep(Duration::from_millis(250));
        }
        return Ok(());
    }
    let scopes = Scopes {
        prefix: prefix(),
        limits,
    };
    client.subscribe(&[Topic::AgentLifecycle, Topic::Resync])?;
    client.call("report_health", json!({"state": "running"}))?;
    scopes.sweep();
    let mut swept = Instant::now();
    while heartbeat.running(&client)? {
        // Short, so the worker's SIGTERM ends it within a quarter second.
        match client.next_event(Duration::from_millis(250))? {
            Some(Event::AgentStarted(agent)) => scopes.start(&agent),
            Some(Event::AgentExited(agent)) => {
                scopes.stop(&unit(&scopes.prefix, agent.pid, &agent.start_time))
            }
            Some(Event::Resync) => scopes.resync(&client)?,
            _ => {}
        }
        if swept.elapsed() >= SWEEP {
            scopes.sweep();
            swept = Instant::now();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("scopes");
    }

    #[test]
    fn an_agent_whose_scope_is_loaded_already_is_not_said_outside_one() {
        let unit = "vendetta-agent-1-2-3.scope";
        assert!(already_scoped(
            "Call failed: Unit vendetta-agent-1-2-3.scope was already loaded or has a fragment file.",
            unit
        ));
        assert!(!already_scoped(
            "Call failed: Unit vendetta-agent-9-2-3.scope was already loaded or has a fragment file.",
            unit
        ));
        assert!(!already_scoped("Call failed: Access denied", unit));
    }

    #[test]
    fn defaults_are_valid_and_bad_limits_are_refused() {
        let gib = 1 << 30;
        assert_eq!(
            Settings::default().limits(10 * gib).unwrap(),
            Limits {
                cpu_weight: 50,
                io_weight: 50,
                tasks_max: 4096,
                memory_high: 2 * gib,
                memory_max: 3 * gib,
            }
        );
        let parse = |text: &str| {
            vendetta_plugin_rt::parse_plugin_table::<Settings>(text, "scopes")
                .map(|table| table.settings.unwrap())
        };
        let set =
            parse("[plugins.scopes]\nmemory_high = \"768M\"\nmemory_max = \"infinity\"\n").unwrap();
        let limits = set.limits(gib).unwrap();
        assert_eq!(
            (limits.memory_high, limits.memory_max),
            (768 << 20, u64::MAX)
        );
        assert!(parse("[plugins.scopes]\nmemory = \"1G\"\n").is_err());
        for bad in [
            "cpu_weight = 0",
            "io_weight = 10001",
            "tasks_max = 4",
            "memory_high = \"0\"",
            "memory_high = \"1.5G\"",
            "memory_max = \"120%\"",
            "memory_max = \"lots\"",
            "memory_max = \"\"",
        ] {
            let settings = parse(&format!("[plugins.scopes]\n{bad}\n")).unwrap();
            assert!(settings.limits(gib).is_err(), "{bad}");
        }
    }

    #[test]
    fn scope_names_carry_the_agent_and_only_this_prefix_reads() {
        let prefix = "vendetta-agent-0000abcd-";
        let name = unit(prefix, 42, "1234");
        assert_eq!(name, "vendetta-agent-0000abcd-42-1234.scope");
        assert_eq!(agent_of(prefix, &name), Some((42, "1234")));
        assert_eq!(agent_of("vendetta-agent-ffffffff-", &name), None);
        assert_eq!(agent_of(prefix, "vendetta-agent-0000abcd-x-1.scope"), None);
    }

    #[test]
    fn a_scope_stays_in_its_agents_slice() {
        let user = "0::/user.slice/user-1000.slice/user@1000.service";
        assert_eq!(
            slice_of(&format!("{user}/app.slice/tmux-spawn-1.scope\n")),
            Some("app.slice")
        );
        assert_eq!(
            slice_of(&format!(
                "{user}/vendetta_tests.slice/vendetta_tests-a.slice/run-1.scope\n"
            )),
            Some("vendetta_tests-a.slice")
        );
        assert_eq!(slice_of(&format!("{user}/init.scope\n")), None);
        assert_eq!(slice_of("0::/system.slice/sshd.service\n"), None);
    }

    #[test]
    fn the_tree_holds_the_process_and_its_children() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let found = tree(std::process::id());
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(found[0], std::process::id());
        assert!(found.contains(&child.id()));
    }
}
