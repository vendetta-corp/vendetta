//! `muxscope hud-kitty`: toggles the panel that the `muxscope-hud-kitty` plugin shows.
//! The plugin runs under the notification worker and watches this option.
use crate::{config::Config, plugins};
use anyhow::Result;
use muxscope_tmux::Tmux;
use muxscope_ui_common::{desktop, runtime::runtime_file, tmux::Tmux as Server};
use std::{fs::File, path::PathBuf};

const ENABLED: &str = "@muxscope-hud-kitty-enabled";

#[derive(clap::Subcommand)]
pub enum Command {
    /// Show the panel; repeated starts are harmless.
    Start,
    /// Close the panel.
    Stop,
    /// Enable or disable the panel.
    Toggle,
}

pub fn command(socket: &std::path::Path, path: Option<PathBuf>, command: Command) -> Result<()> {
    let tmux = Tmux {
        socket: socket.to_path_buf(),
    };
    match command {
        Command::Stop => {
            tmux.call(&["set-option", "-g", ENABLED, "0"])?;
            Ok(())
        }
        Command::Toggle if enabled(&tmux)? => self::command(socket, path, Command::Stop),
        Command::Start | Command::Toggle => start(&tmux, path),
    }
}

fn start(tmux: &Tmux, path: Option<PathBuf>) -> Result<()> {
    let config = Config::load(path)?;
    plugins::require(&config, plugins::HUD_KITTY, &tmux.socket)?;
    let server = Server::new(tmux.socket.clone());
    // A live panel already owns its desktop connection. In particular, an SSH
    // client must not need desktop credentials to start it again.
    if enabled(tmux)? && monitor_live(&server)? {
        return Ok(());
    }
    // Record the desktop this local terminal resolved, including a live
    // compositor instance when its shell kept a stale signature.
    let connection = desktop::check()?;
    desktop::save(&desktop::record_path(&server)?, &connection)?;
    tmux.call(&["set-option", "-g", ENABLED, "1"])?;
    Ok(())
}

fn enabled(tmux: &Tmux) -> Result<bool> {
    Ok(tmux.call(&["show-options", "-gqv", ENABLED])?.trim() == "1")
}

/// The plugin holds this lock while it shows the panel for the current server.
fn monitor_live(server: &Server) -> Result<bool> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(runtime_file(server, "lock")?)?;
    match lock.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(error) => Err(error.into()),
    }
}
