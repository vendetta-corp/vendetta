//! Worker socket handover across restarts, plugin rescan, and live
//! configuration reload.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    net::{TcpListener, TcpStream},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{
            net::{UnixListener, UnixStream},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::Command as Process,
};
use vendetta_plugins::Supervisor;
#[derive(Default, Serialize, Deserialize)]
struct WorkerHandoverMeta {
    proxies: Vec<(String, String, PathBuf)>,
    #[serde(default)]
    awaiting: Vec<(String, String, u64)>,
    tools: bool,
    login_bridge: Option<vendetta_people::login_bridge::Bridge>,
    login_bridge_listener: bool,
    login_bridge_conns: Vec<vendetta_people::login_bridge::HandoverConnState>,
    pipes: Vec<vendetta_link::pipes::SuspendedPipeMeta>,
}

fn worker_handover_path() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("h-wk.sock")
}

pub(super) fn adopt_handover() {
    let loaded = match vendetta_handover::connect_handover(&worker_handover_path()) {
        Ok(Some(loaded)) => loaded,
        Ok(None) => return,
        Err(error) => {
            eprintln!("Worker handover: {error:#}");
            return;
        }
    };
    let (meta_bytes, fds) = loaded;
    let Ok(meta) = serde_json::from_slice::<WorkerHandoverMeta>(&meta_bytes) else {
        return;
    };
    let mut iter = fds.into_iter();
    let mut proxies = Vec::with_capacity(meta.proxies.len());
    for (target, socket, path) in meta.proxies {
        let Some(fd) = iter.next() else {
            return;
        };
        proxies.push((target, socket, path, UnixListener::from(fd)));
    }
    if !proxies.is_empty() {
        crate::worker::proxies::adopt(proxies);
    }
    let mut awaiting = Vec::with_capacity(meta.awaiting.len());
    for (target, socket, remaining_ms) in meta.awaiting {
        let Some(fd) = iter.next() else {
            return;
        };
        awaiting.push(crate::worker::proxies::AwaitingStream {
            target,
            socket,
            remaining_ms,
            stream: UnixStream::from(fd),
        });
    }
    if !awaiting.is_empty() {
        crate::worker::proxies::adopt_awaiting(awaiting);
    }
    if meta.tools
        && let Some(fd) = iter.next()
    {
        crate::tools::pipe::adopt(UnixListener::from(fd));
    }
    if let Some(bridge) = meta.login_bridge {
        let listener = if meta.login_bridge_listener {
            iter.next().map(TcpListener::from)
        } else {
            None
        };
        let mut connections = Vec::with_capacity(meta.login_bridge_conns.len());
        for state in meta.login_bridge_conns {
            let (Some(tcp), Some(unix)) = (iter.next(), iter.next()) else {
                break;
            };
            connections.push(vendetta_people::login_bridge::HandoverConn {
                tcp: TcpStream::from(tcp),
                unix: UnixStream::from(unix),
                state,
            });
        }
        if let Err(error) =
            vendetta_people::login_bridge::adopt(vendetta_people::login_bridge::Handover {
                bridge,
                listener,
                connections,
            })
        {
            eprintln!("Login bridge handover: {error:#}");
        }
    }
    let mut pipes = Vec::with_capacity(meta.pipes.len());
    for pipe_meta in meta.pipes {
        let Some(fd) = iter.next() else {
            break;
        };
        match vendetta_link::pipes::SuspendedPipe::from_parts(pipe_meta, UnixStream::from(fd)) {
            Ok(pipe) => pipes.push(pipe),
            Err(error) => eprintln!("Coordinator pipe handover: {error:#}"),
        }
    }
    if !pipes.is_empty() {
        crate::worker::coordinator::adopt_pipes(pipes);
    }
}

pub(super) fn handover_before_exit() {
    if vendetta_instance::current().is_some() {
        return;
    }
    let proxy_handover = crate::worker::proxies::stop_for_handover();
    let tools = crate::tools::pipe::stop_for_handover();
    let bridge = vendetta_people::login_bridge::stop_for_handover();
    let pipes = crate::worker::coordinator::suspend_for_handover();
    if proxy_handover.listeners.is_empty()
        && proxy_handover.awaiting.is_empty()
        && tools.is_none()
        && bridge.is_none()
        && pipes.is_empty()
    {
        return;
    }
    let mut meta = WorkerHandoverMeta::default();
    let mut fds: Vec<OwnedFd> = Vec::new();
    for (target, socket, path, listener) in proxy_handover.listeners {
        meta.proxies.push((target, socket, path));
        fds.push(OwnedFd::from(listener));
    }
    for item in proxy_handover.awaiting {
        meta.awaiting
            .push((item.target, item.socket, item.remaining_ms));
        fds.push(OwnedFd::from(item.stream));
    }
    if let Some(listener) = tools {
        meta.tools = true;
        fds.push(OwnedFd::from(listener));
    }
    if let Some(handover) = bridge {
        meta.login_bridge = Some(handover.bridge);
        if let Some(listener) = handover.listener {
            meta.login_bridge_listener = true;
            fds.push(OwnedFd::from(listener));
        }
        meta.login_bridge_conns = handover
            .connections
            .iter()
            .map(|conn| conn.state.clone())
            .collect();
        for conn in handover.connections {
            fds.push(OwnedFd::from(conn.tcp));
            fds.push(OwnedFd::from(conn.unix));
        }
    }
    for pipe in pipes {
        let (pipe_meta, stream) = pipe.into_parts();
        meta.pipes.push(pipe_meta);
        fds.push(OwnedFd::from(stream));
    }
    let Ok(meta_bytes) = serde_json::to_vec(&meta) else {
        return;
    };
    let raw: Vec<_> = fds.iter().map(AsRawFd::as_raw_fd).collect();
    if let Err(error) = vendetta_handover::spawn_holder(
        &worker_handover_path(),
        vendetta_handover::grace(),
        &meta_bytes,
        &raw,
    ) {
        eprintln!("Worker handover: {error:#}");
    }
}

/// Reads the config file and applies it, or, when it is invalid or cannot be
/// applied, changes nothing. A change only a restart applies is left to it.
/// Starts the plugins `current` runs that can run now and did not, as a
/// shipped one whose binary was just installed; the rest are left be.
pub(super) fn rescan(
    current: &crate::worker::config_reload::Loaded,
    supervisor: &mut Supervisor,
) -> vendetta_plugins::Changes {
    crate::plugins::configure_harnesses(&current.config);
    crate::plugins::judge(&current.config, &current.raw);
    let (changes, errors) = supervisor.apply(&current.config.plugins, &current.raw, false);
    if !changes.started.is_empty() {
        eprintln!("Plugins installed: started {}", changes.started.join(", "));
    }
    for error in errors {
        eprintln!("Plugins installed: {error}");
    }
    changes
}

pub(super) fn reload(
    watched: &Path,
    current: &mut crate::worker::config_reload::Loaded,
    supervisor: Option<&mut Supervisor>,
) -> Result<crate::worker::config_reload::Outcome> {
    let new = crate::worker::config_reload::Loaded::read(watched)?;
    crate::worker::config_reload::warn_unknown(watched, &new.unknown);
    vendetta_base::settings::placement::warn_ignored(
        &vendetta_base::settings::placement::own_rules(watched),
        new.config.coordinator.is_some(),
    );
    vendetta_base::placement::configure(&new.config);
    crate::control::delegated::forget_removed(&new.config.owner.agents_may);
    let plan = crate::worker::config_reload::Plan::new(current, &new);
    let mut outcome = crate::worker::config_reload::Outcome {
        sections: plan.sections.clone(),
        restart: plan.restart.clone(),
        ..Default::default()
    };
    if plan.sections.is_empty() || plan.restart.is_some() {
        return Ok(outcome);
    }
    // What can fail comes first, so a failure leaves everything as it was.
    if plan.master {
        vendetta_agents::agents::master_start::configure(
            &new.config.master,
            new.config.terminal_tmux().socket.as_deref(),
            vendetta_base::config::running().map(Path::to_path_buf),
        )?;
    }
    if plan.harnesses {
        vendetta_agents::agents::harnesses::configure(&new.config.harnesses);
    }
    // Cheap, and read as each reminder is set or due.
    vendetta_agents::agents::relay::configure(&new.config.teams);
    // Its tags may have changed, which the coordinator picks shared settings by.
    if plan.sections.contains("worker") {
        vendetta_projects::projects::registry::want_sync();
    }
    if plan.sections.contains("workflows") {
        vendetta_projects::workflows::configure(&new.config.workflows);
    }
    vendetta_agents::agents::terminal::configure_plugins(&new.config.plugins);
    vendetta_agents::agents::pictures::configure(&new.config.plugins);
    vendetta_people::claude_proxy::configure(&new.config.claude, &new.config.plugins);
    if plan.launch {
        vendetta_agents::agents::terminal::configure(&new.config.launch);
    }
    // A harness's `command` turns its plugin on, whatever `PATH` holds.
    // Placement rules alone bar and free plugins.
    let plugins = plan.shared
        || ["plugins", "placement"]
            .iter()
            .any(|section| plan.sections.contains(*section));
    if plugins || plan.harnesses {
        match supervisor {
            Some(supervisor) => {
                crate::plugins::configure_harnesses(&new.config);
                crate::plugins::judge(&new.config, &new.raw);
                (outcome.plugins, outcome.errors) =
                    supervisor.apply(&new.config.plugins, &new.raw, plan.shared);
                // One that has not declared itself tries again now, not after its backoff.
                let asked: Vec<String> = vendetta_agents::agents::harness_plugins::never_declared()
                    .into_iter()
                    .filter(|name| {
                        let table = |raw: &toml::Table| {
                            raw.get("harnesses")?
                                .get(name.strip_prefix("harness-")?)
                                .cloned()
                        };
                        table(&current.raw) != table(&new.raw)
                            && !outcome.plugins.started.contains(name)
                            && !outcome.plugins.restarted.contains(name)
                    })
                    .collect();
                supervisor.restart(&asked);
                outcome.plugins.restarted.extend(asked);
            }
            None if !plugins => {}
            None if vendetta_plugins::enabled_plugins(&new.config.plugins)
                .next()
                .is_some() =>
            {
                outcome
                    .errors
                    .push("plugins need the control socket, which is unavailable".into())
            }
            None => {}
        }
    }
    *current = new;
    crate::worker::harnesses::reloaded();
    Ok(outcome)
}

/// Replaces this worker with a fresh one, same executable and arguments, once
/// it has stopped its plugins and released its socket and lock.
pub(super) fn restart_worker(reason: &str) -> Result<()> {
    eprintln!("Config changed ({reason}); the worker restarts to apply it");
    let current = std::env::current_exe()?;
    let text = current.to_string_lossy();
    let current = PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(&text));
    let error = Process::new(&current)
        .args(std::env::args_os().skip(1))
        .exec();
    Err(error).context("Restart the worker")
}
