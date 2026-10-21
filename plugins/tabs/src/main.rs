//! Optional tmux tab labels. Publishes only the per-window
//! `@muxscope-tab-label` option from the agents the core reports.
mod config;
mod labels;

use anyhow::{Result, ensure};
use clap::Parser;
use muxscope_protocol::AgentInfo;
use muxscope_ui_common::{
    icons::IconSet,
    plugin::{Feed, terminating, watch_termination},
    tmux::Tmux,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Toggled by `muxscope tabs start|stop`.
const ENABLED: &str = "@muxscope-tabs-enabled";
const LABEL: &str = "@muxscope-tab-label";
const TICK: Duration = Duration::from_millis(200);
/// How often the enable flag is read and published labels are reconciled with
/// tmux, which also repairs labels that were cleared or changed externally.
const CONTROL: Duration = Duration::from_secs(1);

#[derive(Parser)]
#[command(
    name = "muxscope-tabs",
    version,
    about = "tmux tab labels for Muxscope; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    serve(Cli::parse().config.as_deref())
}

fn enabled(tmux: &Tmux) -> bool {
    tmux.call(&["show-options", "-gqv", ENABLED])
        .is_ok_and(|value| value.trim() == "1")
}

fn publish(tmux: &Tmux, labels: &HashMap<String, String>) -> Result<()> {
    let windows = tmux.call(&[
        "list-windows",
        "-a",
        "-F",
        &format!("#{{window_id}}\x1f#{{{LABEL}}}"),
    ])?;
    let mut seen = HashSet::new();
    for line in windows.lines() {
        let Some((window, previous)) = line.split_once('\x1f') else {
            continue;
        };
        if !seen.insert(window) {
            continue;
        }
        let next = labels.get(window).map(String::as_str).unwrap_or_default();
        if previous != next {
            // Windows can close between discovery and publishing. The next pass
            // reconciles labels, including cleared or externally changed options.
            let _ = if next.is_empty() {
                tmux.call(&["set-option", "-wuq", "-t", window, LABEL])
            } else {
                tmux.call(&["set-option", "-w", "-t", window, LABEL, next])
            };
        }
    }
    Ok(())
}

fn serve(explicit: Option<&Path>) -> Result<()> {
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let mut loaded = config::load(explicit)?;
    let tmux = Tmux::new(&loaded.socket);
    let mut feed = Feed::connect("tabs")?;
    let mut mode = loaded.icons;
    let mut icons = IconSet::detect(mode);
    let mut agents: Vec<AgentInfo> = Vec::new();
    let mut active = false;
    let mut published: Option<HashMap<String, String>> = None;
    let mut checked = Instant::now() - CONTROL;
    let heartbeat = muxscope_protocol::Heartbeat::new("Tab labels", Duration::from_secs(120));
    let mut reconciled = Instant::now() - CONTROL;
    while !terminating() {
        heartbeat.beat();
        if checked.elapsed() >= CONTROL {
            checked = Instant::now();
            if let Ok(next) = config::load(explicit) {
                ensure!(
                    next.socket == loaded.socket,
                    "master.socket changed; restart the worker"
                );
                loaded = next;
                if loaded.icons != mode {
                    mode = loaded.icons;
                    icons = IconSet::detect(mode);
                }
            }
            let wanted = loaded.enabled && enabled(&tmux);
            if active && !wanted {
                let _ = publish(&tmux, &HashMap::new());
                published = None;
            }
            active = wanted;
        }
        feed.wait(TICK)?;
        ensure!(!feed.closed(), "Control connection closed");
        if !active {
            continue;
        }
        if feed.dirty() {
            match feed.agents() {
                Ok(next) => agents = next,
                Err(error) => eprintln!("muxscope tabs: {error:#}"),
            }
        }
        let labels = labels::labels(&agents, &icons, loaded.title_width.into());
        if published.as_ref() != Some(&labels) || reconciled.elapsed() >= CONTROL {
            if publish(&tmux, &labels).is_ok() {
                published = Some(labels);
            }
            reconciled = Instant::now();
        }
    }
    // Monitoring stops with the worker: leave no labels behind.
    if active {
        let _ = publish(&tmux, &HashMap::new());
    }
    Ok(())
}
