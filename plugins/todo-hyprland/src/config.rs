//! The plugin reads the chooser's `icons` and its own
//! `[plugins.todo-hyprland]` table from the shared `config.toml`.
use anyhow::{Result, ensure};
use muxscope_hyprland_ui::panel::Level;
use muxscope_ui_common::{icons::Icons, plugin::load_config};
use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Todo {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    pub max_tasks: usize,
    pub width_px: u32,
    /// A connector name such as "DP-2"; the focused monitor otherwise.
    pub monitor: Option<String>,
    pub layer: Level,
}

impl Default for Todo {
    fn default() -> Self {
        Self {
            _enabled: None,
            _command: None,
            max_tasks: 10,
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
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "todo-hyprland")]
    todo: Todo,
    #[serde(flatten)]
    _others: toml::Table,
}

pub struct Loaded {
    pub icons: Icons,
    pub todo: Todo,
}

pub fn load(explicit: Option<&Path>) -> Result<Loaded> {
    let file: File = load_config(explicit)?;
    let todo = file.plugins.todo;
    ensure!(
        (1..=50).contains(&todo.max_tasks),
        "plugins.todo-hyprland.max_tasks must be 1..50"
    );
    ensure!(
        (200..=1200).contains(&todo.width_px),
        "plugins.todo-hyprland.width_px must be 200..1200"
    );
    ensure!(
        todo.monitor
            .as_deref()
            .is_none_or(|monitor| !monitor.trim().is_empty()),
        "plugins.todo-hyprland.monitor must name a monitor"
    );
    Ok(Loaded {
        icons: file.icons.unwrap_or(Icons::Auto),
        todo,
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
            "[plugins.todo-hyprland]\nmax_tasks = 4\nlayer = 'overlay'\n[plugins.hud]\nmax_agents = 3\n",
        )
        .unwrap();
        let loaded = load(Some(&path)).unwrap();
        assert_eq!(loaded.todo.max_tasks, 4);
        assert_eq!(loaded.todo.layer, Level::Overlay);
        for bad in [
            "[plugins.todo-hyprland]\nmax_tasks = 0\n",
            "[plugins.todo-hyprland]\nwidth_px = 5000\n",
            "[plugins.todo-hyprland]\nshow = 'all'\n",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(load(Some(&path)).is_err(), "{bad}");
        }
    }
}
