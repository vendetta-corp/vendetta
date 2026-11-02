//! `[plugins.host-tmux]`: tmux as a host. The core, the plugin, and every plugin
//! that reads tmux take the tmux server from this one table.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::path::PathBuf;

pub const HOST_TMUX: &str = "host-tmux";

/// What of `[plugins.host-tmux]` more than the plugin reads. Other keys belong
/// to the plugin.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct HostTmux {
    /// The tmux server; tmux's default when unset.
    pub socket: Option<PathBuf>,
}

impl HostTmux {
    /// The tmux server Muxscope uses, whether or not it is running.
    pub fn tmux_socket(&self) -> PathBuf {
        self.socket.clone().unwrap_or_else(default_tmux_socket)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.socket.as_ref().is_none_or(|path| path.is_absolute()),
            "plugins.host-tmux.socket must be an absolute tmux socket path"
        );
        Ok(())
    }
}

/// tmux's default server socket for this user, whether or not it is running.
pub fn default_tmux_socket() -> PathBuf {
    let directory = std::env::var_os("TMUX_TMPDIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let uid = crate::process::uid();
    directory.join(format!("tmux-{uid}")).join("default")
}
