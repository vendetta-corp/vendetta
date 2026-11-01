//! `muxscope tabs`: toggles the labels that the `muxscope-tabs` plugin
//! publishes. The plugin runs under the notification worker and watches this
//! option.
use crate::{config::Config, plugins};
use anyhow::Result;
use muxscope_tmux::Tmux;
use std::path::PathBuf;

const ENABLED: &str = "@muxscope-tabs-enabled";

#[derive(clap::Subcommand)]
pub enum Command {
    /// Start supplying labels; repeated starts are harmless.
    Start,
    /// Stop supplying labels and clear them from the tab bar.
    Stop,
}

pub fn command(socket: &std::path::Path, path: Option<PathBuf>, command: Command) -> Result<()> {
    let tmux = Tmux {
        socket: socket.to_path_buf(),
    };
    match command {
        Command::Stop => {
            tmux.call(&["set-option", "-g", ENABLED, "0"])?;
        }
        Command::Start => {
            let config = Config::load(path)?;
            plugins::require(&config, plugins::TABS, &tmux.socket)?;
            tmux.call(&["set-option", "-g", ENABLED, "1"])?;
        }
    }
    Ok(())
}
