//! `muxscope shortcut`: a desktop-wide key, bound by the shortcuts plugin. The
//! focused desktop window decides what it does. A host whose window it is takes
//! the key as its own, as Kitty's mapping would; a multiplexer's client inside
//! it acts as that multiplexer's binding would; anywhere else the chooser floats
//! over the window, and the agent it opens comes forward wherever it runs.
use crate::{config::Config, host::Hosts, navigation};
use anyhow::{Context, Result};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Action {
    Chooser,
    History,
    Overview,
    Master,
    Previous,
    Agents,
    Layout,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::Chooser => "chooser",
            Self::History => "history",
            Self::Overview => "overview",
            Self::Master => "master",
            Self::Previous => "previous",
            Self::Agents => "agents",
            Self::Layout => "layout",
        }
    }
}

/// The app in front as the key was pressed, which the shortcuts plugin passes
/// on where the desktop told it, as the Muxscope app does on macOS.
const FOCUSED_ENV: &str = "MUXSCOPE_FOCUSED_PID";

/// The process of the focused desktop window; 0 with none.
pub(crate) fn focused_window() -> Result<u32> {
    if let Some(pid) = std::env::var(FOCUSED_ENV)
        .ok()
        .and_then(|pid| pid.parse().ok())
    {
        return Ok(pid);
    }
    let window: muxscope_ui_common::hyprland::Window =
        muxscope_ui_common::hyprland::query("activewindow")
            .context("Desktop-wide shortcuts need Hyprland, or the Muxscope app on macOS")?;
    Ok(u32::try_from(window.pid).unwrap_or(0))
}

/// The `muxscope` a host runs for the key, with the config this one read.
fn program(config: Option<&Path>) -> Result<Vec<String>> {
    // A worker outlives the binary an install replaces; name the file there now.
    let mut program = vec![
        crate::plugins::sibling("muxscope")?
            .to_string_lossy()
            .into_owned(),
    ];
    if let Some(path) = config {
        program.extend(["--config".to_owned(), path.to_string_lossy().into_owned()]);
    }
    Ok(program)
}

/// Muxscope's own actions, which the worker offers for desktop-wide keys:
/// `muxscope:chooser` and the rest, each acting where the owner is.
pub(crate) fn actions(config: Option<&Path>) -> Result<Vec<muxscope_protocol::Action>> {
    let program = program(config)?;
    Ok([
        (Action::Chooser, "Muxscope chooser"),
        (Action::History, "Muxscope chooser on its history"),
        (Action::Overview, "Muxscope overview"),
        (Action::Master, "Open the Master"),
        (Action::Previous, "Previous agent"),
        (Action::Agents, "This project's Agents"),
        (
            Action::Layout,
            "This project's Agents side by side, or the one in view",
        ),
    ]
    .into_iter()
    .map(|(action, description)| muxscope_protocol::Action {
        name: format!("muxscope:{}", action.name()),
        run: program
            .iter()
            .cloned()
            .chain(["shortcut", action.name(), "--key", muxscope_protocol::KEY].map(str::to_owned))
            .collect(),
        description: description.into(),
    })
    .collect())
}

pub(crate) fn command(
    hosts: &Hosts,
    path: Option<&Path>,
    config: &Config,
    action: Action,
    key: &str,
    window: Option<u32>,
    host: Option<&str>,
) -> Result<()> {
    let window = match window {
        Some(window) => window,
        None => focused_window()?,
    };
    let program = program(path)?;
    let focus = (action == Action::History).then_some(crate::config::Focus::History);
    let overview = action == Action::Overview;
    let chooser = || navigation::chooser_command(hosts, None, path, focus, overview);
    // Where the key acts: in the focused window's own host, else in the
    // viewport inside that window; `host` names the one to use whatever has focus.
    let client = match host {
        None => {
            if hosts.shortcut(window, key, action.name(), &program)? {
                return Ok(());
            }
            hosts.viewport_in(window)
        }
        Some(kind) => {
            let backend = hosts
                .backends()
                .into_iter()
                .find(|backend| backend.kind() == kind)
                .with_context(|| format!("The {kind} host is not running"))?;
            if backend.shortcut(window, key, action.name(), &program)? {
                return Ok(());
            }
            if matches!(action, Action::Chooser | Action::History | Action::Overview) {
                anyhow::ensure!(
                    backend.float(&chooser()?)?,
                    "The {kind} host cannot float the chooser"
                );
                return Ok(());
            }
            // Its window used last.
            backend
                .viewports()?
                .into_iter()
                .next()
                .map(|viewport| viewport.id)
        }
    };
    let client = client.as_deref();
    match action {
        Action::Chooser | Action::History | Action::Overview => match client {
            Some(client) => navigation::popup(hosts, client, path, focus, overview),
            None => hosts.float(&chooser()?),
        },
        Action::Master => {
            if let Some(client) = client
                && crate::visibility::forward_master(hosts, client)?
            {
                return Ok(());
            }
            navigation::focus_master(hosts, client, &config.master.project)
        }
        Action::Previous => navigation::focus_previous_agent(hosts, client),
        Action::Agents => {
            let client = client.context("This project's Agents need a terminal that shows it")?;
            let target = hosts.agents_pane(client)?;
            hosts.show(Some(client), &target)
        }
        Action::Layout => {
            let client = client.context("This project's Agents need a terminal that shows them")?;
            navigation::toggle_agents_layout(hosts, Some(client))
        }
    }
}
