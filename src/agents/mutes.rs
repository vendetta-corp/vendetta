//! Muted agents: conversations whose turns, questions, and approvals reach
//! the owner nowhere, or reach their manager instead. Kept like teams: by
//! conversation key, the process key until the provider names one, across
//! restarts and resumes.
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

const FILE: &str = "mutes.json";
const LOCK: &str = "mutes.lock";
/// The most muted conversations the store keeps.
const LIMIT: usize = 4096;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub(crate) type Mutes = BTreeSet<String>;

/// Whether either key of an agent, its conversation's or its process's, is muted.
pub(crate) fn muted(mutes: &Mutes, conversation: &str, process: &str) -> bool {
    mutes.contains(conversation) || mutes.contains(process)
}

/// Mutes or unmutes `keys`; whether anything changed.
pub(crate) fn set(mutes: &mut Mutes, keys: &[String], muted: bool) -> Result<bool> {
    let before = mutes.len();
    for key in keys {
        ensure!(!key.is_empty(), "An agent to mute needs a conversation");
        if muted {
            mutes.insert(key.clone());
        } else {
            mutes.remove(key);
        }
    }
    ensure!(mutes.len() <= LIMIT, "Too many muted agents");
    Ok(mutes.len() != before)
}

/// Renames each `(from, to)` key: a process key whose provider has since
/// named its conversation. Whether anything changed.
pub(crate) fn rename(mutes: &mut Mutes, pairs: &[(String, String)]) -> bool {
    let mut changed = false;
    for (from, to) in pairs {
        if from != to && mutes.remove(from) {
            mutes.insert(to.clone());
            changed = true;
        }
    }
    changed
}

/// Drops every key `gone` says is gone for good.
pub(crate) fn forget(mutes: &mut Mutes, gone: impl Fn(&str) -> bool) -> bool {
    let before = mutes.len();
    mutes.retain(|key| !gone(key));
    mutes.len() != before
}

fn directory() -> PathBuf {
    vendetta_protocol::state_directory()
}

/// When the saved mutes last changed, as far as the file tells.
pub(crate) fn stamp() -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(directory().join(FILE)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Every muted key, reread only when the file changes. Unreadable is none.
pub(crate) fn current() -> Arc<Mutes> {
    type Cache = Option<(Option<(SystemTime, u64)>, Arc<Mutes>)>;
    static CACHE: Mutex<Cache> = Mutex::new(None);
    let stamp = stamp();
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, mutes)) = cache.as_ref()
        && *cached == stamp
    {
        return mutes.clone();
    }
    let mutes = Arc::new(read(&directory()).unwrap_or_default());
    *cache = Some((stamp, mutes.clone()));
    mutes
}

/// Changes the saved mutes under their lock; saves only what `change`
/// accepted, and only when it changed something.
pub(crate) fn update<T>(change: impl FnOnce(&mut Mutes) -> Result<T>) -> Result<T> {
    update_in(&directory(), change)
}

fn update_in<T>(dir: &Path, change: impl FnOnce(&mut Mutes) -> Result<T>) -> Result<T> {
    vendetta_protocol::private_state_directory(dir)?;
    let lock = vendetta_protocol::open_state_file(dir, LOCK, true)?;
    lock.lock()?;
    let before = read(dir)?;
    let mut mutes = before.clone();
    let result = change(&mut mutes)?;
    if mutes != before {
        write(dir, &mutes)?;
    }
    Ok(result)
}

fn read(dir: &Path) -> Result<Mutes> {
    let file = match vendetta_protocol::open_state_file(dir, FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Mutes::new());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        "Saved mutes exceed their size limit"
    );
    serde_json::from_slice(&raw).context("Invalid saved mutes")
}

fn write(dir: &Path, mutes: &Mutes) -> Result<()> {
    let raw = serde_json::to_vec(mutes)?;
    let temporary = dir.join(format!("{}.mutes.tmp", vendetta_protocol::process::uuid()?));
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
    fn mutes_follow_a_process_key_to_its_conversation_and_forget_drops_keys() {
        let mut mutes = Mutes::new();
        assert!(set(&mut mutes, &keys(&["process-a", "b"]), true).unwrap());
        assert!(!set(&mut mutes, &keys(&["b"]), true).unwrap(), "again");
        assert!(muted(&mutes, "conv-a", "process-a"));
        assert!(rename(&mut mutes, &[("process-a".into(), "conv-a".into())]));
        assert!(muted(&mutes, "conv-a", "process-other"));
        assert!(!rename(&mut mutes, &[("absent".into(), "x".into())]));
        assert!(set(&mut mutes, &keys(&["b"]), false).unwrap());
        assert!(forget(&mut mutes, |key| key == "conv-a"));
        assert!(mutes.is_empty());
        assert!(set(&mut mutes, &keys(&["c", ""]), true).is_err());
    }

    #[test]
    fn the_store_is_private_and_saves_only_accepted_changes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        update_in(dir, |mutes| set(mutes, &keys(&["a"]), true)).unwrap();
        assert!(update_in(dir, |mutes| set(mutes, &keys(&["b", ""]), true)).is_err());
        assert_eq!(read(dir).unwrap(), Mutes::from(["a".to_owned()]));
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join(FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
}
