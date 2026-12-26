//! A service's own log where its supervisor keeps none, as under launchd: private to the
//! user and held to a size.

use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};

/// What the log holds before it is moved to its `.old`.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// How often its size is looked at.
const EVERY: Duration = Duration::from_secs(30);

/// Sends whichever of this process's stdout and stderr nobody reads (`/dev/null`) to the
/// log at `path`, and holds that log to its size, whether it was opened here or whoever
/// started the process handed it over. Children inherit it. A log that can't be kept
/// leaves the process as it was.
pub fn keep_log(path: &Path) {
    if let Err(error) = keep(path) {
        say(format_args!(
            "Could not keep the log {}: {error:#}",
            path.display()
        ));
    }
}

/// `eprintln!` panics when the write fails, as on a full disk, and a panic ends a service.
fn say(line: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

fn keep(path: &Path) -> Result<()> {
    let (stdout, stderr) = (std::io::stdout(), std::io::stderr());
    let dir = path.parent().context("A log needs a folder")?;
    crate::private_state_directory(dir)?;
    let log = open(path)?;
    let null = std::fs::metadata("/dev/null")?;
    let kept = log.metadata()?;
    let mut ours = false;
    for stream in [stdout.as_fd(), stderr.as_fd()] {
        let meta = File::from(stream.try_clone_to_owned()?).metadata()?;
        if meta.rdev() == null.rdev() && meta.mode() == null.mode() {
            redirect(&log, stream)?;
            ours = true;
        } else if (meta.dev(), meta.ino()) == (kept.dev(), kept.ino()) {
            ours = true;
        }
    }
    if ours {
        let path = path.to_owned();
        let look = move || {
            if let Err(error) = trim(&path, MAX_BYTES) {
                say(format_args!("Could not trim the log: {error:#}"));
            }
        };
        look();
        std::thread::Builder::new()
            .name("log-trim".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(EVERY);
                    look();
                }
            })?;
    }
    Ok(())
}

/// The log opened to append, so that every holder of it writes at its end after a trim.
fn open(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == crate::process::uid(),
        "It is not a file of yours"
    );
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

fn redirect(log: &File, stream: BorrowedFd<'_>) -> Result<()> {
    use std::os::fd::AsRawFd;
    // SAFETY: both descriptors are open for the whole call.
    let done = unsafe { libc::dup2(log.as_raw_fd(), stream.as_raw_fd()) };
    ensure!(done >= 0, std::io::Error::last_os_error());
    Ok(())
}

/// Moves a log over `max` bytes to its `.old`, keeping its last `max`, and empties it.
/// Lines written between the two are lost.
fn trim(path: &Path, max: u64) -> Result<()> {
    let mut log = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let length = log.metadata()?.len();
    if length <= max {
        return Ok(());
    }
    log.seek(SeekFrom::Start(length - max))?;
    let mut tail = Vec::new();
    Read::by_ref(&mut log).take(max).read_to_end(&mut tail)?;
    // Empty when another process has just trimmed it: its `.old` stays.
    if !tail.is_empty() {
        open_old(path)?.write_all(&tail)?;
        log.set_len(0)?;
    }
    Ok(())
}

fn open_old(path: &Path) -> Result<File> {
    let mut old = PathBuf::from(path).into_os_string();
    old.push(".old");
    let file = open(Path::new(&old))?;
    file.set_len(0)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_over_its_size_moves_its_end_aside_and_writers_go_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("worker.log");
        let mut writer = open(&path).unwrap();
        writer.write_all(b"first\nsecond\n").unwrap();
        trim(&path, 100).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first\nsecond\n");
        trim(&path, 7).unwrap();
        writer.write_all(b"third\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"third\n");
        let old = dir.path().join("worker.log.old");
        assert_eq!(std::fs::read(&old).unwrap(), b"second\n");
        for file in [&path, &old] {
            let mode = std::fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_link_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("worker.log");
        std::os::unix::fs::symlink(dir.path().join("elsewhere"), &path).unwrap();
        assert!(open(&path).is_err());
        assert!(!dir.path().join("elsewhere").exists());
    }
}
