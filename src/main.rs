mod admin;
mod agent_cli;
mod alerts;
mod auto_delete;
mod canvas;
mod canvas_ui;
mod capabilities;
mod chooser_layout;
mod claude_bridge;
mod claude_install;
mod claude_proxy;
mod codex;
mod config;
mod connections;
mod control_server;
mod deletion;
mod dialog;
mod file_wake;
mod graphics;
mod harnesses;
mod history;
mod hooks;
mod host;
mod hud_kitty;
mod instances;
pub(crate) use muxscope_ui_common::icons;
mod interactive;
mod kept;
mod keys;
mod launch;
mod launch_ui;
mod lifecycle;
mod machines;
mod machines_ui;
mod master_start;
mod mcp_bridge;
mod mcp_control;
mod mcp_messages;
mod mutes;
mod names;
mod navigation;
mod peers;
mod tailnet;
mod teams;
use muxscope_media as media;
mod notifications;
mod open;
mod overview;
mod overview_ui;
mod pages;
mod person;
mod personal_hub;
mod plugins;
mod preview;
mod project_file;
mod project_file_ui;
mod project_reconcile;
mod prompts;
mod providers;
mod relay;
mod schedule_dispatch;
mod scheduling;
mod scheduling_ui;
mod screen;
mod server;
mod session_profiles;
mod session_ui;
mod shared_reload;
mod shared_tools;
mod shortcut;
mod tasks_ui;
mod terminal;
mod titles;
mod ui;
mod visibility;
mod voice_share;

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
    /// Initially focus the tree (the projects, in the projects view) or activity history (overrides TOML).
    #[arg(long, value_enum)]
    focus: Option<config::Focus>,
    /// Open on the overview dashboard; leaving it closes the chooser.
    #[arg(long)]
    overview: bool,
    #[command(subcommand)]
    command: Option<Action>,
}

#[derive(Subcommand)]
enum ClaudeProxyCommand {
    /// The login's expiry and refresh, and each target's state and use; never a token.
    Status {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Action {
    /// Open a popup on the explicit originating tmux client.
    Popup {
        /// Initially focus the tree (the projects, in the projects view) or activity history (overrides TOML).
        #[arg(long, value_enum)]
        focus: Option<config::Focus>,
        /// Open on the overview dashboard; leaving it closes the chooser.
        #[arg(long)]
        overview: bool,
    },
    /// Print a live snapshot as JSON.
    Snapshot,
    #[command(about = agent_cli::ABOUT, long_about = agent_cli::LONG_ABOUT)]
    Agent {
        #[command(subcommand)]
        command: agent_cli::Command,
    },
    /// The Personal Hub, for the configured Master: REQUEST is a JSON object,
    /// "-" reads it from stdin.
    Hub {
        #[arg(value_enum)]
        operation: agent_cli::HubOperation,
        request: Option<String>,
    },
    /// Start the configured Master through the shared guarded managed launcher.
    MasterStart,
    /// Open the existing configured Master terminal without launching an agent.
    MasterFocus,
    /// Open the previously focused live agent on this exact client.
    LastAgent,
    /// Open this project's Agents on this exact client.
    AgentsFocus,
    /// Toggle this project's Agents on this exact client between the one in
    /// view and all of them side by side.
    AgentsLayout,
    /// A desktop-wide shortcut, run where the owner is; the shortcuts plugin binds these.
    Shortcut {
        action: shortcut::Action,
        /// The key that ran it, which a terminal passes on unchanged.
        #[arg(long)]
        key: String,
        /// The desktop window's process; the focused window's by default.
        #[arg(long, hide = true)]
        window: Option<u32>,
        /// The host to use whatever has focus, such as kitty.
        #[arg(long)]
        host: Option<String>,
    },
    /// Open the live agent in an exact tmux pane, such as %12, or a machine's
    /// agent by its process key, on the client.
    AgentFocus {
        /// The agent's exact tmux pane, such as %12.
        #[arg(required_unless_present = "agent", conflicts_with = "agent")]
        pane: Option<String>,
        /// A machine agent's process key, for an agent with no host pane of its own.
        #[arg(long, value_name = "KEY")]
        agent: Option<String>,
    },
    /// Open the live agent a muxscope://conversation/… link names, in the
    /// terminal you are at.
    Open { link: String },
    /// Project files (muxscope.toml): trust a folder, see and start its agents.
    Project {
        #[command(subcommand)]
        command: project_file::Command,
    },
    /// Manage native cron and one-time schedules and their Muxscope worker.
    Schedule {
        #[command(subcommand)]
        command: Box<scheduling::Command>,
    },
    /// Control the top-right agent panel in Kitty on Hyprland.
    HudKitty {
        #[command(subcommand)]
        command: hud_kitty::Command,
    },
    /// Tools for the pages agents write for the Muxscope app.
    Page {
        #[command(subcommand)]
        command: pages::Command,
    },
    /// Add, update, and remove people: a Muxscope each under your account, their agents in containers.
    Instance {
        #[command(subcommand)]
        command: instances::Command,
    },
    /// Runs a person's Muxscope command in their folders (their units run this).
    #[command(hide = true)]
    Person {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Project machines: containers that run a project's agents on a private clone.
    Machine {
        #[command(subcommand)]
        command: machines::cli::Command,
    },
    /// Share container projects and chats with other people on this computer.
    Share {
        #[command(subcommand)]
        command: peers::cli::Command,
    },
    /// What you can connect or are given (GitHub and the like): list, connect, disconnect.
    Providers {
        #[command(subcommand)]
        command: Option<connections::Command>,
    },
    /// The Claude proxy: the admin's Claude login for machines and instances.
    ClaudeProxy {
        #[command(subcommand)]
        command: ClaudeProxyCommand,
    },
    /// Inside a machine in token mode: relay a loopback port to the Claude proxy's socket.
    #[command(hide = true)]
    ClaudeForward {
        #[arg(long, default_value = claude_proxy::FORWARD)]
        listen: String,
        #[arg(long, default_value = "/run/muxscope-claude/claude.sock")]
        socket: PathBuf,
    },
    /// The MCP server Claude runs for one the admin shares: relays it to the
    /// admin's proxy socket, which runs it as the admin.
    #[command(hide = true)]
    McpBridge { socket: PathBuf },
    /// Run optional desktop/ntfy alerts and configured agent messaging.
    Notify {
        #[command(subcommand)]
        command: notifications::Command,
    },
    /// Sound an alert on the owner's devices, in this agent's chat, now or up
    /// to a day ahead. Pending alerts live in the worker's memory only.
    Alert {
        /// What the alert says: one line of at most 300 characters.
        #[arg(required_unless_present = "cancel")]
        text: Option<String>,
        /// Fire after this long, such as 90s, 5m, or 1h30m.
        #[arg(long = "in", value_name = "DURATION", conflicts_with = "at")]
        after: Option<String>,
        /// Fire at HH:MM local time (today, or tomorrow once that has passed)
        /// or at an RFC 3339 instant.
        #[arg(long, value_name = "TIME")]
        at: Option<String>,
        /// The sound devices play.
        #[arg(long, value_enum, default_value = "ping")]
        sound: alerts::Sound,
        /// Cancel the pending alert or timer with this ID instead.
        #[arg(long, value_name = "ID", conflicts_with_all = ["text", "after", "at"])]
        cancel: Option<u64>,
    },
    /// Start a timer the owner's app counts down, sounding when it ends: an
    /// alert set DURATION ahead.
    Timer {
        /// How long, such as 90s, 25m, or 1h30m; at most a day.
        duration: String,
        /// What it says when it ends (default: "Time's up").
        text: Option<String>,
        /// The sound devices play.
        #[arg(long, value_enum, default_value = "ping")]
        sound: alerts::Sound,
    },
    #[command(hide = true)]
    ClaudeBridge,
    /// Inside a machine: the host worker's link to this machine's worker.
    #[command(hide = true)]
    MachineReport,
    /// Record a lifecycle hook from stdin. Silent and always exits successfully.
    Hook {
        #[arg(long, value_enum, default_value = "codex")]
        provider: hooks::Provider,
    },
    /// Merge observer hooks into ~/.codex/hooks.json, preserving other hooks.
    InstallHooks,
    /// Install the omp lifecycle extension in ~/.omp/agent/extensions/.
    InstallOmp,
    /// Install the native Claude Code integration, preserving unrelated settings.
    InstallClaude,
    /// Merge observer hooks into ~/.gemini/settings.json, preserving settings.
    InstallGemini,
    /// Install the OpenCode observer in its config directory's plugins/.
    InstallOpencode,
}

fn main() -> Result<()> {
    muxscope_protocol::few_arenas();
    let cli = Cli::parse();
    if matches!(cli.command, Some(Action::ClaudeBridge)) {
        return claude_bridge::run();
    }
    if matches!(cli.command, Some(Action::MachineReport)) {
        return machines::report::run();
    }
    if let Some(Action::Alert {
        text,
        after,
        at,
        sound,
        cancel,
    }) = cli.command
    {
        if let Some(id) = cancel {
            return alerts::cancel_command(id);
        }
        let request = alerts::Request {
            text: text.unwrap_or_default(),
            after,
            at,
            sound,
        };
        return alerts::command(&request, "Alert");
    }
    if let Some(Action::Timer {
        duration,
        text,
        sound,
    }) = cli.command
    {
        let timer = alerts::Timer {
            duration,
            text,
            sound,
        };
        return alerts::command(&timer.into(), "Timer");
    }
    if let Some(Action::Person { name, command }) = &cli.command {
        return person::run(name, command);
    }
    if let Some(Action::Instance { command }) = cli.command {
        return instances::command(cli.config, command);
    }
    if let Some(Action::Machine { command }) = cli.command {
        return machines::cli::command(cli.config, command);
    }
    if let Some(Action::Share { command }) = cli.command {
        return peers::cli::command(command);
    }
    if let Some(Action::Providers { command }) = cli.command {
        return connections::command(command.unwrap_or(connections::Command::List { json: false }));
    }
    if let Some(Action::ClaudeProxy {
        command: ClaudeProxyCommand::Status { json },
    }) = cli.command
    {
        return claude_proxy::status_command(json);
    }
    if let Some(Action::ClaudeForward { listen, socket }) = &cli.command {
        return claude_proxy::forward(listen, socket);
    }
    if let Some(Action::McpBridge { socket }) = &cli.command {
        return mcp_bridge::run(socket);
    }
    if let Some(Action::Project { command }) = cli.command {
        return project_file::command(command);
    }
    if let Some(Action::Agent { command }) = cli.command {
        return agent_cli::command(command);
    }
    if let Some(Action::Hub { operation, request }) = cli.command {
        return agent_cli::hub(operation, request);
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
        return notifications::command(cli.config, command);
    }
    let config = config::Config::load(cli.config.clone())?;
    master_start::configure(
        &config.master,
        config.host_tmux().socket.as_deref(),
        cli.config.clone(),
    )?;
    harnesses::configure(&config.harnesses)?;
    terminal::configure(&config.launch)?;
    if let Some(Action::Page { command }) = cli.command {
        return pages::command(&config, command);
    }
    if let Some(Action::Schedule { command }) = cli.command {
        let socket = cli.socket.unwrap_or_else(|| config.tmux_socket());
        return scheduling::command(Some(socket), *command);
    }
    if let Some(Action::Notify { command }) = cli.command {
        return notifications::command(cli.config, command);
    }
    // Outside tmux, the worker's own tmux socket, whether or not it runs.
    let socket = cli.socket.clone().or_else(|| {
        std::env::var_os("TMUX")
            .is_none()
            .then(|| config.tmux_socket())
    });
    let hosts = host::open(socket)?;
    match cli.command {
        // Chooser options before `popup` count too.
        Some(Action::Popup { focus, overview }) => navigation::popup(
            &hosts,
            cli.client.as_deref().context("popup requires --client")?,
            cli.config.as_deref(),
            focus.or(cli.focus),
            overview || cli.overview,
        ),
        Some(Action::Snapshot) => {
            let mut monitor = codex::Monitor::default();
            let mut panes = host::Host::panes(hosts.as_ref())?;
            monitor.refresh(&mut panes);
            println!("{}", serde_json::to_string_pretty(&panes)?);
            Ok(())
        }
        Some(Action::MasterFocus) => {
            let client = hosts.current_viewport(cli.client.as_deref())?;
            if let Some(client) = client.as_deref()
                && visibility::forward_master(&hosts, client)?
            {
                return Ok(());
            }
            navigation::focus_master(&hosts, client.as_deref(), &config.master.project)
        }
        Some(Action::LastAgent) => navigation::focus_previous_agent(&hosts, cli.client.as_deref()),
        Some(Action::AgentFocus { pane, agent }) => match (pane, agent) {
            (_, Some(key)) => navigation::focus_machine_agent(&hosts, cli.client.as_deref(), &key),
            (Some(pane), None) => navigation::focus_agent(&hosts, cli.client.as_deref(), &pane),
            (None, None) => anyhow::bail!("Name a pane or --agent"),
        },
        Some(Action::Open { link }) => open::command(&hosts, cli.client.as_deref(), &link),
        Some(Action::MasterStart) => {
            anyhow::ensure!(
                master_start::project(host::Host::socket(hosts.as_ref()))?
                    == Some(config.master.project.as_str()),
                "Master startup requires the configured master socket"
            );
            let start = config
                .master
                .start
                .as_ref()
                .context("Configure master.start before starting the Master")?;
            let receipt = mcp_control::Control::new(hosts.clone()).call(
                "start_master",
                serde_json::json!({
                    "project":config.master.project,
                    "cwd":start.cwd,
                    "command":start.command,
                }),
            )?;
            println!("{}", receipt);
            Ok(())
        }
        Some(Action::Shortcut {
            action,
            key,
            window,
            host,
        }) => shortcut::command(
            &hosts,
            cli.config.as_deref(),
            &config,
            action,
            &key,
            window,
            host.as_deref(),
        ),
        Some(Action::AgentsFocus) => {
            let client = hosts
                .current_viewport(cli.client.as_deref())?
                .context("agents-focus needs a terminal to show them in")?;
            let target = hosts.agents_pane(&client)?;
            hosts.show(Some(&client), &target)
        }
        Some(Action::AgentsLayout) => {
            navigation::toggle_agents_layout(&hosts, cli.client.as_deref())
        }
        Some(Action::HudKitty { command }) => {
            hud_kitty::command(host::Host::socket(hosts.as_ref()), cli.config, command)
        }
        _ => {
            let mut config = config;
            if let Some(focus) = cli.focus {
                config.focus = focus;
            }
            ui::run((*hosts).clone(), cli.client, config, cli.overview)
        }
    }
}

#[cfg(test)]
mod cli_tests {
    #[test]
    fn the_command_line_is_consistent() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }
}
