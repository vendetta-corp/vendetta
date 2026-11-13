//! Kitty as a Muxscope host, supervised by the notification worker: serves the
//! host protocol over Kitty's remote control until the worker goes away, and
//! keeps Muxscope's shortcuts in Kitty from its `keys` table.
mod discover;
mod host;
mod labels;
mod rc;
mod shortcuts;
mod tree;

use anyhow::{Context, Result};
use clap::Parser;
use muxscope_protocol::Heartbeat;
use muxscope_ui_common::plugin::{terminating, watch_termination};
use serde::Deserialize;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const KITTEN: &str = include_str!("kitten.py");

#[derive(Parser)]
#[command(
    name = "muxscope-host-kitty",
    version,
    about = "Kitty as a Muxscope host"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.host-kitty]`.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: bool,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// Kitty sockets to use, each `unix:/path`. Empty finds running Kitties.
    sockets: Vec<String>,
    /// How the chooser opens over a Kitty window.
    popup: host::Popup,
    /// Title tabs after the agents running in them.
    tab_labels: bool,
    /// Muxscope's shortcuts in Kitty.
    keys: muxscope_host::keys::GlobalKeys,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            _enabled: true,
            _command: None,
            sockets: Vec::new(),
            popup: host::Popup::Auto,
            tab_labels: false,
            keys: Default::default(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "host-kitty")]
    kitty: Settings,
}

fn load(path: Option<&Path>) -> Result<Config> {
    let (path, _) = muxscope_protocol::config_path(path.map(Path::to_owned));
    match fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("Read {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(error) => Err(error.into()),
    }
}

/// The actions this plugin offers for desktop-wide keys: Muxscope's, always
/// in Kitty, whatever window has focus.
fn actions(explicit: Option<PathBuf>) -> Result<Vec<muxscope_protocol::Action>> {
    let (config, named) = muxscope_protocol::config_path(explicit);
    let mut program = vec![
        std::env::current_exe()?
            .with_file_name("muxscope")
            .to_string_lossy()
            .into_owned(),
    ];
    if named {
        program.extend(["--config".to_owned(), config.to_string_lossy().into_owned()]);
    }
    Ok([
        ("chooser", "Muxscope chooser in Kitty"),
        ("history", "Muxscope chooser on its history, in Kitty"),
        ("overview", "Muxscope overview in Kitty"),
        ("master", "Open the Master in Kitty"),
        ("previous", "Previous agent, in Kitty"),
        ("agents", "This project's Agents, in Kitty"),
        (
            "layout",
            "This project's Agents side by side, or the one in view, in Kitty",
        ),
    ]
    .into_iter()
    .map(|(action, description)| muxscope_protocol::Action {
        name: format!("kitty:{action}"),
        run: program
            .iter()
            .cloned()
            .chain(
                [
                    "shortcut",
                    action,
                    "--key",
                    muxscope_protocol::KEY,
                    "--host",
                    host::KIND,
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
    let directory = muxscope_protocol::state_directory().join("kitty");
    fs::create_dir_all(&directory)?;
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    let path = directory.join("muxscope_kitten.py");
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, KITTEN)?;
    fs::rename(&temporary, &path)?;
    Ok(path)
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let config = load(cli.config.as_deref())?;
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let kitten = write_kitten()?;
    let settings = config.plugins.kitty;
    let backend = Arc::new(host::Kitty::new(settings.sockets, settings.popup, kitten));
    let socket = muxscope_host::rpc::serve(backend.clone())?;
    let client = Arc::new(muxscope_protocol::Client::from_env("host-kitty")?);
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

    fn parse(text: &str) -> Result<Config, toml::de::Error> {
        toml::from_str(text)
    }

    #[test]
    fn settings_read_strictly() {
        let config = parse("[plugins.host-kitty]\npopup = \"overlay\"\nenabled = true\n").unwrap();
        assert_eq!(config.plugins.kitty.popup, host::Popup::Overlay);
        assert_eq!(parse("").unwrap().plugins.kitty.popup, host::Popup::Auto);
        assert!(parse("[plugins.host-kitty]\npopup = \"overlay \"\n").is_err());
        assert!(parse("[plugins.host-kitty]\ntab_label = true\n").is_err());
        // Other plugins' tables are theirs.
        assert!(parse("[plugins.host-tmux]\nanything = 1\n").is_ok());
    }
}
