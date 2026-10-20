mod claude_bridge;
mod claude_install;
mod codex;
mod config;
mod control_server;
use muxscope_credentials as credentials;
mod desktop;
mod graphics;
mod harnesses;
mod history;
mod hooks;
mod hud;
mod icons;
mod input;
mod interactive;
mod keys;
mod launch_ui;
mod lifecycle;
mod managed;
mod master_mcp_install;
mod master_start;
mod mcp;
mod mcp_control;
mod mcp_messages;
use muxscope_media as media;
mod messaging;
mod notifications;
mod personal_hub;
mod preview;
mod providers;
mod schedule_dispatch;
mod scheduling;
mod scheduling_ui;
mod session_profiles;
mod session_ui;
mod speech;
mod tabs;
mod titles;
mod tmux;
mod transcription;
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
    #[arg(long, global = true)]
    client: Option<String>,
    /// Override ~/.config/muxscope/config.toml.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Initially focus the tree or activity history (overrides TOML).
    #[arg(long, value_enum, global = true)]
    focus: Option<config::Focus>,
    #[command(subcommand)]
    command: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Open a popup on the explicit originating tmux client.
    Popup,
    /// Print a live snapshot as JSON.
    Snapshot,
    /// Serve local agent-control tools over MCP stdio.
    Mcp,
    /// Start the configured Master through the shared guarded managed launcher.
    MasterStart,
    /// Open the existing configured Master terminal without launching an agent.
    MasterFocus,
    /// Manage native UTC cron and one-time schedules and their Muxscope worker.
    Schedule {
        #[command(subcommand)]
        command: scheduling::Command,
    },
    /// Control the floating top-right agent panel (Kitty/Hyprland).
    Hud {
        #[command(subcommand)]
        command: hud::Command,
    },
    /// Supply live agent labels for tmux's tab bar.
    Tabs {
        #[command(subcommand)]
        command: tabs::Command,
    },
    /// Run optional desktop/ntfy alerts and configured agent messaging.
    Notify {
        #[command(subcommand)]
        command: notifications::Command,
    },
    #[command(hide = true)]
    ClaudeBridge,
    /// Record a lifecycle hook from stdin. Silent and always exits successfully.
    Hook {
        #[arg(long, value_enum, default_value = "codex")]
        provider: hooks::Provider,
    },
    /// Merge observer hooks into ~/.codex/hooks.json, preserving other hooks.
    InstallHooks,
    /// Install the omp lifecycle extension in ~/.omp/agent/extensions/.
    InstallOmp,
    /// Update OMP Master MCP, or explicitly create a private native Claude MCP config.
    InstallMasterMcp {
        #[arg(long, value_enum, default_value = "omp")]
        provider: session_profiles::Provider,
        /// Fresh file in an existing private directory; required for Claude.
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Install the native Claude Code integration, preserving unrelated settings.
    InstallClaude,
    /// Merge observer hooks into ~/.gemini/settings.json, preserving settings.
    InstallGemini,
    /// Install the OpenCode observer in its config directory's plugins/.
    InstallOpencode,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if matches!(cli.command, Some(Action::ClaudeBridge)) {
        return claude_bridge::run();
    }
    if let Some(Action::Hook { provider }) = &cli.command {
        let _ = hooks::record(*provider);
        return Ok(());
    }
    if matches!(cli.command, Some(Action::InstallHooks)) {
        return hooks::install(hooks::Provider::Codex);
    }
    if matches!(cli.command, Some(Action::InstallOmp)) {
        return hooks::install_omp();
    }
    if let Some(Action::InstallMasterMcp { provider, path }) = &cli.command {
        return master_mcp_install::install_provider(
            *provider,
            path.as_deref(),
            cli.socket.as_deref(),
            cli.config.as_deref(),
        );
    }
    if matches!(cli.command, Some(Action::InstallClaude)) {
        return claude_install::install();
    }
    if matches!(cli.command, Some(Action::InstallGemini)) {
        return hooks::install(hooks::Provider::Gemini);
    }
    if matches!(cli.command, Some(Action::InstallOpencode)) {
        return hooks::install_opencode();
    }
    if let Some(Action::Notify {
        command: command @ notifications::Command::Recovery { .. },
    }) = cli.command
    {
        return notifications::command(cli.socket, cli.config, command);
    }
    let config = config::Config::load(cli.config.clone())?;
    master_start::configure(&config.messaging, cli.config.clone())?;
    harnesses::configure(&config.harnesses)?;
    if let Some(Action::Schedule { command }) = cli.command {
        return scheduling::command(cli.socket, command);
    }
    if let Some(Action::Notify { command }) = cli.command {
        return notifications::command(cli.socket, cli.config, command);
    }
    let tmux = tmux::Tmux::new(cli.socket)?;
    match cli.command {
        Some(Action::Popup) => tmux.popup(
            cli.client.as_deref().context("popup requires --client")?,
            cli.config.as_deref(),
            cli.focus,
        ),
        Some(Action::Snapshot) => {
            let mut monitor = codex::Monitor::default();
            let mut panes = tmux.panes()?;
            monitor.refresh(&mut panes);
            println!("{}", serde_json::to_string_pretty(&panes)?);
            Ok(())
        }
        Some(Action::Mcp) => mcp::run(tmux),
        Some(Action::MasterFocus) => {
            let client = tmux.navigation_client(cli.client.as_deref())?;
            if let Some(client) = client.as_deref()
                && visibility::forward_master(&tmux, client)?
            {
                return Ok(());
            }
            tmux.focus_master(client.as_deref(), &config.messaging.master_project)
        }
        Some(Action::MasterStart) => {
            anyhow::ensure!(
                master_start::project(&tmux.socket)?
                    == Some(config.messaging.master_project.as_str()),
                "Master startup requires the configured messaging socket"
            );
            let start = config
                .messaging
                .master_start
                .as_ref()
                .context("Configure messaging.master_start before starting the Master")?;
            let receipt = mcp_control::Control::new(tmux).call(
                "start_master",
                serde_json::json!({
                    "project":config.messaging.master_project,
                    "cwd":start.cwd,
                    "command":start.command,
                }),
            )?;
            println!("{}", receipt);
            Ok(())
        }
        Some(Action::Hud { command }) => hud::command(tmux, cli.config, command),
        Some(Action::Tabs { command }) => tabs::command(tmux, cli.config, command),
        _ => {
            let mut config = config;
            if let Some(focus) = cli.focus {
                config.focus = focus;
            }
            ui::run(tmux, cli.client, config)
        }
    }
}
