//! Background singleton scheduler daemon lifecycle (`start`, `stop`, `run`, and worker identity).

use crate::dispatch::{Passes, execute};
use crate::state::{Paths, nonce};
use crate::sync::prune;
use crate::{Agents, Running, Worker};
use anyhow::{Context, Result, bail, ensure};
use chrono::Utc;
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command as Process, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Whether the scheduler runs, as a start or stop answers it.
pub(crate) fn running(running: bool, pid: Option<u32>) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(Running { running, pid })?)
}

pub(crate) fn process_start(pid: u32) -> Result<String> {
    let start = vendetta_protocol_rt::process::process_start(pid);
    ensure!(!start.is_empty(), "Missing process start");
    ensure!(
        !vendetta_protocol_rt::process::zombie(pid),
        "Schedule worker has exited"
    );
    let boot = vendetta_protocol_rt::process::boot_id();
    anyhow::ensure!(!boot.is_empty(), "This boot is unknown");
    Ok(format!("{boot}:{start}"))
}

/// Whether `pid` is the running schedule worker.
pub fn is_worker(pid: u32) -> bool {
    (|| -> Result<bool> {
        let paths = Paths::new()?;
        let worker: Option<Worker> = paths.load("worker.json")?;
        Ok(
            worker.is_some_and(|worker| worker.pid == pid && worker_alive(&worker))
                && paths.try_lock("worker.lock")?.is_none(),
        )
    })()
    .unwrap_or(false)
}

pub(crate) fn worker_alive(worker: &Worker) -> bool {
    process_start(worker.pid).is_ok_and(|start| start == worker.start)
}

pub(crate) fn worker_running(paths: &Paths, worker: Option<&Worker>) -> Result<bool> {
    Ok(worker.is_some_and(worker_alive) && paths.try_lock("worker.lock")?.is_none())
}

/// Status readers can briefly own worker.lock. Only a live pinned worker
/// identity makes contention proof of an existing worker; otherwise wait for
/// the observer (or a starting worker publishing its identity), with a bound.
pub(crate) fn acquire_worker(paths: &Paths) -> Result<Option<File>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(lock) = paths.try_lock("worker.lock")? {
            return Ok(Some(lock));
        }
        if paths
            .load::<Worker>("worker.json")?
            .as_ref()
            .is_some_and(worker_alive)
        {
            return Ok(None);
        }
        ensure!(
            Instant::now() < deadline,
            "Worker lock remained busy without a live owned worker identity; inspect scheduler status"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

pub(crate) fn run(
    agents: &dyn Agents,
    paths: &Paths,
    socket: &Path,
    startup_id: Option<String>,
) -> Result<()> {
    let _worker_lock = acquire_worker(paths)?.context("Schedule worker is already running")?;
    let worker = Worker {
        pid: std::process::id(),
        start: process_start(std::process::id())?,
        id: startup_id.unwrap_or(nonce()?),
    };
    paths.save("worker.json", &worker)?;
    let mut last_second = None;
    let mut passes = Passes::default();
    // Dispatch launches agents and waits for them, so allow several in one pass.
    let heartbeat =
        vendetta_protocol_rt::Heartbeat::new("Schedule worker", Duration::from_secs(600));
    await_worker(&heartbeat);
    loop {
        heartbeat.beat();
        if paths
            .load::<String>("stop.json")?
            .is_some_and(|id| id == worker.id)
        {
            break;
        }
        if last_second != Some(Utc::now().timestamp()) {
            // Additions are checked each second, cron only for minutes not yet looked at.
            let lock = paths.lock("state.lock")?;
            let now = Utc::now().timestamp();
            let new_minute = passes.begin(lock, now, Instant::now());
            execute(
                agents,
                &|schedule| {
                    // Each run may wait for a worker that is away.
                    heartbeat.beat();
                    agents.dispatch(socket, schedule, &|| heartbeat.beat())
                },
                paths,
                crate::dispatch::DispatchOptions {
                    explicit: None,
                    trigger: None,
                    now,
                    expected: None,
                    passes: Some(&mut passes),
                },
            )?;
            if new_minute {
                // Plugins' harnesses as they last declared themselves.
                match agents.keep_finished() {
                    Ok(keep) => prune(agents, paths, keep)?,
                    Err(error) => eprintln!("Schedule cleanup skipped: {error:#}"),
                }
            }
            last_second = Some(now);
        }
        // To the next second, which is all a pass looks at.
        let into = Utc::now().timestamp_subsec_millis().min(999);
        thread::sleep(Duration::from_millis(u64::from(1000 - into)));
    }
    Ok(())
}

/// How long a starting scheduler waits for the worker it reaches agents through.
pub(crate) const WORKER_WAIT: Duration = Duration::from_secs(60);

/// Waits, up to [`WORKER_WAIT`], for the worker to answer: a scheduler
/// started beside a starting worker (a boot, a sandbox's start) would
/// otherwise spend a one-time run already due on a dispatch that cannot
/// reach its agent.
pub(crate) fn await_worker(heartbeat: &vendetta_protocol_rt::Heartbeat) {
    let Ok(socket) = vendetta_protocol_rt::socket_path() else {
        return;
    };
    let deadline =
        Instant::now() + vendetta_protocol::deadline("SCHEDULE_WORKER_WAIT", WORKER_WAIT);
    while Instant::now() < deadline
        && vendetta_protocol_rt::Client::connect(&socket, "schedule").is_err()
    {
        heartbeat.beat();
        thread::sleep(Duration::from_millis(200));
    }
}

/// A tmux pane runs in its own systemd scope, which systemd tears down with the
/// pane, including detached children. Run the worker as its own transient user
/// unit when a user manager is available; otherwise detach a process group.
pub(crate) fn user_manager() -> bool {
    vendetta_protocol_rt::dirs::var_os("XDG_RUNTIME_DIR")
        .is_some_and(|runtime| Path::new(&runtime).join("systemd/private").exists())
        && vendetta_instance::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|directory| directory.join("systemd-run").is_file())
        })
}

pub(crate) fn start(
    agents: &dyn Agents,
    paths: &Paths,
    socket: &Path,
) -> Result<serde_json::Value> {
    let _launch = paths.lock("launch.lock")?;
    if acquire_worker(paths)?.is_none() {
        return running(true, None);
    }
    let id = nonce()?;
    let mut arguments: Vec<std::ffi::OsString> = vec!["--socket".into(), socket.into()];
    if let Some(path) = agents.config_path() {
        arguments.extend(["--config".into(), path.into()]);
    }
    arguments.extend(["schedule", "run", "--startup-id", &id].map(Into::into));
    let unit = user_manager();
    let mut process = if unit {
        let mut process = Process::new("systemd-run");
        // A tmux server first started by the worker lives in its unit;
        // stopping the worker must never take that server or its agents down.
        process.args([
            "--user",
            "--quiet",
            "--collect",
            "--property=KillMode=process",
            "--unit",
        ]);
        process.arg(format!("vendetta-schedule-{id}"));
        // Transient units start from the manager's environment; keep the
        // caller's (provider PATH, XDG state), never its pane identity.
        for (key, value) in std::env::vars_os() {
            if key != "TMUX" && key != "TMUX_PANE" && !value.as_bytes().contains(&b'\n') {
                let mut assignment = std::ffi::OsString::from("--setenv=");
                assignment.push(&key);
                assignment.push("=");
                assignment.push(&value);
                process.arg(assignment);
            }
        }
        process.arg("--").arg(std::env::current_exe()?);
        process
    } else {
        let mut process = Process::new(std::env::current_exe()?);
        process.process_group(0);
        process
    };
    // No log from here: dispatch diagnostics could contain private prompts. On macOS the
    // scheduler keeps its own, private to the user, as its launchd job does.
    let mut child = process
        .args(&arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Start schedule worker")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // systemd-run exits once the unit has started; a direct worker never should.
        match child.try_wait()? {
            Some(status) if unit => ensure!(
                status.success(),
                "systemd-run could not start the schedule worker"
            ),
            Some(_) => bail!("Schedule worker exited before becoming ready"),
            None => {}
        }
        if paths.load::<Worker>("worker.json")?.is_some_and(|worker| {
            worker.id == id && (unit || worker.pid == child.id()) && worker_alive(&worker)
        }) && paths.try_lock("worker.lock")?.is_none()
        {
            let pid = paths
                .load::<Worker>("worker.json")?
                .map(|worker| worker.pid);
            return running(true, pid);
        }
        if Instant::now() >= deadline {
            paths.save("stop.json", &id)?;
            bail!("Schedule worker did not become ready; an owned stop request was persisted");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

pub(crate) fn stop(paths: &Paths) -> Result<serde_json::Value> {
    let _launch = paths.lock("launch.lock")?;
    if acquire_worker(paths)?.is_some() {
        return running(false, None);
    }
    let worker: Worker = paths
        .load("worker.json")?
        .context("Worker identity unavailable; no process was signalled")?;
    ensure!(
        process_start(worker.pid)? == worker.start,
        "Worker identity mismatch; no process was signalled"
    );
    paths.save("stop.json", &worker.id)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if paths.try_lock("worker.lock")?.is_some() {
            return running(false, None);
        }
        ensure!(
            Instant::now() < deadline,
            "Owned stop requested; worker is still finishing dispatch"
        );
        thread::sleep(Duration::from_millis(50));
    }
}
