//! `vendetta shortcut`: a desktop-wide key, bound by the shortcuts plugin. The
//! focused desktop window decides what it does. A terminal whose window it is takes
//! the key as its own, as Kitty's mapping would; a multiplexer's client inside
//! it acts as that multiplexer's binding would; anywhere else the chooser floats
//! over the window, and the agent it opens comes forward wherever it runs.
use crate::chooser::navigation;
use anyhow::{Context, Result};
use std::path::Path;
use vendetta_agents::terminals::terminal::Terminals;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Action {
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
/// on where the desktop told it, as the Vendetta app does on macOS.
const FOCUSED_ENV: &str = "VENDETTA_FOCUSED_PID";

/// The process of the focused desktop window; 0 with none.
pub(super) fn focused_window() -> Result<u32> {
    if let Some(pid) = vendetta_instance::var(FOCUSED_ENV)
        .ok()
        .and_then(|pid| pid.parse().ok())
    {
        return Ok(pid);
    }
    let window: vendetta_ui_common::hyprland::Window =
        vendetta_ui_common::hyprland::query("activewindow")
            .context("Desktop-wide shortcuts need Hyprland, or the Vendetta app on macOS")?;
    Ok(u32::try_from(window.pid).unwrap_or(0))
}

/// The `vendetta` a terminal runs for the key, with the config this one read.
fn program(config: Option<&Path>) -> Result<Vec<String>> {
    // A worker outlives the binary an install replaces; name the file there now.
    let mut program = vec![
        vendetta_plugins::sibling("vendetta")?
            .to_string_lossy()
            .into_owned(),
    ];
    if let Some(path) = config {
        program.extend(["--config".to_owned(), path.to_string_lossy().into_owned()]);
    }
    Ok(program)
}

/// Vendetta's own actions, which the worker offers for desktop-wide keys:
/// `vendetta:chooser` and the rest, each acting where the owner is.
pub(crate) fn actions(config: Option<&Path>) -> Result<Vec<vendetta_protocol::Action>> {
    let program = program(config)?;
    Ok([
        (Action::Chooser, "Vendetta chooser"),
        (Action::History, "Vendetta chooser on its history"),
        (Action::Overview, "Vendetta overview"),
        (Action::Master, "Open the Master"),
        (Action::Previous, "Previous agent"),
        (Action::Agents, "This project's Agents"),
        (
            Action::Layout,
            "This project's Agents side by side, or the one in view",
        ),
    ]
    .into_iter()
    .map(|(action, description)| vendetta_protocol::Action {
        name: format!("vendetta:{}", action.name()),
        run: program
            .iter()
            .cloned()
            .chain(["shortcut", action.name(), "--key", vendetta_protocol::KEY].map(str::to_owned))
            .collect(),
        description: description.into(),
    })
    .collect())
}

pub(crate) fn command(
    terminals: &Terminals,
    path: Option<&Path>,
    action: Action,
    key: &str,
    window: Option<u32>,
    terminal: Option<&str>,
) -> Result<()> {
    let window = match window {
        Some(window) => window,
        None => focused_window()?,
    };
    let program = program(path)?;
    let view = vendetta_terminal::keys::ChooserView::of_action(action.name())
        .unwrap_or(vendetta_terminal::keys::ChooserView::Tree);
    let chooser = || navigation::chooser_command(terminals, None, path, view);
    // Where the key acts: in the focused window's own terminal, else in the
    // viewport inside that window; `terminal` names the one to use whatever has focus.
    let client = match terminal {
        None => {
            if terminals.shortcut(window, key, action.name(), &program)? {
                return Ok(());
            }
            terminals.viewport_in(window)
        }
        Some(kind) => {
            let backend = terminals
                .backends()
                .into_iter()
                .find(|backend| backend.kind() == kind)
                .with_context(|| format!("The {kind} terminal is not running"))?;
            if backend.shortcut(window, key, action.name(), &program)? {
                return Ok(());
            }
            if matches!(action, Action::Chooser | Action::History | Action::Overview) {
                anyhow::ensure!(
                    backend.float(&chooser()?)?,
                    "The {kind} terminal cannot float the chooser"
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
            Some(client) => navigation::popup(terminals, client, path, view),
            None => terminals.float(&chooser()?),
        },
        Action::Master => navigation::focus_master(terminals, client),
        Action::Previous => navigation::focus_previous_agent(terminals, client),
        Action::Agents => {
            let client = client.context("This project's Agents need a terminal that shows it")?;
            let target = terminals.agents_pane(client)?;
            terminals.show(Some(client), &target)
        }
        Action::Layout => {
            let client = client.context("This project's Agents need a terminal that shows them")?;
            navigation::toggle_agents_layout(terminals, Some(client))
        }
    }
}
