use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::{self, File, OpenOptions, TryLockError},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

// State files must never follow a symlink supplied by another process.
const NOFOLLOW: i32 = libc::O_NOFOLLOW;

/// The user's private directory for sockets and other files of the session:
/// `$XDG_RUNTIME_DIR`. macOS has none, and its temporary directory is long
/// for a socket's path and cleaned; there it is the state root,
/// `$XDG_STATE_HOME` or `~/.local/state`.
pub fn runtime_directory() -> Option<PathBuf> {
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            cfg!(target_os = "macos")
                .then(|| state_directory().parent().map(PathBuf::from))
                .flatten()
        })
}

/// Muxscope's per-user state root: `$XDG_STATE_HOME/muxscope`, else
/// `$HOME/.local/state/muxscope`.
pub fn state_directory() -> PathBuf {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".local/state")
        })
        .join("muxscope")
}

/// Where the notification worker, messaging checkpoints, and deletion
/// requests live.
pub fn notifications_directory() -> PathBuf {
    state_directory().join("notifications")
}

/// Create a state directory if needed and require that it is private, owned by
/// the caller, and not a symlink.
pub fn private_state_directory(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .context("Create notification state directory")?;
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir() && meta.uid() == crate::process::uid() && meta.mode() & 0o077 == 0,
        "Notification state directory must be owned by you, not a symlink, and private (mode 0700)"
    );
    Ok(())
}

/// Open a private regular file in a state directory without following links.
pub fn open_state_file(dir: &Path, name: &str, create: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(NOFOLLOW)
        .open(dir.join(name))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == fs::metadata(dir)?.uid() && meta.mode() & 0o077 == 0,
        "Notification state files must be private regular files owned by you"
    );
    Ok(file)
}

/// Try to take an exclusive lock on a state file. `None` means it is held.
pub fn lock_state_file(dir: &Path, name: &str) -> Result<Option<File>> {
    let file = open_state_file(dir, name, true)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Serializes worker start, stop, and offline recovery commands.
pub fn launch_lock(dir: &Path) -> Result<File> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Some(lock) = lock_state_file(dir, "launch.lock")? {
            return Ok(lock);
        }
        ensure!(
            Instant::now() < deadline,
            "Another notification start/stop command is still in progress"
        );
        thread::sleep(Duration::from_millis(50));
    }
}
