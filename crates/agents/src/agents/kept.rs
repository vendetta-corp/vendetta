//! Kept conversations, which auto-delete never deletes, and ephemeral ones,
//! which it deletes once idle: the owner's two sets, each kept like mutes
//! and teams, by conversation key, the process key until the provider names
//! one, across restarts and resumes. A key leaves only when the owner
//! changes it, sets the other, or deletes its conversation by hand.
use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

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
    vendetta_protocol_rt::state_directory()
}

type Stamp = Option<(SystemTime, u64)>;
type Cache<T> = Option<(PathBuf, Stamp, Result<Arc<T>, String>)>;

/// A saved value in the state directory, private, changed under its lock,
/// and reread only when the file changes: kept and ephemeral conversations,
/// mutes, teams, and shares.
pub struct Store<T = Kept> {
    file: &'static str,
    lock: &'static str,
    /// What the file holds, for errors.
    what: &'static str,
    max_bytes: u64,
    pretty: bool,
    cache: Mutex<Cache<T>>,
}

vendetta_instance::instance_local! {
    /// The owner's kept conversations, `kept.json`.
    pub static KEPT: Store<Kept> = Store::new("kept.json", "kept.lock", "kept conversations");
}
vendetta_instance::instance_local! {
    /// The owner's ephemeral conversations, `ephemeral.json`: each goes once
    /// idle for `[auto_delete] ephemeral_after`.
    pub static EPHEMERAL: Store<Kept> = Store::new(
        "ephemeral.json",
        "ephemeral.lock",
        "ephemeral conversations",
    );
}

impl<T> Store<T>
where
    T: Clone + Default + PartialEq + Serialize + DeserializeOwned,
{
    /// `file`, changed under `lock`, of at most 2 MiB, saved compact.
    pub const fn new(file: &'static str, lock: &'static str, what: &'static str) -> Self {
        Self {
            file,
            lock,
            what,
            max_bytes: MAX_BYTES,
            pretty: false,
            cache: Mutex::new(None),
        }
    }

    /// At most `max_bytes`.
    pub const fn max_bytes(mut self, max_bytes: u64) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// Saved as indented JSON.
    pub const fn pretty(mut self) -> Self {
        self.pretty = true;
        self
    }

    /// When the saved value last changed, as far as the file tells.
    pub fn stamp(&self) -> Stamp {
        Self::stamp_in(&directory().join(self.file))
    }

    fn stamp_in(path: &Path) -> Stamp {
        let meta = fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// The value, reread only when the file changes. Unreadable is the
    /// default: for showing only; auto-delete reads `checked`.
    pub fn current(&self) -> Arc<T> {
        self.checked().unwrap_or_default()
    }

    /// The value, or why the saved one cannot be read; auto-delete deletes
    /// nothing then.
    pub fn checked(&self) -> Result<Arc<T>, String> {
        self.checked_in(&directory())
    }

    pub fn checked_in(&self, dir: &Path) -> Result<Arc<T>, String> {
        let stamp = Self::stamp_in(&dir.join(self.file));
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_dir, cached, value)) = cache.as_ref()
            && cached_dir == dir
            && *cached == stamp
        {
            return value.clone();
        }
        let value = self
            .read(dir)
            .map(Arc::new)
            .map_err(|error| format!("{error:#}"));
        *cache = Some((dir.to_owned(), stamp, value.clone()));
        value
    }

    /// Changes the saved value under its lock; saves only what `change`
    /// accepted, and only when it changed something.
    pub fn update<R>(&self, change: impl FnOnce(&mut T) -> Result<R>) -> Result<R> {
        self.update_in(&directory(), change)
    }

    pub fn update_in<R>(&self, dir: &Path, change: impl FnOnce(&mut T) -> Result<R>) -> Result<R> {
        vendetta_protocol_rt::private_state_directory(dir)?;
        let lock = vendetta_protocol_rt::open_state_file(dir, self.lock, true)?;
        lock.lock()?;
        let before = self.read(dir)?;
        let mut value = before.clone();
        let result = change(&mut value)?;
        if value != before {
            self.write(dir, &value)?;
        }
        Ok(result)
    }

    /// Saves `value` whole under the lock, as a coordinator's copy arrives;
    /// nothing when it is what the file holds. One that can't be read is replaced.
    pub fn replace(&self, value: &T) -> Result<()> {
        let dir = &directory();
        vendetta_protocol_rt::private_state_directory(dir)?;
        let lock = vendetta_protocol_rt::open_state_file(dir, self.lock, true)?;
        lock.lock()?;
        if self.read(dir).is_ok_and(|before| before == *value) {
            return Ok(());
        }
        self.write(dir, value)
    }

    pub fn read(&self, dir: &Path) -> Result<T> {
        vendetta_protocol_rt::load_state(
            dir,
            self.file,
            self.max_bytes,
            format_args!("Saved {} exceed their size limit", self.what),
            format_args!("Invalid saved {}", self.what),
        )
    }

    fn write(&self, dir: &Path, value: &T) -> Result<()> {
        let raw = if self.pretty {
            serde_json::to_vec_pretty(value)?
        } else {
            serde_json::to_vec(value)?
        };
        let temporary = format!(
            "{}.{}.tmp",
            vendetta_protocol_rt::process::uuid()?,
            self.lock.trim_end_matches(".lock")
        );
        vendetta_protocol_rt::write_state(dir, self.file, &temporary, &raw)
    }
}

/// When the saved kept conversations last changed.
pub fn stamp() -> Option<(SystemTime, u64)> {
    KEPT.stamp()
}

/// Every kept key; see [`Store::current`].
pub fn current() -> Arc<Kept> {
    KEPT.current()
}

/// Every kept key, or why they cannot be read.
pub fn checked() -> Result<Arc<Kept>, String> {
    KEPT.checked()
}

/// Changes the saved kept conversations; see [`Store::update`].
pub fn update<T>(change: impl FnOnce(&mut Kept) -> Result<T>) -> Result<T> {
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
