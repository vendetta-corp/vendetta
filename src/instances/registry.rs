//! The admin's record of the people Muxscope made: `instances.json` in the
//! admin's state directory. Only people listed here are Muxscope's to change.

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

/// Whether a person takes one of the admin's capabilities through the admin
/// (`proxy`, the default: their credentials never leave the admin) or uses
/// their own (`own`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Proxy,
    Own,
}

/// Whose Claude login: the admin's, through the Claude proxy, or their own
/// account, logged in inside each machine.
pub(crate) type Claude = Mode;
/// Whose git login for the admin's git hosts.
pub(crate) type Git = Mode;
/// Whose shared services (transcription, narration, and any other a plugin
/// shares with people): the admin's, through the admin's worker.
pub(crate) type Services = Mode;

/// The admin's capabilities a person can take. Each is on (`proxy`) unless
/// turned off; a new one joins here, with its flag and its setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Capability {
    Claude,
    Git,
    Services,
}

impl Capability {
    pub(crate) const ALL: [Capability; 3] = [Self::Claude, Self::Git, Self::Services];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Git => "git",
            Self::Services => "services",
        }
    }

    /// The `instance add`/`update` flag that sets it.
    pub(crate) fn flag(self) -> &'static str {
        match self {
            Self::Claude => "--claude-login",
            Self::Git => "--git",
            Self::Services => "--services",
        }
    }

    /// Its id as a provider, which the apps name it by.
    pub(crate) fn provider(self) -> &'static str {
        match self {
            Self::Claude => "claude-login",
            Self::Git => "git-proxy",
            Self::Services => "services",
        }
    }

    /// The provider as the apps show it: name, what it gives, and its icon.
    pub(crate) fn shown(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Claude => (
                "Claude",
                "Your Claude login, through the Claude proxy",
                "sparkles",
            ),
            Self::Git => ("Git", "Your git login for your git hosts", "git"),
            Self::Services => (
                "Services",
                "Your shared services, such as transcription and narration",
                "server",
            ),
        }
    }

    /// By its name or its provider id.
    pub(crate) fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|capability| capability.name() == name || capability.provider() == name)
    }
}

/// Which capabilities a person takes from the admin, each `proxy` or `own`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Modes {
    #[serde(default)]
    pub(crate) claude: Mode,
    #[serde(default)]
    pub(crate) git: Mode,
    #[serde(default)]
    pub(crate) services: Mode,
}

impl Modes {
    pub(crate) fn get(&self, capability: Capability) -> Mode {
        match capability {
            Capability::Claude => self.claude,
            Capability::Git => self.git,
            Capability::Services => self.services,
        }
    }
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
    #[serde(default)]
    pub(crate) claude: Claude,
    #[serde(default)]
    pub(crate) git: Git,
    #[serde(default)]
    pub(crate) services: Services,
    /// The choices last written to their folder; different ones are written
    /// by the next add or update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) applied: Option<Modes>,
}

impl Instance {
    /// What the registry says they take from the admin.
    pub(crate) fn modes(&self) -> Modes {
        Modes {
            claude: self.claude,
            git: self.git,
            services: self.services,
        }
    }

    pub(crate) fn set(&mut self, capability: Capability, mode: Mode) {
        match capability {
            Capability::Claude => self.claude = mode,
            Capability::Git => self.git = mode,
            Capability::Services => self.services = mode,
        }
    }
}

pub(crate) struct Store {
    directory: PathBuf,
    _lock: File,
}

impl Store {
    /// The registry in `directory`, held for this command's whole run.
    pub(crate) fn open(directory: &Path) -> Result<Store> {
        muxscope_protocol::private_state_directory(directory)?;
        let lock = muxscope_protocol::lock_state_file(directory, "instances.lock")?
            .context("Another `muxscope instance` command is running")?;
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
        crate::instances::setup::write_replacing(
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
