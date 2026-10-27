//! Bounded reads of regular files, without following symlinks or blocking on
//! FIFOs and devices.
use anyhow::{Context, Result, bail};
use std::{fs::File, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

#[cfg(target_os = "macos")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(target_os = "macos")]
const O_NOFOLLOW: i32 = 0x0100;
#[cfg(not(target_os = "macos"))]
const O_NONBLOCK: i32 = 0o4000;
#[cfg(not(target_os = "macos"))]
const O_NOFOLLOW: i32 = 0o400000;

pub fn read_regular_text(path: &Path, max_bytes: u64) -> Result<String> {
    let mut file = File::options()
        .read(true)
        .custom_flags(O_NONBLOCK | O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("could not safely open {}", path.display()))?;
    let metadata = file
        .metadata()
        .with_context(|| format!("could not inspect {}", path.display()))?;
    if !metadata.file_type().is_file() {
        bail!("{} is not a regular file", path.display());
    }
    if metadata.len() > max_bytes {
        bail!("{} exceeds the {max_bytes} byte size limit", path.display());
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("could not read {}", path.display()))?;
    if bytes.len() as u64 > max_bytes {
        bail!("{} exceeds the {max_bytes} byte size limit", path.display());
    }
    String::from_utf8(bytes).with_context(|| format!("{} is not valid UTF-8", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, process::Command};

    #[test]
    fn reads_only_bounded_regular_files_without_following_symlinks() {
        let directory = tempfile::tempdir().unwrap();
        let regular = directory.path().join("regular");
        let link = directory.path().join("link");
        let fifo = directory.path().join("fifo");
        fs::write(&regular, "hello").unwrap();
        symlink(&regular, &link).unwrap();
        assert!(
            Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );

        assert_eq!(read_regular_text(&regular, 5).unwrap(), "hello");
        assert!(read_regular_text(&regular, 4).is_err());
        assert!(read_regular_text(&link, 64).is_err());
        assert!(read_regular_text(&fifo, 64).is_err());
        assert!(read_regular_text(Path::new("/dev/null"), 64).is_err());
    }
}
