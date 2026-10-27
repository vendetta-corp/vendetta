//! The Hyprland to-do panel. Started by the notification worker as
//! `[plugins.todo-hyprland]`, it shows the Personal Hub's unfinished tasks in
//! a card under the agent panel, over every window. The header's button, or
//! `muxscope-todo-hyprland toggle`, minimizes the card to its header.
mod config;
mod tasks;

use anyhow::{Result, anyhow, ensure};
use chrono::Utc;
use clap::{Parser, Subcommand};
use gtk::{glib, prelude::*};
use gtk4 as gtk;
use muxscope_hyprland_ui::{
    panel::{self, Options, Panel},
    theme::Theme,
};
use muxscope_protocol::{Client, Event, Heartbeat, Topic};
use muxscope_ui_common::{
    icons::{Icon, IconSet},
    plugin::{control_socket, terminating, watch_termination},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use tasks::{Due, Priority, Status, Task, Tasks};

const NAMESPACE: &str = "muxscope-todo";
/// The agent panel's layer, which this one goes under.
const BELOW: &str = "muxscope-hud";
const HUB: Duration = Duration::from_secs(10);
/// Without a change, the tasks are reread this often, and sooner after an error.
const REFRESH: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(10);
/// Dates read "today" and snoozes end without a change in the hub.
const RECOUNT: Duration = Duration::from_secs(30);
const WATCHDOG: Duration = Duration::from_secs(120);

pub const CSS: &str = "
    .todo-mark { min-width: 1.2em; }
    .todo-when { margin-left: 6px; }
";

#[derive(Parser)]
#[command(
    name = "muxscope-todo-hyprland",
    version,
    about = "Hyprland to-do panel for Muxscope; started by the notification worker"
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
    /// Show the panel's tasks again.
    Restore,
    /// Minimize or restore the panel.
    Toggle,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("muxscope-todo-hyprland: {error:#}");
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

/// The hub's snapshot, or why it could not be read.
type Snapshot = Result<Value, String>;

/// The hub's tasks, reread on each change on a thread of their own. A lost
/// worker connection ends the feed, and with it the plugin.
fn feed() -> Result<Receiver<Result<Snapshot, String>>> {
    let client = Client::connect(&control_socket()?, "todo-hyprland")?;
    client.subscribe(&[Topic::Tasks, Topic::Resync])?;
    client.call("report_health", json!({"state": "running"}))?;
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("todo-feed".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("To-do feed", WATCHDOG);
            let result = (|| -> Result<()> {
                loop {
                    heartbeat.beat();
                    let snapshot = client
                        .call_timeout("hub_projection", json!({}), HUB)
                        .map_err(|error| format!("{error:#}"));
                    let wait = if snapshot.is_ok() { REFRESH } else { RETRY };
                    if sender.send(Ok(snapshot)).is_err() {
                        return Ok(());
                    }
                    let deadline = Instant::now() + wait;
                    while Instant::now() < deadline {
                        heartbeat.beat();
                        ensure!(!client.closed(), "Control connection closed");
                        if let Some(event) = client.next_event(Duration::from_secs(1))?
                            && matches!(event, Event::Tasks | Event::Resync)
                        {
                            break;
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

/// The chooser's status marks.
fn mark(task: &Task) -> (&'static str, &'static str) {
    match task.status {
        Status::Open => ("○", "#7f849c"),
        Status::InProgress => ("◐", "#89b4fa"),
        Status::Blocked => ("⊘", "#f38ba8"),
    }
}

fn widget(task: &Task, (when, due): &(String, Due), theme: &Theme) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.add_css_class("panel-row");
    let (glyph, color) = mark(task);
    let status = gtk::Label::new(None);
    status.set_markup(&format!("<span foreground=\"{color}\">{glyph}</span>"));
    status.add_css_class("todo-mark");
    line.append(&status);
    let title = gtk::Label::new(None);
    let urgency = match task.priority {
        Priority::Urgent => format!("<span foreground=\"{}\">‼</span> ", theme.error.css()),
        Priority::High => "<span foreground=\"#f9e2af\">!</span> ".into(),
        Priority::Normal | Priority::Low => String::new(),
    };
    title.set_markup(&format!(
        "{urgency}{}",
        glib::markup_escape_text(&task.title)
    ));
    title.set_hexpand(true);
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line.append(&title);
    if !when.is_empty() {
        let label = gtk::Label::new(None);
        let color = match due {
            Due::Overdue => theme.error.css(),
            Due::Today => "#f9e2af".into(),
            Due::Later | Due::None => theme.on_surface_variant.css(),
        };
        label.set_markup(&format!(
            "<span foreground=\"{color}\">{}</span>",
            glib::markup_escape_text(when)
        ));
        label.add_css_class("panel-muted");
        label.add_css_class("todo-when");
        line.append(&label);
    }
    let tooltip = match &task.project {
        Some(project) => format!("{} · {project}", task.title),
        None => task.title.clone(),
    };
    line.set_tooltip_text(Some(&tooltip));
    line
}

/// What the body shows, so it is rebuilt only when that changes.
#[derive(Clone, PartialEq)]
enum Shown {
    /// The first tasks with their dates, and how many there are in all.
    Tasks(Vec<(Task, (String, Due))>, usize),
    Message(String),
}

fn serve(explicit: Option<&Path>) -> Result<()> {
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let loaded = config::load(explicit)?;
    panel::init()?;
    let snapshots = feed()?;
    let icons = IconSet::detect(loaded.icons);
    let panel = Panel::new(Options {
        namespace: NAMESPACE,
        icon: icons.get(Icon::Task),
        title: "To-do",
        level: loaded.todo.layer,
        monitor: loaded.todo.monitor.clone(),
        below: Some(BELOW),
        width: loaded.todo.width_px,
    })?;
    let max_tasks = loaded.todo.max_tasks;
    let heartbeat = Heartbeat::new("To-do panel", WATCHDOG);
    let mut snapshot: Option<Snapshot> = None;
    let mut parsed: Option<(Result<Tasks, String>, Instant)> = None;
    let mut shown: Option<(Shown, Theme)> = None;
    let mut summary = String::new();
    panel::run(panel, CSS, move |panel, theme| {
        heartbeat.beat();
        if terminating() {
            return Ok(false);
        }
        loop {
            match snapshots.try_recv() {
                Ok(Ok(next)) => {
                    snapshot = Some(next);
                    parsed = None;
                }
                Ok(Err(error)) => return Err(anyhow!(error)),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Err(anyhow!("The task feed stopped")),
            }
        }
        let Some(snapshot) = &snapshot else {
            return Ok(true);
        };
        let now = Utc::now();
        if parsed
            .as_ref()
            .is_none_or(|(_, at)| at.elapsed() >= RECOUNT)
        {
            let tasks = snapshot.clone().and_then(|value| Tasks::parse(&value, now));
            parsed = Some((tasks, Instant::now()));
        }
        let Some((tasks, _)) = &parsed else {
            return Ok(true);
        };
        let (next_summary, next) = match tasks {
            Ok(tasks) => {
                let overdue = tasks.overdue(now);
                let mut text = format!("{} open", tasks.tasks.len());
                if overdue > 0 {
                    text.push_str(&format!(
                        " · <span foreground=\"{}\">{overdue} overdue</span>",
                        theme.error.css()
                    ));
                }
                let rows = tasks
                    .tasks
                    .iter()
                    .take(max_tasks)
                    .map(|task| (task.clone(), task.when(tasks.zone, now)))
                    .collect();
                (text, Shown::Tasks(rows, tasks.tasks.len()))
            }
            Err(error) => (String::new(), Shown::Message(error.clone())),
        };
        if next_summary != summary {
            panel.header.summary.set_markup(&next_summary);
            summary = next_summary;
        }
        if shown
            .as_ref()
            .is_none_or(|(old, styled)| *old != next || styled != theme)
        {
            panel.clear();
            match &next {
                Shown::Tasks(rows, total) => {
                    if rows.is_empty() {
                        let empty = gtk::Label::new(Some("Nothing to do"));
                        empty.add_css_class("panel-muted");
                        empty.set_xalign(0.0);
                        panel.body.append(&empty);
                    }
                    for (task, when) in rows {
                        panel.body.append(&widget(task, when, theme));
                    }
                    if *total > rows.len() {
                        let more = gtk::Label::new(Some(&format!("+{} more", total - rows.len())));
                        more.add_css_class("panel-muted");
                        more.set_xalign(0.0);
                        panel.body.append(&more);
                    }
                }
                Shown::Message(message) => {
                    let label = gtk::Label::new(Some(message));
                    label.add_css_class("panel-error");
                    label.set_xalign(0.0);
                    label.set_wrap(true);
                    panel.body.append(&label);
                }
            }
            shown = Some((next, theme.clone()));
        }
        Ok(true)
    })
}
