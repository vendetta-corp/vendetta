//! Kitty as a Vendetta terminal, supervised by the notification worker: serves the
//! terminal protocol over Kitty's remote control until the worker goes away, and
//! keeps Vendetta's shortcuts in Kitty from its `keys` table.
mod discover;
mod kitty;
mod labels;
mod rc;
mod shortcuts;
mod tree;

use anyhow::Result;
use clap::Parser;
use serde::Deserialize;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use vendetta_plugin_rt::terminating;
use vendetta_protocol_rt::Heartbeat;

const KITTEN: &str = include_str!("kitten.py");

#[derive(Parser)]
#[command(
    name = "vendetta-terminal-kitty",
    version,
    about = "Kitty as a Vendetta terminal"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// Kitty as a terminal: its windows and tabs, the chooser over them, tab titles,
/// and shortcuts.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: bool,
    /// Kitty sockets to use, each `unix:/path`. Empty finds running Kitties on
    /// Linux; macOS needs them named.
    sockets: Vec<String>,
    /// How the chooser opens over a Kitty window.
    #[schemars(extend("x-shared" = true))]
    popup: kitty::Popup,
    /// Title tabs after the agents running in them.
    #[schemars(extend("x-shared" = true))]
    tab_labels: bool,
    /// Vendetta's shortcuts in Kitty.
    #[schemars(extend("x-shared" = true))]
    keys: vendetta_terminal::keys::GlobalKeys,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            _enabled: true,
            sockets: Vec::new(),
            popup: kitty::Popup::Auto,
            tab_labels: false,
            keys: Default::default(),
        }
    }
}

/// The settings, once `check` takes them.
fn load(path: Option<&Path>, check: impl Fn(&Settings) -> Result<()>) -> Result<Settings> {
    Ok(
        vendetta_plugin_rt::checked_table(path, "terminal-kitty", check)?
            .settings
            .unwrap_or_default(),
    )
}

/// The actions this plugin offers for desktop-wide keys: Vendetta's, always
/// in Kitty, whatever window has focus.
fn actions(explicit: Option<PathBuf>) -> Result<Vec<vendetta_protocol::Action>> {
    let (config, named) = vendetta_protocol_rt::config_path(explicit);
    let mut program = vec![
        std::env::current_exe()?
            .with_file_name("vendetta")
            .to_string_lossy()
            .into_owned(),
    ];
    if named {
        program.extend(["--config".to_owned(), config.to_string_lossy().into_owned()]);
    }
    Ok([
        ("chooser", "Vendetta chooser in Kitty"),
        ("history", "Vendetta chooser on its history, in Kitty"),
        ("overview", "Vendetta overview in Kitty"),
        ("master", "Open the Master in Kitty"),
        ("previous", "Previous agent, in Kitty"),
        ("agents", "This project's Agents, in Kitty"),
        (
            "layout",
            "This project's Agents side by side, or the one in view, in Kitty",
        ),
    ]
    .into_iter()
    .map(|(action, description)| vendetta_protocol::Action {
        name: format!("kitty:{action}"),
        run: program
            .iter()
            .cloned()
            .chain(
                [
                    "shortcut",
                    action,
                    "--key",
                    vendetta_protocol::KEY,
                    "--terminal",
                    kitty::KIND,
                ]
                .map(str::to_owned),
            )
            .collect(),
        description: description.into(),
    })
    .collect())
}

/// Where the kitten lives: Kitty loads it from a file.
fn write_kitten() -> Result<PathBuf> {
    let directory = vendetta_protocol_rt::state_directory().join("kitty");
    fs::create_dir_all(&directory)?;
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    let path = directory.join("vendetta_kitten.py");
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, KITTEN)?;
    fs::rename(&temporary, &path)?;
    Ok(path)
}

fn main() {
    vendetta_protocol_rt::run_main("Error", run);
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    // The keys are checked where they are written: a bad one of this worker's
    // own costs the keys, not the terminal.
    let settings = load(cli.config.as_deref(), |_| Ok(()))?;
    vendetta_protocol_rt::supervise()?;
    let kitten = write_kitten()?;
    let backend = Arc::new(kitty::Kitty::new(settings.sockets, settings.popup, kitten));
    let socket = vendetta_terminal::rpc::serve(backend.clone())?;
    let client = Arc::new(vendetta_protocol_rt::Client::from_env("terminal-kitty")?);
    client.call("report_health", serde_json::json!({"state": "running"}))?;
    client.call(
        "set_actions",
        serde_json::json!({ "actions": actions(cli.config.clone())? }),
    )?;
    let shortcuts = shortcuts::Shortcuts::new(backend.clone(), cli.config)?;
    std::thread::Builder::new()
        .name("shortcuts".into())
        .spawn(move || shortcuts.run())?;
    let labels = if settings.tab_labels {
        Some(labels::watch(backend, client.clone())?)
    } else {
        None
    };
    let heartbeat = Heartbeat::new("Main", Duration::from_secs(60));
    while !terminating() {
        heartbeat.beat();
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = fs::remove_file(socket);
    // Its tabs get their own titles back before the process ends.
    if let Some(labels) = labels {
        let _ = labels.join();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("terminal-kitty");
    }

    pub(crate) fn parse(text: &str) -> Result<Settings, toml::de::Error> {
        Ok(
            vendetta_plugin_rt::parse_plugin_table(text, "terminal-kitty")?
                .settings
                .unwrap_or_default(),
        )
    }

    #[test]
    fn settings_read_strictly() {
        let config =
            parse("[plugins.terminal-kitty]\npopup = \"overlay\"\nenabled = true\n").unwrap();
        assert_eq!(config.popup, kitty::Popup::Overlay);
        assert_eq!(parse("").unwrap().popup, kitty::Popup::Auto);
        assert!(parse("[plugins.terminal-kitty]\npopup = \"overlay \"\n").is_err());
        assert!(parse("[plugins.terminal-kitty]\ntab_label = true\n").is_err());
        // Other plugins' tables are theirs.
        assert!(parse("[plugins.terminal-tmux]\nanything = 1\n").is_ok());
    }
}
