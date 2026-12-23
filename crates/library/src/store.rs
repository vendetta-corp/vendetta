//! Skills kept read-only by content hash: `ROOT/HEX/…`, files 0444 (0555 when
//! they run), folders 0555. A copy is written beside its place and renamed
//! into it, so a reader never sees half a skill; the same content is never
//! written twice.
use crate::files::{self, File};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub struct Store {
    root: PathBuf,
}

const TEMPORARY: &str = ".tmp-";

/// A temporary folder or file beside `place` is this old before a sweep takes it.
const STALE: std::time::Duration = std::time::Duration::from_secs(300);

fn file_mode(file: &File) -> u32 {
    if file.executable() { 0o555 } else { 0o444 }
}

/// Makes `path`'s whole tree writable, then removes it; a link goes, not what it leads to.
/// Nothing there is no failure.
pub fn remove_tree(path: &Path) -> Result<()> {
    fn open(path: &Path) {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.is_dir() {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
            if let Ok(entries) = std::fs::read_dir(path) {
                for entry in entries.flatten() {
                    open(&entry.path());
                }
            }
        }
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            open(path);
            std::fs::remove_dir_all(path).with_context(|| format!("Remove {}", path.display()))
        }
        Ok(_) => std::fs::remove_file(path).with_context(|| format!("Remove {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("Remove {}", path.display())),
    }
}

/// Unique per call, so two threads writing at once never share a folder.
fn temporary(beside: &Path, name: &str) -> PathBuf {
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    beside.join(format!("{TEMPORARY}{name}-{}-{call}", std::process::id()))
}

/// Writes `files` as a read-only tree at `at`, which must not exist; made in
/// a temporary folder beside it and renamed in.
fn write_tree(at: &Path, files: &[File]) -> Result<()> {
    let parent = at.parent().context("A skill's copy has a folder")?;
    std::fs::create_dir_all(parent)?;
    let partial = temporary(parent, "put");
    remove_tree(&partial)?;
    std::fs::create_dir(&partial)?;
    let written = (|| -> Result<()> {
        for file in files {
            let path = partial.join(&file.path);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&path, &file.bytes)?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(file_mode(file)))?;
        }
        seal(&partial)?;
        std::fs::rename(&partial, at)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = remove_tree(&partial);
    }
    written
}

/// Folders read-only, deepest first.
fn seal(folder: &Path) -> Result<()> {
    for entry in std::fs::read_dir(folder)?.flatten() {
        if entry.file_type()?.is_dir() {
            seal(&entry.path())?;
        }
    }
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555))?;
    Ok(())
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder of `hash`, present or not.
    pub fn path(&self, hash: &str) -> Result<PathBuf> {
        Ok(self.root.join(files::bare(hash)?))
    }

    pub fn has(&self, hash: &str) -> bool {
        self.path(hash).is_ok_and(|path| path.is_dir())
    }

    /// Keeps `files` under their hash, which must be `expect` when given:
    /// what a fetch was told to get is what it got.
    pub fn put(&self, files: &[File], expect: Option<&str>) -> Result<String> {
        files::check(files)?;
        let hash = files::hash(files);
        if let Some(expect) = expect {
            ensure!(hash == expect, "The files hash to {hash}, not {expect}");
        }
        if !self.has(&hash) {
            let at = self.path(&hash)?;
            if let Err(error) = write_tree(&at, files)
                && !at.is_dir()
            {
                return Err(error).context("Keeping a skill's copy");
            }
        }
        Ok(hash)
    }

    /// The files of `hash`, checked against it: a copy someone changed is no copy.
    pub fn read(&self, hash: &str) -> Result<Vec<File>> {
        let path = self.path(hash)?;
        ensure!(path.is_dir(), "{hash} is not in the store");
        let read = files::read_folder(&path)?;
        ensure!(
            files::hash(&read) == hash,
            "{hash}: the stored copy changed on disk"
        );
        Ok(read)
    }

    /// A read-only copy of `hash` at `dest` (absent), hard-linked from the
    /// store, or copied where a link cannot cross. Made beside `dest`, renamed in.
    pub fn link_into(&self, hash: &str, dest: &Path) -> Result<()> {
        let from = self.path(hash)?;
        ensure!(from.is_dir(), "{hash} is not in the store");
        if dest.exists() {
            bail!("{} exists", dest.display());
        }
        let parent = dest.parent().context("A copy has a folder")?;
        std::fs::create_dir_all(parent)?;
        let partial = temporary(parent, "link");
        remove_tree(&partial)?;
        let made = link_tree(&from, &partial).and_then(|()| {
            seal(&partial)?;
            std::fs::rename(&partial, dest).map_err(Into::into)
        });
        if made.is_err() {
            let _ = remove_tree(&partial);
        }
        made
    }

    /// Removes every copy not in `keep` (hashes), and stale temporaries.
    pub fn keep_only(&self, keep: &BTreeSet<String>) {
        sweep(&self.root, |name| {
            files::bare(&format!("sha256:{name}")).is_ok()
                && keep.contains(&format!("sha256:{name}"))
        });
    }
}

/// Removes entries of `root` the `keep` test does not name, and temporaries
/// left by a run that ended.
pub fn sweep(root: &Path, keep: impl Fn(&str) -> bool) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stale = name.starts_with(TEMPORARY);
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= STALE);
        if (stale && old) || (!stale && !keep(&name)) {
            let _ = remove_tree(&entry.path());
        }
    }
}

fn link_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)?.flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            link_tree(&entry.path(), &target)?;
        } else if std::fs::hard_link(entry.path(), &target).is_err() {
            std::fs::copy(entry.path(), &target)?;
            let mode = entry.metadata()?.permissions().mode() & 0o555;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    fn skill(text: &str) -> Vec<File> {
        vec![
            File {
                path: "SKILL.md".into(),
                mode: 0o644,
                bytes: text.as_bytes().to_vec(),
            },
            File {
                path: "bin/run".into(),
                mode: 0o755,
                bytes: b"#!/bin/sh\n".to_vec(),
            },
        ]
    }

    #[test]
    fn two_threads_putting_at_once_never_share_a_temporary_folder() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(Store::new(dir.path().join("store")));
        let names: Vec<_> = (0..8)
            .map(|index| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for round in 0..20 {
                        store
                            .put(&skill(&format!("skill {index} {round}")), None)
                            .unwrap();
                    }
                })
            })
            .collect();
        for thread in names {
            thread.join().unwrap();
        }
    }

    #[test]
    fn a_copy_is_read_only_once_and_read_back_whole() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        let hash = store.put(&skill("one"), None).unwrap();
        assert_eq!(store.put(&skill("one"), Some(&hash)).unwrap(), hash);
        assert!(store.put(&skill("one"), Some("sha256:00")).is_err());
        let path = store.path(&hash).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path.join("SKILL.md")), 0o444);
        assert_eq!(mode(&path.join("bin/run")), 0o555);
        assert_eq!(mode(&path.join("bin")), 0o555);
        assert_eq!(store.read(&hash).unwrap(), {
            let mut files = skill("one");
            files.sort_by(|a, b| a.path.cmp(&b.path));
            files
        });
        // Root writes whatever the mode says.
        let root = unsafe { libc::geteuid() } == 0;
        assert!(root || std::fs::write(path.join("SKILL.md"), "x").is_err());
    }

    #[test]
    fn a_target_copy_shares_the_stored_files_and_unkept_ones_go() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        let one = store.put(&skill("one"), None).unwrap();
        let two = store.put(&skill("two"), None).unwrap();
        let dest = dir.path().join("target/store/x");
        store.link_into(&one, &dest).unwrap();
        assert_eq!(
            std::fs::metadata(dest.join("SKILL.md")).unwrap().ino(),
            std::fs::metadata(store.path(&one).unwrap().join("SKILL.md"))
                .unwrap()
                .ino()
        );
        assert!(store.link_into(&one, &dest).is_err());
        store.keep_only(&BTreeSet::from([one.clone()]));
        assert!(store.has(&one) && !store.has(&two));
        remove_tree(&dest).unwrap();
        assert!(!dest.exists());
        assert!(store.has(&one));
    }
}
