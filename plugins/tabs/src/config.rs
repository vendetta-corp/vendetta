//! The plugin reads the shared `config.toml`: the chooser's `icons`, the
//! shared `[master]` socket, and its own `[plugins.tabs]` table.
use anyhow::{Result, ensure};
use muxscope_protocol::Master;
use muxscope_ui_common::{icons::Icons, plugin::load_config};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Tabs {
    /// Read by the worker, which only supervises an enabled plugin.
    enabled: bool,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    title_width: u16,
}

impl Default for Tabs {
    fn default() -> Self {
        Self {
            enabled: true,
            _command: None,
            title_width: 42,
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
    tabs: Tabs,
    #[serde(flatten)]
    _others: toml::Table,
}

pub struct Loaded {
    pub icons: Icons,
    pub socket: PathBuf,
    pub enabled: bool,
    pub title_width: u16,
}

pub fn load(explicit: Option<&Path>) -> Result<Loaded> {
    let file: File = load_config(explicit)?;
    let tabs = file.plugins.tabs;
    ensure!(
        (8..=200).contains(&tabs.title_width),
        "plugins.tabs.title_width must be 8..200"
    );
    let socket = file
        .master
        .socket
        .filter(|path| path.is_absolute())
        .ok_or_else(|| anyhow::anyhow!("master.socket must be an absolute tmux socket path"))?;
    Ok(Loaded {
        icons: file.icons.unwrap_or(Icons::Auto),
        socket,
        enabled: tabs.enabled,
        title_width: tabs.title_width,
    })
}
