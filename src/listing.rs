//! Directory listings that keep a file a concurrent rename hid.
//!
//! Records are replaced by renaming a new file over the old one. A directory
//! listing that runs during the rename may miss the name entirely (btrfs does,
//! in large directories), so a record seen in the previous listing of the same
//! directory is looked up by its path before it is treated as gone.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

/// Each directory's files as its last listing returned them.
static SEEN: LazyLock<Mutex<HashMap<PathBuf, HashSet<PathBuf>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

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
        let dir = crate::test_support::tempdir().unwrap();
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
    fn listing_returns_what_the_directory_holds_once() {
        let dir = crate::test_support::tempdir().unwrap();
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
