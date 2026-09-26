//! Private, at-most-once Master startup. This journal never contains user prompts.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub(crate) cwd: PathBuf,
    pub(crate) command: Vec<String>,
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        let cwd = self.cwd.to_str().context("Master cwd must be UTF-8")?;
        ensure!(
            self.cwd.is_absolute() && self.cwd.is_dir() && !cwd.chars().any(char::is_control),
            "Master cwd must be an existing absolute directory"
        );
        ensure!(
            !self.command.is_empty()
                && !self.command[0].is_empty()
                && !self.command[0].starts_with('-')
                && !self.command[0].contains('=')
                && self.command.iter().all(|arg| !arg.contains('\0')),
            "Master command must be nonempty argv with a valid executable and no NUL bytes"
        );
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    pub(crate) project: String,
    pub(crate) cwd: PathBuf,
    pub(crate) command: Vec<String>,
}

impl Request {
    pub(crate) fn settings(self) -> Result<(String, Settings)> {
        ensure!(
            !self.project.is_empty()
                && !self.project.starts_with('-')
                && !self.project.contains([':', '.'])
                && !self.project.chars().any(char::is_control),
            "Invalid Master project name"
        );
        let settings = Settings {
            cwd: self.cwd,
            command: self.command,
        };
        settings.validate()?;
        Ok((self.project, settings))
    }
}

/// The lock file is permanent: unlinking it would split concurrent lock owners.
/// Unconfirmed intent survives errors and restarts. Only an exact live, ready
/// launch receipt can settle it; unknown outcomes require manual recovery.
pub(crate) struct Guard {
    dir: PathBuf,
    _lock: File,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Confirmation {
    pub(crate) project: String,
    pub(crate) target: String,
    pub(crate) id: String,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    pub(crate) target: String,
    pub(crate) server: String,
    pub(crate) pane_pid: u32,
    pub(crate) pane_start: String,
}

impl Guard {
    pub(crate) fn acquire(socket: &Path, project: &str) -> Result<Self> {
        let socket = absolute(socket)?;
        let root = crate::hooks::directory().join("master-start");
        private_directory(&root)?;
        let mut digest = Sha256::new();
        digest.update(socket.as_os_str().as_bytes());
        digest.update([0]);
        digest.update(project.as_bytes());
        Self::at(root.join(format!("{:x}", digest.finalize())))
    }

    fn at(dir: PathBuf) -> Result<Self> {
        private_directory(&dir)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(0x20000 | 0x800)
            .open(dir.join("launch.lock"))?;
        let meta = lock.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == fs::metadata("/proc/self")?.uid()
                && meta.mode() & 0o077 == 0,
            "Master lock must be a private owned regular file"
        );
        lock.try_lock()
            .context("Master startup is already in progress; do not replay")?;
        Ok(Self { dir, _lock: lock })
    }

    /// Must run under the lock, after final live-agent/session discovery and
    /// immediately before invoking tmux. Even a partial write consumes intent.
    pub(crate) fn claim(&self, project: &str) -> Result<()> {
        ensure!(
            !self.dir.join("receipt.json").try_exists()?,
            "Unsettled Master launch receipt; manual recovery required"
        );
        let mut file = OpenOptions::new().write(true).create_new(true)
            .mode(0o600).custom_flags(0x20000 | 0x800)
            .open(self.dir.join("intent.json"))
            .context("Master startup was already attempted; inspect the Master and recover its launch intent manually")?;
        let result = (|| -> Result<()> {
            serde_json::to_writer(
                &mut file,
                &serde_json::json!({
                    "version": 1, "project": project, "status": "creation_uncertain"
                }),
            )?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            File::open(&self.dir)?.sync_all()?;
            Ok(())
        })();
        result.context("Cannot durably record Master intent; startup was not invoked")
    }

    pub(crate) fn record(&self, receipt: &Receipt) -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(0x20000 | 0x800)
            .open(self.dir.join("receipt.json"))?;
        serde_json::to_writer(&mut file, receipt)?;
        file.sync_all()?;
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }

    pub(crate) fn confirm(&self, live: &Receipt) -> Result<()> {
        if !self.dir.join("intent.json").try_exists()? {
            return Ok(());
        }
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(0x20000 | 0x800)
            .open(self.dir.join("receipt.json"))
        {
            Ok(file) => file,
            // A live Master remains usable, but cannot clear a no-target intent.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == fs::metadata("/proc/self")?.uid()
                && meta.mode() & 0o077 == 0
                && meta.len() <= 64 * 1024,
            "Invalid Master launch receipt"
        );
        let mut raw = Vec::new();
        file.take(64 * 1024 + 1).read_to_end(&mut raw)?;
        let receipt: Receipt = serde_json::from_slice(&raw)?;
        if receipt != *live {
            // An independently started/replaced live Master can accept new
            // owner input, but must never settle another startup's intent.
            return Ok(());
        }
        // Removing receipt first fails closed if interrupted during settlement.
        fs::remove_file(self.dir.join("receipt.json"))?;
        File::open(&self.dir)?.sync_all()?;
        fs::remove_file(self.dir.join("intent.json"))?;
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

fn private_directory(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir()
            && meta.uid() == fs::metadata("/proc/self")?.uid()
            && meta.mode() & 0o077 == 0,
        "Master journal directory must be private, owned, and not a symlink"
    );
    Ok(())
}

// Normalize existing ancestors too, so a missing socket has the same journal
// key after tmux starts, and equivalent paths share the cross-process guard.
fn absolute(path: &Path) -> Result<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => {
                normalized.push(other.as_os_str());
                match fs::canonicalize(&normalized) {
                    Ok(path) => normalized = path,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory() -> PathBuf {
        let nonce = fs::read_to_string("/proc/sys/kernel/random/uuid").unwrap();
        let path = std::env::temp_dir().join(format!("muxscope-master-start-{}", nonce.trim()));
        private_directory(&path).unwrap();
        path
    }

    #[test]
    fn concurrent_owner_and_uncertain_restart_cannot_claim_again() {
        let dir = directory();
        let first = Guard::at(dir.clone()).unwrap();
        assert!(Guard::at(dir.clone()).is_err());
        first.claim("Master").unwrap();
        drop(first);
        let restarted = Guard::at(dir.clone()).unwrap();
        assert!(restarted.claim("Master").is_err());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(
                &fs::read(dir.join("intent.json")).unwrap()
            )
            .unwrap(),
            serde_json::json!({"version":1,"project":"Master","status":"creation_uncertain"})
        );
        drop(restarted);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn malformed_or_partial_intent_still_blocks_creation() {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        fs::write(dir.join("intent.json"), b"{").unwrap();
        assert!(guard.claim("Master").is_err());
        assert_eq!(fs::read(dir.join("intent.json")).unwrap(), b"{");
        drop(guard);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_exact_receipt_settles_intent_and_allows_later_start() {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        let mut receipt = Receipt {
            target: "$1:@2.%3".into(),
            server: "server-one".into(),
            pane_pid: 42,
            pane_start: "1234".into(),
        };
        guard.claim("Master").unwrap();
        // Observing a live Master is not enough when creation's target is unknown.
        guard.confirm(&receipt).unwrap();
        assert!(guard.claim("Master").is_err());
        guard.record(&receipt).unwrap();
        receipt.server = "replacement-server".into();
        guard.confirm(&receipt).unwrap();
        assert!(guard.claim("Master").is_err());
        receipt.server = "server-one".into();
        receipt.pane_start = "recycled-pid".into();
        guard.confirm(&receipt).unwrap();
        assert!(guard.claim("Master").is_err());
        receipt.pane_start = "1234".into();
        guard.confirm(&receipt).unwrap();
        // Simulates a later prompt after the confirmed Master exits.
        guard.claim("Master").unwrap();
        drop(guard);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn receipt_write_failure_preserves_launch_intent() {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        guard.claim("Master").unwrap();
        fs::create_dir(dir.join("receipt.json")).unwrap();
        assert!(
            guard
                .record(&Receipt {
                    target: "$1:@2.%3".into(),
                    server: "server".into(),
                    pane_pid: 42,
                    pane_start: "1234".into(),
                })
                .is_err()
        );
        drop(guard);
        let restarted = Guard::at(dir.clone()).unwrap();
        assert!(restarted.claim("Master").is_err());
        drop(restarted);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn settings_reject_invalid_argv_and_cwd() {
        let dir = directory();
        for command in [
            vec![],
            vec!["".into()],
            vec!["--help".into()],
            vec!["KEY=value".into()],
            vec!["omp".into(), "bad\0arg".into()],
        ] {
            assert!(
                Settings {
                    cwd: dir.clone(),
                    command
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            Settings {
                cwd: "relative".into(),
                command: vec!["omp".into()]
            }
            .validate()
            .is_err()
        );
        assert!(
            Settings {
                cwd: dir.join("missing"),
                command: vec!["omp".into()]
            }
            .validate()
            .is_err()
        );
        assert!(
            Settings {
                cwd: dir.clone(),
                command: vec!["omp".into(), "space ; literal".into()]
            }
            .validate()
            .is_ok()
        );
        assert!(
            serde_json::from_value::<Settings>(serde_json::json!({"command":["omp"]})).is_err()
        );
        assert!(
            serde_json::from_value::<Settings>(
                serde_json::json!({"cwd":dir,"command":["omp"],"prompt":"never"})
            )
            .is_err()
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
