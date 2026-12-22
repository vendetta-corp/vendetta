//! What the views read from the mirror, kept by the commit ids it was read
//! between: a diff's files and counts first, each file's patch only once a
//! page shows it, and a range's commits. All of it is immutable once read,
//! so it is never read again; the least recently used goes past a bound.

use crate::{
    diff::{self, File},
    git::{FileStat, Logged, Mirror},
};
use anyhow::Result;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
    time::Duration,
};

/// Diffs kept.
const SETS: usize = 24;
/// Commits whose counts are kept.
const NUMSTATS: usize = 20_000;
/// The longest a range's commit list takes, and the longest its counts take:
/// together below the plugin's 120 s heartbeat.
const RANGE_LIMIT: Duration = Duration::from_secs(45);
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
    commits: HashMap<(String, String), Rc<Vec<Logged>>>,
    counts: HashMap<(String, String), u32>,
    /// Each commit's lines added and removed, which never change.
    numstats: HashMap<String, (u32, u32)>,
    /// Commits whose counts were read from git.
    pub numstat_reads: usize,
    /// Commits whose counts are kept; zero is [`NUMSTATS`].
    pub numstat_cap: usize,
    /// Each tip's commits on no remote branch; forgotten when its repo is fetched.
    remote: HashMap<String, Rc<HashSet<String>>>,
}

impl Cache {
    #[cfg(test)]
    pub fn numstat_len(&self) -> usize {
        self.numstats.len()
    }

    fn cap(&self) -> usize {
        if self.numstat_cap == 0 {
            NUMSTATS
        } else {
            self.numstat_cap
        }
    }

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

    /// `from..to`'s commits, newest first, with authors.
    pub fn commits(&mut self, mirror: &Mirror, from: &str, to: &str) -> Result<Rc<Vec<Logged>>> {
        let key = (from.to_owned(), to.to_owned());
        if let Some(found) = self.commits.get(&key) {
            return Ok(found.clone());
        }
        let found = Rc::new(mirror.commit_list(from, to, RANGE_LIMIT)?);
        if self.commits.len() >= SETS {
            self.commits.clear();
        }
        self.commits.insert(key, found.clone());
        Ok(found)
    }

    /// The lines each of `commits` added and removed, in their order.
    pub fn line_counts(&mut self, mirror: &Mirror, commits: &[Logged]) -> Result<Vec<(u32, u32)>> {
        let unknown: Vec<String> = commits
            .iter()
            .filter(|c| !self.numstats.contains_key(&c.sha))
            .map(|c| c.sha.clone())
            .collect();
        let mut fresh = HashMap::new();
        if !unknown.is_empty() {
            self.numstat_reads += unknown.len();
            fresh = mirror.commit_counts(&unknown, RANGE_LIMIT)?;
        }
        let counts = commits
            .iter()
            .map(|c| fresh.get(&c.sha).or_else(|| self.numstats.get(&c.sha)))
            .map(|found| found.copied().unwrap_or_default())
            .collect();
        // Room for what was read, taken from commits these lack.
        let cap = self.cap();
        let need = (self.numstats.len() + fresh.len()).saturating_sub(cap);
        if need > 0 {
            let here: HashSet<&str> = commits.iter().map(|c| c.sha.as_str()).collect();
            let victims: Vec<String> = self
                .numstats
                .keys()
                .filter(|sha| !here.contains(sha.as_str()))
                .take(need)
                .cloned()
                .collect();
            for sha in victims {
                self.numstats.remove(&sha);
            }
        }
        for (sha, read) in fresh {
            if self.numstats.len() >= cap {
                break;
            }
            self.numstats.insert(sha, read);
        }
        Ok(counts)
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
