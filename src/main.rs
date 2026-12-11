//! The `vendetta` binary: the CLI, and the worker and scheduler it starts. The
//! chooser is `vendetta tui` (`apps/tui`), a command its plugin registers.

mod chooser;
#[cfg(test)]
mod config_keys;
mod control;
mod plugins;
mod tools;
mod worker;

#[cfg(test)]
mod fleet_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod world;

use anyhow::{Context, Result};

/// The worker samples its heap as it runs (`vendetta notify memory`); a
/// command that never starts sampling only counts bytes.
#[global_allocator]
static HEAP: vendetta_protocol::heap::Sampled = vendetta_protocol::heap::Sampled;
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

/// `vendetta tools`.
#[derive(Subcommand)]
enum ToolsCommand {
    /// The gateway's servers, the other workers' gateways, and each place
    /// that takes tools with the sessions using each server; never a definition.
    Status {
        #[arg(long)]
        json: bool,
    },
}

/// `vendetta api`.
#[derive(Subcommand)]
enum ApiCommand {
    /// The control socket's methods as an OpenRPC document, or with --app the
    /// app protocol's frames as JSON Schema: names alone, or with --json the
    /// document, which docs.vendetta.sh/schema/ publishes.
    Schema {
        /// The app protocol (docs/app-protocol.md) instead of the control socket.
        #[arg(long)]
        app: bool,
        /// Print the whole document.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Action {
    /// Print a live snapshot as JSON.
    Snapshot,
    #[command(about = vendetta_agents::agents::agent_cli::ABOUT, long_about = vendetta_agents::agents::agent_cli::LONG_ABOUT)]
    Agent {
        #[command(subcommand)]
        command: vendetta_agents::agents::agent_cli::Command,
    },
    /// Services plugins serve: list them, or call one's method through the worker.
    Service {
        #[command(subcommand)]
        command: vendetta_agents::agents::agent_cli::ServiceCommand,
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
        action: chooser::shortcut::Action,
        /// The key that ran it, which a terminal passes on unchanged.
        #[arg(long)]
        key: String,
        /// The desktop window's process; the focused window's by default.
        #[arg(long, hide = true)]
        window: Option<u32>,
        /// The terminal to use whatever has focus, such as kitty.
        #[arg(long)]
        terminal: Option<String>,
    },
    /// Open the live agent in an exact tmux pane, such as %12, or a sandbox's
    /// agent by its process key, on the client.
    AgentFocus {
        /// The agent's exact tmux pane, such as %12.
        #[arg(required_unless_present = "agent", conflicts_with = "agent")]
        pane: Option<String>,
        /// A sandbox agent's process key, for an agent with no host pane of its own.
        #[arg(long, value_name = "KEY")]
        agent: Option<String>,
    },
    /// Open the live agent a vendetta://conversation/… link names, in the
    /// terminal you are at.
    Open { link: String },
    /// Project files (vendetta.toml): see and start their agents; trust a project from the chooser or app.
    Project {
        #[command(subcommand)]
        command: vendetta_projects::projects::file::Command,
    },
    /// Manage native cron and one-time schedules and their Vendetta worker.
    Schedule {
        #[command(subcommand)]
        command: Box<vendetta_scheduler::Command>,
    },
    /// Tools for the pages agents write for the Vendetta app.
    Page {
        #[command(subcommand)]
        command: vendetta_agents::agents::pages::Command,
    },
    /// Add, connect, update, and remove people: a Vendetta each under your account, their agents in sandboxes.
    People {
        #[command(subcommand)]
        command: vendetta_people::people::members::Command,
    },
    /// A one-time pairing code for a new app device, from the plugin that
    /// pairs them; what `vendetta people connect` runs as the person.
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
    /// Sandboxes: a project's own isolated place (a container or a VM) that runs its agents on a private clone.
    Sandbox {
        #[command(subcommand)]
        command: vendetta_people::people::sandboxes::cli::Command,
    },
    /// Hosts this worker makes as VMs, each with a worker that joins your
    /// coordinator.
    Host {
        #[command(subcommand)]
        command: vendetta_people::hosts::cli::Command,
    },
    /// The VM folder that VM sandboxes and hosts share.
    Vm {
        #[command(subcommand)]
        command: vendetta_people::hosts::cli::VmCommand,
    },
    /// What people and projects get from you (Claude, Git, Voice, skills, MCP
    /// servers, passwords), and sandbox projects shared with a person.
    Share(vendetta_people::people::sharing::cli::Share),
    /// What you can connect or are given (GitHub and the like): list, connect, disconnect.
    Providers {
        #[command(subcommand)]
        command: Option<vendetta_people::people::connections::Command>,
    },
    /// Your skills and MCP tools for projects and people (the tools plugin).
    Tools {
        #[command(subcommand)]
        command: ToolsCommand,
    },
    /// Inside a sandbox in token mode: relay a loopback port to the Claude proxy's socket.
    #[command(hide = true)]
    ClaudeForward {
        #[arg(long, default_value = vendetta_people::claude_proxy::FORWARD)]
        listen: String,
        #[arg(long, default_value = "/run/vendetta-link/claude/claude.sock")]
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
        command: vendetta_secrets::cli::Command,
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
        sound: worker::alerts::SoundArg,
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
        sound: worker::alerts::SoundArg,
    },
    /// Show a Live Activity on the owner's iPhone: what this agent is doing,
    /// with progress, a timer, and counters. One per agent.
    Live {
        #[command(subcommand)]
        command: worker::live::Command,
    },
    /// A coordinator: what one owner's workers share, and the link between them.
    Coordinator {
        #[command(subcommand)]
        command: vendetta_coordinator::coordinator::Command,
    },
    /// Inside a sandbox: the host worker's link to this sandbox's worker.
    #[command(hide = true)]
    SandboxReport,
    /// This boot and each PID's start, as the worker identifies processes,
    /// as JSON `{boot, starts: {PID: START}}`, a start empty for one gone: what a
    /// harness extension that has no other way to the kernel's process data asks.
    #[command(hide = true)]
    ProcessIdentity { pids: Vec<u32> },
    /// Install a harness plugin's integration (`vendetta install ID`): its
    /// observer hooks, extension, or launcher.
    Install {
        /// The harness, as its plugin `harness-ID` declares it.
        id: String,
    },
    /// Take a harness plugin's integration out again (`vendetta uninstall ID`): its
    /// hooks and extension; the provider's other hooks and settings stay.
    Uninstall {
        /// The harness, as its plugin `harness-ID` declares it.
        id: String,
    },
    /// Publish this install as a signed release, or show this worker's release key.
    Release {
        #[command(subcommand)]
        command: vendetta_coordinator::update::Release,
    },
    /// Install a release, or return to what the last one replaced.
    Update {
        #[command(subcommand)]
        command: vendetta_coordinator::update::Update,
    },
    /// The control socket's and app protocol's machine-readable schemas.
    Api {
        #[command(subcommand)]
        command: ApiCommand,
    },
    /// Plugins from a Git repository: install, list, update, remove, turn
    /// on or off, and search the public index.
    #[command(name = "plugin")]
    PluginInstall {
        #[command(subcommand)]
        command: plugins::install::cli::Command,
    },
    /// Workflows: instructions for the Master, managers, members, and agents,
    /// and team settings, from a repository; install, scope, and edit them.
    Workflow {
        #[command(subcommand)]
        command: vendetta_projects::workflows::cli::Command,
    },
    /// What agents may do in your place ([owner] agents_may), and your confirm of it.
    Owner {
        #[command(subcommand)]
        command: control::delegated_cli::Command,
    },
    /// A command a plugin registers, such as `tui`.
    #[command(external_subcommand)]
    Plugin(Vec<String>),
}

/// `vendetta api schema`: each method's or request's name, or with `json`
/// the document.
fn api_schema(app: bool, json: bool) -> Result<()> {
    let (document, expand) = if app {
        (
            vendetta_app_wire::schema::document(),
            vendetta_app_wire::schema::EXPAND,
        )
    } else {
        (
            vendetta_protocol::schema::control(),
            vendetta_protocol::schema::EXPAND,
        )
    };
    if json {
        print!("{}", vendetta_app_wire::schema::text(&document, expand));
        return Ok(());
    }
    let (list, key) = if app {
        (&document["oneOf"], "title")
    } else {
        (&document["methods"], "name")
    };
    for entry in list.as_array().into_iter().flatten() {
        println!("{}", entry[key].as_str().unwrap_or_default());
    }
    Ok(())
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
fn plugin_listing(name: Option<&str>) -> bool {
    name.is_none_or(|name| name == "help" || !builtin_commands().iter().any(|known| known == name))
}

/// The global `--config`, wherever it is, and the first two command words,
/// before clap parses: what runs ahead of it needs them.
fn command_words(arguments: impl IntoIterator<Item = String>) -> (Option<PathBuf>, Vec<String>) {
    let mut config = None;
    let mut words = Vec::new();
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--" => break,
            "--config" => config = arguments.next().map(PathBuf::from),
            "--socket" | "--client" => {
                arguments.next();
            }
            _ if argument.starts_with("--config=") => {
                config = argument.strip_prefix("--config=").map(PathBuf::from);
            }
            _ if argument.starts_with('-') => {}
            _ if words.len() < 2 => words.push(argument),
            _ => {}
        }
    }
    (config, words)
}

/// The `--config` among a plugin command's own arguments.
fn own_config(arguments: &[String]) -> Option<PathBuf> {
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        if argument == "--" {
            break;
        }
        if argument == "--config" {
            return arguments.next().map(PathBuf::from);
        }
        if let Some(path) = argument.strip_prefix("--config=") {
            return Some(PathBuf::from(path));
        }
    }
    None
}

/// The commands enabled plugins register, from the config on disk.
fn plugin_commands(config: Option<PathBuf>) -> Result<vendetta_plugins::commands::Commands> {
    let mut config = vendetta_base::config::Config::load(config)?;
    // A proxy this worker's coordinator runs for it keeps its status
    // command with no table here.
    for name in vendetta_base::proxies::PLUGINS {
        if vendetta_base::proxies::offered(name) && !config.plugins.contains_key(*name) {
            config
                .plugins
                .insert((*name).to_owned(), toml::from_str("")?);
        }
    }
    vendetta_plugins::commands::resolve(&config.plugins, &builtin_commands())
}

/// Reads the config and sets what every command reads of it.
fn configure(path: Option<PathBuf>) -> Result<vendetta_base::config::Config> {
    let config = vendetta_base::config::Config::load(path.clone())?;
    // Plugins' harnesses are known by what their plugins last declared; the
    // worker follows them as they change.
    vendetta_agents::agents::harness_plugins::identify_kept_harnesses(&config);
    vendetta_agents::agents::master_start::configure(
        &config.master,
        config.terminal_tmux().socket.as_deref(),
        path,
    )?;
    vendetta_agents::agents::harnesses::configure(&config.harnesses);
    vendetta_agents::agents::terminal::configure(&config.launch);
    vendetta_agents::agents::terminal::configure_plugins(&config.plugins);
    vendetta_agents::agents::pictures::configure(&config.plugins);
    vendetta_people::claude_proxy::configure(&config.claude);
    vendetta_agents::agents::relay::configure(&config.teams);
    vendetta_projects::workflows::configure(&config.workflows);
    Ok(config)
}

fn main() -> Result<()> {
    vendetta_protocol::few_arenas();
    control::methods::install_handles();
    vendetta_projects::above::install();
    let (config_path, words) = command_words(std::env::args().skip(1));
    // Plugin commands under their own heading; an unreadable config lists none.
    let listing = plugin_listing(words.first().map(String::as_str));
    let listed = listing.then(|| plugin_commands(config_path).ok()).flatten();
    let mut command = Cli::command();
    if let Some(help) = listed
        .as_ref()
        .and_then(vendetta_plugins::commands::Commands::help)
    {
        command = command.after_help(help);
    }
    // `vendetta agent … --help` ends with the JSON each command prints.
    if words.first().is_some_and(|word| word == "agent")
        && std::env::args().any(|argument| argument == "--help" || argument == "help")
    {
        command = command.mut_subcommand("agent", vendetta_agents::agents::agent_cli::with_outputs);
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
        // The config it names after its own name, as `vendetta tui --config`, finds it too.
        let commands = plugin_commands(cli.config.clone().or_else(|| own_config(rest)))?;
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
        return vendetta_plugins::commands::exec(registered, &globals, rest);
    }
    if let Some(Action::PluginInstall { command }) = cli.command {
        return plugins::install::cli::run(command, cli.config);
    }
    if let Some(Action::Workflow { command }) = cli.command {
        return vendetta_projects::workflows::cli::run(command, cli.config);
    }
    if let Some(Action::Owner { command }) = cli.command {
        return control::delegated_cli::run(command);
    }
    if matches!(cli.command, Some(Action::SandboxReport)) {
        return vendetta_people::people::sandboxes::report::run();
    }
    if let Some(Action::ProcessIdentity { pids }) = &cli.command {
        println!("{}", vendetta_protocol::process::identity(pids));
        return Ok(());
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
            sound: sound.into(),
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
            sound: sound.into(),
        };
        return worker::alerts::command(&timer.into(), "Timer");
    }
    if let Some(Action::Live { command }) = cli.command {
        return worker::live::command(command);
    }
    if let Some(Action::Person { name, command }) = &cli.command {
        return vendetta_people::people::person::run(name, command);
    }
    if let Some(Action::People { command }) = cli.command {
        return vendetta_people::people::members::command(cli.config, command);
    }
    if let Some(Action::Coordinator { command }) = cli.command {
        return match command {
            vendetta_coordinator::coordinator::Command::Join {
                url,
                code,
                name,
                tags,
            } => {
                let code =
                    vendetta_coordinator::coordinator::invite_code(code, std::io::stdin().lock())?;
                worker::coordinator::join(cli.config, &url, &code, name, tags)
            }
            vendetta_coordinator::coordinator::Command::Leave => {
                worker::coordinator::leave(cli.config)
            }
            vendetta_coordinator::coordinator::Command::Run => {
                plugins::install::first_party::warn_unusable_programs("the coordinator");
                vendetta_coordinator::coordinator::command(
                    vendetta_coordinator::coordinator::Command::Run,
                )
            }
            command @ vendetta_coordinator::coordinator::Command::Setup { .. } => {
                plugins::install::first_party::require_usable(
                    plugins::install::first_party::installed_programs_unusable(),
                )?;
                vendetta_coordinator::coordinator::command(command)
            }
            command => vendetta_coordinator::coordinator::command(command),
        };
    }
    if let Some(Action::Host { command }) = cli.command {
        return vendetta_people::hosts::cli::command(cli.config, command);
    }
    if let Some(Action::Vm { command }) = cli.command {
        return vendetta_people::hosts::cli::vm_command(cli.config, command);
    }
    if let Some(Action::Sandbox { command }) = cli.command {
        return vendetta_people::people::sandboxes::cli::command(cli.config, command);
    }
    if let Some(Action::Secret { command }) = cli.command {
        return vendetta_secrets::cli::command(command);
    }
    if let Some(Action::Share(args)) = cli.command {
        return vendetta_people::people::sharing::cli::share(args);
    }
    if let Some(Action::Providers { command }) = cli.command {
        return vendetta_people::people::connections::command(
            command.unwrap_or(vendetta_people::people::connections::Command::List { json: false }),
        );
    }
    if let Some(Action::ClaudeForward { listen, socket }) = &cli.command {
        return vendetta_people::claude_proxy::forward(listen, socket);
    }
    if let Some(Action::Tools {
        command: ToolsCommand::Status { json },
    }) = &cli.command
    {
        return tools::status_command(*json);
    }
    if let Some(Action::Api {
        command: ApiCommand::Schema { app, json },
    }) = &cli.command
    {
        return api_schema(*app, *json);
    }
    if let Some(Action::McpBridge { socket }) = &cli.command {
        return vendetta_tools::mcp_bridge::run(
            socket,
            vendetta_people::claude_proxy::admin_name(),
        );
    }
    if let Some(Action::Project { command }) = cli.command {
        return vendetta_projects::projects::file::command(command);
    }
    if let Some(Action::Agent { command }) = cli.command {
        return vendetta_agents::agents::agent_cli::command(command);
    }
    if let Some(Action::Service { command }) = cli.command {
        return vendetta_agents::agents::agent_cli::service(command);
    }
    if let Some(Action::Install { id }) = &cli.command {
        return plugins::install_harness(cli.config.clone(), id, false);
    }
    if let Some(Action::Uninstall { id }) = &cli.command {
        return plugins::install_harness(cli.config.clone(), id, true);
    }
    if let Some(Action::Release { command }) = cli.command {
        return vendetta_coordinator::update::release(cli.config, command);
    }
    if let Some(Action::Update { command }) = cli.command {
        return vendetta_coordinator::update::update(cli.config, command);
    }
    if let Some(Action::Config { command }) = cli.command {
        return worker::config_reload::command(cli.config, command);
    }
    let config = configure(cli.config.clone())?;
    if let Some(Action::Pair { json }) = cli.command {
        use std::os::unix::process::CommandExt;
        let argv = vendetta_plugins::pairing(&config.plugins, cli.config.as_deref(), json)?;
        let error = vendetta_instance::command(&argv[0]).args(&argv[1..]).exec();
        return Err(error).with_context(|| format!("Run {}", argv[0]));
    }
    if let Some(Action::Page { command }) = cli.command {
        return vendetta_agents::agents::pages::command(command);
    }
    if let Some(Action::Schedule { command }) = cli.command {
        vendetta_agents::agents::harness_plugins::identify_kept_harnesses(&config);
        let socket = cli.socket.unwrap_or_else(|| config.tmux_socket());
        return vendetta_scheduler::command(
            &vendetta_projects::scheduling::Worker,
            Some(socket),
            *command,
        );
    }
    if let Some(Action::Notify { command }) = cli.command {
        return worker::notifications::command(cli.config, cli.socket, command);
    }
    // Outside tmux, the worker's own tmux socket, whether or not it runs.
    let socket = cli.socket.clone().or_else(|| {
        vendetta_instance::var_os("TMUX")
            .is_none()
            .then(|| config.tmux_socket())
    });
    let terminals = vendetta_agents::terminals::terminal::open(socket)?;
    match cli.command {
        Some(Action::Snapshot) => {
            let mut monitor = vendetta_agents::agents::discovery::Monitor::default();
            let mut panes =
                vendetta_agents::terminals::terminal::Terminal::panes(terminals.as_ref())?;
            monitor.refresh(&mut panes);
            println!("{}", serde_json::to_string_pretty(&panes)?);
            Ok(())
        }
        Some(Action::MasterFocus) => {
            let client = terminals.current_viewport(cli.client.as_deref())?;
            chooser::navigation::focus_master(&terminals, client.as_deref())
        }
        Some(Action::LastAgent) => {
            chooser::navigation::focus_previous_agent(&terminals, cli.client.as_deref())
        }
        Some(Action::AgentFocus { pane, agent }) => match (pane, agent) {
            (_, Some(key)) => {
                chooser::navigation::focus_sandbox_agent(&terminals, cli.client.as_deref(), &key)
            }
            (Some(pane), None) => {
                chooser::navigation::focus_agent(&terminals, cli.client.as_deref(), &pane)
            }
            (None, None) => anyhow::bail!("Name a pane or --agent"),
        },
        Some(Action::Open { link }) => {
            chooser::open::command(&terminals, cli.client.as_deref(), &link)
        }
        Some(Action::MasterStart) => {
            // Another worker runs the Master: this one's autostart starts none.
            if let Some(why) = vendetta_agents::agents::master_start::elsewhere() {
                println!("{why}");
                return Ok(());
            }
            anyhow::ensure!(
                vendetta_agents::agents::master_start::project(
                    vendetta_agents::terminals::terminal::Terminal::socket(terminals.as_ref())
                )?
                .is_some(),
                "Master startup requires [master.start] and the configured master socket"
            );
            let receipt = control::methods::Control::new(terminals.clone())
                .call("start_master", serde_json::json!({}))?;
            println!("{}", receipt);
            Ok(())
        }
        Some(Action::Shortcut {
            action,
            key,
            window,
            terminal,
        }) => chooser::shortcut::command(
            &terminals,
            cli.config.as_deref(),
            action,
            &key,
            window,
            terminal.as_deref(),
        ),
        Some(Action::AgentsFocus) => {
            let client = terminals
                .current_viewport(cli.client.as_deref())?
                .context("agents-focus needs a terminal to show them in")?;
            let target = terminals.agents_pane(&client)?;
            terminals.show(Some(&client), &target)
        }
        Some(Action::AgentsLayout) => {
            chooser::navigation::toggle_agents_layout(&terminals, cli.client.as_deref())
        }
        _ => anyhow::bail!("Unknown command; see `vendetta --help`"),
    }
}

#[cfg(test)]
mod cli_tests {
    /// `vendetta tui --config X`, as the terminals' popups run it, finds its
    /// command in X, never in the default config.
    #[test]
    fn a_plugin_command_finds_its_own_config() {
        let words = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let own = |line: &str| super::own_config(&words(line));
        assert_eq!(
            own("--socket /s --config /c.toml --client c"),
            Some("/c.toml".into())
        );
        assert_eq!(own("--config=/c.toml"), Some("/c.toml".into()));
        assert_eq!(own("--socket /s"), None);
        assert_eq!(own("-- --config /c.toml"), None);
    }

    /// What runs before clap: the global `--config` and the command's words.
    #[test]
    fn command_words_skip_global_options() {
        let words = |line: &str| super::command_words(line.split(' ').map(str::to_owned));
        assert_eq!(
            words("--socket /s --config /c.toml tools status --json"),
            (
                Some("/c.toml".into()),
                vec!["tools".into(), "status".into()]
            )
        );
        assert_eq!(
            words("--config=/c.toml notify run"),
            (Some("/c.toml".into()), vec!["notify".into(), "run".into()])
        );
        assert_eq!(
            words("notify run --config /c.toml -- --config /no.toml"),
            (Some("/c.toml".into()), vec!["notify".into(), "run".into()])
        );
    }

    #[test]
    fn the_command_line_is_consistent() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }

    /// `vendetta agent`'s help names no harness: which there are is the
    /// worker's to say (`vendetta agent options`).
    #[test]
    fn agent_help_names_no_harness() {
        use clap::CommandFactory;
        fn helps(command: &mut clap::Command, out: &mut String) {
            out.push_str(&command.render_long_help().to_string());
            for sub in command.get_subcommands_mut() {
                helps(sub, out);
            }
        }
        let mut cli = super::Cli::command();
        let agent = cli.find_subcommand_mut("agent").unwrap();
        let mut help = String::new();
        helps(agent, &mut help);
        let words: Vec<String> = help
            .split(|c: char| !c.is_ascii_alphanumeric())
            .map(str::to_lowercase)
            .collect();
        for name in ["codex", "claude", "omp", "opencode", "agy"] {
            assert!(!words.iter().any(|word| word == name), "{name} in:\n{help}");
        }
    }
}
