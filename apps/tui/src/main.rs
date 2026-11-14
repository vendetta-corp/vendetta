//! `muxscope-tui`, run as `muxscope tui`: the chooser in the terminal. A client of the user's worker,
//! through its control socket, and of the terminal hosts, through theirs.

mod canvas_ui;
mod chooser_layout;
mod config;
mod dialog;
mod graphics;
mod host;
mod keys;
mod launch_options;
mod launch_ui;
mod machines_ui;
mod overview_ui;
mod preview;
mod project_file_ui;
mod scheduling_ui;
mod server;
mod session_ui;
mod tasks_ui;
mod ui;

#[cfg(test)]
pub(crate) mod test_support {
    /// A temporary directory with a short, canonical path. On macOS the usual
    /// one lies behind the `/var` symlink and is long for a socket's path.
    pub(crate) fn tempdir() -> std::io::Result<tempfile::TempDir> {
        if cfg!(target_os = "macos") {
            tempfile::Builder::new()
                .prefix("mx")
                .tempdir_in("/private/tmp")
        } else {
            tempfile::tempdir()
        }
    }
}

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(version, about, bin_name = "muxscope tui")]
struct Cli {
    /// The tmux server to show: the one this runs in, else the worker's.
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    /// Originating tmux client (set by the popup binding).
    #[arg(long, global = true)]
    client: Option<String>,
    /// Override ~/.config/muxscope/config.toml.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Initially focus the tree (the projects, in the projects view) or activity history (overrides [tui] focus).
    #[arg(long, value_enum, global = true)]
    focus: Option<config::Focus>,
    /// Open on the overview dashboard; leaving it closes the chooser.
    #[arg(long, global = true)]
    overview: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the chooser in a popup on the explicit originating tmux client.
    Popup,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let socket = match cli.socket.clone() {
        Some(socket) => Some(socket),
        // Outside tmux, the worker's own tmux server, whether or not it runs.
        None if std::env::var_os("TMUX").is_none() => worker_tmux_socket(),
        None => None,
    };
    let hosts = host::hosts(muxscope_host::client::resolve_socket(socket)?);
    if let Some(Command::Popup) = cli.command {
        let client = cli.client.as_deref().context("popup requires --client")?;
        return popup(&hosts, client, &cli);
    }
    let mut config = config::Config::load(cli.config.clone())?;
    if let Some(focus) = cli.focus {
        config.focus = focus;
    }
    ui::run(hosts, cli.client, config, cli.overview)
}

/// The tmux server the worker serves, when one runs.
fn worker_tmux_socket() -> Option<PathBuf> {
    let socket = muxscope_protocol::socket_path().ok()?;
    let worker = muxscope_protocol::Client::connect(&socket, "chooser").ok()?;
    Some(worker.welcome().tmux_socket.clone())
}

/// Show the chooser in a popup over `viewport`.
fn popup(hosts: &host::Hosts, viewport: &str, cli: &Cli) -> Result<()> {
    let command = chooser_command(
        hosts.socket(),
        viewport,
        cli.config.as_deref(),
        cli.focus,
        cli.overview,
    )?;
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    let title = if cli.overview {
        " Overview "
    } else {
        " Muxscope "
    };
    hosts.popup(viewport, title, &command)
}

/// This chooser's argv for `viewport`.
fn chooser_command(
    socket: &Path,
    viewport: &str,
    config: Option<&Path>,
    focus: Option<config::Focus>,
    overview: bool,
) -> Result<Vec<String>> {
    let mut command = vec![
        std::env::current_exe()?.to_string_lossy().into_owned(),
        "--socket".to_owned(),
        socket.to_string_lossy().into_owned(),
        "--client".to_owned(),
        viewport.to_owned(),
    ];
    if let Some(path) = config {
        command.extend(["--config".to_owned(), path.to_string_lossy().into_owned()]);
    }
    if let Some(focus) = focus {
        command.extend(["--focus".to_owned(), focus.argument().to_owned()]);
    }
    if overview {
        command.push("--overview".to_owned());
    }
    Ok(command)
}

#[cfg(test)]
mod cli_tests {
    #[test]
    fn the_command_line_is_consistent() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }
}
