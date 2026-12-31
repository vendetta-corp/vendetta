//! The programs a `[plugins.NAME]` table sets for its plugin to run. The supervisor passes
//! them to the process it starts, so the plugin runs what it was started with, whatever the
//! config file says by then.
use anyhow::{Context, Result};
use std::collections::BTreeMap;

/// Settings of a `[plugins.NAME]` table that name a program the plugin runs
/// (`local-secrets` unseals its key with `systemd_creds`, `proton-pass` runs
/// `pass_cli`): bound with its
/// `command`, so a provider running another is trusted, and its references
/// read, only once the owner confirms again.
/// Each with its defaults, which are no change from the shipped plugin.
pub const PROGRAM_SETTINGS: &[(&str, &[&str])] = &[
    ("systemd_creds", &["systemd-creds"]),
    ("pass_cli", &["pass-cli", "~/.local/bin/pass-cli"]),
];

/// What the supervisor passes them in, as JSON.
pub const PROGRAMS_ENV: &str = "VENDETTA_PLUGIN_PROGRAMS";

/// The programs set, by setting.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Programs(BTreeMap<String, String>);

impl Programs {
    /// Those `table`, a plugin's own, sets.
    pub fn of(table: Option<&toml::Value>) -> Self {
        let set = |(setting, _): &(&str, _)| {
            let program = table?.get(*setting)?.as_str()?;
            Some(((*setting).to_owned(), program.to_owned()))
        };
        Self(PROGRAM_SETTINGS.iter().filter_map(set).collect())
    }

    /// Those this plugin was started with.
    pub fn given() -> Result<Self> {
        let given = vendetta_instance::var_os(PROGRAMS_ENV).with_context(|| {
            format!("{PROGRAMS_ENV} is not set; this plugin is started by the worker")
        })?;
        Self::parse(&given.to_string_lossy())
    }

    pub fn parse(given: &str) -> Result<Self> {
        let programs = serde_json::from_str(given);
        Ok(Self(
            programs.with_context(|| format!("Read {PROGRAMS_ENV}"))?,
        ))
    }

    /// As [`PROGRAMS_ENV`] holds them.
    pub fn text(&self) -> String {
        serde_json::json!(self.0).to_string()
    }

    /// The program `setting` names, if it is set.
    pub fn get(&self, setting: &str) -> Option<&str> {
        self.0.get(setting).map(String::as_str)
    }
}
