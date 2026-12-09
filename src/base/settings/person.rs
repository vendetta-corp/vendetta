//! `[person]` (a person's worker's own) and `[people]` (what the admin gives each), and
//! whether this worker is a person's.

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// `[person]` in a person's config.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    /// Their name: the admin's registry's.
    pub(crate) name: String,
    /// The admin's name, whose worker they link to.
    pub(crate) admin: String,
    /// Their folder, `<admin state>/people/NAME`.
    pub(crate) root: PathBuf,
    /// Where every worker's link sockets are.
    pub(crate) links: PathBuf,
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            vendetta_protocol::valid_person_name(&self.name),
            "[person] name is not a person's name"
        );
        ensure!(
            !self.admin.is_empty() && !self.admin.contains('/'),
            "[person] admin is not a name"
        );
        ensure!(
            self.root.is_absolute() && self.links.is_absolute(),
            "[person] root and links must be absolute"
        );
        Ok(())
    }

    /// Their sandbox's Claude proxy target folder.
    pub(crate) fn sandbox_target(&self, sandbox: &str) -> PathBuf {
        sandbox_target(&self.root, sandbox)
    }

    /// Their sandbox's git proxy target folder.
    pub(crate) fn git_target(&self, sandbox: &str) -> PathBuf {
        git_target(&self.root, sandbox)
    }
}

/// `[people]` in the admin's config: what each person's sandboxes may use,
/// and whether each person gets a Master.
#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Limits {
    /// Make each person's Master: an agent in their `master` sandbox project.
    pub(crate) master: bool,
    /// Each sandbox's memory, as `podman run --memory` takes it.
    pub(crate) memory: String,
    /// Each sandbox's CPUs.
    pub(crate) cpus: f64,
    /// Each sandbox's processes.
    pub(crate) pids: u32,
    /// Sandboxes per person.
    pub(crate) sandboxes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            master: true,
            memory: "2g".into(),
            cpus: 2.0,
            pids: 1024,
            sandboxes: 5,
        }
    }
}

impl Limits {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            super::sandboxes::memory_bytes(&self.memory).is_some_and(|bytes| bytes >= 128 << 20),
            "[people] memory must be at least 128m, as 512m or 2g"
        );
        ensure!(
            self.cpus > 0.0 && self.cpus <= 1024.0,
            "[people] cpus must be above 0"
        );
        ensure!(self.pids >= 64, "[people] pids must be at least 64");
        ensure!(
            (1..=64).contains(&self.sandboxes),
            "[people] sandboxes must be 1..64"
        );
        Ok(())
    }
}

/// This worker's `[person]`, read once from its config: `None` for the admin
/// and anyone else.
pub(crate) fn current() -> Option<&'static Settings> {
    static CURRENT: OnceLock<Option<Settings>> = OnceLock::new();
    CURRENT
        .get_or_init(|| {
            let config = crate::config::Config::load(None).ok()?;
            config.person
        })
        .as_ref()
}

/// Whether this worker is a person's.
pub(crate) fn is_person() -> bool {
    current().is_some()
}

/// The refusal for anything a person's worker never does on the host.
pub(crate) fn refuse_host(what: &str) -> Result<()> {
    if let Some(person) = current() {
        bail!(
            "contained: {}'s agents run only in their sandbox projects; {what} needs one",
            person.name
        );
    }
    Ok(())
}

pub(crate) fn sandbox_target(root: &Path, sandbox: &str) -> PathBuf {
    root.join("targets/sandboxes").join(sandbox)
}

pub(crate) fn git_target(root: &Path, sandbox: &str) -> PathBuf {
    root.join("targets/git").join(sandbox)
}
