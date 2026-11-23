//! The admin's record of the people Vendetta made: `instances.json` in the
//! admin's state directory. Only people listed here are Vendetta's to change.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Registry {
    #[serde(default)]
    pub(crate) instances: Vec<Instance>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum State {
    Adding,
    Ready,
    Removing,
}

/// Whether a person has a Master of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Switch {
    On,
    Off,
}

fn on() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Instance {
    pub(crate) name: String,
    pub(crate) port: u16,
    pub(crate) public_url: String,
    pub(crate) state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) failed_step: Option<String>,
    pub(crate) created: String,
    /// What people see them called; their name when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) display_name: Option<String>,
    /// They have a Master of their own.
    #[serde(default = "on")]
    pub(crate) master: bool,
}

pub(crate) struct Store {
    directory: PathBuf,
    _lock: File,
}

impl Store {
    /// The registry in `directory`, held for this command's whole run.
    pub(crate) fn open(directory: &Path) -> Result<Store> {
        vendetta_protocol::private_state_directory(directory)?;
        let lock = vendetta_protocol::lock_state_file(directory, "instances.lock")?
            .context("Another `vendetta people` command is running")?;
        Ok(Store {
            directory: directory.to_owned(),
            _lock: lock,
        })
    }

    /// The registry without the lock, for a read that never writes.
    pub(crate) fn peek(directory: &Path) -> Result<Registry> {
        match std::fs::read(directory.join("instances.json")) {
            Ok(raw) => serde_json::from_slice(&raw).context("Read instances.json"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn load(&self) -> Result<Registry> {
        Store::peek(&self.directory)
    }

    pub(crate) fn save(&self, registry: &Registry) -> Result<()> {
        crate::people::members::setup::write_replacing(
            &self.directory.join("instances.json"),
            &format!("{}\n", serde_json::to_string_pretty(registry)?),
            0o600,
        )
    }

    /// Change one instance (or drop it, when `change` returns false) and save.
    pub(crate) fn update(
        &self,
        name: &str,
        change: impl FnOnce(&mut Instance) -> bool,
    ) -> Result<()> {
        let mut registry = self.load()?;
        if let Some(index) = registry.instances.iter().position(|i| i.name == name)
            && !change(&mut registry.instances[index])
        {
            registry.instances.remove(index);
        }
        self.save(&registry)
    }
}

impl Registry {
    pub(crate) fn get(&self, name: &str) -> Option<&Instance> {
        self.instances.iter().find(|instance| instance.name == name)
    }
}
