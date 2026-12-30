//! Private atomic file writes and bounded non-following file reads.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, fchown},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const NOFOLLOW: i32 = libc::O_NOFOLLOW;

/// How [`write_atomic`] writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Atomic {
    /// The new file's mode.
    pub mode: u32,
    /// Sync the file before it replaces the old one.
    pub sync: bool,
    /// Sync its folder after.
    pub sync_folder: bool,
}

impl Atomic {
    /// Mode 0600, synced: for state files.
    pub const PRIVATE: Self = Self {
        mode: 0o600,
        sync: true,
        sync_folder: true,
    };
    /// Mode 0600, not synced: for files whose loss on a crash is harmless.
    pub const UNSYNCED: Self = Self {
        mode: 0o600,
        sync: false,
        sync_folder: false,
    };
}

fn temp_prefix(path: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_else(|| OsStr::new("file")));
    name.push(".tmp");
    match path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}

/// Writes `raw` to a new file named for `temporary`, and renames it over
/// `destination`, in the same folder; removes it when any step fails. Its
/// name is this process's and this write's alone (`temporary`, then the pid
/// and a count), so a temporary a crash left, or another writer's, never
/// blocks a write. It is created new, so never through a link.
pub fn write_atomic(
    temporary: &Path,
    destination: &Path,
    raw: &[u8],
    how: Atomic,
) -> io::Result<()> {
    write_atomic_owned(temporary, destination, raw, how, None)
}

/// Like [`write_atomic`], optionally changing the temporary file's ownership
/// before renaming it over `destination`.
pub fn write_atomic_owned(
    temporary: &Path,
    destination: &Path,
    raw: &[u8],
    how: Atomic,
    owner: Option<(u32, u32)>,
) -> io::Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let mut name = temporary.as_os_str().to_owned();
    name.push(format!(
        ".{}.{}",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = Path::new(&name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(how.mode)
        .custom_flags(NOFOLLOW)
        .open(temporary)?;
    let result = (|| -> io::Result<()> {
        if let Some((uid, gid)) = owner {
            fchown(&file, Some(uid), Some(gid))?;
        }
        file.write_all(raw)?;
        if how.sync {
            file.sync_all()?;
        }
        fs::rename(temporary, destination)?;
        if how.sync_folder {
            let folder = destination
                .parent()
                .filter(|folder| !folder.as_os_str().is_empty());
            File::open(folder.unwrap_or(Path::new(".")))?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Writes `raw` to `path` whole, replacing it, private to this user (mode
/// 0600): its missing parent folders are made 0700, through a temporary beside
/// it ([`write_atomic`] with [`Atomic::PRIVATE`]).
pub fn write_private(path: &Path, raw: &[u8]) -> io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    write_atomic(&temp_prefix(path), path, raw, Atomic::PRIVATE)
}

/// Writes `raw` atomically to `path` with mode 0600 and optional `(uid, gid)`
/// ownership, without creating parent directories.
pub fn write_private_owned(path: &Path, raw: &[u8], owner: Option<(u32, u32)>) -> io::Result<()> {
    write_atomic_owned(&temp_prefix(path), path, raw, Atomic::PRIVATE, owner)
}

/// Writes `raw` to a new 0600 regular file at `path`, failing if `path`
/// already exists or is a symlink.
pub fn write_private_new(path: &Path, raw: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(NOFOLLOW)
        .open(path)?;
    file.write_all(raw)
}

/// Opens the regular file at `path` to read, without following symlinks or
/// blocking on FIFOs and devices.
pub fn open_regular(path: &Path) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        ));
    }
    Ok(file)
}

/// Reads at most `max_bytes` from a regular file at `path` without following
/// symlinks or blocking on FIFOs and devices.
pub fn read_regular_bytes(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let file = open_regular(path)?;
    if file.metadata()?.len() > max_bytes {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("{} exceeds the {max_bytes} byte size limit", path.display()),
        ));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("{} exceeds the {max_bytes} byte size limit", path.display()),
        ));
    }
    Ok(bytes)
}

/// Reads at most `max_bytes` of valid UTF-8 text from a regular file at `path`
/// without following symlinks or blocking on FIFOs and devices.
pub fn read_regular_text(path: &Path, max_bytes: u64) -> io::Result<String> {
    let bytes = read_regular_bytes(path, max_bytes)?;
    String::from_utf8(bytes).map_err(|error| {
        io::Error::new(
            ErrorKind::InvalidData,
            format!("{} is not valid UTF-8: {error}", path.display()),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::{
        ffi::OsStrExt,
        fs::{PermissionsExt, symlink},
    };

    #[test]
    fn reads_only_bounded_regular_files_without_following_symlinks() {
        let directory = tempfile::tempdir().unwrap();
        let regular = directory.path().join("regular");
        let link = directory.path().join("link");
        let fifo = directory.path().join("fifo");
        fs::write(&regular, "hello").unwrap();
        symlink(&regular, &link).unwrap();
        let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);

        assert_eq!(read_regular_text(&regular, 5).unwrap(), "hello");
        assert!(read_regular_text(&regular, 4).is_err());
        assert!(read_regular_text(&link, 64).is_err());
        assert!(read_regular_text(&fifo, 64).is_err());
        assert!(read_regular_text(Path::new("/dev/null"), 64).is_err());
        assert!(open_regular(&regular).is_ok());
        assert!(open_regular(&link).is_err() && open_regular(&fifo).is_err());
    }

    #[test]
    fn write_private_sets_0600_creates_0700_parents_and_replaces_atomically() {
        let directory = tempfile::tempdir().unwrap();
        let parent = directory.path().join("nested");
        let target = parent.join("secret.json");

        write_private(&target, b"first").unwrap();
        assert_eq!(
            fs::metadata(&parent).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(&target).unwrap(), b"first");

        write_private(&target, b"second").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");
    }

    #[test]
    fn write_private_new_refuses_existing_and_symlinks() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("new.txt");
        let link = directory.path().join("link.txt");
        let other = directory.path().join("other.txt");
        fs::write(&other, b"keep").unwrap();
        symlink(&other, &link).unwrap();

        write_private_new(&target, b"secret").unwrap();
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read(&target).unwrap(), b"secret");
        assert_eq!(
            write_private_new(&target, b"overwrite").unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        assert!(write_private_new(&link, b"bad").is_err());
        assert_eq!(fs::read(&other).unwrap(), b"keep");
    }
}
