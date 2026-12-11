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

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Where workers dial, loopback only: TLS comes from `tailscale serve` or a reverse proxy.
    pub listen: SocketAddr,
    /// The URL workers join with, as they reach it.
    pub public_url: Option<String>,
    /// The worker that runs the Master.
    pub master_worker: Option<String>,
    /// `notify` or `auto`.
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

/// `coordinator.toml`, read whole: `[coordinator]`, `[[placement]]`, and
/// `[plugins.*]` for [`PLUGINS`] only. Any other section is refused.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub coordinator: Settings,
    pub plugins: toml::Table,
    /// The placement rules every joined worker takes.
    pub placement: Vec<crate::settings::placement::Rule>,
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
        let placement: Vec<crate::settings::placement::Rule> = match table.remove("placement") {
            Some(value) => value.try_into().context("[[placement]]")?,
            None => Vec::new(),
        };
        crate::settings::placement::validate(
            &placement,
            crate::settings::placement::known_anywhere,
        )?;
        if let Some(other) = table.keys().next() {
            bail!(
                "A coordinator's config takes [coordinator], [[placement]], and [plugins] only, not {other}"
            );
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
            placement,
        })
    }
}
