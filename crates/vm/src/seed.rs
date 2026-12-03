//! The seed disk: a small ext4 (0600) with `seed.json`, which the guest's
//! generator reads at boot (virtio serial `seed`). Never the kernel command
//! line: a VMM's argv is readable by every local user.

use crate::NOT_BUILT;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::path::Path;
use vendetta_provision::host::Enroll;

/// The seed's virtio serial.
pub const SERIAL: &str = "seed";
/// Its file on the disk.
pub const FILE: &str = "seed.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedVolume {
    pub serial: String,
    /// Where it mounts inside, absolute.
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seed {
    pub name: String,
    pub hostname: String,
    /// The guest agent's token: 32 random bytes, hex.
    pub token: String,
    /// A sandbox's: its spec's env, written as the sandbox unit's
    /// environment file.
    #[serde(default)]
    pub env: Vec<(String, String)>,
    #[serde(default)]
    pub workdir: Option<String>,
    /// The sandbox unit's `TasksMax`.
    #[serde(default)]
    pub pids: Option<u32>,
    #[serde(default)]
    pub volumes: Vec<SeedVolume>,
    /// A host's worker config, and its enrollment, removed once it ran.
    #[serde(default)]
    pub config: Option<String>,
    #[serde(default)]
    pub enroll: Option<Enroll>,
}

/// Writes `seed` as the disk at `path`, 0600, replacing one there.
pub fn write(_path: &Path, _seed: &Seed) -> Result<()> {
    bail!(NOT_BUILT)
}

/// A fresh token for the guest agent.
pub fn token() -> Result<String> {
    bail!(NOT_BUILT)
}
