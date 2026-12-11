//! Files written whole: readers see the old or the new, never part.

use anyhow::{Context, Result};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// Write a file through a temporary beside it, so readers see old or new.
/// Each write has a temporary of its own, so concurrent writers of one file
/// never rename each other's away: the last one's stays.
pub fn write_replacing(path: &Path, text: &str, mode: u32) -> Result<()> {
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let directory = path.parent().context("No parent")?;
    fs::create_dir_all(directory)?;
    let temporary: PathBuf = directory.join(format!(
        ".{}.{}.{}.tmp",
        path.file_name().context("No file name")?.to_string_lossy(),
        std::process::id(),
        WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let written = fs::write(&temporary, text)
        .and_then(|()| fs::set_permissions(&temporary, fs::Permissions::from_mode(mode)))
        .and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    Ok(written?)
}

/// The path of the binary process `pid` runs when an install has since put
/// another file there (or removed it): the process still runs the old one.
pub fn replaced_binary(pid: u32) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let exe = PathBuf::from(format!("/proc/{pid}/exe"));
    let link = std::fs::read_link(&exe).ok()?;
    let path = link
        .to_str()
        .and_then(|text| text.strip_suffix(" (deleted)"))
        .map_or_else(|| link.clone(), PathBuf::from);
    let running = std::fs::metadata(&exe).ok()?;
    let same = std::fs::metadata(&path).is_ok_and(|installed| {
        (installed.dev(), installed.ino()) == (running.dev(), running.ino())
    });
    (!same).then_some(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn concurrent_writers_of_one_file_each_finish() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.json");
        std::thread::scope(|scope| {
            for writer in 0..8 {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..50 {
                        super::write_replacing(path, &writer.to_string(), 0o600).unwrap();
                    }
                });
            }
        });
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .parse::<u32>()
                .unwrap()
                < 8
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
