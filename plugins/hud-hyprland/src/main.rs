//! The Hyprland HUD. Started by the notification worker as
//! `[plugins.hud-hyprland]`, it shows its sections as cards over every window
//! of the focused monitor, stacked in the top-right corner in the configured
//! order: the built-in agents and to-do sections, and any program's own. A
//! running dictation shows above them all. Each card minimizes to its header,
//! from its button or `muxscope-hud-hyprland toggle [SECTION]`, and keeps the
//! place its header is dragged to until a double click or `reset` stacks it
//! again.
mod agents;
mod card;
mod command;
mod config;
mod dictation;
mod open;
mod section;
mod tasks;
mod todo;

use anyhow::{Result, bail, ensure};
use chrono::Utc;
use clap::{Parser, Subcommand};
use muxscope_hyprland_ui::{
    panel::{self, Options, Panel},
    theme::Theme,
};
use muxscope_protocol::{AgentInfo, Heartbeat};
use muxscope_ui_common::{
    icons::IconSet,
    plugin::{terminating, watch_termination},
};
use section::{Color, Section, Span, Text};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};

/// The layers' name, and the start of each card's minimized state and place.
const NAMESPACE: &str = "muxscope-hud";
/// How long a failed click stays in its card's header.
const NOTICE: Duration = Duration::from_secs(5);
/// Dates read "today" and snoozes end without a change in the hub.
const RECOUNT: Duration = Duration::from_secs(30);
const WATCHDOG: Duration = Duration::from_secs(120);

#[derive(Parser)]
#[command(
    name = "muxscope-hud-hyprland",
    version,
    about = "Hyprland HUD for Muxscope; started by the notification worker"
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
    /// Minimize a section to its header, or every section.
    Minimize { section: Option<String> },
    /// Show a section's rows again, or every section's.
    Restore { section: Option<String> },
    /// Minimize or restore a section; with none, minimize every section
    /// unless all are minimized already.
    Toggle { section: Option<String> },
    /// Return a dragged section to the corner's stack, or every section.
    Reset { section: Option<String> },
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
        Some(command) => card_command(cli.config.as_deref(), command),
    }
}

fn card_command(explicit: Option<&Path>, command: Command) -> Result<()> {
    let loaded = config::load(explicit)?;
    let ids: Vec<&str> = std::iter::once(dictation::ID)
        .chain(loaded.hud.sections.iter().map(|s| s.id()))
        .collect();
    let (section, wanted) = match &command {
        Command::Minimize { section } => (section, Some(true)),
        Command::Restore { section } => (section, Some(false)),
        Command::Toggle { section } | Command::Reset { section } => (section, None),
    };
    let chosen = match section {
        Some(name) => {
            ensure!(
                ids.contains(&name.as_str()),
                "The HUD has no section {name}; it has {}",
                ids.join(", ")
            );
            vec![name.as_str()]
        }
        None => ids,
    };
    let keys: Vec<String> = chosen
        .iter()
        .map(|id| panel::minimized_key(NAMESPACE, id))
        .collect();
    if let Command::Reset { .. } = command {
        for key in &keys {
            panel::set_position(key, None)?;
        }
        return Ok(());
    }
    let minimized = wanted.unwrap_or_else(|| !keys.iter().all(|key| panel::minimized(key)));
    for key in &keys {
        panel::set_minimized(key, minimized)?;
    }
    Ok(())
}

/// Where a section's content comes from.
enum Source {
    Agents {
        max: usize,
        feed: Receiver<agents::Agents>,
        agents: Option<Vec<AgentInfo>>,
    },
    Todo {
        max: usize,
        feed: Receiver<Result<todo::Snapshot, String>>,
        snapshot: Option<todo::Snapshot>,
        built: Option<Instant>,
    },
    Command {
        name: String,
        runner: command::Runner,
        last: Section,
    },
}

/// Everything waiting on `feed`: the newest value, if any arrived.
fn newest<T>(feed: &Receiver<Result<T, String>>, name: &str) -> Result<Option<T>> {
    let mut newest = None;
    loop {
        match feed.try_recv() {
            Ok(Ok(value)) => newest = Some(value),
            Ok(Err(error)) => bail!(error),
            Err(TryRecvError::Empty) => return Ok(newest),
            Err(TryRecvError::Disconnected) => bail!("The {name} feed stopped"),
        }
    }
}

impl Source {
    fn new(section: &config::Section) -> Result<Self> {
        Ok(match section {
            config::Section::Agents(agents) => Self::Agents {
                max: agents.max,
                feed: agents::feed()?,
                agents: None,
            },
            config::Section::Todo(todo) => Self::Todo {
                max: todo.max,
                feed: todo::feed()?,
                snapshot: None,
                built: None,
            },
            config::Section::Command(configured) => Self::Command {
                name: configured.name.clone(),
                runner: command::Runner::start(
                    &configured.name,
                    &configured.command,
                    Duration::from_secs(configured.interval_seconds),
                )?,
                last: Section::default(),
            },
        })
    }

    /// What the card shows before the first content.
    fn waiting(&self, icons: &IconSet) -> Section {
        let (title, icon) = match self {
            Self::Agents { .. } => (agents::TITLE, icons.get(agents::ICON)),
            Self::Todo { .. } => (todo::TITLE, icons.get(todo::ICON)),
            Self::Command { name, .. } => (name.as_str(), ""),
        };
        Section {
            title: title.into(),
            icon: icon.into(),
            empty: "Loading…".into(),
            ..Section::default()
        }
    }

    /// A new section when there is news; an error ends the plugin.
    fn poll(&mut self, icons: &IconSet) -> Result<Option<Section>> {
        match self {
            Self::Agents { max, feed, agents } => {
                let Some(next) = newest(feed, "agent")? else {
                    return Ok(None);
                };
                let section = agents::section(&next, *max, icons);
                *agents = Some(next);
                Ok(Some(section))
            }
            Self::Todo {
                max,
                feed,
                snapshot,
                built,
            } => {
                let next = newest(feed, "to-do")?;
                let changed = next.is_some();
                if let Some(next) = next {
                    *snapshot = Some(next);
                }
                let Some(current) = snapshot else {
                    return Ok(None);
                };
                if !changed && built.is_some_and(|at| at.elapsed() < RECOUNT) {
                    return Ok(None);
                }
                *built = Some(Instant::now());
                Ok(Some(todo::section(current, *max, Utc::now(), icons)))
            }
            Self::Command { name, runner, last } => Ok(runner.poll().map(|printed| {
                match printed {
                    Ok(section) => {
                        // A program may leave the title to the configured name.
                        let section = Section {
                            title: if section.title.is_empty() {
                                name.clone()
                            } else {
                                section.title
                            },
                            ..section
                        };
                        *last = section.clone();
                        section
                    }
                    // Keep the header the program last printed.
                    Err(error) => Section {
                        title: if last.title.is_empty() {
                            name.clone()
                        } else {
                            last.title.clone()
                        },
                        icon: last.icon.clone(),
                        error,
                        ..Section::default()
                    },
                }
            })),
        }
    }
}

fn serve(explicit: Option<&Path>) -> Result<()> {
    muxscope_protocol::exit_on_panic();
    // Before any thread starts.
    panel::init()?;
    watch_termination()?;
    let loaded = config::load(explicit)?;
    let icons = IconSet::detect(loaded.icons);
    let mut panel = Panel::new(Options {
        namespace: NAMESPACE,
        level: loaded.hud.layer,
        monitor: loaded.hud.monitor.clone(),
        width: loaded.hud.width_px,
        opacity: loaded.hud.opacity,
        font_size: loaded.hud.font_size,
    })?;
    panel.add(dictation::ID, icons.get(dictation::ICON), dictation::TITLE);
    let mut display = dictation::Display::new(&mut panel.cards[0], &icons)?;
    let mut sources = Vec::new();
    let mut sections = Vec::new();
    for configured in &loaded.hud.sections {
        let source = Source::new(configured)?;
        let waiting = source.waiting(&icons);
        panel.add(configured.id(), &waiting.icon, &waiting.title);
        sections.push(waiting);
        sources.push(source);
    }
    let (clicks, failed) = open::clicks(loaded.socket.clone())?;
    let heartbeat = Heartbeat::new("HUD panel", WATCHDOG);
    let mut notices: Vec<Option<(String, Instant)>> = vec![None; sections.len()];
    let mut shown: Vec<Option<(Section, Theme)>> = vec![None; sections.len()];
    panel::run(panel, card::CSS, move |panel, theme| {
        heartbeat.beat();
        if terminating() {
            return Ok(false);
        }
        display.poll(&mut panel.cards[0], theme)?;
        for (source, section) in sources.iter_mut().zip(&mut sections) {
            if let Some(next) = source.poll(&icons)? {
                *section = next.clean();
            }
        }
        while let Ok((index, error)) = failed.try_recv() {
            if let Some(notice) = notices.get_mut(index) {
                *notice = Some((error, Instant::now()));
            }
        }
        for (index, card) in panel.cards[1..].iter().enumerate() {
            let mut section = sections[index].clone();
            if let Some((error, at)) = &notices[index]
                && at.elapsed() < NOTICE
            {
                section.summary = Text::Spans(vec![Span::new(error.clone(), Color::Error)]);
            }
            if shown[index]
                .as_ref()
                .is_none_or(|(old, styled)| *old != section || styled != theme)
            {
                card::show(card, index, &section, theme, &clicks);
                shown[index] = Some((section, theme.clone()));
            }
        }
        Ok(true)
    })
}
