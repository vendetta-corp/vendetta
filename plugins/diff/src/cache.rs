//! What the views read from the mirror, kept by the commit ids it was read
//! between: a diff's files and counts first, each file's patch only once a
//! page shows it, and a range's commits. All of it is immutable once read,
//! so it is never read again; the least recently used goes past a bound.

use crate::{
    diff::{self, File},
    git::{CommitStat, FileStat, Mirror},
};
use anyhow::Result;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
};

/// Diffs kept.
const SETS: usize = 24;
/// Lines of patches kept across them all.
const LINES: usize = 400_000;

/// One diff, `from..to`: its files at once, their patches as asked for.
pub struct DiffSet {
    pub files: Vec<FileStat>,
    pub generated: HashSet<String>,
    patches: HashMap<String, Rc<File>>,
    lines: usize,
}

impl DiffSet {
    pub fn patch(&self, path: &str) -> Option<Rc<File>> {
        self.patches.get(path).cloned()
    }
}

#[derive(Default)]
pub struct Cache {
    sets: HashMap<(String, String), DiffSet>,
    order: VecDeque<(String, String)>,
    commits: HashMap<(String, String), Rc<Vec<CommitStat>>>,
    counts: HashMap<(String, String), u32>,
    /// Each tip's commits on no remote branch; forgotten when its repo is fetched.
    remote: HashMap<String, Rc<HashSet<String>>>,
}

impl Cache {
    fn touch(&mut self, key: &(String, String)) {
        self.order.retain(|k| k != key);
        self.order.push_back(key.clone());
    }

    /// The diff `from..to`'s files and counts: no patch is read.
    pub fn set(&mut self, mirror: &Mirror, from: &str, to: &str) -> Result<&DiffSet> {
        let key = (from.to_owned(), to.to_owned());
        if !self.sets.contains_key(&key) {
            let files = mirror.file_stats(from, to)?;
            let paths: Vec<&str> = files
                .iter()
                .filter(|f| f.letter != 'D')
                .map(|f| f.path.as_str())
                .collect();
            let generated = mirror.generated(to, &paths).into_iter().collect();
            self.sets.insert(
                key.clone(),
                DiffSet {
                    files,
                    generated,
                    patches: HashMap::new(),
                    lines: 0,
                },
            );
            while self.order.len() >= SETS {
                if let Some(old) = self.order.pop_front() {
                    self.sets.remove(&old);
                }
            }
        }
        self.touch(&key);
        Ok(&self.sets[&key])
    }

    /// Reads, in one call, the patches of `paths` not read yet.
    pub fn load(
        &mut self,
        mirror: &Mirror,
        from: &str,
        to: &str,
        paths: &[&str],
    ) -> Result<&DiffSet> {
        self.set(mirror, from, to)?;
        let key = (from.to_owned(), to.to_owned());
        let set = self.sets.get_mut(&key).expect("just read");
        let missing: Vec<&str> = paths
            .iter()
            .copied()
            .filter(|path| !set.patches.contains_key(*path))
            .collect();
        if !missing.is_empty() {
            // A rename's patch needs its old path in the pathspec too.
            let mut spec: Vec<&str> = missing.clone();
            for file in &set.files {
                if let Some(old) = &file.old_path
                    && missing.contains(&file.path.as_str())
                {
                    spec.push(old);
                }
            }
            let text = mirror.patches(from, to, &spec)?;
            for file in diff::parse(&text) {
                set.lines += file.hunks.iter().map(|h| h.lines.len()).sum::<usize>();
                set.patches.insert(file.path.clone(), Rc::new(file));
            }
            // A file with no textual patch (binary, mode only) is read too.
            for path in missing {
                set.patches.entry(path.to_owned()).or_insert_with(|| {
                    Rc::new(File {
                        path: path.to_owned(),
                        old_path: None,
                        status: diff::Status::Modified,
                        add: 0,
                        del: 0,
                        hunks: Vec::new(),
                    })
                });
            }
        }
        self.trim(&key);
        Ok(&self.sets[&key])
    }

    /// Drops the oldest diffs' patches past the bound on lines kept.
    fn trim(&mut self, keep: &(String, String)) {
        let mut total: usize = self.sets.values().map(|s| s.lines).sum();
        for key in self.order.clone() {
            if total <= LINES {
                break;
            }
            if &key == keep {
                continue;
            }
            if let Some(set) = self.sets.get_mut(&key) {
                total -= set.lines;
                set.patches.clear();
                set.lines = 0;
            }
        }
    }

    /// `from..to`'s commits, newest first, with authors and counts.
    pub fn commits(
        &mut self,
        mirror: &Mirror,
        from: &str,
        to: &str,
    ) -> Result<Rc<Vec<CommitStat>>> {
        let key = (from.to_owned(), to.to_owned());
        if let Some(found) = self.commits.get(&key) {
            return Ok(found.clone());
        }
        let found = Rc::new(mirror.commit_stats(from, to)?);
        if self.commits.len() >= SETS {
            self.commits.clear();
        }
        self.commits.insert(key, found.clone());
        Ok(found)
    }

    /// How many commits `from..to` has.
    pub fn count(&mut self, mirror: &Mirror, from: &str, to: &str) -> Result<u32> {
        let key = (from.to_owned(), to.to_owned());
        if let Some(count) = self.counts.get(&key) {
            return Ok(*count);
        }
        let count = mirror.count(from, to)?;
        if self.counts.len() >= 256 {
            self.counts.clear();
        }
        self.counts.insert(key, count);
        Ok(count)
    }

    /// `tip`'s commits on no remote branch.
    pub fn not_on_remote(&mut self, mirror: &Mirror, tip: &str) -> Result<Rc<HashSet<String>>> {
        if let Some(found) = self.remote.get(tip) {
            return Ok(found.clone());
        }
        let found = Rc::new(mirror.not_on_remote(tip)?);
        self.remote.insert(tip.to_owned(), found.clone());
        Ok(found)
    }

    /// A fetch moved remote branches: what is on them is read again.
    pub fn fetched(&mut self) {
        self.remote.clear();
    }
}
