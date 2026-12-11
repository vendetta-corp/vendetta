//! The plugin reads the shared `config.toml`: the chooser's `icons`, the
//! shared `[master]` socket, and its own `[plugins.hud-kitty]` table.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use vendetta_protocol::TerminalTmux;
use vendetta_ui_common::{icons::Icons, plugin::load_config};

/// A small panel in your terminal's top-right corner on Hyprland, listing running
/// agents first, then recent ones.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Hud {
    /// Read by the worker, which only supervises an enabled plugin.
    #[schemars(skip)]
    pub enabled: bool,
    #[serde(rename = "command")]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
    /// The most agents it lists, 1 to 20.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 1, max = 20))]
    pub max_agents: usize,
    /// The panel's width in pixels, 160 to 1600.
    pub width_px: u16,
    /// The panel's text size, 6 to 36; Kitty's own when unset.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 6.0, max = 36.0))]
    pub font_size: Option<f32>,
    /// The panel's font; Kitty's own when unset.
    #[schemars(extend("x-shared" = true))]
    pub font_family: Option<String>,
    /// The gap between the panel and the terminal's edges, in pixels, up to 200.
    pub margin_px: u16,
    /// The panel hides in a terminal narrower than this many columns, at least 24.
    pub min_width: u16,
    /// The panel hides in a terminal shorter than this many rows, at least 8.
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
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "hud-kitty")]
    hud: Option<Hud>,
    #[serde(rename = "terminal-tmux")]
    tmux: TerminalTmux,
    #[serde(flatten)]
    _others: toml::Table,
}

pub struct Loaded {
    pub icons: Icons,
    pub socket: PathBuf,
    pub hud: Hud,
    /// Whether the config has a `[plugins.hud-kitty]` table.
    pub configured: bool,
}

pub fn load(explicit: Option<&Path>) -> Result<Loaded> {
    let file: File = load_config(explicit)?;
    let configured = file.plugins.hud.is_some();
    let hud = file.plugins.hud.unwrap_or_default();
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
    file.plugins.tmux.validate()?;
    let socket = file.plugins.tmux.tmux_socket();
    Ok(Loaded {
        icons: file.icons.unwrap_or(Icons::Auto),
        socket,
        hud,
        configured,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Hud>(
            "hud-kitty",
            env!("CARGO_MANIFEST_DIR"),
        );
    }
}
