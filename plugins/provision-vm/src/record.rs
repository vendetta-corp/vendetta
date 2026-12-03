//! What this provisioner keeps of each VM it made, `vm.json` (0600) in the
//! VM's folder: its role, sizes, image, the guest agent's token, and its seed
//! without a host's enrollment, so a later call rebuilds its domain and seed
//! and `exec` reaches it. The enrollment code is only ever on the seed disk.

use crate::domain::Role;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use vendetta_vm::{layout::Layout, seed::Seed};

pub const FILE: &str = "vm.json";
/// Beside it once a host's worker has enrolled.
pub const ENROLLED: &str = "enrolled";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub role: Role,
    /// The image id its OS disk was made from.
    pub image: String,
    pub cpus: u32,
    /// RAM in bytes.
    pub memory: u64,
    /// The OS disk's most in bytes.
    pub disk: u64,
    /// Volumes attached after the seed, in order.
    #[serde(default)]
    pub volumes: Vec<String>,
    pub network: bool,
    /// The seed, its `enroll` always `None` here.
    pub seed: Seed,
}

impl Record {
    pub fn path(layout: &Layout, name: &str) -> PathBuf {
        layout.disks(name).join(FILE)
    }

    pub fn read(layout: &Layout, name: &str) -> Result<Option<Self>> {
        let path = Self::path(layout, name);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .with_context(|| format!("A malformed {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
        }
    }

    pub fn write(&self, layout: &Layout, name: &str) -> Result<()> {
        let mut record = self.clone();
        record.seed.enroll = None;
        let text = serde_json::to_vec_pretty(&record)?;
        write_private(&Self::path(layout, name), &text)
    }

    pub fn token(&self) -> &str {
        &self.seed.token
    }
}

/// Writes `bytes` at `path`, 0600, through a temporary file renamed over it.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let folder = path.parent().context("A path with no folder")?;
    std::fs::create_dir_all(folder).with_context(|| format!("Create {}", folder.display()))?;
    let temporary = folder.join(format!(
        ".{}.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)
        .with_context(|| format!("Write {}", temporary.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path).with_context(|| format!("Write {}", path.display()))
}

/// Names of the VMs whose folder has a record.
pub fn names(layout: &Layout) -> Result<Vec<String>> {
    let folder = layout.root().join("disks");
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("Read {}", folder.display())),
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().join(FILE).exists())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    Ok(names)
}
