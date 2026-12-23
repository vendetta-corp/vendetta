//! A socket's file as its process bound it, told from one another process
//! bound at the same path since.

use crate::bounded::try_connect;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::UnixListener,
    },
    path::{Path, PathBuf},
};

/// The file a listener is bound to: its path, device and inode. Whoever stops
/// the listener removes this file alone, never the path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocketFile {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl SocketFile {
    /// Listens on `path`, mode 0600, in place of any socket there; a file
    /// that is no socket stays, and refuses it.
    pub fn bind(path: &Path) -> Result<(UnixListener, Self)> {
        if let Ok(meta) = fs::symlink_metadata(path) {
            ensure!(
                meta.file_type().is_socket(),
                "{} is not a socket",
                path.display()
            );
            match fs::remove_file(path) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    return Err(error).with_context(|| format!("Remove {}", path.display()));
                }
                _ => {}
            }
        }
        let listener =
            UnixListener::bind(path).with_context(|| format!("Bind {}", path.display()))?;
        let file =
            Self::at(path).with_context(|| format!("{} went as it was bound", path.display()))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok((listener, file))
    }

    /// The socket at `path` now, whoever bound it.
    pub fn at(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        meta.file_type().is_socket().then(|| Self {
            path: path.to_path_buf(),
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether it is still what its path names.
    pub fn present(&self) -> bool {
        Self::at(&self.path).as_ref() == Some(self)
    }

    /// Removes it while it is still what its path names. Call it with the
    /// listener open: once that is closed and the file replaced, a new file
    /// may take its inode's number.
    pub fn remove(&self) {
        if self.present() {
            let _ = fs::remove_file(&self.path);
        }
    }

    /// Removes the socket at `path` if nothing listens on it: one a process
    /// that ended left there. One in use is its listener's to remove.
    pub fn remove_dead(path: &Path) {
        if let Some(file) = Self::at(path)
            && try_connect(path).is_err_and(|error| error.kind() == ErrorKind::ConnectionRefused)
        {
            file.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn only_the_socket_bound_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sock");
        let (first, file) = SocketFile::bind(&path).unwrap();
        assert!(file.present());
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Another takes the path over: it is no more the first's.
        let (second, other) = SocketFile::bind(&path).unwrap();
        assert!(!file.present() && other.present());
        file.remove();
        drop(first);
        UnixStream::connect(&path).unwrap();
        second.accept().unwrap();
        other.remove();
        assert!(!path.exists() && !other.present());
        // Nor is a file that is no socket.
        fs::write(&path, "kept").unwrap();
        assert!(SocketFile::at(&path).is_none() && SocketFile::bind(&path).is_err());
        other.remove();
        assert_eq!(fs::read_to_string(&path).unwrap(), "kept");
    }

    #[test]
    fn a_leftover_goes_only_once_nothing_listens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sock");
        SocketFile::remove_dead(&path);
        let (listener, _) = SocketFile::bind(&path).unwrap();
        SocketFile::remove_dead(&path);
        assert!(path.exists(), "a socket in use went");
        drop(listener);
        assert!(path.exists());
        SocketFile::remove_dead(&path);
        assert!(!path.exists(), "a dead socket stayed");
        fs::write(&path, "kept").unwrap();
        SocketFile::remove_dead(&path);
        assert!(path.exists());
    }
}
