//! Releases and updates (docs/coordinator.md, "Updates"): `vendetta release
//! publish` packs this install as a release its identity key signs; `vendetta
//! update apply` installs one, restarts the scheduler and the worker on it, and
//! returns to the previous install when they are not healthy.

mod apply;

pub(crate) mod layout;
mod machines;
mod publish;
mod restart;

use anyhow::Result;
use clap::Subcommand;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub(crate) enum Release {
    /// Pack this install (`VENDETTA_INSTALL_PREFIX`, else ~/.local) as a
    /// release signed with this worker's identity key, into TO/REVISION-PLATFORM.
    Publish {
        /// The folder the release is written into.
        #[arg(long)]
        to: PathBuf,
        /// The revision to publish it as, for a build install.sh did not stamp.
        #[arg(long)]
        revision: Option<String>,
    },
    /// This worker's release key, for another worker's `[updates] release_keys`.
    Key,
    /// What this executable is, as JSON.
    #[command(hide = true)]
    Describe,
}

#[derive(Subcommand)]
pub(crate) enum Update {
    /// Install a release from its folder: checked, placed, the scheduler and the
    /// worker restarted on it, and the previous install back if they are not healthy.
    Apply {
        /// The release's folder, as `vendetta release publish` wrote it.
        release: PathBuf,
    },
    /// Return to what the last apply replaced.
    Rollback,
}

pub(crate) fn release(command: Release) -> Result<()> {
    match command {
        Release::Publish { to, revision } => {
            let folder = publish::publish(&to, revision)?;
            println!("{}", folder.display());
            Ok(())
        }
        Release::Key => {
            println!(
                "{}",
                crate::worker::identity::public(&crate::worker::identity::key()?)
            );
            Ok(())
        }
        Release::Describe => {
            println!(
                "{}",
                serde_json::to_string(&crate::people::sharing::build_info())?
            );
            Ok(())
        }
    }
}

pub(crate) fn update(config: Option<PathBuf>, command: Update) -> Result<()> {
    match command {
        Update::Apply { release } => apply::apply(config, &release),
        Update::Rollback => apply::rollback(config),
    }
}

/// A file's SHA-256, lowercase hex, and its size.
pub(super) fn sha256_file(path: &Path) -> Result<(String, u64)> {
    use anyhow::Context;
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path).with_context(|| format!("Open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    Ok((
        digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        size,
    ))
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}
