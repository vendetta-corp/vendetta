//! Directory listings that keep a file a concurrent rename hid.
//!
//! Records are replaced by renaming a new file over the old one. A directory
//! listing that runs during the rename may miss the name entirely (btrfs does,
//! in large directories), so a record seen in the previous listing of the same
//! directory is looked up by its path before it is treated as gone.
//!
//! Since every record is replaced by a rename, a directory whose own inode,
//! modification and change times are as they were holds the same files with
//! the same metadata: [`list_reusing`] then answers from its last listing
//! instead of statting every file again. [`REUSE`] bounds that, for a file
//! whose time alone was set.

use std::{
    collections::{HashMap, HashSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime},
};

vendetta_instance::instance_local! {
    /// Each directory's files as its last listing returned them.
    static SEEN: LazyLock<Mutex<HashMap<PathBuf, HashSet<PathBuf>>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
}

/// How long a directory must have been left alone before its listing is
/// reused: its times come from a coarse clock, so a change within the same
/// tick as the listing could keep them.
const QUIET: Duration = Duration::from_millis(50);

/// The longest a listing is reused.
const REUSE: Duration = Duration::from_secs(60);

/// A directory's identity and times, which any rename, creation, or removal
/// in it changes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

/// Each directory's last listing that may be reused, by the caller's name.
type Reused = HashMap<(PathBuf, &'static str), (Stamp, Instant, Vec<(PathBuf, fs::Metadata)>)>;
vendetta_instance::instance_local! {
    static REUSED: LazyLock<Mutex<Reused>> = LazyLock::new(|| Mutex::new(HashMap::new()));
}

/// As [`list`], for a directory whose files are only ever replaced by a
/// rename: while the directory itself is unchanged, the last listing this
/// `site` made of it within [`REUSE`], without statting each file again.
/// A reused listing was filtered by its first caller's `keep`: every call at
/// one `site` passes the same filter.
pub fn list_reusing(
    dir: &Path,
    site: &'static str,
    keep: impl Fn(&Path) -> bool,
) -> Option<Vec<(PathBuf, fs::Metadata)>> {
    let metadata = fs::metadata(dir).ok()?;
    let stamp = Stamp {
        inode: metadata.ino(),
        modified: (metadata.mtime(), metadata.mtime_nsec()),
        changed: (metadata.ctime(), metadata.ctime_nsec()),
    };
    let key = (dir.to_owned(), site);
    if let Some((at, listed, files)) = REUSED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&key)
        && *at == stamp
        && listed.elapsed() < REUSE
    {
        return Some(files.clone());
    }
    // Before it is listed: a file added in the same tick as `metadata` may come after a slow listing.
    let quiet = metadata
        .modified()
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age >= QUIET);
    let files = list(dir, keep)?;
    let mut reused = REUSED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if quiet {
        reused.insert(key, (stamp, Instant::now(), files.clone()));
    } else {
        reused.remove(&key);
    }
    Some(files)
}

/// The files in `dir` that `keep` accepts, with their metadata (not followed
/// through links), including any the previous listing returned that this one
/// missed but which still exist. `None` when the directory cannot be read.
pub fn list(dir: &Path, keep: impl Fn(&Path) -> bool) -> Option<Vec<(PathBuf, fs::Metadata)>> {
    let listed: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| keep(path))
        .collect();
    let mut seen = SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous = seen.entry(dir.to_owned()).or_default();
    Some(complete(listed, previous, keep))
}

/// `listed`, plus each file of `previous` that `keep` accepts and `listed`
/// lacks but still exists; `previous` then holds what is returned in place of
/// what `keep` accepted, as other listings of the directory keep their own.
pub fn complete(
    listed: Vec<PathBuf>,
    previous: &mut HashSet<PathBuf>,
    keep: impl Fn(&Path) -> bool,
) -> Vec<(PathBuf, fs::Metadata)> {
    let names: HashSet<&PathBuf> = listed.iter().collect();
    let missed: Vec<PathBuf> = previous
        .iter()
        .filter(|path| keep(path) && !names.contains(path))
        .cloned()
        .collect();
    let found: Vec<(PathBuf, fs::Metadata)> = listed
        .into_iter()
        .chain(missed)
        .filter_map(|path| {
            let metadata = fs::symlink_metadata(&path).ok()?;
            Some((path, metadata))
        })
        .collect();
    previous.retain(|path| !keep(path));
    previous.extend(found.iter().map(|(path, _)| path.clone()));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_a_listing_missed_is_kept_until_it_is_really_gone() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let record = dir.path().join("record.json");
        fs::write(&record, b"{}").unwrap();
        let mut seen = HashSet::new();
        let all = |_: &Path| true;
        let first = complete(vec![record.clone()], &mut seen, all);
        assert_eq!(first.len(), 1);
        // A rename over it hid the name from this listing.
        fs::write(dir.path().join("record.tmp"), b"{\"new\":1}").unwrap();
        fs::rename(dir.path().join("record.tmp"), &record).unwrap();
        let missed = complete(Vec::new(), &mut seen, all);
        assert_eq!(missed.len(), 1);
        assert_eq!(missed[0].0, record);
        assert_eq!(fs::read(&missed[0].0).unwrap(), b"{\"new\":1}");
        // Removed: the next listing that misses it lets it go.
        fs::remove_file(&record).unwrap();
        assert!(complete(Vec::new(), &mut seen, all).is_empty());
        assert!(seen.is_empty());
    }

    #[test]
    fn an_unchanged_directory_s_listing_is_reused_and_a_rename_ends_that() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let json = |path: &Path| path.extension().is_some_and(|ext| ext == "json");
        fs::write(dir.path().join("a.json"), b"{}").unwrap();
        // Quiet for a while: changed longer than QUIET ago.
        fs::File::open(dir.path())
            .unwrap()
            .set_modified(std::time::SystemTime::now() - QUIET * 2)
            .unwrap();
        let first = list_reusing(dir.path(), "test", json).unwrap();
        assert_eq!(first.len(), 1);
        // Read from the last listing: the file's own change, which a writer
        // never makes in place, is not seen.
        fs::write(dir.path().join("a.json"), b"{\"changed\": 1}").unwrap();
        let again = list_reusing(dir.path(), "test", json).unwrap();
        assert_eq!(again[0].1.len(), first[0].1.len());
        // A record renamed over it changes the directory: listed afresh.
        fs::write(dir.path().join("a.tmp"), b"{\"renamed\": 22}").unwrap();
        fs::rename(dir.path().join("a.tmp"), dir.path().join("a.json")).unwrap();
        let renamed = list_reusing(dir.path(), "test", json).unwrap();
        // (The in-place change would show past REUSE as well.)
        assert_eq!(renamed[0].1.len(), 15);
        // Listed within the coarse clock's reach of a change, it is not kept.
        fs::write(dir.path().join("b.json"), b"{}").unwrap();
        assert_eq!(list_reusing(dir.path(), "test", json).unwrap().len(), 2);
        assert!(
            REUSED
                .lock()
                .unwrap()
                .get(&(dir.path().to_owned(), "test"))
                .is_none()
        );
    }

    #[test]
    fn listing_returns_what_the_directory_holds_once() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        fs::write(dir.path().join("a.json"), b"{}").unwrap();
        fs::write(dir.path().join("b.txt"), b"").unwrap();
        let json = |path: &Path| path.extension().is_some_and(|ext| ext == "json");
        let listed = list(dir.path(), json).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(list(dir.path(), json).unwrap().len(), 1);
        // Another filter on the same directory keeps to its own files.
        let text = |path: &Path| path.extension().is_some_and(|ext| ext == "txt");
        let mut seen: HashSet<PathBuf> = [dir.path().join("a.json")].into();
        let found = complete(Vec::new(), &mut seen, text);
        assert!(found.is_empty());
        assert!(seen.contains(&dir.path().join("a.json")));
    }
}
