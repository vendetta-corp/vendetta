//! Kitty as a Muxscope host, supervised by the notification worker: serves the
//! host protocol over Kitty's remote control until the worker goes away. `keys`
//! prints the bindings that make Kitty handle Muxscope's shortcuts.
mod discover;
mod host;
mod labels;
mod rc;
mod tree;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use std::{
    fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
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
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Write the kitten and print the kitty.conf lines for Muxscope's shortcuts.
    Keys,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Settings {
    /// Kitty sockets to use, each `unix:/path`. Empty finds running Kitties.
    sockets: Vec<String>,
    /// `auto`, `panel`, or `overlay`.
    popup: Option<String>,
    /// Title tabs after the agents running in them.
    tab_labels: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
    global_keys: muxscope_host::keys::GlobalKeys,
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
    if let Some(Command::Keys) = cli.command {
        print!("{}", keys(&config, cli.config.as_deref())?);
        return Ok(());
    }
    let kitten = write_kitten()?;
    let settings = config.plugins.kitty;
    let backend = Arc::new(host::Kitty::new(
        settings.sockets,
        settings.popup.unwrap_or_else(|| "auto".into()),
        kitten,
    ));
    let socket = muxscope_host::rpc::serve(backend.clone())?;
    let client = Arc::new(muxscope_protocol::Client::from_env("host-kitty")?);
    client.call("report_health", serde_json::json!({"state": "running"}))?;
    if settings.tab_labels {
        labels::watch(backend, client.clone())?;
    }
    // The worker holds the other end of stdin; end of file means it is gone.
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    let _ = fs::remove_file(socket);
    Ok(())
}

/// The kitty.conf lines for every global key.
fn keys(config: &Config, config_path: Option<&Path>) -> Result<String> {
    let kitten = write_kitten()?;
    let kitten = kitten.to_str().context("Non-UTF8 state directory")?;
    let style = config.plugins.kitty.popup.as_deref().unwrap_or("auto");
    let muxscope = std::env::current_exe()?.with_file_name("muxscope");
    let mut program = vec![muxscope.to_string_lossy().into_owned()];
    if let Some(path) = config_path {
        program.extend(["--config".to_owned(), path.to_string_lossy().into_owned()]);
    }
    let mut lines = String::from(
        "# Muxscope's shortcuts, from `muxscope keys kitty`.\n\
         allow_remote_control socket-only\n\
         # The plugin needs a socket. Uncomment this unless your kitty.conf sets one:\n\
         # listen_on unix:/tmp/kitty-muxscope.sock\n\
         # Forward Shift+Enter distinctly through tmux.\n\
         map shift+enter send_text normal,application \\x1b[13;2u\n",
    );
    for (action, key) in config.global_keys.bindings() {
        lines.push_str(&format!(
            "map --allow-fallback=shifted,ascii {key} kitten {kitten} route {key} {action} {style} {}\n",
            program.join(" "),
        ));
    }
    Ok(lines)
}
