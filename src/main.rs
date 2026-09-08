mod codex;
mod config;
mod desktop;
mod graphics;
mod history;
mod hooks;
mod hud;
mod icons;
mod keys;
mod preview;
mod titles;
mod tmux;
mod ui;
mod visibility;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Connect to a specific tmux socket.
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    /// Originating tmux client (set by the popup binding).
    #[arg(long)]
    client: Option<String>,
    /// Override ~/.config/muxscope/config.toml.
    #[arg(long)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Open a popup on the explicit originating tmux client.
    Popup,
    /// Print a live snapshot as JSON.
    Snapshot,
    /// Control the floating top-right agent panel (Kitty/Hyprland).
    Hud {
        #[command(subcommand)]
        command: hud::Command,
    },
    /// Record a Codex lifecycle hook from stdin. Always exits successfully.
    Hook,
    /// Merge observer hooks into ~/.codex/hooks.json, preserving other hooks.
    InstallHooks,
    /// Install the omp lifecycle extension in ~/.omp/agent/extensions/.
    InstallOmp,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if matches!(cli.command, Some(Action::Hook)) {
        if let Err(error) = hooks::record() {
            eprintln!("muxscope hook: {error:#}");
        }
        return Ok(());
    }
    if matches!(cli.command, Some(Action::InstallHooks)) {
        return hooks::install();
    }
    if matches!(cli.command, Some(Action::InstallOmp)) {
        return hooks::install_omp();
    }
    let tmux = tmux::Tmux::new(cli.socket)?;
    match cli.command {
        Some(Action::Popup) => tmux.popup(
            cli.client.as_deref().context("popup requires --client")?,
            cli.config.as_deref(),
        ),
        Some(Action::Snapshot) => {
            let mut monitor = codex::Monitor::default();
            let mut panes = tmux.panes()?;
            monitor.refresh(&mut panes);
            println!("{}", serde_json::to_string_pretty(&panes)?);
            Ok(())
        }
        Some(Action::Hud { command }) => hud::command(tmux, cli.config, command),
        _ => ui::run(tmux, cli.client, config::Config::load(cli.config)?),
    }
}
