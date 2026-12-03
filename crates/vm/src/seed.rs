//! The seed disk: a small ext4 (0600) with `seed.json`, which the guest's
//! generator reads at boot (virtio serial `seed`). Never the kernel command
//! line: a VMM's argv is readable by every local user.

use anyhow::{Context, Result};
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

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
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

impl std::fmt::Debug for Seed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Seed")
            .field("name", &self.name)
            .field("hostname", &self.hostname)
            .field("token", &"<redacted>")
            .field(
                "env",
                &self.env.iter().map(|(key, _)| key).collect::<Vec<_>>(),
            )
            .field("workdir", &self.workdir)
            .field("pids", &self.pids)
            .field("volumes", &self.volumes)
            .field("config", &self.config.as_ref().map(|_| "<config>"))
            .field("enroll", &self.enroll)
            .finish()
    }
}

/// The seed disk's size: room for the seed and a filesystem's own.
const SIZE: u64 = 8 << 20;

/// Writes `seed` as the disk at `path`, 0600, replacing one there. Its one
/// file is root's, 0600, as the guest reads it.
pub fn write(path: &Path, seed: &Seed) -> Result<()> {
    let json = serde_json::to_vec_pretty(seed)?;
    let mut archive = Vec::new();
    crate::tar::write(
        &mut archive,
        &[crate::tar::Entry {
            path: FILE,
            mode: 0o600,
            uid: 0,
            gid: 0,
            contents: Some(&json),
        }],
    )?;
    let partial = path.with_extension("partial");
    let tar = path.with_extension("tar");
    let _ = std::fs::remove_file(&partial);
    let made = (|| -> Result<()> {
        crate::util::write_file(&tar, &archive, 0o600)?;
        crate::image::make_ext4(&partial, SIZE, (0, 0), Some(&tar), SERIAL)?;
        std::fs::rename(&partial, path)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&tar);
    if made.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    made.with_context(|| format!("Writing the seed {}", path.display()))
}

/// Reads a seed back from its disk, with `debugfs` (no mount): for tests and checks.
pub fn read(path: &Path) -> Result<Seed> {
    let dumped = crate::util::run(
        "debugfs",
        [
            "-R".as_ref(),
            format!("cat /{FILE}").as_ref(),
            path.as_os_str(),
        ],
    )?;
    serde_json::from_str(&dumped).context("A malformed seed")
}

/// A fresh token for the guest agent.
pub fn token() -> Result<String> {
    let mut bytes = [0u8; 32];
    let mut filled = 0;
    while filled < bytes.len() {
        let read = unsafe {
            libc::getrandom(bytes[filled..].as_mut_ptr().cast(), bytes.len() - filled, 0)
        };
        if read < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error).context("getrandom");
        }
        filled += read as usize;
    }
    Ok(crate::util::hex(&bytes))
}
