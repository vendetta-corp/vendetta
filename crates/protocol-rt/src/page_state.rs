//! A page's saved state: the JSON `vendetta.state.save` keeps beside the page
//! as `<page>.state.json`, read and written by the page's agent too.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

/// The most JSON one page saves.
pub const MAX_PAGE_STATE: usize = 256 * 1024;

/// A page's file name without `.html`: one path component, not hidden, and
/// short enough to name its state file.
pub fn valid_page_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.chars().any(|ch| {
            ch == '/'
                || ch.is_control()
                || vendetta_protocol::prompt_lines::LINE_BREAKS.contains(&ch)
        })
}

/// The pages folder and a page's file in it, both canonical: a regular file
/// inside the folder, never one a link leads elsewhere.
pub fn page_file(directory: &Path, page: &str) -> Result<(PathBuf, PathBuf)> {
    ensure!(valid_page_name(page), "That is not a page");
    let gone = || anyhow::anyhow!("That page is no longer in the pages folder");
    let root = fs::canonicalize(directory).map_err(|_| gone())?;
    let path = fs::canonicalize(root.join(format!("{page}.html"))).map_err(|_| gone())?;
    ensure!(
        path.parent() == Some(root.as_path())
            && fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()),
        "That page is no longer in the pages folder"
    );
    Ok((root, path))
}

/// The JSON `page` saved, or `null` before its first save. The agent may
/// write the file too, so it is read as it is: a regular file, never a link.
pub fn load(directory: &Path, page: &str) -> Result<Value> {
    let (root, _) = page_file(directory, page)?;
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(root.join(format!("{page}.state.json")))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(_) => bail!("The page's saved state cannot be read"),
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.uid() == crate::process::uid(),
        "The page's saved state cannot be read"
    );
    let mut raw = Vec::new();
    file.take(MAX_PAGE_STATE as u64 + 1)
        .read_to_end(&mut raw)
        .context("The page's saved state cannot be read")?;
    ensure!(
        raw.len() <= MAX_PAGE_STATE,
        "The page's saved state is over 256 KiB"
    );
    serde_json::from_slice(&raw).context("The page's saved state is not valid JSON")
}

static SAVES: AtomicU64 = AtomicU64::new(0);

/// Replaces `page`'s saved JSON with `data`, at most 256 KiB, written
/// atomically as a private file beside the page.
pub fn save(directory: &Path, page: &str, data: &Value) -> Result<()> {
    let raw = serde_json::to_vec(data)?;
    ensure!(raw.len() <= MAX_PAGE_STATE, "A page saves at most 256 KiB");
    let (root, _) = page_file(directory, page)?;
    let temporary = root.join(format!(
        ".{page}.state-{}-{}.tmp",
        std::process::id(),
        SAVES.fetch_add(1, Ordering::Relaxed)
    ));
    crate::write_atomic(
        &temporary,
        &root.join(format!("{page}.state.json")),
        &raw,
        crate::Atomic::PRIVATE,
    )
    .context("The page's state could not be saved")
}

/// A state file's modification time, inode, and size: an agent's rename
/// changes the inode even within the clock's granularity.
pub type Stamp = (SystemTime, u64, u64);

/// The stamp of `page`'s state file; none while it has none.
pub fn stamp(directory: &Path, page: &str) -> Option<Stamp> {
    let metadata = fs::symlink_metadata(directory.join(format!("{page}.state.json"))).ok()?;
    Some((metadata.modified().ok()?, metadata.ino(), metadata.len()))
}

/// [`stamp`] as a word that changes when the file does.
pub fn etag(directory: &Path, page: &str) -> String {
    stamp(directory, page).map_or_else(
        || "none".into(),
        |(modified, inode, size)| {
            let nanos = modified
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            format!("{nanos:x}-{inode:x}-{size:x}")
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn a_state_loads_saves_and_stays_beside_its_page() {
        let directory = tempfile::tempdir().unwrap();
        let pages = directory.path().join("pages");
        fs::create_dir(&pages).unwrap();
        fs::write(pages.join("tracker.html"), "<title>Tracker</title>").unwrap();
        assert_eq!(load(&pages, "tracker").unwrap(), Value::Null);
        let unsaved = etag(&pages, "tracker");
        let data = json!({"sets": [{"exercise": "EZ curl", "kg": 32.5, "reps": 12}]});
        save(&pages, "tracker", &data).unwrap();
        assert_eq!(load(&pages, "tracker").unwrap(), data);
        let saved = etag(&pages, "tracker");
        assert_ne!(saved, unsaved);
        assert_eq!(saved, etag(&pages, "tracker"));
        save(&pages, "tracker", &data).unwrap();
        assert_ne!(saved, etag(&pages, "tracker"), "each write is a new one");
        let file = pages.join("tracker.state.json");
        assert_eq!(fs::read(&file).unwrap(), serde_json::to_vec(&data).unwrap());
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // The agent may write it too, as an ordinary file.
        fs::write(&file, "{\"next\": \"35x10\"}").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(load(&pages, "tracker").unwrap(), json!({"next": "35x10"}));
        fs::write(&file, "{not json").unwrap();
        assert!(load(&pages, "tracker").is_err());

        let large = json!({"text": "x".repeat(MAX_PAGE_STATE)});
        let error = save(&pages, "tracker", &large).unwrap_err();
        assert!(error.to_string().contains("256 KiB"), "{error}");
        fs::write(&file, serde_json::to_vec(&large).unwrap()).unwrap();
        assert!(load(&pages, "tracker").is_err());

        // Only pages inside the folder have state.
        let outside = directory.path().join("outside.html");
        fs::write(&outside, "<title>x</title>").unwrap();
        symlink(&outside, pages.join("escape.html")).unwrap();
        for refused in ["escape", "missing", "../outside", ""] {
            assert!(load(&pages, refused).is_err(), "{refused}");
            assert!(save(&pages, refused, &json!(1)).is_err(), "{refused}");
        }
        assert!(!directory.path().join("outside.state.json").exists());
        assert!(!pages.join("escape.state.json").exists());
        // A state file that is a link is never followed.
        fs::remove_file(&file).unwrap();
        symlink(&outside, &file).unwrap();
        assert!(load(&pages, "tracker").is_err());
        assert!(
            fs::read_dir(&pages)
                .unwrap()
                .flatten()
                .all(|entry| !entry.file_name().to_string_lossy().ends_with(".tmp"))
        );
    }
}
