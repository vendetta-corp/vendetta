//! The scheduler and the worker restarted on an install, and what makes it
//! healthy: each that ran before runs again as a new process, the worker
//! answers on its socket as the installed build, and every plugin that was
//! healthy is again. A service manager's unit (`vendetta-schedule.service`,
//! `vendetta-notify.service`, launchd's `dev.vendetta.*`) is restarted by it;
//! anything else is stopped as `stop` does and started from the install.
//!
//! The worker is the process that runs `notify run` for this state directory
//! and answers its control socket, found from the processes themselves, never
//! from its lock or `status.json` alone: a worker an earlier update started,
//! under a unit or not, is the one stopped, ended outright when it outlives
//! its stop, and the restart is healthy only once the one worker left runs
//! the installed executable as its build.

use super::layout::Layout;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use vendetta_base::worker_state::RunningWorker;

/// How long a restarted install has to become healthy.
const HEALTH: Duration = Duration::from_secs(60);
const VERSION_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Manager {
    Systemd(String),
    Launchd(String),
}

#[derive(Clone, Debug)]
struct Service {
    pid: u32,
    manager: Option<Manager>,
    config: Option<PathBuf>,
    socket: Option<PathBuf>,
}

/// What ran before an update.
pub(super) struct Before {
    config: Option<PathBuf>,
    tmux_socket: PathBuf,
    scheduler: Option<Service>,
    worker: Option<(Service, Vec<String>)>,
}

/// A plugin state that is up.
fn up(state: &str) -> bool {
    !matches!(state, "starting" | "unavailable")
}

pub(super) fn before(config: Option<&Path>) -> Result<Before> {
    let settings = vendetta_base::config::Config::load(config.map(Path::to_path_buf))?;
    let tmux_socket = settings.tmux_socket();
    let scheduler = scheduler_pid(&tmux_socket)?.map(|pid| service(pid, "schedule"));
    let running = vendetta_base::worker_state::running()?;
    // The worker is the process that answers, else the one its state names.
    let pid = answering()
        .map(|(pid, _)| pid)
        .or_else(|| running.as_ref().map(|running| running.pid))
        .or_else(|| workers_here().first().map(|(pid, _)| *pid));
    let worker = pid.map(|pid| {
        let healthy = running
            .map(|running| {
                running
                    .plugins
                    .into_iter()
                    .filter(|(_, state)| up(state))
                    .map(|(name, _)| name)
                    .collect()
            })
            .unwrap_or_default();
        (service(pid, "notify"), healthy)
    });
    Ok(Before {
        config: config.map(Path::to_path_buf),
        tmux_socket,
        scheduler,
        worker,
    })
}

fn scheduler_pid(socket: &Path) -> Result<Option<u32>> {
    let status = vendetta_scheduler::request(
        &vendetta_projects::scheduling::Worker,
        socket,
        vendetta_scheduler::Command::Status,
    )?;
    Ok((status["running"] == true)
        .then(|| status["worker"]["pid"].as_u64())
        .flatten()
        .and_then(|pid| u32::try_from(pid).ok()))
}

fn service(pid: u32, name: &str) -> Service {
    let (config, socket) = arguments(pid);
    Service {
        pid,
        manager: manager(pid, name),
        config,
        socket,
    }
}

/// The unit that runs `pid`, by the units install.sh writes.
fn manager(pid: u32, name: &str) -> Option<Manager> {
    if cfg!(target_os = "macos") {
        let parent = vendetta_instance::command("ps")
            .args(["-o", "ppid=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let parent = String::from_utf8_lossy(&parent.stdout).trim().to_owned();
        return (parent == "1").then(|| Manager::Launchd(format!("dev.vendetta.{name}")));
    }
    let unit = format!("vendetta-{name}.service");
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    cgroup
        .lines()
        .any(|line| line.ends_with(&format!("/{unit}")))
        .then_some(Manager::Systemd(unit))
}

/// The `--config` and `--socket` a process was started with.
fn arguments(pid: u32) -> (Option<PathBuf>, Option<PathBuf>) {
    let Some(raw) = vendetta_protocol_rt::process::command_line(pid) else {
        return (None, None);
    };
    let words: Vec<String> = raw
        .split(|byte| *byte == 0)
        .map(|word| String::from_utf8_lossy(word).into_owned())
        .collect();
    let after = |flag: &str| {
        words
            .windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| PathBuf::from(&pair[1]))
    };
    (after("--config"), after("--socket"))
}

/// The installed `vendetta` runs at all, before anything is restarted on it.
pub(super) fn check_binary(layout: &Layout) -> Result<()> {
    let vendetta = layout.bin.join("vendetta");
    let mut child = vendetta_instance::command(&vendetta)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("Run {}", vendetta.display()))?;
    let deadline = Instant::now() + VERSION_WAIT;
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "{} --version failed", vendetta.display());
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{} --version did not answer", vendetta.display());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Restarts the scheduler, then the worker, each only if it ran before.
pub(super) fn restart(layout: &Layout, before: &Before) -> Result<()> {
    if let Some(scheduler) = &before.scheduler {
        match &scheduler.manager {
            Some(manager) => restart_unit(manager)?,
            None => {
                // Stopped whether or not it is the one that ran: a rollback
                // restarts what the failed install started.
                let _ = vendetta_scheduler::request(
                    &vendetta_projects::scheduling::Worker,
                    &before.tmux_socket,
                    vendetta_scheduler::Command::Stop,
                );
                start(layout, before, scheduler, "schedule")?;
            }
        }
    }
    if let Some((worker, _)) = &before.worker {
        match &worker.manager {
            Some(manager) => restart_unit(manager)?,
            None => {
                stop_workers();
                start(layout, before, worker, "notify")?;
            }
        }
        // A unit restarts its own; any other worker of this state outlives
        // nothing: one that still runs on another executable is stopped.
        end_strays();
    }
    Ok(())
}

/// How long a worker may take to end once asked; then it is ended outright.
const STOP_WAIT: Duration = Duration::from_secs(30);

/// Asks the running worker to stop as `notify stop` does, then ends every
/// worker process of this state directory that outlived it.
fn stop_workers() {
    if let Err(error) = vendetta_base::worker_state::stop_running() {
        eprintln!("Stopping the worker: {error:#}");
    }
    let deadline = Instant::now() + vendetta_protocol::deadline("UPDATE_STOP", STOP_WAIT);
    while !workers_here().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    for (pid, start) in workers_here() {
        end(pid, &start);
    }
}

/// Ends every worker of this state directory whose executable was replaced
/// under it: one an earlier install started, which no restart reached, still
/// running a file this update or its rollback put away.
fn end_strays() {
    for (pid, start) in workers_here() {
        let replaced = vendetta_protocol_rt::process::executable(pid)
            .is_some_and(|path| path.to_string_lossy().ends_with(" (deleted)"));
        if replaced {
            eprintln!("Ending worker {pid}, which runs a replaced executable");
            end(pid, &start);
        }
    }
}

/// SIGTERM, then SIGKILL after a while, to `pid` while it is the process
/// that started at `start`.
fn end(pid: u32, start: &str) {
    let same = || vendetta_protocol_rt::process::process_start(pid) == start;
    if !same() {
        return;
    }
    // SAFETY: kill has no memory preconditions; the pid was just checked to
    // be the same process, a worker of this user's state directory.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(10);
    while same() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    if same() {
        // SAFETY: as above.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    }
}

/// Every `vendetta notify run` process of this user whose state directory is
/// this one's, with its start: a worker, whatever its lock or state says.
fn workers_here() -> Vec<(u32, String)> {
    let state = vendetta_protocol_rt::state_directory();
    let mut found: Vec<(u32, String)> = vendetta_protocol_rt::process::table()
        .into_keys()
        .filter(|pid| *pid != std::process::id())
        .filter(|pid| {
            vendetta_protocol_rt::process::command_line(*pid).is_some_and(|line| {
                let words: Vec<&[u8]> = line.split(|byte| *byte == 0).collect();
                words
                    .windows(2)
                    .any(|pair| pair == [b"notify".as_slice(), b"run".as_slice()])
            })
        })
        .filter(|pid| {
            vendetta_protocol_rt::process::environment(*pid)
                .and_then(|environment| vendetta_protocol_rt::state_directory_of(&environment))
                .is_some_and(|dir| dir == state)
        })
        .map(|pid| (pid, vendetta_protocol_rt::process::process_start(pid)))
        .filter(|(_, start)| !start.is_empty())
        .collect();
    // Also the process that answers, should the table miss it.
    if let Some((pid, _)) = answering()
        && !found.iter().any(|(known, _)| *known == pid)
    {
        found.push((pid, vendetta_protocol_rt::process::process_start(pid)));
    }
    found
}

/// The process that answers this state directory's control socket, and its
/// build as `hello` says.
fn answering() -> Option<(u32, String)> {
    let path = vendetta_protocol_rt::socket_path().ok()?;
    let stream = std::os::unix::net::UnixStream::connect(&path).ok()?;
    let (pid, _) = vendetta_protocol_rt::process::peer(&stream).ok()?;
    drop(stream);
    let client = vendetta_protocol_rt::Client::connect(&path, "update").ok()?;
    Some((pid, client.welcome().build.build.clone()))
}

fn restart_unit(manager: &Manager) -> Result<()> {
    let status = match manager {
        Manager::Systemd(unit) => vendetta_instance::command("systemctl")
            .args(["--user", "restart", unit])
            .status(),
        Manager::Launchd(label) => {
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            vendetta_instance::command("launchctl")
                .args(["kickstart", "-k", &format!("gui/{uid}/{label}")])
                .status()
        }
    }
    .context("Run the service manager")?;
    ensure!(status.success(), "Could not restart {manager:?}");
    Ok(())
}

/// `vendetta [--socket S] [--config C] NAME start`, from the install.
fn start(layout: &Layout, before: &Before, service: &Service, name: &str) -> Result<()> {
    let mut command = vendetta_instance::command(layout.bin.join("vendetta"));
    if let Some(socket) = &service.socket {
        command.arg("--socket").arg(socket);
    }
    if let Some(config) = service.config.as_ref().or(before.config.as_ref()) {
        command.arg("--config").arg(config);
    }
    let output = command
        .args([name, "start"])
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("Start the {name} worker"))?;
    ensure!(
        output.status.success(),
        "The installed vendetta could not start its {name} worker: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// Waits until everything that ran before runs healthy on the install.
pub(super) fn healthy(layout: &Layout, before: &Before) -> Result<()> {
    let expected = vendetta_people::people::sharing::build_of(&layout.bin.join("vendetta"));
    let deadline = Instant::now() + vendetta_protocol::deadline("UPDATE_HEALTH", HEALTH);
    loop {
        let reason = match unhealthy(before, &expected) {
            Ok(None) => return Ok(()),
            Ok(Some(reason)) => reason,
            Err(error) => format!("{error:#}"),
        };
        if Instant::now() >= deadline {
            bail!("not healthy: {reason}");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Why the install is not healthy yet, or `None` once it is.
fn unhealthy(before: &Before, expected: &str) -> Result<Option<String>> {
    if let Some(scheduler) = &before.scheduler {
        match scheduler_pid(&before.tmux_socket)? {
            Some(pid) if pid != scheduler.pid => {}
            _ => return Ok(Some("the scheduler has not restarted".into())),
        }
    }
    let Some((worker, plugins)) = &before.worker else {
        return Ok(None);
    };
    // The one that answers is the worker; it must be new, alone, and the build.
    let Some((pid, build)) = answering() else {
        return Ok(Some("the worker is not running".into()));
    };
    if pid == worker.pid {
        return Ok(Some("the worker has not restarted".into()));
    }
    if !expected.is_empty() && !build.is_empty() && build != expected {
        return Ok(Some(format!(
            "the worker runs build {build}, not {expected}"
        )));
    }
    let others: Vec<u32> = workers_here()
        .into_iter()
        .map(|(other, _)| other)
        .filter(|other| *other != pid)
        .collect();
    if !others.is_empty() {
        return Ok(Some(format!("other workers still run: {others:?}")));
    }
    let Some(running) = vendetta_base::worker_state::running()? else {
        return Ok(Some("the worker has no state yet".into()));
    };
    if running.pid != pid || !running.ready {
        return Ok(Some("the worker is not ready".into()));
    }
    let socket = vendetta_protocol_rt::socket_path()?;
    let client = vendetta_protocol_rt::Client::connect(&socket, "update")?;
    client.call_timeout(
        "list_agents",
        serde_json::json!({}),
        Duration::from_secs(10),
    )?;
    for plugin in plugins {
        if let Some(reason) = down(&running, plugin) {
            return Ok(Some(reason));
        }
    }
    Ok(None)
}

/// Why `plugin` is not up, or `None` once it is, with what the worker says of it: the owner may
/// have no terminal to look in.
fn down(running: &RunningWorker, plugin: &str) -> Option<String> {
    match running.plugins.get(plugin) {
        None => Some(format!("plugin {plugin} is not installed")),
        Some(state) if up(state) => None,
        Some(_) => Some(match running.reasons.get(plugin) {
            Some(why) => format!("plugin {plugin} is not up: {why}"),
            None => format!("plugin {plugin} is not up"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_that_is_down_is_named_with_what_its_worker_says_of_it() {
        let of = |pairs: &[(&str, &str)]| {
            let owned = |(name, said): &(&str, &str)| (name.to_string(), said.to_string());
            pairs.iter().map(owned).collect()
        };
        let running = RunningWorker {
            pid: 7,
            ready: true,
            plugins: of(&[("app", "unavailable"), ("hud", "starting"), ("web", "ok")]),
            reasons: of(&[("app", "unknown field `web`")]),
        };
        for (plugin, said) in [
            ("app", Some("plugin app is not up: unknown field `web`")),
            ("hud", Some("plugin hud is not up")),
            ("web", None),
            ("gone", Some("plugin gone is not installed")),
        ] {
            assert_eq!(down(&running, plugin).as_deref(), said);
        }
    }

    #[test]
    fn a_processs_config_and_socket_come_from_its_command_line() {
        let mut child = vendetta_instance::command("python3")
            .args(["-c", "import time; time.sleep(30)"])
            .args(["--config", "/a/config.toml", "--socket", "/a/notify.sock"])
            .spawn()
            .unwrap();
        // Until it has exec'd python3.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut read = arguments(child.id());
        while read.0.is_none() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
            read = arguments(child.id());
        }
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(
            read,
            (
                Some(PathBuf::from("/a/config.toml")),
                Some(PathBuf::from("/a/notify.sock"))
            )
        );
    }
}
