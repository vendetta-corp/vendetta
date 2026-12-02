//! Releases and updates (docs/dev/coordinator-updates.md): `vendetta release
//! publish` packs this install as a release its identity key signs; `vendetta
//! update apply` installs one, restarts the scheduler and the worker on it, and
//! returns to the previous install when they are not healthy.

mod apply;

pub(crate) mod layout;
mod publish;
mod restart;
mod sandboxes;

pub(crate) use apply::{coordinator_place, coordinator_restore};
pub(crate) use publish::valid_revision;

use anyhow::Result;
use clap::Subcommand;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub(crate) enum Release {
    /// Pack this install (`VENDETTA_INSTALL_PREFIX`, else ~/.local) as a
    /// release signed with this worker's identity key: into TO/REVISION-PLATFORM,
    /// or, without --to, up to this worker's coordinator.
    Publish {
        /// The folder the release is written into.
        #[arg(long)]
        to: Option<PathBuf>,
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
    #[command(group(clap::ArgGroup::new("from").required(true).args(["release", "revision"])))]
    Apply {
        /// The release's folder, as `vendetta release publish` wrote it.
        release: Option<PathBuf>,
        /// A release of this worker's coordinator, fetched for this platform.
        #[arg(long)]
        revision: Option<String>,
        /// Tell the coordinator what it did: a rollout's worker does.
        #[arg(long, hide = true, requires = "revision")]
        report: bool,
    },
    /// Return to what the last apply replaced.
    Rollback {
        /// Tell the coordinator, for this rollout's revision.
        #[arg(long, hide = true)]
        report: Option<String>,
    },
}

pub(crate) fn release(config: Option<PathBuf>, command: Release) -> Result<()> {
    match command {
        Release::Publish {
            to: Some(to),
            revision,
        } => {
            let folder = publish::publish(&to, revision)?;
            println!("{}", folder.display());
            Ok(())
        }
        Release::Publish { to: None, revision } => {
            let staging = vendetta_protocol::state_directory()
                .join("coordinator")
                .join(format!(".publish.{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&staging);
            let uploaded = publish::publish(&staging, revision)
                .and_then(|folder| crate::worker::coordinator::upload(config, &folder));
            let _ = std::fs::remove_dir_all(&staging);
            println!("Uploaded {} to the coordinator", uploaded?);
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
        Update::Apply {
            release: Some(release),
            ..
        } => {
            apply::apply(config, &release)?;
            // The sandboxes follow in the worker's job, which goes on alone.
            let sandboxes = apply::sandboxes_after(false)?;
            match (sandboxes.job, sandboxes.error) {
                (Some(job), _) => println!(
                    "The sandboxes follow in the worker's job {job}: `vendetta sandbox update-all --wait` waits for it"
                ),
                (None, Some(error)) => {
                    println!("The sandboxes follow once the worker runs: {error}")
                }
                (None, None) => {}
            }
            Ok(())
        }
        Update::Apply {
            revision: Some(revision),
            report,
            ..
        } => {
            let layout = layout::Layout::new()?;
            std::fs::create_dir_all(&layout.releases)?;
            let fetched = layout
                .releases
                .join(format!(".fetched.{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&fetched);
            let applied = crate::worker::coordinator::fetch(config.clone(), &revision, &fetched)
                .and_then(|()| apply::apply(config.clone(), &fetched));
            let _ = std::fs::remove_dir_all(&fetched);
            if report {
                let (state, error) = match &applied {
                    Ok(()) => ("applied".to_owned(), None),
                    Err(error) => (
                        apply::last(&layout)
                            .filter(|last| last.revision == revision)
                            .map_or_else(|| "refused".to_owned(), |last| last.state),
                        Some(format!("{error:#}")),
                    ),
                };
                if let Err(error) =
                    crate::worker::coordinator::report(config.clone(), &revision, &state, error)
                {
                    eprintln!("Could not tell the coordinator: {error:#}");
                }
                // Healthy: the sandboxes follow, and the rollout hears how,
                // apart from the worker's own outcome.
                if applied.is_ok() {
                    let sandboxes = apply::sandboxes_after(true)?;
                    if let Err(error) = crate::worker::coordinator::report(
                        config,
                        &revision,
                        &format!("sandboxes_{}", sandboxes.state),
                        sandboxes.error,
                    ) {
                        eprintln!("Could not tell the coordinator: {error:#}");
                    }
                }
            }
            applied
        }
        Update::Apply { .. } => unreachable!("clap requires a release or a revision"),
        Update::Rollback { report } => {
            let rolled = apply::rollback(config.clone());
            if let Some(revision) = report {
                let (state, error) = match &rolled {
                    Ok(()) => ("rolled_back", None),
                    Err(error) => ("rollback_failed", Some(format!("{error:#}"))),
                };
                if let Err(error) =
                    crate::worker::coordinator::report(config, &revision, state, error)
                {
                    eprintln!("Could not tell the coordinator: {error:#}");
                }
            }
            rolled
        }
    }
}

/// A file's SHA-256, lowercase hex, and its size.
pub(crate) fn sha256_file(path: &Path) -> Result<(String, u64)> {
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
