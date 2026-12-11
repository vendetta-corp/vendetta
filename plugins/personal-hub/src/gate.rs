//! When the hub needs reading again. Each adapter call starts the hub's own
//! program (~85 ms of CPU), so a pass whose inputs are unchanged, and a
//! projection read moments ago, reuse what the hub last said. The hub's
//! reminders also follow the clock (catch-ups, the daily budget), so nothing
//! is reused for longer than [`STALE`]. Schedules already made fire on time
//! regardless: the scheduler runs them, not these passes.
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// The longest the hub goes unread while nothing it reads changed.
pub const STALE: Duration = Duration::from_secs(60);

/// What the hub reads: the vault's `Hub.yaml` and notes, which skip dot
/// folders, by path, size, and time.
pub fn vault(vault: &Path) -> u64 {
    let mut entries = Vec::new();
    walk(vault, vault, &mut entries);
    entries.sort();
    fingerprint(&entries)
}

fn walk(root: &Path, folder: &Path, entries: &mut Vec<(PathBuf, u64, i64, i64)>) {
    let Ok(read) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in read.flatten() {
        if entry.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let path = entry.path();
        if metadata.is_dir() {
            walk(root, &path, entries);
        } else {
            let relative = path.strip_prefix(root).unwrap_or(&path).to_owned();
            entries.push((
                relative,
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ));
        }
    }
}

/// The hub's own state folder, `$XDG_STATE_HOME/personal-hub`, as its
/// contents: the hub rewrites its ledger on every call, unchanged or not.
pub fn hub_state() -> u64 {
    let base = vendetta_protocol::dirs::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            vendetta_protocol::dirs::var_os("HOME")
                .map(|home| Path::new(&home).join(".local/state"))
        });
    let Some(base) = base else {
        return 0;
    };
    contents(&base.join("personal-hub"))
}

type Seen = (u64, i64, i64, u64);
static CONTENTS: LazyLock<Mutex<HashMap<PathBuf, Seen>>> = LazyLock::new(Mutex::default);

/// Every file under `folder` but its locks, by content, each read again only
/// when its size or time changed.
pub fn contents(folder: &Path) -> u64 {
    let mut files = Vec::new();
    walk(folder, folder, &mut files);
    files.retain(|(path, ..)| path.file_name().is_none_or(|name| name != "lock"));
    files.sort();
    let mut seen = CONTENTS.lock().unwrap_or_else(PoisonError::into_inner);
    let hashes: Vec<(PathBuf, u64)> = files
        .into_iter()
        .map(|(relative, len, mtime, nsec)| {
            let path = folder.join(&relative);
            let hash = match seen.get(&path) {
                Some(&(l, m, n, hash)) if (l, m, n) == (len, mtime, nsec) => hash,
                _ => {
                    let hash = read_hash(&path);
                    seen.insert(path, (len, mtime, nsec, hash));
                    hash
                }
            };
            (relative, hash)
        })
        .collect();
    fingerprint(&hashes)
}

fn read_hash(path: &Path) -> u64 {
    let mut bytes = Vec::new();
    match std::fs::File::open(path).and_then(|mut file| file.read_to_end(&mut bytes)) {
        Ok(_) => fingerprint(&bytes),
        // Unreadable now: never equal to a later reading.
        Err(_) => fingerprint(&Instant::now().elapsed().as_nanos()),
    }
}

pub fn fingerprint(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The inputs a pass last ran with, and when.
#[derive(Default)]
pub struct Gate {
    last: Option<(u64, Instant)>,
}

impl Gate {
    /// Whether a pass over `inputs` can be skipped: the last ran over the
    /// same, within [`STALE`].
    pub fn unchanged(&self, inputs: u64) -> bool {
        self.last
            .is_some_and(|(seen, at)| seen == inputs && at.elapsed() < STALE)
    }

    /// A pass over `inputs` began.
    pub fn ran(&mut self, inputs: u64) {
        self.last = Some((inputs, Instant::now()));
    }

    /// The next pass runs, whatever its inputs.
    pub fn forget(&mut self) {
        self.last = None;
    }
}

/// The hub's projection, with what it was read over and when.
#[derive(Default)]
pub struct Cached {
    held: Option<(u64, Instant, serde_json::Value)>,
}

impl Cached {
    pub fn get(&self, inputs: u64) -> Option<serde_json::Value> {
        self.held
            .as_ref()
            .filter(|(seen, at, _)| *seen == inputs && at.elapsed() < STALE)
            .map(|(.., value)| value.clone())
    }

    pub fn put(&mut self, inputs: u64, at: Instant, value: serde_json::Value) {
        self.held = Some((inputs, at, value));
    }

    pub fn clear(&mut self) {
        self.held = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vault_stamp_follows_notes_and_settings_but_not_dot_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Tasks")).unwrap();
        std::fs::create_dir_all(root.join(".obsidian")).unwrap();
        std::fs::write(root.join("Hub.yaml"), "a: 1\n").unwrap();
        std::fs::write(root.join("Tasks/one.md"), "- [ ] one\n").unwrap();
        let first = vault(root);
        assert_eq!(vault(root), first);
        std::fs::write(root.join(".obsidian/workspace.json"), "{}").unwrap();
        assert_eq!(vault(root), first);
        std::fs::write(root.join("Tasks/one.md"), "- [x] one\n").unwrap();
        let edited = vault(root);
        assert_ne!(edited, first);
        std::fs::write(root.join("Hub.yaml"), "a: 2\n").unwrap();
        assert_ne!(vault(root), edited);
    }

    #[test]
    fn state_counts_what_files_hold_not_when_they_were_written() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("hub");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("ledger.json"), "{\"a\":1}").unwrap();
        std::fs::write(folder.join("lock"), "").unwrap();
        let first = contents(&folder);
        // Rewritten the same, as the hub does on every call, and dated later.
        std::fs::write(folder.join("ledger.json"), "{\"a\":1}").unwrap();
        std::fs::write(folder.join("lock"), "x").unwrap();
        for name in ["ledger.json", "lock"] {
            let file = std::fs::File::options()
                .write(true)
                .open(folder.join(name))
                .unwrap();
            let written = file.metadata().unwrap().modified().unwrap();
            file.set_modified(written + Duration::from_secs(1)).unwrap();
        }
        assert_eq!(contents(&folder), first);
        std::fs::write(folder.join("ledger.json"), "{\"a\":2}").unwrap();
        assert_ne!(contents(&folder), first);
    }

    #[test]
    fn a_pass_is_skipped_only_over_the_same_inputs_and_not_for_long() {
        let mut gate = Gate::default();
        assert!(!gate.unchanged(1));
        gate.ran(1);
        assert!(gate.unchanged(1));
        assert!(!gate.unchanged(2));
        gate.last = Some((1, Instant::now() - STALE));
        assert!(!gate.unchanged(1));
        gate.ran(1);
        gate.forget();
        assert!(!gate.unchanged(1));
        let mut cached = Cached::default();
        cached.put(7, Instant::now(), serde_json::json!({"tasks": []}));
        assert_eq!(cached.get(7), Some(serde_json::json!({"tasks": []})));
        assert_eq!(cached.get(8), None);
        cached.put(7, Instant::now() - STALE, serde_json::json!({}));
        assert_eq!(cached.get(7), None);
        cached.put(7, Instant::now(), serde_json::json!({}));
        cached.clear();
        assert_eq!(cached.get(7), None);
    }
}
