//! Files written whole: readers see the old or the new, never part.

use anyhow::{Context, Result};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

/// Write a file through a temporary beside it, so readers see old or new.
pub(crate) fn write_replacing(path: &Path, text: &str, mode: u32) -> Result<()> {
    let directory = path.parent().context("No parent")?;
    fs::create_dir_all(directory)?;
    let temporary: PathBuf = directory.join(format!(
        ".{}.tmp",
        path.file_name().unwrap().to_string_lossy()
    ));
    fs::write(&temporary, text)?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
    fs::rename(&temporary, path)?;
    Ok(())
}

/// The path of the binary process `pid` runs when an install has since put
/// another file there (or removed it): the process still runs the old one.
pub(crate) fn replaced_binary(pid: u32) -> Option<PathBuf> {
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
