//! Kept conversations, which auto-delete never deletes, and ephemeral ones,
//! which it deletes once idle: the owner's two sets, each kept like mutes
//! and teams, by conversation key, the process key until the provider names
//! one, across restarts and resumes. A key leaves only when the owner
//! changes it, sets the other, or deletes its conversation by hand.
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

/// The most kept conversations the store holds.
const LIMIT: usize = 4096;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub(crate) type Kept = BTreeSet<String>;

/// Whether either key of an agent, its conversation's or its process's, is kept.
pub(crate) fn is_kept(kept: &Kept, conversation: &str, process: &str) -> bool {
    kept.contains(conversation) || (!process.is_empty() && kept.contains(process))
}

/// Keeps or stops keeping `keys`; whether anything changed.
pub(crate) fn set(store: &mut Kept, keys: &[String], kept: bool) -> Result<bool> {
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
pub(crate) fn rename(kept: &mut Kept, pairs: &[(String, String)]) -> bool {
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
pub(super) fn forget(kept: &mut Kept, gone: impl Fn(&str) -> bool) -> bool {
    let before = kept.len();
    kept.retain(|key| !gone(key));
    kept.len() != before
}

fn directory() -> PathBuf {
    vendetta_protocol::state_directory()
}

type Cache = Option<(Option<(SystemTime, u64)>, Result<Arc<Kept>, String>)>;

/// A saved set of conversation keys in the state directory.
pub(crate) struct Store {
    file: &'static str,
    lock: &'static str,
    /// What the set holds, for errors.
    what: &'static str,
    cache: Mutex<Cache>,
}

/// The owner's kept conversations, `kept.json`.
pub(crate) static KEPT: Store = Store::new("kept.json", "kept.lock", "kept conversations");
/// The owner's ephemeral conversations, `ephemeral.json`: each goes once
/// idle for `[auto_delete] ephemeral_after`.
pub(crate) static EPHEMERAL: Store = Store::new(
    "ephemeral.json",
    "ephemeral.lock",
    "ephemeral conversations",
);

impl Store {
    const fn new(file: &'static str, lock: &'static str, what: &'static str) -> Self {
        Self {
            file,
            lock,
            what,
            cache: Mutex::new(None),
        }
    }

    /// When the saved set last changed, as far as the file tells.
    pub(crate) fn stamp(&self) -> Option<(SystemTime, u64)> {
        let meta = fs::metadata(directory().join(self.file)).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// Every key, reread only when the file changes. Unreadable is none:
    /// for showing only; auto-delete reads `checked`.
    pub(crate) fn current(&self) -> Arc<Kept> {
        self.checked().unwrap_or_default()
    }

    /// Every key, or why the saved ones cannot be read; auto-delete deletes
    /// nothing then.
    pub(super) fn checked(&self) -> Result<Arc<Kept>, String> {
        let stamp = self.stamp();
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached, kept)) = cache.as_ref()
            && *cached == stamp
        {
            return kept.clone();
        }
        let kept = self
            .read(&directory())
            .map(Arc::new)
            .map_err(|error| format!("{error:#}"));
        *cache = Some((stamp, kept.clone()));
        kept
    }

    /// Changes the saved set under its lock; saves only what `change`
    /// accepted, and only when it changed something.
    pub(crate) fn update<T>(&self, change: impl FnOnce(&mut Kept) -> Result<T>) -> Result<T> {
        self.update_in(&directory(), change)
    }

    fn update_in<T>(&self, dir: &Path, change: impl FnOnce(&mut Kept) -> Result<T>) -> Result<T> {
        vendetta_protocol::private_state_directory(dir)?;
        let lock = vendetta_protocol::open_state_file(dir, self.lock, true)?;
        lock.lock()?;
        let before = self.read(dir)?;
        let mut kept = before.clone();
        let result = change(&mut kept)?;
        if kept != before {
            self.write(dir, &kept)?;
        }
        Ok(result)
    }

    fn read(&self, dir: &Path) -> Result<Kept> {
        let file = match vendetta_protocol::open_state_file(dir, self.file, false) {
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
            "Saved {} exceed their size limit",
            self.what
        );
        serde_json::from_slice(&raw).with_context(|| format!("Invalid saved {}", self.what))
    }

    fn write(&self, dir: &Path, kept: &Kept) -> Result<()> {
        let raw = serde_json::to_vec(kept)?;
        let temporary = dir.join(format!(
            "{}.{}.tmp",
            vendetta_protocol::process::uuid()?,
            self.lock.trim_end_matches(".lock")
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temporary)?;
        let result = (|| -> Result<()> {
            file.write_all(&raw)?;
            file.sync_all()?;
            fs::rename(&temporary, dir.join(self.file))?;
            File::open(dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

/// When the saved kept conversations last changed.
pub(crate) fn stamp() -> Option<(SystemTime, u64)> {
    KEPT.stamp()
}

/// Every kept key; see [`Store::current`].
pub(crate) fn current() -> Arc<Kept> {
    KEPT.current()
}

/// Every kept key, or why they cannot be read.
pub(crate) fn checked() -> Result<Arc<Kept>, String> {
    KEPT.checked()
}

/// Changes the saved kept conversations; see [`Store::update`].
pub(crate) fn update<T>(change: impl FnOnce(&mut Kept) -> Result<T>) -> Result<T> {
    KEPT.update(change)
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
        for store in [&KEPT, &EPHEMERAL] {
            store
                .update_in(dir, |kept| set(kept, &keys(&["a"]), true))
                .unwrap();
            assert!(
                store
                    .update_in(dir, |kept| set(kept, &keys(&["b", ""]), true))
                    .is_err()
            );
            assert_eq!(store.read(dir).unwrap(), Kept::from(["a".to_owned()]));
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join(store.file))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0);
        }
        // Each set is its own file.
        EPHEMERAL
            .update_in(dir, |kept| set(kept, &keys(&["e"]), true))
            .unwrap();
        assert_eq!(KEPT.read(dir).unwrap(), Kept::from(["a".to_owned()]));
    }
}
