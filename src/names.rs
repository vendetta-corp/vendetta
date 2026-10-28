//! Names the owner gives conversations. A name takes the place of the title
//! the provider or terminal gives an agent wherever Muxscope shows it, and
//! stays with the conversation across restarts and resumes.
use anyhow::{Context, Result, ensure};
use muxscope_protocol::Provider;
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

const FILE: &str = "names.json";
/// The most named conversations, and the longest name in characters.
const LIMIT: usize = 4096;
pub const MAX_CHARS: usize = 80;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub type Names = BTreeMap<String, String>;

fn directory() -> PathBuf {
    muxscope_protocol::state_directory()
}

/// A live agent's conversation key, as `list_agents` reports it.
pub fn key(provider: Provider, pid: u32, session_id: &str) -> String {
    let start = if session_id.is_empty() {
        crate::codex::process_start(pid)
    } else {
        String::new()
    };
    crate::mcp_control::conversation_key(
        muxscope_ui_common::process::boot_id(),
        provider.as_str(),
        pid,
        &start,
        session_id,
    )
}

/// When the saved names last changed, as far as the file tells.
pub fn stamp() -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(directory().join(FILE)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Every saved name by conversation key, reread only when the file changes.
pub fn current() -> Arc<Names> {
    type Cache = Option<(Option<(SystemTime, u64)>, Arc<Names>)>;
    static CACHE: Mutex<Cache> = Mutex::new(None);
    let stamp = stamp();
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, names)) = cache.as_ref()
        && *cached == stamp
    {
        return names.clone();
    }
    let names = Arc::new(read(&directory()).unwrap_or_default());
    *cache = Some((stamp, names.clone()));
    names
}

/// A name as it is kept: one line of single spaces, at most `MAX_CHARS`.
/// Empty means no name.
pub fn clean(name: &str) -> Result<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(
        name.chars().count() <= MAX_CHARS,
        "A name has at most {MAX_CHARS} characters"
    );
    ensure!(
        !name.chars().any(char::is_control),
        "A name cannot contain control characters"
    );
    Ok(name)
}

/// Name a conversation, or remove its name with an empty one.
pub fn set(key: &str, name: &str) -> Result<String> {
    set_in(&directory(), key, name)
}

fn set_in(dir: &Path, key: &str, name: &str) -> Result<String> {
    let name = clean(name)?;
    ensure!(!key.is_empty(), "That agent has no conversation to name");
    muxscope_protocol::private_state_directory(dir)?;
    let lock = muxscope_protocol::open_state_file(dir, "names.lock", true)?;
    lock.lock()?;
    let mut names = read(dir)?;
    if name.is_empty() {
        names.remove(key);
    } else {
        ensure!(
            names.contains_key(key) || names.len() < LIMIT,
            "Too many named conversations"
        );
        names.insert(key.to_owned(), name.clone());
    }
    write(dir, &names)?;
    Ok(name)
}

fn read(dir: &Path) -> Result<Names> {
    let file = match muxscope_protocol::open_state_file(dir, FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Names::new());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        "Saved names exceed their size limit"
    );
    serde_json::from_slice(&raw).context("Invalid saved names")
}

fn write(dir: &Path, names: &Names) -> Result<()> {
    let raw = serde_json::to_vec(names)?;
    let temporary = dir.join(format!("{}.names.tmp", muxscope_protocol::process::uuid()?));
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

    #[test]
    fn names_are_one_clean_line_and_an_empty_one_removes_the_name() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        assert_eq!(
            set_in(dir, "k1", "  Personal\n coach\t").unwrap(),
            "Personal coach"
        );
        set_in(dir, "k2", "Other").unwrap();
        assert_eq!(read(dir).unwrap()["k1"], "Personal coach");
        set_in(dir, "k1", "   ").unwrap();
        let names = read(dir).unwrap();
        assert!(!names.contains_key("k1"));
        assert_eq!(names["k2"], "Other");
        assert!(set_in(dir, "k3", &"x".repeat(MAX_CHARS + 1)).is_err());
        assert!(set_in(dir, "k3", "bell\u{7}").is_err());
        assert!(set_in(dir, "", "No key").is_err());
        assert!(!read(dir).unwrap().contains_key("k3"));
    }
}
