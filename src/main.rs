//! The `vendetta` binary: the CLI, and the worker and scheduler it starts. The
//! chooser is `vendetta tui` (`apps/tui`), a command its plugin registers.

mod agents;
mod chooser;
mod claude;
mod claude_proxy;
mod config;
mod control;
mod git_proxy;
mod hosts;
mod listing;
mod people;
mod plugins;
mod projects;
mod scheduling;
mod secrets;
mod worker;

use vendetta_media as media;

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
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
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
    /// Override ~/.config/vendetta/config.toml.
    #[arg(long)]
    config: Option<PathBuf>,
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
enum GitProxyCommand {
    /// The hosts it serves, and each target's state and use; never a token.
    Status {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Action {
    /// Print a live snapshot as JSON.
    Snapshot,
    #[command(about = agents::agent_cli::ABOUT, long_about = agents::agent_cli::LONG_ABOUT)]
    Agent {
        #[command(subcommand)]
        command: agents::agent_cli::Command,
    },
    /// Services plugins serve: list them, or call one's method through the worker.
    Service {
        #[command(subcommand)]
        command: agents::agent_cli::ServiceCommand,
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
        action: hosts::shortcut::Action,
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
    /// Open the live agent a vendetta://conversation/… link names, in the
    /// terminal you are at.
    Open { link: String },
    /// Project files (vendetta.toml): trust a folder, see and start its agents.
    Project {
        #[command(subcommand)]
        command: projects::file::Command,
    },
    /// Manage native cron and one-time schedules and their Vendetta worker.
    Schedule {
        #[command(subcommand)]
        command: Box<scheduling::Command>,
    },
    /// Tools for the pages agents write for the Vendetta app.
    Page {
        #[command(subcommand)]
        command: agents::pages::Command,
    },
    /// Add, update, and remove people: a Vendetta each under your account, their agents in containers.
    Instance {
        #[command(subcommand)]
        command: people::instances::Command,
    },
    /// A one-time pairing code for a new app device, from the plugin that
    /// pairs them; what `vendetta instance pair` runs as the person.
    #[command(hide = true)]
    Pair {
        /// Print `{code, qr, web_url, expires_ms}` as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Runs a person's Vendetta command in their folders (their units run this).
    #[command(hide = true)]
    Person {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Project machines: containers that run a project's agents on a private clone.
    Machine {
        #[command(subcommand)]
        command: people::machines::cli::Command,
    },
    /// Share container projects and chats with other people on this computer.
    Share {
        #[command(subcommand)]
        command: people::peers::cli::Command,
    },
    /// What you can connect or are given (GitHub and the like): list, connect, disconnect.
    Providers {
        #[command(subcommand)]
        command: Option<people::connections::Command>,
    },
    /// The Claude proxy: the admin's Claude login for machines and instances.
    ClaudeProxy {
        #[command(subcommand)]
        command: ClaudeProxyCommand,
    },
    /// The git proxy: the admin's git login for machines and instances.
    GitProxy {
        #[command(subcommand)]
        command: GitProxyCommand,
    },
    /// Inside a machine in token mode: relay a loopback port to the Claude proxy's socket.
    #[command(hide = true)]
    ClaudeForward {
        #[arg(long, default_value = claude_proxy::FORWARD)]
        listen: String,
        #[arg(long, default_value = "/run/vendetta-claude/claude.sock")]
        socket: PathBuf,
    },
    /// The MCP server Claude runs for one the admin shares: relays it to the
    /// admin's proxy socket, which runs it as the admin.
    #[command(hide = true)]
    McpBridge { socket: PathBuf },
    /// Secrets from your password manager: providers, search, requests,
    /// grants, the audit, and confirming the config's secrets.
    Secret {
        #[command(subcommand)]
        command: secrets::cli::Command,
    },
    /// Check config.toml, or have the worker apply it now.
    Config {
        #[command(subcommand)]
        command: worker::config_reload::Command,
    },
    /// Run the worker: alerts, the control socket, and supervised plugins.
    Notify {
        #[command(subcommand)]
        command: worker::notifications::Command,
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
        sound: worker::alerts::Sound,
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
        sound: worker::alerts::Sound,
    },
    /// Show a Live Activity on the owner's iPhone: what this agent is doing,
    /// with progress, a timer, and counters. One per agent.
    Live {
        #[command(subcommand)]
        command: worker::live::Command,
    },
    #[command(hide = true)]
    ClaudeBridge,
    /// Inside a machine: the host worker's link to this machine's worker.
    #[command(hide = true)]
    MachineReport,
    /// Record a lifecycle hook from stdin. Silent and always exits successfully.
    Hook {
        /// The harness whose hook this is. Without it nothing is recorded,
        /// and the hook still exits quietly so it never blocks the harness.
        #[arg(long)]
        provider: Option<String>,
    },
    /// Merge observer hooks into ~/.codex/hooks.json, preserving other hooks.
    InstallHooks,
    /// Install the omp lifecycle extension in ~/.omp/agent/extensions/.
    InstallOmp,
    /// Install the native Claude Code integration, preserving unrelated settings.
    InstallClaude,
    /// Install a harness plugin's integration (`vendetta install gemini`): its
    /// observer hooks, extension, or launcher.
    Install {
        /// The harness, as its plugin `harness-ID` declares it.
        id: String,
    },
    /// A command a plugin registers, such as `tui`.
    #[command(external_subcommand)]
    Plugin(Vec<String>),
}

/// The commands built into `vendetta`, which a plugin's never replace.
pub(crate) fn builtin_commands() -> Vec<String> {
    let command = Cli::command();
    let mut names: Vec<String> = command
        .get_subcommands()
        .flat_map(|sub| std::iter::once(sub.get_name()).chain(sub.get_all_aliases()))
        .map(str::to_owned)
        .collect();
    names.push("help".to_owned());
    names
}

/// Before the arguments are parsed: the config file named ahead of the
/// command, and whether the help or a plugin command may need plugins'
/// commands, which a built-in's run never reads.
fn plugin_listing() -> (Option<PathBuf>, bool) {
    let mut config = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--config" => config = arguments.next().map(PathBuf::from),
            "--socket" | "--client" => {
                arguments.next();
            }
            _ if argument.starts_with("--config=") => {
                config = argument.strip_prefix("--config=").map(PathBuf::from);
            }
            _ if argument.starts_with('-') => {}
            name => {
                let builtin =
                    name != "help" && builtin_commands().iter().any(|known| known == name);
                return (config, !builtin);
            }
        }
    }
    (config, true)
}

/// The commands enabled plugins register, from the config on disk.
fn plugin_commands(config: Option<PathBuf>) -> Result<plugins::commands::Commands> {
    let config = config::Config::load(config)?;
    plugins::commands::resolve(&config, &builtin_commands())
}

fn main() -> Result<()> {
    vendetta_protocol::few_arenas();
    // Plugin commands under their own heading; an unreadable config lists none.
    let (config_path, listing) = plugin_listing();
    let listed = listing.then(|| plugin_commands(config_path).ok()).flatten();
    let mut command = Cli::command();
    if let Some(help) = listed.as_ref().and_then(plugins::commands::Commands::help) {
        command = command.after_help(help);
    }
    let cli = match Cli::from_arg_matches(&command.clone().get_matches()) {
        Ok(cli) => cli,
        Err(error) => error.exit(),
    };
    if cli.command.is_none() {
        command.print_help()?;
        println!();
        return Ok(());
    }
    if let Some(Action::Plugin(arguments)) = &cli.command {
        let (name, rest) = arguments.split_first().context("Name a command")?;
        let commands = plugin_commands(cli.config.clone())?;
        let Some(registered) = commands.find(name) else {
            eprintln!(
                "error: unrecognized subcommand '{name}'\n\nFor more information, try '--help'."
            );
            std::process::exit(2);
        };
        // The global options it was given reach the command, then the rest.
        let mut globals = Vec::new();
        for (flag, value) in [
            (
                "--config",
                cli.config
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned()),
            ),
            (
                "--socket",
                cli.socket
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned()),
            ),
            ("--client", cli.client.clone()),
        ] {
            if let Some(value) = value {
                globals.extend([flag.to_owned(), value]);
            }
        }
        return plugins::commands::exec(registered, &globals, rest);
    }
    if matches!(cli.command, Some(Action::ClaudeBridge)) {
        return claude::bridge::run();
    }
    if matches!(cli.command, Some(Action::MachineReport)) {
        return people::machines::report::run();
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
            return worker::alerts::cancel_command(id);
        }
        let request = worker::alerts::Request {
            text: text.unwrap_or_default(),
            after,
            at,
            sound,
        };
        return worker::alerts::command(&request, "Alert");
    }
    if let Some(Action::Timer {
        duration,
        text,
        sound,
    }) = cli.command
    {
        let timer = worker::alerts::Timer {
            duration,
            text,
            sound,
        };
        return worker::alerts::command(&timer.into(), "Timer");
    }
    if let Some(Action::Live { command }) = cli.command {
        return worker::live::command(command);
    }
    if let Some(Action::Person { name, command }) = &cli.command {
        return people::person::run(name, command);
    }
    if let Some(Action::Instance { command }) = cli.command {
        return people::instances::command(cli.config, command);
    }
    if let Some(Action::Machine { command }) = cli.command {
        return people::machines::cli::command(cli.config, command);
    }
    if let Some(Action::Secret { command }) = cli.command {
        return secrets::cli::command(command);
    }
    if let Some(Action::Share { command }) = cli.command {
        return people::peers::cli::command(command);
    }
    if let Some(Action::Providers { command }) = cli.command {
        return people::connections::command(
            command.unwrap_or(people::connections::Command::List { json: false }),
        );
    }
    if let Some(Action::ClaudeProxy {
        command: ClaudeProxyCommand::Status { json },
    }) = cli.command
    {
        return claude_proxy::status_command(json);
    }
    if let Some(Action::GitProxy {
        command: GitProxyCommand::Status { json },
    }) = cli.command
    {
        return git_proxy::status_command(json);
    }
    if let Some(Action::ClaudeForward { listen, socket }) = &cli.command {
        return claude_proxy::forward(listen, socket);
    }
    if let Some(Action::McpBridge { socket }) = &cli.command {
        return claude_proxy::mcp_bridge::run(socket);
    }
    if let Some(Action::Project { command }) = cli.command {
        return projects::file::command(command);
    }
    if let Some(Action::Agent { command }) = cli.command {
        return agents::agent_cli::command(command);
    }
    if let Some(Action::Service { command }) = cli.command {
        return agents::agent_cli::service(command);
    }
    if let Some(Action::Hook { provider }) = &cli.command {
        if let Some(provider) = provider {
            let _ = agents::hooks::record(provider);
        }
        return Ok(());
    }
    if matches!(cli.command, Some(Action::InstallHooks)) {
        return agents::hooks::install("codex");
    }
    if matches!(cli.command, Some(Action::InstallOmp)) {
        return agents::hooks::install("omp");
    }
    if matches!(cli.command, Some(Action::InstallClaude)) {
        return claude::install::install();
    }
    if let Some(Action::Install { id }) = &cli.command {
        return plugins::install_harness(cli.config.clone(), id);
    }
    if let Some(Action::Config { command }) = cli.command {
        return worker::config_reload::command(cli.config, command);
    }
    let config = config::Config::load(cli.config.clone())?;
    agents::master_start::configure(
        &config.master,
        config.host_tmux().socket.as_deref(),
        cli.config.clone(),
    )?;
    agents::harnesses::configure(&config.harnesses);
    agents::terminal::configure(&config.launch);
    agents::relay::configure(&config.teams);
    if let Some(Action::Pair { json }) = cli.command {
        use std::os::unix::process::CommandExt;
        let argv = plugins::pairing(&config, cli.config.as_deref(), json)?;
        let error = std::process::Command::new(&argv[0]).args(&argv[1..]).exec();
        return Err(error).with_context(|| format!("Run {}", argv[0]));
    }
    if let Some(Action::Page { command }) = cli.command {
        return agents::pages::command(command);
    }
    if let Some(Action::Schedule { command }) = cli.command {
        let socket = cli.socket.unwrap_or_else(|| config.tmux_socket());
        return scheduling::command(Some(socket), *command);
    }
    if let Some(Action::Notify { command }) = cli.command {
        return worker::notifications::command(cli.config, command);
    }
    // Outside tmux, the worker's own tmux socket, whether or not it runs.
    let socket = cli.socket.clone().or_else(|| {
        std::env::var_os("TMUX")
            .is_none()
            .then(|| config.tmux_socket())
    });
    let hosts = hosts::host::open(socket)?;
    match cli.command {
        Some(Action::Snapshot) => {
            plugins::identify_kept_harnesses(&config);
            let mut monitor = agents::discovery::Monitor::default();
            let mut panes = hosts::host::Host::panes(hosts.as_ref())?;
            monitor.refresh(&mut panes);
            println!("{}", serde_json::to_string_pretty(&panes)?);
            Ok(())
        }
        Some(Action::MasterFocus) => {
            let client = hosts.current_viewport(cli.client.as_deref())?;
            chooser::navigation::focus_master(&hosts, client.as_deref(), &config.master.project)
        }
        Some(Action::LastAgent) => {
            chooser::navigation::focus_previous_agent(&hosts, cli.client.as_deref())
        }
        Some(Action::AgentFocus { pane, agent }) => match (pane, agent) {
            (_, Some(key)) => {
                chooser::navigation::focus_machine_agent(&hosts, cli.client.as_deref(), &key)
            }
            (Some(pane), None) => {
                chooser::navigation::focus_agent(&hosts, cli.client.as_deref(), &pane)
            }
            (None, None) => anyhow::bail!("Name a pane or --agent"),
        },
        Some(Action::Open { link }) => chooser::open::command(&hosts, cli.client.as_deref(), &link),
        Some(Action::MasterStart) => {
            anyhow::ensure!(
                agents::master_start::project(hosts::host::Host::socket(hosts.as_ref()))?
                    == Some(config.master.project.as_str()),
                "Master startup requires the configured master socket"
            );
            let receipt = control::methods::Control::new(hosts.clone())
                .call("start_master", serde_json::json!({}))?;
            println!("{}", receipt);
            Ok(())
        }
        Some(Action::Shortcut {
            action,
            key,
            window,
            host,
        }) => hosts::shortcut::command(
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
            chooser::navigation::toggle_agents_layout(&hosts, cli.client.as_deref())
        }
        _ => anyhow::bail!("Unknown command; see `vendetta --help`"),
    }
}

#[cfg(test)]
mod cli_tests {
    #[test]
    fn the_command_line_is_consistent() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }

    /// A hook installed before hooks named their harness still parses, so it
    /// exits quietly instead of failing a harness's tool call or prompt.
    #[test]
    fn a_hook_without_its_harness_parses_and_names_none() {
        use clap::Parser;
        let cli = super::Cli::try_parse_from(["vendetta", "hook"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(super::Action::Hook { provider: None })
        ));
        let cli = super::Cli::try_parse_from(["vendetta", "hook", "--provider", "codex"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(super::Action::Hook { provider: Some(ref id) }) if id == "codex"
        ));
    }
}
