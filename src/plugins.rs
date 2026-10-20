//! `[plugins.<name>]` tables. The core reads only `command` and `enabled`;
//! every other key belongs to the plugin, which parses its own table.
use crate::config::Config;
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::path::PathBuf;

/// The one plugin the core knows how to find without a configured command.
pub(crate) const MESSAGING: &str = "messaging";

#[derive(Clone, Deserialize)]
pub struct Plugin {
    /// Argv that starts the plugin; defaults to the sibling executable of a
    /// built-in plugin.
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(flatten)]
    _settings: toml::Table,
}

fn enabled() -> bool {
    true
}

impl Plugin {
    /// The argv for this plugin: configured, else `muxscope-<name>` beside the
    /// running executable for built-in plugins.
    #[allow(dead_code)]
    pub(crate) fn argv(&self, name: &str) -> Result<Vec<String>> {
        if let Some(command) = &self.command {
            return Ok(command.clone());
        }
        ensure!(
            name == MESSAGING,
            "plugins.{name}.command is required for a plugin Muxscope does not ship"
        );
        Ok(vec![
            sibling(&format!("muxscope-{name}"))?
                .to_string_lossy()
                .into_owned(),
        ])
    }
}

/// An executable next to this one. A replaced binary's `/proc` link carries a
/// " (deleted)" suffix that is not part of its path.
pub(crate) fn sibling(name: &str) -> Result<PathBuf> {
    let current = std::env::current_exe()?;
    let text = current.to_string_lossy();
    let current = PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(&text));
    Ok(current.with_file_name(name))
}

pub(crate) fn enabled_plugins(config: &Config) -> impl Iterator<Item = (&String, &Plugin)> {
    config.plugins.iter().filter(|(_, plugin)| plugin.enabled)
}

pub fn validate(config: &Config) -> Result<()> {
    for (name, plugin) in &config.plugins {
        ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
            "plugins.{name}: plugin names are lowercase letters, digits, and hyphens"
        );
        if let Some(command) = &plugin.command {
            ensure!(
                !command.is_empty()
                    && !command[0].is_empty()
                    && command.iter().all(|arg| !arg.contains('\0')),
                "plugins.{name}.command must be a nonempty argv without NUL bytes"
            );
        }
        if plugin.enabled {
            ensure!(
                plugin.command.is_some() || name == MESSAGING,
                "plugins.{name}.command is required for a plugin Muxscope does not ship"
            );
        }
    }
    if enabled_plugins(config).next().is_some() {
        ensure!(
            config
                .master
                .socket
                .as_ref()
                .is_some_and(|path| path.is_absolute()),
            "master.socket must be an absolute tmux socket path when plugins are enabled"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(source: &str) -> Result<Config> {
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), source)?;
        Config::load(Some(file.path().into()))
    }

    #[test]
    fn plugin_tables_are_opaque_except_command_and_enabled() {
        let config = load(
            "[master]\nsocket = '/tmp/muxscope-plugin-test.sock'\n\
             [plugins.messaging]\ntelegram = { owner_id = 1 }\nanything = [1, 2]\n\
             [plugins.other]\ncommand = ['other-plugin', '--flag']\nenabled = false\n",
        )
        .unwrap();
        assert!(config.plugins["messaging"].enabled);
        assert_eq!(config.plugins["messaging"].command, None);
        assert!(!config.plugins["other"].enabled);
        assert_eq!(
            enabled_plugins(&config)
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["messaging"]
        );
        assert!(
            config.plugins["messaging"].argv("messaging").unwrap()[0]
                .ends_with("muxscope-messaging")
        );
        assert_eq!(
            config.plugins["other"].argv("other").unwrap(),
            ["other-plugin", "--flag"]
        );
    }

    #[test]
    fn enabled_plugins_need_a_command_and_the_master_socket() {
        assert!(load("[plugins.messaging]\n").is_err());
        assert!(load("[master]\nsocket = 'relative'\n[plugins.messaging]\n").is_err());
        assert!(load("[master]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\n").is_err());
        assert!(
            load("[master]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\ncommand = []\n").is_err()
        );
        assert!(load("[plugins.Bad_Name]\nenabled = false\n").is_err());
        load("[plugins.unknown]\nenabled = false\n").unwrap();
        load("[master]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\ncommand = ['x']\n").unwrap();
        load("").unwrap();
    }

    #[test]
    fn a_replaced_executable_keeps_its_directory() {
        assert!(sibling("muxscope-messaging").unwrap().is_absolute());
    }
}
