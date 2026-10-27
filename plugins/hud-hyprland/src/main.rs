//! The Hyprland agent panel. Started by the notification worker as
//! `[plugins.hud-hyprland]`, it shows the live agents in a card in the
//! top-right corner of the focused monitor, over every window. Clicking a row
//! opens its agent; the header's button, or `muxscope-hud-hyprland toggle`,
//! minimizes the card to its header.
mod config;
mod open;
mod view;

use anyhow::{Result, anyhow, ensure};
use clap::{Parser, Subcommand};
use gtk::{glib, prelude::*};
use gtk4 as gtk;
use muxscope_hyprland_ui::panel::{self, Options, Panel};
use muxscope_protocol::{AgentInfo, Heartbeat};
use muxscope_ui_common::{
    icons::{Icon, IconSet},
    plugin::{Feed, terminating, watch_termination},
};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

/// The layer's name; the to-do panel stacks below it.
const NAMESPACE: &str = "muxscope-hud";
const FEED: Duration = Duration::from_millis(200);
/// How long a failed open stays in the header.
const NOTICE: Duration = Duration::from_secs(5);
const WATCHDOG: Duration = Duration::from_secs(120);

#[derive(Parser)]
#[command(
    name = "muxscope-hud-hyprland",
    version,
    about = "Hyprland agent panel for Muxscope; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Minimize the panel to its header.
    Minimize,
    /// Show the panel's agents again.
    Restore,
    /// Minimize or restore the panel.
    Toggle,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("muxscope-hud-hyprland: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => serve(cli.config.as_deref()),
        Some(Command::Minimize) => panel::set_minimized(NAMESPACE, true),
        Some(Command::Restore) => panel::set_minimized(NAMESPACE, false),
        Some(Command::Toggle) => panel::set_minimized(NAMESPACE, !panel::minimized(NAMESPACE)),
    }
}

type Agents = Result<Vec<AgentInfo>, String>;

/// The worker's agents, reread on each change on a thread of their own.
fn feed() -> Result<Receiver<Agents>> {
    let mut feed = Feed::connect("hud-hyprland")?;
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("hud-feed".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("HUD feed", WATCHDOG);
            let result = (|| -> Result<()> {
                loop {
                    heartbeat.beat();
                    feed.wait(FEED)?;
                    ensure!(!feed.closed(), "Control connection closed");
                    if feed.dirty() {
                        match feed.agents() {
                            Ok(agents) => {
                                if sender.send(Ok(agents)).is_err() {
                                    return Ok(());
                                }
                            }
                            Err(error) => eprintln!("muxscope-hud-hyprland: {error:#}"),
                        }
                    }
                }
            })();
            if let Err(error) = result {
                let _ = sender.send(Err(format!("{error:#}")));
            }
        })?;
    Ok(receiver)
}

/// Opens agents off the GTK thread; failures come back for the header.
fn opener(socket: PathBuf) -> Result<(Sender<String>, Receiver<String>)> {
    let (opens, panes) = mpsc::channel::<String>();
    let (failures, failed) = mpsc::channel();
    thread::Builder::new()
        .name("hud-open".into())
        .spawn(move || {
            for pane in panes {
                if let Err(error) = open::open(&socket, &pane) {
                    let error = format!("{error:#}");
                    eprintln!("muxscope-hud-hyprland: could not open {pane}: {error}");
                    if failures.send(error).is_err() {
                        return;
                    }
                }
            }
        })?;
    Ok((opens, failed))
}

fn serve(explicit: Option<&Path>) -> Result<()> {
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let loaded = config::load(explicit)?;
    panel::init()?;
    let agents = feed()?;
    let (opens, failed) = opener(loaded.socket.clone())?;
    let icons = IconSet::detect(loaded.icons);
    let panel = Panel::new(Options {
        namespace: NAMESPACE,
        icon: icons.get(Icon::Active),
        title: "Agents",
        level: loaded.hud.layer,
        monitor: loaded.hud.monitor.clone(),
        below: None,
        width: loaded.hud.width_px,
    })?;
    let max_agents = loaded.hud.max_agents;
    let heartbeat = Heartbeat::new("HUD panel", WATCHDOG);
    let mut current: Vec<AgentInfo> = Vec::new();
    let mut notice: Option<(String, Instant)> = None;
    let mut shown: Option<Vec<view::Row>> = None;
    let mut summary = String::new();
    panel::run(panel, view::CSS, move |panel, theme| {
        heartbeat.beat();
        if terminating() {
            return Ok(false);
        }
        loop {
            match agents.try_recv() {
                Ok(Ok(agents)) => current = agents,
                Ok(Err(error)) => return Err(anyhow!(error)),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Err(anyhow!("The agent feed stopped")),
            }
        }
        while let Ok(error) = failed.try_recv() {
            notice = Some((error, Instant::now()));
        }
        let next = match &notice {
            Some((error, at)) if at.elapsed() < NOTICE => format!(
                "<span foreground=\"{}\">{}</span>",
                theme.error.css(),
                glib::markup_escape_text(error)
            ),
            _ => view::summary(&current, &icons),
        };
        if next != summary {
            panel.header.summary.set_markup(&next);
            summary = next;
        }
        let rows = view::rows(&current, max_agents);
        if shown.as_ref() != Some(&rows) {
            panel.clear();
            if rows.is_empty() {
                let empty = gtk::Label::new(Some("No agents are running"));
                empty.add_css_class("panel-muted");
                empty.set_xalign(0.0);
                panel.body.append(&empty);
            }
            for row in &rows {
                let opens = opens.clone();
                panel.body.append(&view::widget(row, &icons, move |pane| {
                    let _ = opens.send(pane);
                }));
            }
            shown = Some(rows);
        }
        Ok(true)
    })
}
