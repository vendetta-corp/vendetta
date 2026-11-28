//! The scheduler and the worker restarted on an install, and what makes it
//! healthy: each that ran before runs again as a new process, the worker
//! answers on its socket as the installed build, and every plugin that was
//! healthy is again. A service manager's unit (`vendetta-schedule.service`,
//! `vendetta-notify.service`, launchd's `dev.vendetta.*`) is restarted by it;
//! anything else is stopped as `stop` does and started from the install.

use super::layout::Layout;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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
pub(crate) struct Before {
    config: Option<PathBuf>,
    tmux_socket: PathBuf,
    scheduler: Option<Service>,
    worker: Option<(Service, Vec<String>)>,
}

/// A plugin state that is up.
fn up(state: &str) -> bool {
    !matches!(state, "starting" | "unavailable")
}

pub(crate) fn before(config: Option<&Path>) -> Result<Before> {
    let settings = crate::config::Config::load(config.map(Path::to_path_buf))?;
    let tmux_socket = settings.tmux_socket();
    let scheduler = scheduler_pid(&tmux_socket)?.map(|pid| service(pid, "schedule"));
    let worker = crate::worker::notifications::running()?.map(|running| {
        let pid = running.pid;
        let healthy = running
            .plugins
            .into_iter()
            .filter(|(_, state)| up(state))
            .map(|(name, _)| name)
            .collect();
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
        &crate::scheduling::Worker,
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
        let parent = std::process::Command::new("ps")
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

/// The `--config` and `--socket` a process was started with (Linux).
fn arguments(pid: u32) -> (Option<PathBuf>, Option<PathBuf>) {
    let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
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
pub(crate) fn check_binary(layout: &Layout) -> Result<()> {
    let vendetta = layout.bin.join("vendetta");
    let mut child = std::process::Command::new(&vendetta)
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
pub(crate) fn restart(layout: &Layout, before: &Before) -> Result<()> {
    if let Some(scheduler) = &before.scheduler {
        match &scheduler.manager {
            Some(manager) => restart_unit(manager)?,
            None => {
                // Stopped whether or not it is the one that ran: a rollback
                // restarts what the failed install started.
                let _ = vendetta_scheduler::request(
                    &crate::scheduling::Worker,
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
                let _ = crate::worker::notifications::stop_running();
                start(layout, before, worker, "notify")?;
            }
        }
    }
    Ok(())
}

fn restart_unit(manager: &Manager) -> Result<()> {
    let status = match manager {
        Manager::Systemd(unit) => std::process::Command::new("systemctl")
            .args(["--user", "restart", unit])
            .status(),
        Manager::Launchd(label) => {
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() };
            std::process::Command::new("launchctl")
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
    let mut command = std::process::Command::new(layout.bin.join("vendetta"));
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
pub(crate) fn healthy(layout: &Layout, before: &Before) -> Result<()> {
    let expected = crate::people::sharing::build_of(&layout.bin.join("vendetta"));
    let deadline = Instant::now() + crate::worker::timer("UPDATE_HEALTH", HEALTH);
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
    let Some(running) = crate::worker::notifications::running()? else {
        return Ok(Some("the worker is not running".into()));
    };
    if running.pid == worker.pid || !running.ready {
        return Ok(Some("the worker has not restarted".into()));
    }
    let client = vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "update")?;
    let build = &client.welcome().build.build;
    if !expected.is_empty() && !build.is_empty() && build != expected {
        return Ok(Some(format!(
            "the worker runs build {build}, not {expected}"
        )));
    }
    client.call_timeout(
        "list_agents",
        serde_json::json!({}),
        Duration::from_secs(10),
    )?;
    for plugin in plugins {
        if !running.plugins.get(plugin).is_some_and(|state| up(state)) {
            return Ok(Some(format!("plugin {plugin} is not up")));
        }
    }
    Ok(None)
}
