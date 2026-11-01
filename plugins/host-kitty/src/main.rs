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
    terminal_keys: muxscope_host::keys::TerminalKeys,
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

/// The kitty.conf lines for every key.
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
    let global = config
        .global_keys
        .bindings()
        .into_iter()
        .map(|(action, key)| {
            (
                key.to_owned(),
                format!(
                    "kitten {kitten} route {key} {action} {style} {}",
                    program.join(" "),
                ),
            )
        })
        .collect::<Vec<_>>();
    lines.push_str(&terminal_lines(&config.terminal_keys, kitten, &global)?);
    for (key, action) in &global {
        lines.push_str(&format!("{FALLBACK} {key} {action}\n"));
    }
    Ok(lines)
}

/// Without this, Alt+Shift+H and friends miss on a non-Latin keyboard layout.
const FALLBACK: &str = "map --allow-fallback=shifted,ascii";
const PREFIX_MODE: &str = "muxscope-prefix";
const REPEAT_MODE: &str = "muxscope-repeat";

/// What a neutral action is in Kitty: one of its own, or one the kitten does.
fn kitty_action(action: &str, prefix: &str, kitten: &str) -> Result<String> {
    if let Some(number) = action
        .strip_prefix("tab-")
        .filter(|number| number.parse::<u8>().is_ok_and(|number| number >= 1))
    {
        return Ok(format!("kitten {kitten} do tab {number}"));
    }
    let own = match action {
        "tab-previous" => "previous_tab",
        "tab-next" => "next_tab",
        "tab-last" => "goto_tab -1",
        "tab-new" => "launch --type=tab --cwd=current",
        "tab-close" => "close_tab",
        "tab-rename" => "set_tab_title",
        "pane-left" => "neighboring_window left",
        "pane-down" => "neighboring_window bottom",
        "pane-up" => "neighboring_window top",
        "pane-right" => "neighboring_window right",
        "pane-next" => "next_window",
        "pane-last" => "nth_window -1",
        "pane-close" => "close_window",
        "pane-zoom" => "toggle_layout stack",
        // tmux's -L, -D, -U, and -R move the border, as these do from a top-left pane.
        "resize-left" => "resize_window narrower 2",
        "resize-down" => "resize_window taller 2",
        "resize-up" => "resize_window shorter 2",
        "resize-right" => "resize_window wider 2",
        "session-close" => "close_session .",
        "session-list" => "goto_session",
        "scrollback" => "show_scrollback",
        "reload" => "load_config_file",
        "split-down" => return Ok(format!("kitten {kitten} do split hsplit")),
        "split-right" => return Ok(format!("kitten {kitten} do split vsplit")),
        "session-previous" => return Ok(format!("kitten {kitten} do session-previous")),
        "session-new" => return Ok(format!("kitten {kitten} do session-new")),
        "send-prefix" => return Ok(format!("send_key {prefix}")),
        _ => anyhow::bail!("Unknown action {action} in [terminal_keys]"),
    };
    Ok(own.to_owned())
}

/// Kitty's tabs, panes, and sessions. Every key from the root goes through the
/// kitten, which hands it on when a multiplexer or another machine is in front.
fn terminal_lines(
    keys: &muxscope_host::keys::TerminalKeys,
    kitten: &str,
    global: &[(String, String)],
) -> Result<String> {
    use muxscope_host::keys::repeats;
    let mut lines = String::new();
    let mut root = Vec::new();
    for (key, action) in &keys.direct {
        let done = kitty_action(action, &keys.prefix, kitten)?;
        let done = done
            .strip_prefix(&format!("kitten {kitten} do "))
            .unwrap_or(&done);
        root.push((key.clone(), format!("kitten {kitten} own {key} {done}")));
    }
    if !keys.prefix.is_empty() {
        let prefix = &keys.prefix;
        // A mode is declared with a key; the kitten's line after these takes that key.
        lines.push_str(&format!(
            "map --new-mode {PREFIX_MODE} --on-action end --on-unknown end {prefix}\n\
             map --new-mode {REPEAT_MODE} --on-action keep --on-unknown passthrough_and_end --timeout 2 {prefix}\n",
        ));
        root.push((prefix.clone(), format!("kitten {kitten} prefix {prefix}")));
        lines.push_str(&format!(
            "{FALLBACK} --mode {PREFIX_MODE} {prefix} {}\n",
            kitty_action("send-prefix", prefix, kitten)?,
        ));
        for (key, action) in &keys.prefixed {
            let done = kitty_action(action, prefix, kitten)?;
            if repeats(action) {
                lines.push_str(&format!(
                    "{FALLBACK} --mode {PREFIX_MODE} {key} combine : {done} : push_keyboard_mode {REPEAT_MODE}\n\
                     {FALLBACK} --mode {REPEAT_MODE} {key} {done}\n",
                ));
            } else {
                lines.push_str(&format!("{FALLBACK} --mode {PREFIX_MODE} {key} {done}\n"));
            }
        }
        // While a repeat can still come, every other key works as usual.
        lines.push_str(&format!(
            "{FALLBACK} --mode {REPEAT_MODE} {prefix} combine : pop_keyboard_mode : push_keyboard_mode {PREFIX_MODE}\n",
        ));
        for (key, action) in root.iter().chain(global) {
            if key != prefix {
                lines.push_str(&format!("{FALLBACK} --mode {REPEAT_MODE} {key} {action}\n"));
            }
        }
    }
    for (key, action) in root {
        lines.push_str(&format!("{FALLBACK} {key} {action}\n"));
    }
    Ok(lines)
}
