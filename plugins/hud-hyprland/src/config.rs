//! The plugin reads the shared `config.toml`: the chooser's `icons`, the
//! shared `[master]` socket, and its own `[plugins.hud-hyprland]` table.
use anyhow::{Result, ensure};
use muxscope_hyprland_ui::panel::Level;
use muxscope_protocol::Master;
use muxscope_ui_common::{icons::Icons, plugin::load_config};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Hud {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    pub max_agents: usize,
    pub width_px: u32,
    /// A connector name such as "DP-2"; the focused monitor otherwise.
    pub monitor: Option<String>,
    pub layer: Level,
}

impl Default for Hud {
    fn default() -> Self {
        Self {
            _enabled: None,
            _command: None,
            max_agents: 8,
            width_px: 380,
            monitor: None,
            layer: Level::Top,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct File {
    icons: Option<Icons>,
    master: Master,
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "hud-hyprland")]
    hud: Hud,
    #[serde(flatten)]
    _others: toml::Table,
}

pub struct Loaded {
    pub icons: Icons,
    pub socket: PathBuf,
    pub hud: Hud,
}

pub fn load(explicit: Option<&Path>) -> Result<Loaded> {
    let file: File = load_config(explicit)?;
    let hud = file.plugins.hud;
    ensure!(
        (1..=30).contains(&hud.max_agents),
        "plugins.hud-hyprland.max_agents must be 1..30"
    );
    ensure!(
        (200..=1200).contains(&hud.width_px),
        "plugins.hud-hyprland.width_px must be 200..1200"
    );
    ensure!(
        hud.monitor
            .as_deref()
            .is_none_or(|monitor| !monitor.trim().is_empty()),
        "plugins.hud-hyprland.monitor must name a monitor"
    );
    let socket = file.master.tmux_socket();
    ensure!(
        socket.is_absolute(),
        "master.socket must be an absolute tmux socket path"
    );
    Ok(Loaded {
        icons: file.icons.unwrap_or(Icons::Auto),
        socket,
        hud,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_the_plugins_own() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "icons = 'text'\n[master]\nsocket = '/tmp/tmux.sock'\n\
             [plugins.hud-hyprland]\nmax_agents = 4\nmonitor = 'DP-2'\nlayer = 'overlay'\n\
             [plugins.hud]\nmax_agents = 3\n",
        )
        .unwrap();
        let loaded = load(Some(&path)).unwrap();
        assert_eq!(loaded.hud.max_agents, 4);
        assert_eq!(loaded.hud.monitor.as_deref(), Some("DP-2"));
        assert_eq!(loaded.hud.layer, Level::Overlay);
        assert_eq!(loaded.icons, Icons::Text);
        for bad in [
            "[plugins.hud-hyprland]\nmax_agents = 0\n",
            "[plugins.hud-hyprland]\nwidth_px = 50\n",
            "[plugins.hud-hyprland]\nmonitor = ' '\n",
            "[plugins.hud-hyprland]\nlayer = 'bottom'\n",
            "[plugins.hud-hyprland]\nfont_size = 12\n",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(load(Some(&path)).is_err(), "{bad}");
        }
    }
}
