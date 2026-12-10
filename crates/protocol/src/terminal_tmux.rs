//! `[plugins.terminal-tmux]`: tmux as a host. The core, the plugin, and every plugin
//! that reads tmux take the tmux server from this one table.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::path::PathBuf;

pub const TERMINAL_TMUX: &str = "terminal-tmux";

/// What of `[plugins.terminal-tmux]` more than the plugin reads. Other keys belong
/// to the plugin.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TerminalTmux {
    /// The tmux server; tmux's default when unset.
    pub socket: Option<PathBuf>,
}

impl TerminalTmux {
    /// The tmux server Vendetta uses, whether or not it is running.
    pub fn tmux_socket(&self) -> PathBuf {
        self.socket.clone().unwrap_or_else(default_tmux_socket)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.socket.as_ref().is_none_or(|path| path.is_absolute()),
            "plugins.terminal-tmux.socket must be an absolute tmux socket path"
        );
        Ok(())
    }
}

/// tmux's default server socket for this user, whether or not it is running.
pub fn default_tmux_socket() -> PathBuf {
    let directory = vendetta_instance::var_os("TMUX_TMPDIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let uid = crate::process::uid();
    directory.join(format!("tmux-{uid}")).join("default")
}
