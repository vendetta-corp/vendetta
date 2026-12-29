//! `coordinator.toml`: a coordinator's own config, `[coordinator]`, the
//! plugins it runs, and what it gives every joined worker: `[[shared]]`
//! settings and `[[placement]]` rules.

use crate::settings::coordinator::endpoint;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};
use vendetta_protocol::rpc::coordinator::PLACES;

/// `$XDG_CONFIG_HOME/vendetta/coordinator.toml`.
pub fn config_path() -> PathBuf {
    crate::config::default_path().with_file_name("coordinator.toml")
}

/// The most `[[shared]]` entries.
pub const MAX_SHARED: usize = 64;

/// The plugins a coordinator's own process serves. Every other `[plugins.NAME]`
/// table in `coordinator.toml` runs on the worker of the coordinator's computer.
pub use vendetta_protocol::config::{COORDINATOR_PLUGINS as PLUGINS, is_coordinator_plugin};

/// The coordinator itself: where it listens and how workers reach it.
#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Where workers dial, a loopback address: TLS comes from `tailscale serve` or a reverse proxy.
    #[schemars(with = "String")]
    pub listen: SocketAddr,
    /// The URL workers join with, as they reach it.
    pub public_url: Option<String>,
    /// The worker that runs the Master, by name; the first enrolled when unset.
    pub master_worker: Option<String>,
    /// `auto` starts a rollout when a release arrives; `notify` waits for you.
    pub updates: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8760)),
            public_url: None,
            master_worker: None,
            updates: "notify".into(),
        }
    }
}

/// `coordinator.toml`, read whole: `[coordinator]`, `[[shared]]`,
/// `[[placement]]`, and `[plugins.*]` (the eight the coordinator's process
/// runs itself, and any other plugin for the worker on the coordinator's
/// computer). Any other top-level section is refused.
#[derive(Clone, Debug, Default, PartialEq, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Config {
    /// The coordinator itself: where it listens and how workers reach it.
    ///
    /// Guide: [The coordinator's config](coordinator.md#the-coordinators-config)
    pub coordinator: Settings,
    /// Plugins on the coordinator's computer: the eight the coordinator's
    /// process serves itself (`app`, `ntfy`, `claude-proxy`, `git-proxy`,
    /// `tools`, `local-secrets`, `webhooks`, `places`), and every other
    /// plugin, which runs on the worker of the coordinator's computer.
    ///
    /// Guide: [Plugins](plugins.md)
    #[schemars(schema_with = "plugin_tables")]
    pub plugins: toml::Table,
    /// The placement rules every joined worker takes instead of its own.
    ///
    /// Guide: [Placement rules](coordinator.md#placement-rules)
    pub placement: Vec<crate::settings::placement::Rule>,
    /// Settings joined workers take under their own config: each entry's
    /// `settings` where its `on` selects, a later entry winning per key.
    ///
    /// Guide: [Shared settings](coordinator.md#shared-settings)
    pub shared: Vec<crate::settings::shared::Entry>,
}

/// `[plugins.NAME]`, any valid plugin table.
fn plugin_tables(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "object",
        "additionalProperties": {"type": "object"},
    })
}

impl Config {
    /// The `[plugins.*]` tables served by the coordinator's own process.
    pub fn coordinator_plugins(&self) -> toml::Table {
        self.plugins
            .iter()
            .filter(|(name, _)| is_coordinator_plugin(name))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }

    /// The `[plugins.*]` tables handed on to the worker on the coordinator's
    /// computer (every plugin outside [`PLUGINS`]).
    pub fn worker_plugins(&self) -> toml::Table {
        self.plugins
            .iter()
            .filter(|(name, _)| !is_coordinator_plugin(name))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }

    /// Whether `coordinator.toml` has any enabled plugin table that runs on the
    /// worker of the coordinator's computer.
    pub fn has_enabled_worker_plugins(&self) -> bool {
        self.plugins.iter().any(|(name, value)| {
            !is_coordinator_plugin(name)
                && value
                    .as_table()
                    .and_then(|table| table.get("enabled"))
                    .and_then(toml::Value::as_bool)
                    != Some(false)
        })
    }

    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(raw) => Self::parse(&raw).with_context(|| format!("Read {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let mut table = crate::config::table(raw)?;
        let coordinator: Settings = match table.remove("coordinator") {
            Some(value) => value.try_into().context("[coordinator]")?,
            None => Settings::default(),
        };
        let plugins = match table.remove("plugins") {
            Some(toml::Value::Table(plugins)) => plugins,
            Some(_) => bail!("plugins must be a table"),
            None => toml::Table::new(),
        };
        let placement: Vec<crate::settings::placement::Rule> = match table.remove("placement") {
            Some(value) => value.try_into().context("[[placement]]")?,
            None => Vec::new(),
        };
        crate::settings::placement::shape(&placement)?;
        let shared: Vec<crate::settings::shared::Entry> = match table.remove("shared") {
            Some(value) => value.try_into().context("[[shared]]")?,
            None => Vec::new(),
        };
        ensure!(
            shared.len() <= MAX_SHARED,
            "[[shared]] holds at most {MAX_SHARED} entries"
        );
        for (index, entry) in shared.iter().enumerate() {
            if let Some(on) = &entry.on {
                on.validate().with_context(|| format!("shared[{index}]"))?;
            }
            crate::settings::shared::check(&entry.settings)
                .with_context(|| format!("shared[{index}].settings"))?;
        }
        if let Some(other) = table.keys().next() {
            bail!(
                "A coordinator's config takes [coordinator], [[shared]], [[placement]], and [plugins] only, not {other}"
            );
        }
        // Validate every [plugins.NAME] table as config.toml does.
        let parsed_plugins: vendetta_plugins::Plugins = toml::Value::Table(plugins.clone())
            .try_into()
            .context("[plugins]")?;
        vendetta_plugins::validate(&parsed_plugins, false)?;
        // The owner's own program: Vendetta ships none to run without a command.
        if let Some(toml::Value::Table(places)) = plugins.get(PLACES) {
            let off = places.get("enabled").and_then(toml::Value::as_bool) == Some(false);
            ensure!(
                off || places.contains_key("command"),
                "plugins.{PLACES}.command is required: it is a program of your own"
            );
        }
        ensure!(
            coordinator.listen.ip().is_loopback(),
            "[coordinator] listen must be a loopback address; TLS comes from `tailscale serve` or a reverse proxy"
        );
        ensure!(
            matches!(coordinator.updates.as_str(), "notify" | "auto"),
            "[coordinator] updates must be notify or auto"
        );
        if let Some(url) = &coordinator.public_url {
            endpoint(url).context("[coordinator] public_url")?;
        }
        Ok(Self {
            coordinator,
            plugins,
            placement,
            shared,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_entries_take_shareable_settings_for_selected_workers() {
        let config = Config::parse(
            "[[shared]]\nsettings.auto_delete.ephemeral_after = '30m'\n\
             [[shared]]\non = { os = 'macos' }\nsettings.launch.terminal = 'kitty'\n\
             [[placement]]\ndeny = '*'\non = { os = 'macos' }\n",
        )
        .unwrap();
        assert_eq!(config.shared.len(), 2);
        assert_eq!(config.placement.len(), 1);
        // A harness only some workers run (a plugin's) is named freely.
        let plugin_harness = Config::parse("[[placement]]\nallow = ['harness-only-elsewhere']\n");
        assert_eq!(plugin_harness.unwrap().placement.len(), 1);
        assert!(Config::parse("[[placement]]\nreason = 'shape'\n").is_err());
        for bad in [
            "[[shared]]\nsettings.worker.tags = ['x']\n",
            "[[shared]]\nsettings.coordinator.url = 'https://x'\n",
            "[[shared]]\nsettings.plugins.ntfy.token = 'plain'\n",
            "[[shared]]\non = { kind = 'host' }\nsettings.icons = 'nerd'\n",
            "[[shared]]\non = { os = 'windows' }\nsettings.icons = 'nerd'\n",
            "[[shared]]\nsettings.auto_delete.after = 'soon'\n",
            "[[shared]]\nicons = 'nerd'\n",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }
}
