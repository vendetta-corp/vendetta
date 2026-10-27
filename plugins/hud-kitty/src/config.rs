//! The plugin reads the shared `config.toml`: the chooser's `icons`, the
//! shared `[master]` socket, and its own `[plugins.hud-kitty]` table.
use anyhow::{Result, ensure};
use muxscope_protocol::Master;
use muxscope_ui_common::{icons::Icons, plugin::load_config};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Hud {
    /// Read by the worker, which only supervises an enabled plugin.
    pub enabled: bool,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    pub max_agents: usize,
    pub width_px: u16,
    pub font_size: Option<f32>,
    pub font_family: Option<String>,
    pub margin_px: u16,
    pub min_width: u16,
    pub min_height: u16,
}

impl Default for Hud {
    fn default() -> Self {
        Self {
            enabled: true,
            _command: None,
            max_agents: 5,
            width_px: 640,
            font_size: None,
            font_family: None,
            margin_px: 12,
            min_width: 100,
            min_height: 24,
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
    #[serde(rename = "hud-kitty")]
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
        (1..=20).contains(&hud.max_agents),
        "plugins.hud-kitty.max_agents must be 1..20"
    );
    ensure!(
        (160..=1600).contains(&hud.width_px),
        "plugins.hud-kitty.width_px must be 160..1600"
    );
    ensure!(
        hud.font_size
            .is_none_or(|size| (6.0..=36.0).contains(&size)),
        "plugins.hud-kitty.font_size must be 6..36"
    );
    ensure!(
        hud.font_family
            .as_deref()
            .is_none_or(|family| !family.trim().is_empty()),
        "plugins.hud-kitty.font_family must not be empty"
    );
    ensure!(
        hud.margin_px <= 200,
        "plugins.hud-kitty.margin_px must be 0..200"
    );
    ensure!(
        hud.min_width >= 24 && hud.min_height >= 8,
        "plugins.hud-kitty.min_width must be at least 24 and plugins.hud-kitty.min_height at least 8"
    );
    let socket = file.master.tmux_socket();
    anyhow::ensure!(
        socket.is_absolute(),
        "master.socket must be an absolute tmux socket path"
    );
    Ok(Loaded {
        icons: file.icons.unwrap_or(Icons::Auto),
        socket,
        hud,
    })
}
