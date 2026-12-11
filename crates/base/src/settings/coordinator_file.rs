//! `coordinator.toml`: a coordinator's own config, `[coordinator]` and the
//! plugins it runs.

use crate::settings::coordinator::endpoint;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

/// `$XDG_CONFIG_HOME/vendetta/coordinator.toml`.
pub fn config_path() -> PathBuf {
    crate::config::default_path().with_file_name("coordinator.toml")
}

/// The plugins a coordinator may run.
const PLUGINS: &[&str] = &[
    "app",
    "ntfy",
    "claude-proxy",
    "git-proxy",
    "tools",
    "webhooks",
];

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

/// `coordinator.toml`, read whole: `[coordinator]`, and `[plugins.*]` for
/// [`PLUGINS`] only. Any other section is refused.
#[derive(Clone, Debug, Default, PartialEq, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Config {
    /// The coordinator itself: where it listens and how workers reach it.
    ///
    /// Guide: [The coordinator's config](coordinator.md#the-coordinators-config)
    pub coordinator: Settings,
    /// The plugins the coordinator runs, each `enabled` and its own keys.
    ///
    /// Guide: [Plugins](plugins.md)
    #[schemars(schema_with = "plugin_tables")]
    pub plugins: toml::Table,
}

/// `[plugins.NAME]`, NAME one of [`PLUGINS`].
fn plugin_tables(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "object",
        "propertyNames": {"enum": PLUGINS},
        "additionalProperties": {"type": "object"},
    })
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(raw) => Self::parse(&raw).with_context(|| format!("Read {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let mut table: toml::Table = toml::from_str(raw)?;
        let coordinator: Settings = match table.remove("coordinator") {
            Some(value) => value.try_into().context("[coordinator]")?,
            None => Settings::default(),
        };
        let plugins = match table.remove("plugins") {
            Some(toml::Value::Table(plugins)) => plugins,
            Some(_) => bail!("plugins must be a table"),
            None => toml::Table::new(),
        };
        if let Some(other) = table.keys().next() {
            bail!("A coordinator's config takes [coordinator] and [plugins] only, not {other}");
        }
        for name in plugins.keys() {
            ensure!(
                PLUGINS.contains(&name.as_str()),
                "A coordinator runs the {} plugins only, not {name}",
                PLUGINS.join(", ")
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
        })
    }
}
