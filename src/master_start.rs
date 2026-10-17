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

/// Loaded once from the CLI-selected configuration before any managed workers
/// or controls are created. Socket scope is explicit; names on other servers
/// are ordinary projects.
struct Configuration {
    socket: Option<PathBuf>,
    project: String,
    path: Option<PathBuf>,
}

impl Configuration {
    fn project_for(&self, socket: &Path) -> Result<Option<&str>> {
        if self.project.is_empty()
            || (self.socket.as_deref() != Some(socket)
                && self.socket.as_deref() != Some(absolute(socket)?.as_path()))
        {
            return Ok(None);
        }
        Ok(Some(&self.project))
    }
}

static CONFIGURATION: std::sync::OnceLock<Configuration> = std::sync::OnceLock::new();

pub(crate) fn configure(
    settings: &crate::messaging::Settings,
    path: Option<PathBuf>,
) -> Result<()> {
    let socket = settings.socket.as_deref().map(absolute).transpose()?;
    let path = path.as_deref().map(absolute).transpose()?;
    CONFIGURATION
        .set(Configuration {
            socket,
            project: settings.master_project.clone(),
            path,
        })
        .map_err(|_| anyhow::anyhow!("Master configuration was already initialized"))
}

pub(crate) fn config_path() -> Option<&'static Path> {
    CONFIGURATION
        .get()
        .and_then(|config| config.path.as_deref())
}

pub(crate) fn project(socket: &Path) -> Result<Option<&'static str>> {
    let Some(config) = CONFIGURATION.get() else {
        return Ok(None);
    };
    config.project_for(socket)
}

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
/// Unconfirmed intent survives errors and restarts. An exact live, ready receipt
/// or proof of its process exit can settle it; unknown outcomes fail closed.
pub(crate) struct Guard {
    dir: PathBuf,
    _lock: File,
}

impl Drop for Guard {
    fn drop(&mut self) {
        // Forked children can briefly retain the descriptor before exec.
        let _ = self._lock.unlock();
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Confirmation {
    pub(crate) project: String,
    pub(crate) target: String,
    pub(crate) server_key: String,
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

impl Receipt {
    pub(crate) fn exited(&self) -> bool {
        let Some((_, _, _, Some(boot))) = crate::history::server_parts(&self.server) else {
            return false;
        };
        if boot.len() != 36
            || !boot.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
        {
            return false;
        }
        let Ok(current) = fs::read_to_string("/proc/sys/kernel/random/boot_id") else {
            return false;
        };
        boot != current.trim() || crate::history::process_exited(self.pane_pid, &self.pane_start)
    }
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
        let guard = Self { dir, _lock: lock };
        if let Some(receipt) = guard.receipt()?
            && receipt.exited()
        {
            guard.confirm(&receipt)?;
        }
        Ok(guard)
    }

    pub(crate) fn pending(&self) -> Result<bool> {
        Ok(self.dir.join("intent.json").try_exists()?)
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

    fn receipt(&self) -> Result<Option<Receipt>> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(0x20000 | 0x800)
            .open(self.dir.join("receipt.json"))
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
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
        Ok(Some(serde_json::from_slice(&raw)?))
    }

    pub(crate) fn confirm(&self, live: &Receipt) -> Result<()> {
        let Some(receipt) = self.receipt()? else {
            // A live Master remains usable, but cannot clear a no-target intent.
            return Ok(());
        };
        if receipt != *live {
            // An independently started/replaced live Master can accept new
            // owner input, but must never settle another startup's intent.
            return Ok(());
        }
        // Removing receipt first fails closed if interrupted during settlement.
        fs::remove_file(self.dir.join("receipt.json"))?;
        File::open(&self.dir)?.sync_all()?;
        match fs::remove_file(self.dir.join("intent.json")) {
            Ok(()) => {}
            // A recorded receipt without an intent must not strand startup.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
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

    fn live_receipt() -> Receipt {
        let pid = std::process::id();
        let start = crate::codex::process_start(pid);
        assert!(!start.is_empty());
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
        Receipt {
            target: "$1:@2.%3".into(),
            server: format!("/tmp/master-test.sock,{pid},{start},{}", boot.trim()),
            pane_pid: pid,
            pane_start: start,
        }
    }

    #[test]
    fn previous_boot_receipt_retries_even_with_reused_live_pid() {
        for has_intent in [true, false] {
            let dir = directory();
            let guard = Guard::at(dir.clone()).unwrap();
            if has_intent {
                guard.claim("Master").unwrap();
            }
            let mut receipt = live_receipt();
            let previous = fs::read_to_string("/proc/sys/kernel/random/uuid").unwrap();
            let (server, current) = receipt.server.rsplit_once(',').unwrap();
            assert_ne!(previous.trim(), current);
            receipt.server = format!("{server},{}", previous.trim());
            assert!(receipt.exited());
            guard.record(&receipt).unwrap();
            drop(guard);
            let restarted = Guard::at(dir.clone()).unwrap();
            assert!(!restarted.pending().unwrap());
            assert!(!dir.join("receipt.json").exists());
            restarted.claim("Master").unwrap();
            drop(restarted);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn current_boot_live_receipt_blocks_with_or_without_intent() {
        for has_intent in [true, false] {
            let dir = directory();
            let guard = Guard::at(dir.clone()).unwrap();
            if has_intent {
                guard.claim("Master").unwrap();
            }
            let receipt = live_receipt();
            assert!(!receipt.exited());
            guard.record(&receipt).unwrap();
            let recorded = fs::read(dir.join("receipt.json")).unwrap();
            drop(guard);
            let restarted = Guard::at(dir.clone()).unwrap();
            assert_eq!(restarted.pending().unwrap(), has_intent);
            assert!(restarted.claim("Master").is_err());
            assert_eq!(fs::read(dir.join("receipt.json")).unwrap(), recorded);
            drop(restarted);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn same_boot_exited_receipt_allows_retry() {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        guard.claim("Master").unwrap();
        let mut receipt = live_receipt();
        // A different start time proves that this exact process exited, even
        // if its PID has already been reused within the same boot.
        receipt.pane_start = if receipt.pane_start == "1" { "2" } else { "1" }.into();
        assert!(receipt.exited());
        guard.record(&receipt).unwrap();
        drop(guard);
        let restarted = Guard::at(dir.clone()).unwrap();
        assert!(!restarted.pending().unwrap());
        assert!(!dir.join("receipt.json").exists());
        restarted.claim("Master").unwrap();
        drop(restarted);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_boot_identity_does_not_retire_receipt() {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        guard.claim("Master").unwrap();
        let mut receipt = live_receipt();
        receipt.server = "/tmp/master-test.sock,1,1,not-a-boot".into();
        assert!(!receipt.exited());
        guard.record(&receipt).unwrap();
        let recorded = fs::read(dir.join("receipt.json")).unwrap();
        drop(guard);
        let restarted = Guard::at(dir.clone()).unwrap();
        assert!(restarted.pending().unwrap());
        assert!(restarted.claim("Master").is_err());
        assert_eq!(fs::read(dir.join("receipt.json")).unwrap(), recorded);
        drop(restarted);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn malformed_or_nonprivate_receipt_fails_closed() {
        use std::os::unix::fs::PermissionsExt;

        for malformed in [true, false] {
            let dir = directory();
            let guard = Guard::at(dir.clone()).unwrap();
            guard.claim("Master").unwrap();
            guard.record(&live_receipt()).unwrap();
            let path = dir.join("receipt.json");
            if malformed {
                fs::write(&path, b"{").unwrap();
            } else {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            }
            let recorded = fs::read(&path).unwrap();
            let intent = fs::read(dir.join("intent.json")).unwrap();
            drop(guard);
            assert!(Guard::at(dir.clone()).is_err());
            assert_eq!(fs::read(&path).unwrap(), recorded);
            assert_eq!(fs::read(dir.join("intent.json")).unwrap(), intent);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn configured_master_is_scoped_to_exact_socket_not_other_project_servers() {
        let dir = directory();
        let socket = dir.join("owned.sock");
        let config = Configuration {
            socket: Some(socket.clone()),
            project: "owner-selected-master".into(),
            path: None,
        };
        assert_eq!(
            config.project_for(&socket).unwrap(),
            Some("owner-selected-master")
        );
        assert_eq!(
            config.project_for(&dir.join("./owned.sock")).unwrap(),
            Some("owner-selected-master")
        );
        assert_eq!(config.project_for(&dir.join("other.sock")).unwrap(), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_startup_receipt_blocks_until_exact_ready_confirmation() {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        guard.claim("configured-master").unwrap();
        let receipt = Receipt {
            target: "$1:@1.%1".into(),
            server: "owned-server".into(),
            pane_pid: 100,
            pane_start: "start-100".into(),
        };
        guard.record(&receipt).unwrap();
        let other_dir = dir.clone();
        assert!(
            std::thread::spawn(move || Guard::at(other_dir).is_err())
                .join()
                .unwrap()
        );
        // A concurrent fork can retain this open file description until exec.
        let inherited_lock = guard._lock.try_clone().unwrap();
        drop(guard);
        let restarted = Guard::at(dir.clone()).unwrap();
        assert!(restarted.pending().unwrap());
        assert!(restarted.claim("configured-master").is_err());
        restarted.confirm(&receipt).unwrap();
        assert!(!restarted.pending().unwrap());
        restarted.claim("configured-master").unwrap();
        drop(restarted);
        drop(inherited_lock);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejected_master_launch_is_atomic_and_unknown_launch_never_replays() {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        let tmux = crate::tmux::Tmux {
            socket: dir.join("absent.sock"),
        };
        let cwd = dir.to_str().unwrap();
        for (cwd, command, name) in [
            ("relative", vec!["omp"], "configured-master"),
            (cwd, vec![], "configured-master"),
            (cwd, vec!["omp", "bad\0arg"], "configured-master"),
            (cwd, vec!["omp"], "bad:name"),
        ] {
            assert!(
                tmux.launch_master_command(
                    &guard,
                    "configured-master",
                    cwd,
                    crate::tmux::LaunchDestination::New { name },
                    &command,
                )
                .is_err()
            );
            assert!(!guard.pending().unwrap());
            assert!(!dir.join("receipt.json").exists());
        }
        guard.claim("configured-master").unwrap();
        let intent = fs::read(dir.join("intent.json")).unwrap();
        assert!(
            tmux.launch_master_command(
                &guard,
                "configured-master",
                cwd,
                crate::tmux::LaunchDestination::New {
                    name: "configured-master"
                },
                &["omp"],
            )
            .unwrap_err()
            .to_string()
            .contains("already attempted")
        );
        assert_eq!(fs::read(dir.join("intent.json")).unwrap(), intent);
        assert!(!tmux.socket.exists());
        assert!(!dir.join("receipt.json").exists());
        drop(guard);
        fs::remove_dir_all(dir).unwrap();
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
        assert!(Guard::at(dir.clone()).is_err());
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
