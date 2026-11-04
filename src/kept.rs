//! Kept conversations: the owner's list of conversations auto-delete never
//! deletes. Kept like mutes and teams: by conversation key, the process key
//! until the provider names one, across restarts and resumes. A key leaves
//! only when the owner unkeeps it or deletes its conversation by hand.
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

const FILE: &str = "kept.json";
const LOCK: &str = "kept.lock";
/// The most kept conversations the store holds.
const LIMIT: usize = 4096;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub type Kept = BTreeSet<String>;

/// Whether either key of an agent, its conversation's or its process's, is kept.
pub fn is_kept(kept: &Kept, conversation: &str, process: &str) -> bool {
    kept.contains(conversation) || (!process.is_empty() && kept.contains(process))
}

/// Keeps or stops keeping `keys`; whether anything changed.
pub fn set(store: &mut Kept, keys: &[String], kept: bool) -> Result<bool> {
    let before = store.len();
    for key in keys {
        ensure!(!key.is_empty(), "A conversation to keep needs a key");
        if kept {
            store.insert(key.clone());
        } else {
            store.remove(key);
        }
    }
    ensure!(store.len() <= LIMIT, "Too many kept conversations");
    Ok(store.len() != before)
}

/// Renames each `(from, to)` key: a process key whose provider has since
/// named its conversation. Whether anything changed.
pub fn rename(kept: &mut Kept, pairs: &[(String, String)]) -> bool {
    let mut changed = false;
    for (from, to) in pairs {
        if from != to && kept.remove(from) {
            kept.insert(to.clone());
            changed = true;
        }
    }
    changed
}

/// Drops every key `gone` says is gone for good.
pub fn forget(kept: &mut Kept, gone: impl Fn(&str) -> bool) -> bool {
    let before = kept.len();
    kept.retain(|key| !gone(key));
    kept.len() != before
}

fn directory() -> PathBuf {
    muxscope_protocol::state_directory()
}

/// When the saved kept conversations last changed, as far as the file tells.
pub fn stamp() -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(directory().join(FILE)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Every kept key, reread only when the file changes. Unreadable is none:
/// for showing only; auto-delete reads `checked`.
pub fn current() -> Arc<Kept> {
    checked().unwrap_or_default()
}

/// Every kept key, or why the saved ones cannot be read; auto-delete deletes
/// nothing then.
pub fn checked() -> Result<Arc<Kept>, String> {
    type Cache = Option<(Option<(SystemTime, u64)>, Result<Arc<Kept>, String>)>;
    static CACHE: Mutex<Cache> = Mutex::new(None);
    let stamp = stamp();
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, kept)) = cache.as_ref()
        && *cached == stamp
    {
        return kept.clone();
    }
    let kept = read(&directory())
        .map(Arc::new)
        .map_err(|error| format!("{error:#}"));
    *cache = Some((stamp, kept.clone()));
    kept
}

/// Changes the saved kept conversations under their lock; saves only what `change`
/// accepted, and only when it changed something.
pub fn update<T>(change: impl FnOnce(&mut Kept) -> Result<T>) -> Result<T> {
    update_in(&directory(), change)
}

fn update_in<T>(dir: &Path, change: impl FnOnce(&mut Kept) -> Result<T>) -> Result<T> {
    muxscope_protocol::private_state_directory(dir)?;
    let lock = muxscope_protocol::open_state_file(dir, LOCK, true)?;
    lock.lock()?;
    let before = read(dir)?;
    let mut kept = before.clone();
    let result = change(&mut kept)?;
    if kept != before {
        write(dir, &kept)?;
    }
    Ok(result)
}

fn read(dir: &Path) -> Result<Kept> {
    let file = match muxscope_protocol::open_state_file(dir, FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Kept::new());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        "Saved kept conversations exceed their size limit"
    );
    serde_json::from_slice(&raw).context("Invalid saved kept conversations")
}

fn write(dir: &Path, kept: &Kept) -> Result<()> {
    let raw = serde_json::to_vec(kept)?;
    let temporary = dir.join(format!("{}.kept.tmp", muxscope_protocol::process::uuid()?));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(&raw)?;
        file.sync_all()?;
        fs::rename(&temporary, dir.join(FILE))?;
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn keeping_follows_a_process_key_to_its_conversation_and_forget_drops_keys() {
        let mut kept = Kept::new();
        assert!(set(&mut kept, &keys(&["process-a", "b"]), true).unwrap());
        assert!(!set(&mut kept, &keys(&["b"]), true).unwrap(), "again");
        assert!(is_kept(&kept, "conv-a", "process-a"));
        assert!(rename(&mut kept, &[("process-a".into(), "conv-a".into())]));
        assert!(is_kept(&kept, "conv-a", "process-other"));
        assert!(!rename(&mut kept, &[("absent".into(), "x".into())]));
        assert!(set(&mut kept, &keys(&["b"]), false).unwrap());
        assert!(forget(&mut kept, |key| key == "conv-a"));
        assert!(kept.is_empty());
        assert!(set(&mut kept, &keys(&["c", ""]), true).is_err());
    }

    #[test]
    fn the_store_is_private_and_saves_only_accepted_changes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        update_in(dir, |kept| set(kept, &keys(&["a"]), true)).unwrap();
        assert!(update_in(dir, |kept| set(kept, &keys(&["b", ""]), true)).is_err());
        assert_eq!(read(dir).unwrap(), Kept::from(["a".to_owned()]));
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join(FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
}
