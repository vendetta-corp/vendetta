//! Names the owner gives conversations. A name takes the place of the title
//! the provider or terminal gives an agent wherever Vendetta shows it, and
//! stays with the conversation across restarts and resumes.
//!
//! Beside them, kept apart, are the names Vendetta gives a manager whose
//! provider cannot be renamed natively: from the owner's request. One shows
//! only while the owner has given that conversation no name, and any rename
//! by the owner, an empty one too, removes it for good.
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

const FILE: &str = "names.json";
/// Names from a manager's request, by conversation key.
const REQUESTED: &str = "requested-names.json";
/// The most named conversations, and the longest name in characters.
const LIMIT: usize = 4096;
pub(super) const MAX_CHARS: usize = 80;
const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub(super) type Names = BTreeMap<String, String>;

fn directory() -> PathBuf {
    vendetta_protocol::state_directory()
}

/// A live agent's conversation key, as `list_agents` reports it.
pub fn key(provider: &str, pid: u32, session_id: &str) -> String {
    let start = if session_id.is_empty() {
        crate::agents::discovery::process_start(pid)
    } else {
        String::new()
    };
    vendetta_protocol::conversation_key(
        vendetta_ui_common::process::boot_id(),
        provider,
        pid,
        &start,
        session_id,
    )
}

type Stamp = [Option<(SystemTime, u64)>; 2];

fn file_stamp(dir: &Path, file: &str) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(dir.join(file)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// When the saved names last changed, as far as the files tell.
pub fn stamp() -> Stamp {
    let dir = directory();
    [file_stamp(&dir, FILE), file_stamp(&dir, REQUESTED)]
}

/// Every name an agent shows by conversation key, the owner's over the
/// requested ones, reread only when a file changes.
pub fn current() -> Arc<Names> {
    type Cache = Option<(Stamp, Arc<Names>)>;
    vendetta_instance::instance_local! {
        static CACHE: Mutex<Cache> = Mutex::new(None);
    }
    let stamp = stamp();
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, names)) = cache.as_ref()
        && *cached == stamp
    {
        return names.clone();
    }
    let names = Arc::new(shown(&directory()));
    *cache = Some((stamp, names.clone()));
    names
}

fn shown(dir: &Path) -> Names {
    let mut names = read_file(dir, REQUESTED).unwrap_or_default();
    names.extend(read(dir).unwrap_or_default());
    names
}

/// The names the owner gave, without the requested ones.
pub fn owner() -> Names {
    read(&directory()).unwrap_or_default()
}

/// A name as it is kept: one line of single spaces, at most `MAX_CHARS`.
/// Empty means no name.
pub(super) fn clean(name: &str) -> Result<String> {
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
    vendetta_protocol::private_state_directory(dir)?;
    let lock = vendetta_protocol::open_state_file(dir, "names.lock", true)?;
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
    // The owner's say, even an empty one, ends a requested name.
    let mut requested = read_file(dir, REQUESTED)?;
    if requested.remove(key).is_some() {
        write_file(dir, REQUESTED, &requested)?;
    }
    write(dir, &names)?;
    Ok(name)
}

/// The longest name taken from a request, as a Mod's fallback.
const FROM_REQUEST: usize = 50;

/// A name from a request: its first sentence, cut to 50 characters, as the
/// Mod names a session when its model writes no title.
pub fn from_request(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = text
        .char_indices()
        .find(|&(at, c)| matches!(c, '.' | '!' | '?') && text[at + c.len_utf8()..].starts_with(' '))
        .map_or(text.len(), |(at, c)| at + c.len_utf8());
    let sentence = &text[..end];
    if sentence.chars().count() <= FROM_REQUEST {
        return sentence.to_owned();
    }
    let cut: String = sentence.chars().take(FROM_REQUEST - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Names a manager from its owner's request, unless the owner named it.
/// Whether it was named.
pub fn request(key: &str, name: &str) -> Result<bool> {
    request_in(&directory(), key, name)
}

fn request_in(dir: &Path, key: &str, name: &str) -> Result<bool> {
    let name = clean(name)?;
    ensure!(!key.is_empty(), "That agent has no conversation to name");
    if name.is_empty() {
        return Ok(false);
    }
    vendetta_protocol::private_state_directory(dir)?;
    let lock = vendetta_protocol::open_state_file(dir, "names.lock", true)?;
    lock.lock()?;
    if read(dir)?.contains_key(key) {
        return Ok(false);
    }
    let mut requested = read_file(dir, REQUESTED)?;
    ensure!(
        requested.contains_key(key) || requested.len() < LIMIT,
        "Too many named conversations"
    );
    requested.insert(key.to_owned(), name);
    write_file(dir, REQUESTED, &requested)?;
    Ok(true)
}

/// Moves the names on each `(from, to)` key, the owner's and requested
/// ones: a process key whose provider has since named its conversation.
/// A name the conversation already has stays.
pub fn rename(pairs: &[(String, String)]) -> Result<()> {
    rename_in(&directory(), pairs)
}

fn rename_in(dir: &Path, pairs: &[(String, String)]) -> Result<()> {
    let holds = |file| {
        read_file(dir, file)
            .is_ok_and(|names| pairs.iter().any(|(from, _)| names.contains_key(from)))
    };
    if !holds(FILE) && !holds(REQUESTED) {
        return Ok(());
    }
    let lock = vendetta_protocol::open_state_file(dir, "names.lock", true)?;
    lock.lock()?;
    for file in [FILE, REQUESTED] {
        let mut names = read_file(dir, file)?;
        let mut changed = false;
        for (from, to) in pairs {
            if let Some(name) = names.remove(from) {
                names.entry(to.clone()).or_insert(name);
                changed = true;
            }
        }
        if changed {
            write_file(dir, file, &names)?;
        }
    }
    Ok(())
}

fn read(dir: &Path) -> Result<Names> {
    read_file(dir, FILE)
}

fn read_file(dir: &Path, name: &str) -> Result<Names> {
    vendetta_instance::instance_local! {
        static REQUESTED_NAMES: vendetta_protocol::StateCache<Names> =
            vendetta_protocol::StateCache::new();
    }
    vendetta_instance::instance_local! {
        static OWNER_NAMES: vendetta_protocol::StateCache<Names> = vendetta_protocol::StateCache::new();
    }
    // Parsed again only when the file changes: each scan asks.
    let cache = if name == REQUESTED {
        &REQUESTED_NAMES
    } else {
        &OWNER_NAMES
    };
    cache.load(
        dir,
        name,
        MAX_BYTES,
        "Saved names exceed their size limit",
        "Invalid saved names",
    )
}

fn write(dir: &Path, names: &Names) -> Result<()> {
    write_file(dir, FILE, names)
}

fn write_file(dir: &Path, name: &str, names: &Names) -> Result<()> {
    let temporary = format!("{}.names.tmp", vendetta_protocol::process::uuid()?);
    vendetta_protocol::write_state(dir, name, &temporary, &serde_json::to_vec(names)?)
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

    #[test]
    fn a_request_names_by_its_first_sentence() {
        assert_eq!(
            from_request("Fix the login.  Then ship\nthe release."),
            "Fix the login."
        );
        assert_eq!(from_request("v1.2 is out"), "v1.2 is out");
        let long = from_request(&"word ".repeat(30));
        assert_eq!(long.chars().count(), FROM_REQUEST);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_requested_name_shows_until_the_owner_says_otherwise() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        assert!(request_in(dir, "process", "Fix the login").unwrap());
        assert_eq!(shown(dir)["process"], "Fix the login");
        // It follows the conversation the provider names.
        rename_in(dir, &[("process".into(), "conv".into())]).unwrap();
        assert_eq!(shown(dir)["conv"], "Fix the login");
        assert!(!shown(dir).contains_key("process"));
        // The owner's name wins, and an empty one never brings it back.
        set_in(dir, "conv", "Login").unwrap();
        assert_eq!(shown(dir)["conv"], "Login");
        set_in(dir, "conv", "").unwrap();
        assert!(!shown(dir).contains_key("conv"));
        // Nor does a later request name what the owner named.
        set_in(dir, "other", "Mine").unwrap();
        assert!(!request_in(dir, "other", "Requested").unwrap());
        assert_eq!(shown(dir)["other"], "Mine");
        assert!(!request_in(dir, "blank", "  ").unwrap());
    }

    #[test]
    fn an_owners_name_on_a_process_follows_its_conversation() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        set_in(dir, "process", "Neon plan").unwrap();
        set_in(dir, "named", "Kept").unwrap();
        set_in(dir, "later", "Dropped").unwrap();
        rename_in(
            dir,
            &[
                ("process".into(), "conv".into()),
                ("later".into(), "named".into()),
            ],
        )
        .unwrap();
        let names = read(dir).unwrap();
        assert_eq!(names["conv"], "Neon plan");
        assert_eq!(names["named"], "Kept");
        assert!(!names.contains_key("process") && !names.contains_key("later"));
    }
}
