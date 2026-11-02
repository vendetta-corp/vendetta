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
        }
    }
}

/// The process of the focused desktop window; 0 with none.
fn focused_window() -> Result<u32> {
    let window: muxscope_ui_common::desktop::Window =
        muxscope_ui_common::desktop::query(None, &["-j", "activewindow"])
            .context("Only a Hyprland desktop has desktop-wide shortcuts")?;
    Ok(window.pid)
}

/// The `muxscope` a host runs for the key, with the config this one read.
fn program(config: Option<&Path>) -> Result<Vec<String>> {
    let mut program = vec![std::env::current_exe()?.to_string_lossy().into_owned()];
    if let Some(path) = config {
        program.extend(["--config".to_owned(), path.to_string_lossy().into_owned()]);
    }
    Ok(program)
}

pub(crate) fn command(
    hosts: &Hosts,
    path: Option<&Path>,
    config: &Config,
    action: Action,
    key: &str,
    window: Option<u32>,
) -> Result<()> {
    let window = match window {
        Some(window) => window,
        None => focused_window()?,
    };
    if hosts.shortcut(window, key, action.name(), &program(path)?)? {
        return Ok(());
    }
    let client = hosts.viewport_in(window);
    let client = client.as_deref();
    match action {
        Action::Chooser | Action::History | Action::Overview => {
            let focus = (action == Action::History).then_some(crate::config::Focus::History);
            let overview = action == Action::Overview;
            match client {
                Some(client) => navigation::popup(hosts, client, path, focus, overview),
                None => hosts.float(&navigation::chooser_command(
                    hosts, None, path, focus, overview,
                )?),
            }
        }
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
    }
}
