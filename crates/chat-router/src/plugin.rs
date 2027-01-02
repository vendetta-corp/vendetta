//! What every chat plugin's binary does alike: read its own table beside the
//! shared `[master]`, run under the worker (health, its service, shutdown),
//! and the offline `recovery` command for its own checkpoints.

use crate::{IdleTimeoutSettings, VoiceSettings, router::recovery, run::Runtime, service};
use anyhow::{Context, Result, ensure};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use serde::de::DeserializeOwned;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use vendetta_protocol::Master;
use vendetta_protocol_rt::{Heartbeat, Kept, QUIET, Waker};

pub use vendetta_protocol::CONFIG_ENV;

/// A plugin's table, when the file has one, and the shared `[master]`.
pub struct Loaded<T> {
    pub master: Master,
    pub settings: Option<T>,
}

/// Reads `[plugins.NAME]` and `[master]` from the config file Vendetta uses,
/// or `explicit`, which for a coordinator's plugin is `coordinator.toml` and
/// its `[NAME]`; a missing default file reads as empty. A coordinator's shared
/// value of the plugin's that does not parse, or that `validate` refuses, is
/// left out and logged ([`vendetta_protocol_rt::config::read_plugin`]).
pub fn load<T: DeserializeOwned>(
    explicit: Option<PathBuf>,
    plugin: &str,
    validate: impl Fn(&T, &Master) -> Result<()>,
) -> Result<Loaded<T>> {
    let coordinator = vendetta_protocol_rt::on_coordinator();
    let (path, explicit) = vendetta_protocol_rt::config_path(explicit);
    if !explicit && !path.exists() {
        return parse("", plugin);
    }
    let raw = std::fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
    vendetta_protocol_rt::config::read_plugin(&path, &raw, plugin, |text| {
        let loaded = read::<T>(text, plugin, coordinator).map_err(|(table, error)| {
            vendetta_protocol_rt::config::misread(&error, &table, &path, &raw, text)
        })?;
        if let Some(settings) = &loaded.settings {
            validate(settings, &loaded.master)?;
        }
        Ok(loaded)
    })
}

/// Reads `[plugins.NAME]` and `[master]` from a config file's text; every
/// other table is the core's or another plugin's. The table lacks the keys
/// only the core reads but `secret_approvals`
/// ([`vendetta_protocol::config::hidden_from_plugin`]).
pub fn parse<T: DeserializeOwned>(raw: &str, plugin: &str) -> Result<Loaded<T>> {
    read(raw, plugin, false).map_err(|(table, error)| match table.as_str() {
        "" => vendetta_protocol_rt::config::unread(&error, raw),
        _ => anyhow::Error::from(error).context(format!("[{table}]")),
    })
}

/// [`parse`], its error with the dotted table it is in: none when `raw` is no TOML.
/// A `coordinator`'s plugin has its table at the top, as `[NAME]`.
fn read<T: DeserializeOwned>(
    raw: &str,
    plugin: &str,
    coordinator: bool,
) -> Result<Loaded<T>, (String, toml::de::Error)> {
    let mut file: toml::Table = toml::from_str(raw).map_err(|error| (String::new(), error))?;
    let master = match file.remove("master") {
        Some(master) => master
            .try_into()
            .map_err(|error| ("master".to_owned(), error))?,
        None => Master::default(),
    };
    let (name, own) = if coordinator {
        (plugin.to_owned(), file.remove(plugin))
    } else {
        let plugins = file.get_mut("plugins").and_then(toml::Value::as_table_mut);
        (
            format!("plugins.{plugin}"),
            plugins.and_then(|plugins| plugins.remove(plugin)),
        )
    };
    let settings = match own {
        Some(mut table) => {
            if let Some(table) = table.as_table_mut() {
                vendetta_protocol::config::strip_core_keys(table, true);
            }
            Some(table.try_into().map_err(|error| (name, error))?)
        }
        None => None,
    };
    Ok(Loaded { master, settings })
}

#[derive(Parser)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    Recovery {
        #[command(subcommand)]
        command: RecoveryCommand,
    },
}

/// A chat plugin's `main`: [`run`] under the worker, or `recovery`. `title`
/// names its platform ("Telegram"), `version` is its package's.
pub fn main<T: DeserializeOwned>(
    plugin: &'static str,
    title: &str,
    version: &'static str,
    validate: fn(&T, &Master) -> Result<()>,
    start: fn(T, Master, &Serving) -> Result<Runtime>,
) {
    vendetta_protocol_rt::few_arenas(vendetta_protocol_rt::ARENAS);
    let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    let command = Cli::command()
        .name(leak(format!("vendetta-{plugin}")))
        .bin_name(leak(format!("vendetta {plugin}")))
        .version(version)
        .about(leak(format!(
            "{title} for Vendetta agents; started by the notification worker"
        )))
        .mut_subcommand("recovery", |recovery| {
            recovery.about(leak(format!(
                "Inspect or retire exact {title} fences offline, without replay"
            )))
        });
    vendetta_protocol_rt::run_main("Error", || {
        let cli =
            Cli::from_arg_matches(&command.get_matches()).unwrap_or_else(|error| error.exit());
        match cli.command {
            Some(Command::Recovery { command }) => recover(plugin, command),
            None => run(plugin, cli.config, validate, |_| None, start),
        }
    });
}

/// What a chat plugin's binary runs without a command: its table, required
/// and checked with `validate`, served with `start` and, when it serves the
/// apps, the endpoint it gives and how it pairs a device.
pub fn run<T: DeserializeOwned>(
    plugin: &'static str,
    config: Option<PathBuf>,
    validate: fn(&T, &Master) -> Result<()>,
    apps: fn(&T) -> Option<service::Apps>,
    start: fn(T, Master, &Serving) -> Result<Runtime>,
) -> Result<()> {
    let loaded = load(config, plugin, validate)?;
    let settings = loaded
        .settings
        .with_context(|| format!("Configure [plugins.{plugin}] before starting it"))?;
    serve(plugin, apps(&settings), |serving| {
        start(settings, loaded.master, serving).map(Some)
    })
}

/// Checks what every chat plugin's table has besides its own settings.
pub fn validate_shared(
    plugin: &str,
    master: &Master,
    idle_timeout: &IdleTimeoutSettings,
    voice: &VoiceSettings,
) -> Result<()> {
    master.validate()?;
    idle_timeout
        .validate()
        .with_context(|| format!("plugins.{plugin}"))?;
    voice
        .validate()
        .with_context(|| format!("plugins.{plugin}"))
}

/// Where a plugin serving under the worker runs.
pub struct Serving {
    /// The core's control socket.
    pub control: PathBuf,
    /// The notification state directory holding router checkpoints.
    pub directory: PathBuf,
    /// Told when the router's status changed, which its health report waits for.
    pub status: Waker,
}

/// Runs until the supervising worker closes stdin or the plugin is
/// terminated: reports health, declares the plugin's service (with `endpoint`
/// and `pair` when it serves the apps), and runs what `start` starts.
pub fn serve(
    plugin: &'static str,
    apps: Option<service::Apps>,
    start: impl FnOnce(&Serving) -> Result<Option<Runtime>>,
) -> Result<()> {
    let control = vendetta_protocol_rt::control_socket()?;
    vendetta_protocol_rt::exit_on_panic();
    vendetta_protocol_rt::watch_termination()?;
    let mut health = Kept::start(control.clone(), plugin, |client| {
        client.call("report_health", serde_json::json!({"state":"starting"}))?;
        Ok(())
    })?;
    let directory = vendetta_protocol_rt::notifications_directory();
    vendetta_protocol_rt::private_state_directory(&directory)?;
    service::start(&control, plugin, apps, directory.clone())?;
    let runtime = start(&Serving {
        control,
        directory,
        status: health.waker(),
    })?;
    // What each connection's worker was told last.
    let mut reported = (health.client().clone(), "starting");
    let heartbeat = Heartbeat::new(format!("{plugin} health"), Duration::from_secs(120));
    while health.running(&heartbeat)? {
        let state = runtime.as_ref().map_or("running", Runtime::status);
        let client = health.client();
        if !Arc::ptr_eq(client, &reported.0) {
            reported = (client.clone(), "starting");
        }
        if state != reported.1 && !client.closed() {
            let told = client.call("report_health", serde_json::json!({"state":state}));
            // Lost with its connection, it is told again on the next.
            if told.is_ok() || !client.closed() {
                told?;
                reported.1 = state;
            }
        }
        health.wait(QUIET);
    }
    drop(runtime);
    Ok(())
}

#[derive(Subcommand)]
pub enum RecoveryCommand {
    /// List checkpoint revisions and exact operation handles as JSON.
    List,
    /// Retire one supported fence, accepting lost input or an untracked topic.
    Retire {
        /// The checkpoint's basename, as `recovery list` names it.
        #[arg(long)]
        checkpoint: String,
        /// The checkpoint's revision from `recovery list`; a stale one is refused.
        #[arg(long)]
        revision: String,
        /// The operation handle from `recovery list`.
        #[arg(long)]
        operation: String,
        /// Required: the operation is never replayed.
        #[arg(long, required = true)]
        without_replay: bool,
    },
}

/// Inspects or retires this platform's checkpoints offline, without replay.
pub fn recover(platform: &str, command: RecoveryCommand) -> Result<()> {
    let directory = vendetta_protocol_rt::notifications_directory();
    vendetta_protocol_rt::private_state_directory(&directory)?;
    let prefix = format!("messaging-{platform}-");
    match command {
        RecoveryCommand::List => {
            let mine: Vec<_> = recovery::inspect(&directory)?
                .into_iter()
                .filter(|inspection| inspection.checkpoint.starts_with(&prefix))
                .collect();
            println!("{}", serde_json::to_string(&mine)?);
        }
        RecoveryCommand::Retire {
            checkpoint,
            revision,
            operation,
            without_replay,
        } => {
            ensure!(without_replay, "Retirement requires --without-replay");
            ensure!(
                checkpoint.starts_with(&prefix),
                "{checkpoint} is not a {platform} checkpoint"
            );
            retire(&directory, &checkpoint, &revision, &operation)?;
        }
    }
    Ok(())
}

fn retire(directory: &Path, checkpoint: &str, revision: &str, operation: &str) -> Result<()> {
    let _launch = vendetta_protocol_rt::launch_lock(directory)?;
    let _worker = vendetta_protocol_rt::lock_state_file(directory, "worker.lock")?
        .context("Notification worker is active; stop it before retiring a messaging operation")?;
    let inspection = recovery::retire(directory, checkpoint, revision, operation)?;
    println!("{}", serde_json::to_string(&inspection)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_coordinators_plugin_has_its_table_at_the_top() {
        let raw = "[demo]\nsize = 1\nenabled = true\n[plugins.demo]\nsize = 2\n";
        let size = |coordinator| {
            let loaded = read::<toml::Table>(raw, "demo", coordinator).unwrap();
            loaded.settings.unwrap()
        };
        assert_eq!(
            size(true),
            toml::Table::from_iter([("size".into(), 1.into())])
        );
        assert_eq!(
            size(false),
            toml::Table::from_iter([("size".into(), 2.into())])
        );
    }
}
