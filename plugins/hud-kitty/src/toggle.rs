//! `muxscope-hud-kitty start|stop|toggle`: whether the panel shows, kept in a
//! private runtime file for the worker's tmux server that the running plugin
//! watches. The same commands are its `hud-kitty:` actions for desktop keys.
use crate::config::Loaded;
use anyhow::{Result, ensure};
use muxscope_protocol::Action;
use muxscope_ui_common::{desktop, runtime::runtime_file};
use std::{
    fs::File,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, clap::Subcommand)]
pub enum Command {
    /// Show the panel; repeated starts are harmless.
    Start,
    /// Close the panel.
    Stop,
    /// Show or close the panel.
    Toggle,
}

fn flag(socket: &Path) -> Result<PathBuf> {
    runtime_file(socket, "hud-kitty.enabled")
}

pub fn enabled(socket: &Path) -> bool {
    flag(socket).is_ok_and(|path| path.exists())
}

pub fn command(loaded: &Loaded, command: Command) -> Result<()> {
    let socket = loaded.socket.as_path();
    match command {
        Command::Stop => match std::fs::remove_file(flag(socket)?) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        },
        Command::Toggle if enabled(socket) => self::command(loaded, Command::Stop),
        Command::Start | Command::Toggle => start(loaded, socket),
    }
}

fn start(loaded: &Loaded, socket: &Path) -> Result<()> {
    ensure!(
        loaded.configured,
        "Add [plugins.hud-kitty] to your config and restart the notification worker"
    );
    ensure!(
        loaded.hud.enabled,
        "The hud-kitty plugin is disabled by plugins.hud-kitty.enabled in your config"
    );
    // A live panel already owns its desktop connection. In particular, an SSH
    // client must not need desktop credentials to start it again.
    if enabled(socket) && monitor_live(socket)? {
        return Ok(());
    }
    // Record the desktop this local terminal resolved, including a live
    // compositor instance when its shell kept a stale signature.
    let connection = desktop::check()?;
    desktop::save(&desktop::record_path(socket)?, &connection)?;
    File::create(flag(socket)?)?;
    Ok(())
}

/// The plugin holds this lock while it shows the panel for the current server.
fn monitor_live(socket: &Path) -> Result<bool> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(runtime_file(socket, "lock")?)?;
    match lock.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

/// The actions this plugin offers for desktop keys, each running `program`.
pub fn actions(program: &str) -> Vec<Action> {
    [
        ("toggle", "Show or close the Kitty HUD"),
        ("start", "Show the Kitty HUD"),
        ("stop", "Close the Kitty HUD"),
    ]
    .into_iter()
    .map(|(name, description)| Action {
        name: format!("hud-kitty:{name}"),
        run: vec![program.to_owned(), name.to_owned()],
        description: description.into(),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_are_valid_and_named_for_the_plugin() {
        let actions = actions("/usr/bin/muxscope-hud-kitty");
        assert_eq!(actions.len(), 3);
        assert!(actions.iter().all(Action::valid));
        assert_eq!(actions[0].name, "hud-kitty:toggle");
        assert_eq!(actions[0].run, ["/usr/bin/muxscope-hud-kitty", "toggle"]);
    }
}
