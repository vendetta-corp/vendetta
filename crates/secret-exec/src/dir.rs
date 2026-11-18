//! The private directory `--file` values are written to, and the sweep that removes those
//! a killed CLI left behind.

use crate::{Error, Secret};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use vendetta_protocol::process::{process_start, uid};

const PREFIX: &str = "exec-";

/// Where the private directories live: `$XDG_RUNTIME_DIR/vendetta/secrets` (on macOS, the
/// runtime directory `vendetta_protocol` names). `None` without one.
pub fn secrets_root() -> Option<PathBuf> {
    vendetta_protocol::runtime_directory().map(|runtime| runtime.join("vendetta/secrets"))
}

/// This process's directory, `ROOT/exec-PID-START`, mode 0700, with 0600 files. Removed
/// with everything in it when dropped; [`sweep_stale`] removes it once this process is gone
/// if it never was.
#[derive(Debug)]
pub struct PrivateDir {
    path: PathBuf,
}

impl PrivateDir {
    /// Creates this process's directory under [`secrets_root`].
    pub fn create() -> Result<Self, Error> {
        Self::create_in(&secrets_root().ok_or(Error::NoRuntimeDirectory)?)
    }

    /// Creates this process's directory under `root`, creating `root` (0700) if needed.
    /// `root` must be a directory of this user's, not a symlink, closed to others. One per
    /// process and root: a second is `AlreadyExists`.
    pub fn create_in(root: &Path) -> Result<Self, Error> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)
            .map_err(Error::Io)?;
        let meta = fs::symlink_metadata(root).map_err(Error::Io)?;
        if !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o077 != 0 {
            return Err(Error::Unsafe(root.to_path_buf()));
        }
        let pid = std::process::id();
        let start = process_start(pid);
        if start.is_empty() {
            return Err(Error::Io(io::Error::other(
                "this process's start time is unknown",
            )));
        }
        let path = root.join(format!("{PREFIX}{pid}-{start}"));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(Error::Io)?;
        let dir = Self { path };
        fs::set_permissions(&dir.path, fs::Permissions::from_mode(0o700)).map_err(Error::Io)?;
        Ok(dir)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes `value` to a new 0600 file `name` (a variable name: letters, digits, and
    /// underscores) and returns its path.
    pub fn write(&self, name: &str, value: &Secret) -> Result<PathBuf, Error> {
        if !crate::valid_name(name) {
            return Err(Error::Name(name.to_owned()));
        }
        let path = self.path.join(name);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)
            .map_err(Error::Io)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(Error::Io)?;
        io::Write::write_all(&mut file, value.expose()).map_err(Error::Io)?;
        Ok(path)
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Removes the private directories under [`secrets_root`] whose process (pid and start
/// time) is gone, as `vendetta secret exec` leaves them when it is killed. The worker runs
/// it at start and every minute. Returns how many it removed; no root is none.
pub fn sweep_stale() -> io::Result<usize> {
    match secrets_root() {
        Some(root) => sweep_stale_in(&root),
        None => Ok(0),
    }
}

/// [`sweep_stale`] under `root`. Only this user's directories named `exec-PID-START` are
/// touched; symlinks and anything else are left alone, and a removal that fails is skipped.
pub fn sweep_stale_in(root: &Path) -> io::Result<usize> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let me = uid();
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some((pid, start)) = name.to_str().and_then(owner) else {
            continue;
        };
        if process_start(pid) == start {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if meta.is_dir() && meta.uid() == me && fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// The pid and start time a directory's name gives.
fn owner(name: &str) -> Option<(u32, &str)> {
    let (pid, start) = name.strip_prefix(PREFIX)?.split_once('-')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (digits(pid) && digits(start)).then_some(())?;
    Some((pid.parse().ok()?, start))
}
