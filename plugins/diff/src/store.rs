//! Changes as the plugin keeps them (`<state>/diff/changes.json`): titled
//! views of one branch against a base, each tip they saw a revision pinned
//! in the mirror, whether and how they reached the base, and the anchors
//! and states of the owner's comments (never their text, which lives in the
//! owning agent's transcript).

use crate::git::{Commit, Mirror};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Open,
    Merged,
    Closed,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    /// The repo's common directory.
    pub common: PathBuf,
    /// The work tree the change was opened in.
    pub top: PathBuf,
    /// Its `origin`'s web page; empty for an `origin` with none.
    #[serde(default)]
    pub remote: Option<String>,
    /// The sandbox whose clone it is: its work tree is not read here.
    #[serde(default)]
    pub sandbox: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRecord {
    pub sha: String,
    #[serde(default)]
    pub patch_id: String,
    pub subject: String,
    pub time_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub n: u32,
    pub tip: String,
    pub merge_base: String,
    pub base_tip: String,
    /// Its newest commits, oldest first: at most [`KEPT`].
    pub commits: Vec<CommitRecord>,
    /// How many commits it had, kept or not.
    #[serde(default)]
    pub count: u32,
    pub seen_ms: i64,
    #[serde(default)]
    pub add: u32,
    #[serde(default)]
    pub del: u32,
    #[serde(default)]
    pub files: u32,
}

/// The commits the latest revision keeps a record of: a branch cut from
/// long-gone history can hold thousands. Earlier revisions keep only their
/// count; their commits read from the mirror.
pub const KEPT: usize = if cfg!(test) { 4 } else { 100 };

impl Revision {
    pub fn commit_count(&self) -> u32 {
        self.count
            .max(u32::try_from(self.commits.len()).unwrap_or(u32::MAX))
    }

    /// Whether its records hold every one of its commits.
    pub fn whole(&self) -> bool {
        self.commit_count() as usize == self.commits.len()
    }

    /// Drops the records past the newest `keep`, counting them.
    fn keep(&mut self, keep: usize) {
        self.count = self.commit_count();
        let extra = self.commits.len().saturating_sub(keep);
        self.commits.drain(..extra);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merged {
    /// `ancestor`, `rebased`, `squashed`, or `partial`.
    pub how: String,
    pub at_ms: i64,
    /// Commits in the base for `partial`.
    #[serde(default)]
    pub landed: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentState {
    #[default]
    Open,
    Addressed,
}

/// Where one of the owner's marks was, and what became of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    /// The owner's message (its history key) and the mark's number in it.
    pub message: String,
    pub mark: u32,
    pub rev: u32,
    pub path: String,
    /// `new` or `old`, with the line's number on that side; none for the file.
    #[serde(default)]
    pub side: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
    pub state: CommentState,
    pub sent_ms: i64,
    /// The marked line's content, which places it on later code.
    #[serde(default)]
    pub line_hash: Option<String>,
    /// Made on this commit's page (its full id).
    #[serde(default)]
    pub commit: Option<String>,
    /// Made on the Uncommitted view: HEAD then, and the marked hunk. Its `rev`
    /// stays 0 until a revision's diff holds its line.
    #[serde(default)]
    pub work: Option<WorkAnchor>,
    /// Committed changed: the revision it moved to no longer had its line.
    #[serde(default)]
    pub outdated: bool,
}

/// Where an uncommitted comment was made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkAnchor {
    pub head: String,
    pub hunk: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub id: String,
    pub title: String,
    pub repo: Repo,
    /// The branch it follows; none for a fixed range.
    #[serde(default)]
    pub branch: Option<String>,
    pub base: String,
    /// A fixed range `from..to`, which never moves.
    #[serde(default)]
    pub range: Option<(String, String)>,
    /// The owning conversation, and its title and project as last seen.
    pub owner: String,
    #[serde(default)]
    pub owner_title: String,
    #[serde(default)]
    pub project: String,
    pub created_ms: i64,
    #[serde(default)]
    pub closed_ms: Option<i64>,
    #[serde(default)]
    pub state: State,
    #[serde(default)]
    pub revisions: Vec<Revision>,
    #[serde(default)]
    pub merged: Option<Merged>,
    /// The repo has no branch of its name; of a deleted chat's open change, no
    /// branch at all holds its work ([`Change::fate`]).
    #[serde(default)]
    pub branch_gone: bool,
    /// Its chat's deletion was seen and acted on: never again on its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat_deleted: bool,
    #[serde(default)]
    pub pr: Option<Pr>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    /// When anything about it last moved.
    #[serde(default)]
    pub active_ms: i64,
    /// The tip and base it was last checked merged at: unmoved, it is not
    /// checked again, after a restart too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<(String, String)>,
    /// Reading it failed: when it is tried again.
    #[serde(skip)]
    pub wait: Option<Wait>,
    /// How it was last judged; none since the plugin started.
    #[serde(skip)]
    pub judged: Option<Judged>,
}

/// The rule a change's state and `branch_gone` come from: they say nothing by another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Judged {
    /// As a deleted chat's, not a live one's ([`Change::fate`]).
    deleted: bool,
    /// What a deleted chat's was judged by ([`Change::grounds`]); none when that is
    /// not known, or it is to be judged again.
    grounds: Option<String>,
}

/// A change put off after reading it failed; a restart tries it at once.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd)]
pub struct Wait {
    tries: u32,
    pub until_ms: i64,
    /// What the merged check said; none when it did not get that far.
    check: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pr {
    pub url: String,
    pub number: u64,
    pub state: String,
    pub checked_ms: i64,
}

impl Change {
    /// The latest revision keeps its newest [`KEPT`] commits, earlier ones none.
    fn keep(&mut self) {
        let last = self.revisions.len().saturating_sub(1);
        for (i, revision) in self.revisions.iter_mut().enumerate() {
            revision.keep(if i == last { KEPT } else { 0 });
        }
    }

    pub fn latest(&self) -> Option<&Revision> {
        self.revisions.last()
    }

    pub fn revision(&self, n: u32) -> Option<&Revision> {
        self.revisions.iter().find(|revision| revision.n == n)
    }

    pub fn open_comments(&self) -> usize {
        self.comments
            .iter()
            .filter(|comment| comment.state == CommentState::Open)
            .count()
    }

    /// The ref its base is read from in the mirror: the repo's own branch,
    /// else `origin`'s.
    pub fn base_ref(&self, mirror: &Mirror) -> Option<String> {
        [
            format!("refs/heads/{}", self.base),
            format!("refs/remotes/origin/{}", self.base),
        ]
        .into_iter()
        .find(|reference| mirror.tip(reference).is_some())
    }

    /// Whether no branch of its name is left, by the mirror's last fetch; a
    /// fixed range has none to go.
    pub fn unnamed(&self, mirror: &Mirror) -> bool {
        self.range.is_none()
            && self
                .branch
                .as_ref()
                .is_some_and(|branch| mirror.unnamed(branch))
    }

    /// The newest revision that has commits: what a deleted chat's change is judged by,
    /// as its branch may have been reset to the base, or moved on with it, after.
    pub fn worked(&self) -> Option<&Revision> {
        self.revisions
            .iter()
            .rev()
            .find(|revision| revision.commit_count() > 0)
    }

    /// What became of its work: the one place that says so.
    ///
    /// A chat that is there shows what its branch is now: the latest revision, against the
    /// base it is read from, gone once the repo has no branch of its name (`named`). Nobody is
    /// left to say more of a deleted chat's, and closing it is for good: its newest work is
    /// also merged when `origin`'s base has it, and gone only when no branch holds it.
    fn fate(
        &mut self,
        mirror: &mut Mirror,
        base_tip: &str,
        named: bool,
        deleted: bool,
        now: i64,
    ) -> Result<Fate> {
        let work = if deleted {
            self.worked()
        } else {
            self.latest()
        };
        let work = work.cloned();
        let mut bases = vec![base_tip.to_owned()];
        if deleted {
            let origin = mirror.tip(&format!("refs/remotes/origin/{}", self.base));
            bases.extend(origin.filter(|tip| tip != base_tip));
        }
        if self.state != State::Closed
            && let Some(work) = &work
        {
            let pair = Some((work.tip.clone(), bases.join(" ")));
            if self.checked != pair {
                // Checked against one of these bases before, it has not landed there.
                let known: Vec<&str> = match &self.checked {
                    Some((tip, bases))
                        if deleted && *tip == work.tip && self.state == State::Open =>
                    {
                        bases.split(' ').collect()
                    }
                    _ => Vec::new(),
                };
                let all = bases.len();
                bases.retain(|base| !known.contains(&base.as_str()));
                let found = self.landed(mirror, work, &bases, now)?;
                self.land(found, bases.len() < all, now);
                self.checked = pair;
            }
        }
        if self.state == State::Merged {
            return Ok(Fate::Merged);
        }
        let gone = if deleted {
            self.unnamed(mirror)
                && match &work {
                    Some(work) => mirror.on_no_branch(&work.tip)?,
                    None => true,
                }
        } else {
            !named
        };
        Ok(if gone { Fate::Gone } else { Fate::Held })
    }

    /// Whether `work` reached one of `bases`, and how. Whether they hold its tip is one
    /// small call each, made even while the rest is put off after it failed.
    fn landed(
        &self,
        mirror: &mut Mirror,
        work: &Revision,
        bases: &[String],
        now: i64,
    ) -> Result<Option<(&'static str, u32)>> {
        if work.commit_count() == 0 {
            return Ok(None);
        }
        for base in bases {
            if mirror.is_ancestor(&work.tip, base)? {
                return Ok(Some(("ancestor", work.commit_count())));
            }
        }
        if let Some(error) = self.put_off(now).and_then(|wait| wait.check.as_ref()) {
            bail!("{error}");
        }
        let mut work = work.clone();
        if work.commits.is_empty() {
            // An earlier revision, which keeps only their count.
            (work.commits, _) = records(mirror, &work.merge_base, &work.tip)?;
        }
        let mut partly = None;
        for base in bases {
            match merged(mirror, &work, base)? {
                Some(("partial", found)) => {
                    partly = partly.max(Some(found));
                }
                Some(whole) => return Ok(Some(whole)),
                None => {}
            }
        }
        Ok(partly.map(|found| ("partial", found)))
    }

    /// Takes what a check found; `kept` when it left out a base checked before,
    /// whose part still counts.
    fn land(&mut self, found: Option<(&'static str, u32)>, kept: bool, now: i64) {
        match found {
            Some((how, landed)) if how != "partial" => {
                if self.merged.as_ref().is_none_or(|m| m.how != how) {
                    self.merged = Some(Merged {
                        how: how.into(),
                        at_ms: now,
                        landed,
                    });
                }
                self.state = State::Merged;
            }
            Some((how, landed)) => {
                let before = self.merged.as_ref();
                self.merged = Some(Merged {
                    how: how.into(),
                    at_ms: before.map_or(now, |m| m.at_ms),
                    landed: before
                        .filter(|_| kept)
                        .map_or(landed, |m| m.landed.max(landed)),
                });
                self.state = State::Open;
            }
            None if kept => {}
            // A pull request the forge merged stays merged.
            None if self.merged.as_ref().is_some_and(|m| m.how == "pr") => {}
            None => {
                self.merged = None;
                self.state = State::Open;
            }
        }
    }

    /// What a deleted chat's change was last judged by, but for its revisions: where its
    /// branch and the bases are, and whether any branch holds its work. While this stays
    /// as it was so does its fate, and once the repo is fetched it costs no git call.
    fn grounds(&self, mirror: &mut Mirror) -> Result<String> {
        let heads = |name: &str| mirror.tip(&format!("refs/heads/{name}"));
        let branch = self.branch.as_deref().and_then(heads);
        let base = heads(&self.base);
        let origin = mirror.tip(&format!("refs/remotes/origin/{}", self.base));
        let loose = self.unnamed(mirror)
            && match self.worked() {
                Some(work) => mirror.on_no_branch(&work.tip)?,
                None => true,
            };
        Ok(format!("{branch:?} {base:?} {origin:?} {loose}"))
    }

    /// Whether, by the mirror's last fetch, a deleted chat's change is still as it was judged.
    pub fn stands(&self, mirror: &mut Mirror) -> bool {
        self.judged
            .as_ref()
            .filter(|judged| judged.deleted)
            .and_then(|judged| judged.grounds.as_ref())
            .is_some_and(|grounds| self.grounds(mirror).is_ok_and(|now| now == *grounds))
    }

    /// Its chat is deleted, or there again: whether what it says was judged by the other
    /// rule, and is to be read again. Said once; a deleted chat's branch is then not
    /// known gone until it is. One not judged since the start counts as a live one's.
    pub fn now_deleted(&mut self, deleted: bool) -> bool {
        if self.judged.as_ref().is_some_and(|judged| judged.deleted) == deleted {
            return false;
        }
        if deleted {
            self.unknown();
        } else {
            self.judged = None;
        }
        true
    }

    /// It cannot be told whether a deleted chat's branch is gone, so it is not said to be.
    pub fn unknown(&mut self) {
        self.branch_gone = false;
        self.judged = Some(Judged {
            deleted: true,
            grounds: None,
        });
    }

    /// Reading it failed, and it is not to be tried again yet.
    pub fn put_off(&self, now: i64) -> Option<&Wait> {
        self.wait.as_ref().filter(|wait| now < wait.until_ms)
    }

    /// Puts it off after a failure, each time for longer: a repo that always
    /// fails costs a try a day.
    pub fn wait_after(&mut self, now: i64, check: Option<String>) {
        let tries = self.wait.as_ref().map_or(0, |wait| wait.tries + 1);
        let minutes = (1_i64 << tries.min(11)).min(24 * 60);
        self.wait = Some(Wait {
            tries,
            until_ms: now + minutes * 60_000,
            check,
        });
    }

    /// Closes it: its branch, work tree and commits stay as they are.
    pub fn close(&mut self, now: i64) {
        self.state = State::Closed;
        self.closed_ms = Some(now);
        self.active_ms = now;
    }

    /// Reads the branch again: a new revision when its tip moved, pinned in
    /// the mirror, and what became of it, by whether its chat was deleted
    /// ([`Self::fate`]). Whether anything changed.
    pub fn refresh(&mut self, mirror: &mut Mirror, deleted: bool, now: i64) -> Result<bool> {
        let read = self.read(mirror, deleted, now);
        if deleted && read.is_err() {
            self.unknown();
        } else {
            let grounds = deleted.then(|| self.grounds(mirror).ok()).flatten();
            self.judged = Some(Judged { deleted, grounds });
        }
        read
    }

    fn read(&mut self, mirror: &mut Mirror, deleted: bool, now: i64) -> Result<bool> {
        let before = (
            self.revisions.len(),
            self.merged.clone(),
            self.state,
            self.branch_gone,
        );
        // A merged change stays as it landed, browsable from its pinned revisions:
        // its branch or base may be long gone, so nothing more is read of it until
        // its branch moves again.
        if self.state == State::Merged {
            let tip = match (&self.range, &self.branch) {
                (None, Some(branch)) => mirror.tip(&format!("refs/heads/{branch}")),
                _ => None,
            };
            let moved = tip
                .as_ref()
                .is_some_and(|tip| self.latest().is_none_or(|latest| &latest.tip != tip));
            if !moved {
                let gone = tip.is_none() && self.range.is_none();
                let changed = self.branch_gone != gone;
                self.branch_gone = gone;
                return Ok(changed);
            }
        }
        let base_ref = self
            .base_ref(mirror)
            .with_context(|| format!("No base branch {}", self.base))?;
        let base_tip = mirror.tip(&base_ref).context("No base commit")?;
        let tip = match (&self.range, &self.branch) {
            (Some((_, to)), _) => Some(to.clone()),
            (None, Some(branch)) => mirror.tip(&format!("refs/heads/{branch}")),
            (None, None) => None,
        };
        let named = tip.is_some();
        // A live chat's shows this whatever the merged check below comes to.
        self.branch_gone = !named;
        if let Some(tip) = tip
            && self.latest().is_none_or(|latest| latest.tip != tip)
        {
            let merge_base = match &self.range {
                Some((from, _)) => from.clone(),
                None => mirror.merge_base(&base_tip, &tip)?,
            };
            let (commits, count) = records(mirror, &merge_base, &tip)?;
            let n = self.latest().map_or(1, |latest| latest.n + 1);
            // Counts only: no patch is read here.
            let stat = mirror.file_stats(&merge_base, &tip)?;
            mirror.pin(&format!("{}/r{n}", self.id), &tip)?;
            self.revisions.push(Revision {
                n,
                tip,
                merge_base,
                base_tip: base_tip.clone(),
                commits,
                count,
                seen_ms: now,
                add: stat.iter().map(|file| file.add).sum(),
                del: stat.iter().map(|file| file.del).sum(),
                files: u32::try_from(stat.len()).unwrap_or(u32::MAX),
            });
            self.keep();
        }
        match self.fate(mirror, &base_tip, named, deleted, now) {
            Ok(fate) => {
                self.wait = None;
                self.branch_gone = match fate {
                    Fate::Merged => !named,
                    Fate::Held => false,
                    Fate::Gone => true,
                };
            }
            Err(error) => {
                // One put off already says so again, until its time comes.
                if self.put_off(now).is_none_or(|wait| wait.check.is_none()) {
                    self.wait_after(now, Some(format!("{error:#}")));
                }
                return Err(error);
            }
        }
        let changed = before
            != (
                self.revisions.len(),
                self.merged.clone(),
                self.state,
                self.branch_gone,
            );
        if changed {
            self.active_ms = now;
        }
        Ok(changed)
    }
}

/// What became of a change's work: the base has it, a branch still does, or none.
enum Fate {
    Merged,
    Held,
    Gone,
}

/// The records of `from..to`'s newest [`KEPT`] commits, and how many it has.
fn records(mirror: &mut Mirror, from: &str, to: &str) -> Result<(Vec<CommitRecord>, u32)> {
    let mut commits: Vec<Commit> = mirror.commits(from, to)?;
    let count = u32::try_from(commits.len()).unwrap_or(u32::MAX);
    commits.drain(..commits.len().saturating_sub(KEPT));
    let ids = mirror.patch_ids(&commits.iter().map(|c| c.sha.clone()).collect::<Vec<_>>())?;
    let records = commits.into_iter().map(|commit| CommitRecord {
        patch_id: ids.get(&commit.sha).cloned().unwrap_or_default(),
        sha: commit.sha,
        subject: commit.subject,
        time_ms: commit.time_ms,
    });
    Ok((records.collect(), count))
}

/// Whether a revision reached the base, and how: its tip is in the base
/// (merged or fast-forwarded), every commit's patch is (rebased or
/// cherry-picked; some: `partial`), or merging it adds nothing (squashed).
fn merged(
    mirror: &mut Mirror,
    revision: &Revision,
    base_tip: &str,
) -> Result<Option<(&'static str, u32)>> {
    if revision.commits.is_empty() {
        return Ok(None);
    }
    if mirror.is_ancestor(&revision.tip, base_tip)? {
        return Ok(Some(("ancestor", revision.commit_count())));
    }
    let landed: Vec<String> = mirror
        .commits(&revision.merge_base, base_tip)?
        .into_iter()
        .map(|commit| commit.sha)
        .collect();
    let in_base: HashSet<String> = mirror.patch_ids(&landed)?.into_values().collect();
    let found = revision
        .commits
        .iter()
        .filter(|commit| !commit.patch_id.is_empty() && in_base.contains(&commit.patch_id))
        .count() as u32;
    if found == revision.commit_count() {
        return Ok(Some(("rebased", found)));
    }
    if mirror.content_in(&revision.tip, base_tip)? {
        return Ok(Some(("squashed", revision.commit_count())));
    }
    Ok((found > 0).then_some(("partial", found)))
}

#[derive(Default, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub changes: BTreeMap<String, Change>,
    /// Deletions were read before: the first read only marks the changes whose
    /// chat was already deleted, which the owner closes together.
    #[serde(default)]
    pub deletions_read: bool,
}

impl Store {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let mut store: Self = serde_json::from_slice(&bytes)
                    .with_context(|| format!("Reading {}", path.display()))?;
                store.changes.values_mut().for_each(Change::keep);
                Ok(store)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    /// Written whole, through a temporary file, so a crash leaves the old.
    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().context("No state folder")?;
        std::fs::create_dir_all(dir)?;
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&temporary, path)?;
        Ok(())
    }

    /// A new change's id: eight hex digits not in use.
    pub fn new_id(&self, seed: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut salt = 0u32;
        loop {
            let digest = Sha256::digest(format!("{seed}\n{salt}"));
            let id: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
            if !self.changes.contains_key(&id) {
                return id;
            }
            salt += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn commit(dir: &Path, file: &str, text: &str, message: &str) {
        std::fs::write(dir.join(file), text).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-q", "-m", message]);
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        repo: PathBuf,
        mirror: Mirror,
        change: Change,
    }

    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        commit(&repo, "a.txt", "one\n", "start");
        git(&repo, &["checkout", "-q", "-b", "feature"]);
        commit(&repo, "a.txt", "one\ntwo\n", "add two");
        commit(&repo, "b.txt", "bee\n", "add b");
        let common = crate::git::place(&repo).unwrap().common;
        let mut mirror = Mirror::open(&temp.path().join("mirrors"), &common).unwrap();
        mirror.fetch(&common).unwrap();
        let change = Change {
            id: "abcd1234".into(),
            title: "Feature".into(),
            repo: Repo {
                common,
                top: repo.clone(),
                remote: None,
                sandbox: None,
            },
            branch: Some("feature".into()),
            base: "main".into(),
            range: None,
            owner: "k1".into(),
            owner_title: String::new(),
            project: "p".into(),
            created_ms: 0,
            closed_ms: None,
            state: State::Open,
            revisions: Vec::new(),
            merged: None,
            branch_gone: false,
            chat_deleted: false,
            pr: None,
            comments: Vec::new(),
            active_ms: 0,
            checked: None,
            wait: None,
            judged: None,
        };
        Fixture {
            _temp: temp,
            repo,
            mirror,
            change,
        }
    }

    impl Fixture {
        fn read(&mut self) -> bool {
            self.mirror.fetch(&self.change.repo.common).unwrap();
            self.change.refresh(&mut self.mirror, false, 1).unwrap()
        }
    }

    #[test]
    fn a_store_keeps_the_latest_revisions_newest_commits_and_every_count_on_load() {
        let f = fixture();
        let mut change = f.change.clone();
        let total = KEPT + 3;
        change.revisions.push(Revision {
            n: 1,
            tip: "t".into(),
            merge_base: "m".into(),
            base_tip: "b".into(),
            commits: (0..total)
                .map(|i| CommitRecord {
                    sha: format!("{i}"),
                    patch_id: String::new(),
                    subject: format!("Step {i}"),
                    time_ms: 0,
                })
                .collect(),
            count: 0,
            seen_ms: 0,
            add: 0,
            del: 0,
            files: 0,
        });
        let mut second = change.revisions[0].clone();
        second.n = 2;
        change.revisions.push(second);
        let mut store = Store::default();
        store.changes.insert(change.id.clone(), change);
        let path = f._temp.path().join("changes.json");
        store.save(&path).unwrap();
        let loaded = Store::load(&path).unwrap();
        let first = &loaded.changes["abcd1234"].revisions[0];
        assert!(first.commits.is_empty());
        assert_eq!(first.commit_count() as usize, total);
        let revision = loaded.changes["abcd1234"].latest().unwrap();
        assert_eq!(revision.commits.len(), KEPT);
        assert_eq!(revision.commits[0].subject, "Step 3");
        assert_eq!(revision.commit_count() as usize, total);
        assert!(!revision.whole());
    }

    #[test]
    fn a_rewrite_is_the_next_revision_and_the_first_stays_pinned() {
        let mut f = fixture();
        assert!(f.read());
        let first = f.change.latest().unwrap().clone();
        assert_eq!(first.commits.len(), 2);
        assert_eq!((first.add, first.del, first.files), (2, 0, 2));
        assert!(!f.read(), "nothing moved");
        // Amend the last commit: a rewrite.
        std::fs::write(f.repo.join("b.txt"), "bees\n").unwrap();
        git(
            &f.repo,
            &["commit", "-q", "-a", "--amend", "-m", "add bees"],
        );
        assert!(f.read());
        assert_eq!(f.change.latest().unwrap().n, 2);
        // The branch goes; both revisions stay readable from their pins.
        git(&f.repo, &["checkout", "-q", "main"]);
        git(&f.repo, &["branch", "-q", "-D", "feature"]);
        f.read();
        assert!(f.change.branch_gone);
        assert_eq!(f.change.state, State::Open);
        assert!(f.mirror.resolve(&first.tip).is_some());
        assert!(
            f.mirror
                .diff(&first.merge_base, &first.tip, None)
                .unwrap()
                .contains("+two")
        );
    }

    #[test]
    fn merged_by_merge_rebase_squash_and_partly() {
        // A fast-forward.
        let mut f = fixture();
        f.read();
        git(&f.repo, &["checkout", "-q", "main"]);
        git(&f.repo, &["merge", "-q", "--ff-only", "feature"]);
        f.read();
        assert_eq!(f.change.state, State::Merged);
        assert_eq!(f.change.merged.as_ref().unwrap().how, "ancestor");

        // Cherry-picked onto a moved base: rebased.
        let mut f = fixture();
        f.read();
        git(&f.repo, &["checkout", "-q", "main"]);
        commit(&f.repo, "c.txt", "sea\n", "elsewhere");
        let shas = git(&f.repo, &["rev-list", "--reverse", "main..feature"]);
        for sha in shas.lines() {
            git(&f.repo, &["cherry-pick", sha]);
        }
        f.read();
        assert_eq!(f.change.merged.as_ref().unwrap().how, "rebased");

        // One of two commits picked: partly.
        let mut f = fixture();
        f.read();
        git(&f.repo, &["checkout", "-q", "main"]);
        commit(&f.repo, "c.txt", "sea\n", "elsewhere");
        let first = git(&f.repo, &["rev-list", "--reverse", "main..feature"]);
        git(&f.repo, &["cherry-pick", first.lines().next().unwrap()]);
        f.read();
        let merged = f.change.merged.clone().unwrap();
        assert_eq!((merged.how.as_str(), merged.landed), ("partial", 1));
        assert_eq!(f.change.state, State::Open);

        // Squashed into one commit on a moved base.
        let mut f = fixture();
        f.read();
        git(&f.repo, &["checkout", "-q", "main"]);
        commit(&f.repo, "c.txt", "sea\n", "elsewhere");
        git(&f.repo, &["merge", "-q", "--squash", "feature"]);
        git(&f.repo, &["commit", "-q", "-m", "Feature, squashed"]);
        f.read();
        assert_eq!(f.change.merged.as_ref().unwrap().how, "squashed");

        // Unmerged work stays open.
        let mut f = fixture();
        f.read();
        assert_eq!(f.change.merged, None);
    }

    #[test]
    fn a_merged_check_that_fails_is_tried_again_later_not_each_time() {
        let mut f = fixture();
        f.read();
        git(&f.repo, &["checkout", "-q", "main"]);
        git(&f.repo, &["merge", "-q", "--squash", "feature"]);
        git(&f.repo, &["commit", "-q", "-m", "Feature, squashed"]);
        f.mirror.fetch(&f.change.repo.common).unwrap();
        let before = f.change.checked.clone();
        let latest = f.change.revisions.last_mut().unwrap();
        let fork = std::mem::replace(&mut latest.merge_base, "0".repeat(40));
        let failed = f
            .change
            .refresh(&mut f.mirror, false, 2)
            .unwrap_err()
            .to_string();
        assert_eq!(f.change.checked, before, "it was not checked");
        // It could be read now, but its time has not come: it says the same.
        f.change.revisions.last_mut().unwrap().merge_base = fork;
        let again = f
            .change
            .refresh(&mut f.mirror, false, 3)
            .unwrap_err()
            .to_string();
        assert_eq!((again, f.change.state), (failed, State::Open));
        let until = f.change.wait.as_ref().unwrap().until_ms;
        assert!(f.change.refresh(&mut f.mirror, false, until).unwrap());
        assert_eq!((f.change.state, &f.change.wait), (State::Merged, &None));
    }

    #[test]
    fn a_live_chat_s_branch_shows_as_gone_though_its_check_fails() {
        let mut f = fixture();
        f.read();
        git(&f.repo, &["checkout", "-q", "main"]);
        commit(&f.repo, "c.txt", "sea\n", "elsewhere");
        f.mirror.fetch(&f.change.repo.common).unwrap();
        f.change.revisions.last_mut().unwrap().merge_base = "0".repeat(40);
        assert!(f.change.refresh(&mut f.mirror, false, 2).is_err());
        assert!(!f.change.branch_gone);
        git(&f.repo, &["branch", "-q", "-D", "feature"]);
        f.mirror.fetch(&f.change.repo.common).unwrap();
        assert!(f.change.refresh(&mut f.mirror, false, 3).is_err());
        assert!(f.change.branch_gone);
    }

    #[test]
    fn a_plain_merge_is_seen_while_a_failed_check_waits() {
        let mut f = fixture();
        f.read();
        git(&f.repo, &["checkout", "-q", "main"]);
        commit(&f.repo, "c.txt", "sea\n", "elsewhere");
        f.mirror.fetch(&f.change.repo.common).unwrap();
        let latest = f.change.revisions.last_mut().unwrap();
        latest.merge_base = "0".repeat(40);
        assert!(f.change.refresh(&mut f.mirror, false, 2).is_err());
        git(
            &f.repo,
            &["merge", "-q", "--no-ff", "-m", "Merge", "feature"],
        );
        f.mirror.fetch(&f.change.repo.common).unwrap();
        assert!(f.change.put_off(3).is_some());
        assert!(f.change.refresh(&mut f.mirror, false, 3).unwrap());
        assert_eq!((f.change.state, &f.change.wait), (State::Merged, &None));
    }

    #[test]
    fn a_merged_change_whose_branch_and_base_are_gone_reads_quietly_from_its_pins() {
        let mut f = fixture();
        f.read();
        git(&f.repo, &["checkout", "-q", "main"]);
        git(&f.repo, &["merge", "-q", "--ff-only", "feature"]);
        f.read();
        assert_eq!(f.change.state, State::Merged);
        // The branch deleted, and the base renamed away: nothing to read, no error.
        git(&f.repo, &["checkout", "-q", "--detach"]);
        git(&f.repo, &["branch", "-q", "-D", "feature"]);
        git(&f.repo, &["branch", "-q", "-m", "main", "trunk"]);
        f.mirror.fetch(&f.change.repo.common).unwrap();
        assert!(
            f.change.refresh(&mut f.mirror, false, 2).unwrap(),
            "its branch is now gone"
        );
        assert!(f.change.branch_gone);
        assert!(
            !f.change.refresh(&mut f.mirror, false, 3).unwrap(),
            "and again, nothing"
        );
        assert_eq!(f.change.state, State::Merged);
        assert_eq!(f.change.revisions.len(), 1, "its revision stays pinned");
        // An open change on that base says why, as before.
        let mut open = f.change.clone();
        open.state = State::Open;
        open.id = "open1234".into();
        assert!(open.refresh(&mut f.mirror, false, 4).is_err());
    }

    #[test]
    fn reading_a_repo_runs_none_of_its_hooks_or_monitors() {
        let mut f = fixture();
        let witness = f.repo.parent().unwrap().join("ran");
        let script = f.repo.parent().unwrap().join("hook.sh");
        std::fs::write(&script, format!("#!/bin/sh\ntouch {}\n", witness.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(
            &f.repo,
            &["config", "core.fsmonitor", &script.to_string_lossy()],
        );
        git(
            &f.repo,
            &[
                "config",
                "uploadpack.packObjectsHook",
                &script.to_string_lossy(),
            ],
        );
        for hook in ["post-checkout", "reference-transaction", "pre-push"] {
            let path = f.repo.join(".git/hooks").join(hook);
            std::fs::copy(&script, &path).unwrap();
        }
        commit(&f.repo, "d.txt", "dee\n", "more");
        let _ = std::fs::remove_file(&witness);
        crate::git::place(&f.repo).unwrap();
        f.mirror.fetch(&f.change.repo.common).unwrap();
        assert!(!witness.exists(), "a hook ran");
    }

    fn loose(mirror: &Mirror) -> usize {
        std::fs::read_dir(mirror.dir.join("objects"))
            .unwrap()
            .flatten()
            .filter(|dir| dir.file_name().len() == 2)
            .map(|dir| std::fs::read_dir(dir.path()).unwrap().count())
            .sum()
    }

    #[test]
    fn checking_a_merge_writes_nothing_to_the_mirror_and_maintenance_drops_loose_garbage() {
        let mut f = fixture();
        f.read();
        // Both sides change a.txt: checking a squash merges its content.
        git(&f.repo, &["checkout", "-q", "main"]);
        commit(&f.repo, "a.txt", "zero\none\n", "elsewhere");
        f.mirror.fetch(&f.change.repo.common).unwrap();
        crate::git::run(Some(&f.mirror.dir), &["prune", "--expire=now"], None).unwrap();
        crate::git::run(Some(&f.mirror.dir), &["repack", "-a", "-d", "-q"], None).unwrap();
        assert_eq!(loose(&f.mirror), 0);
        f.read();
        assert_eq!(f.change.merged, None);
        assert_eq!(
            loose(&f.mirror),
            0,
            "the merge's objects stay out of the mirror"
        );
        assert!(!f.mirror.dir.join("scratch").join("1").exists());

        // What nothing reaches goes once an hour old; the rest is packed.
        let (_, garbage) = crate::git::run(
            Some(&f.mirror.dir),
            &["hash-object", "-w", "--stdin"],
            Some(b"garbage"),
        )
        .unwrap();
        let garbage = String::from_utf8(garbage).unwrap();
        let path = f
            .mirror
            .dir
            .join(format!("objects/{}/{}", &garbage[..2], garbage[2..].trim()));
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 60 * 60);
        std::fs::File::open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        git(&f.repo, &["checkout", "-q", "feature"]);
        commit(&f.repo, "c.txt", "sea\n", "more");
        assert!(f.mirror.fetch(&f.change.repo.common).unwrap());
        assert!(
            !f.mirror.fetch(&f.change.repo.common).unwrap(),
            "second fetch with no new commits updates no refs"
        );
        assert!(loose(&f.mirror) > 1);
        f.mirror.maintain();
        assert!(
            f.mirror.maintaining.is_none(),
            "below loose and pack thresholds"
        );

        // Once loose objects pass the threshold, maintenance runs, drops the
        // hour-old garbage, and packs the rest.
        let mut blobs = String::new();
        for i in 0..crate::git::MAINTAIN_LOOSE {
            let p = f.repo.join(format!(".loose-{i}"));
            std::fs::write(&p, format!("loose-{i}\n")).unwrap();
            blobs.push_str(&p.to_string_lossy());
            blobs.push('\n');
        }
        let (ok, _) = crate::git::run(
            Some(&f.mirror.dir),
            &["hash-object", "-w", "--stdin-paths"],
            Some(blobs.as_bytes()),
        )
        .unwrap();
        assert!(ok);
        assert!(loose(&f.mirror) >= crate::git::MAINTAIN_LOOSE as usize);
        f.mirror.maintain();
        f.mirror.maintaining.take().unwrap().join().unwrap();
        assert_eq!(loose(&f.mirror), 0);
        assert!(!path.exists());
        assert!(f.mirror.resolve("refs/heads/feature").is_some());
        f.mirror.maintain();
        assert!(f.mirror.maintaining.is_none(), "not again within the day");

        // Reopening the mirror within the day still remembers the stamp on disk.
        let mut reopened =
            Mirror::open(f.mirror.dir.parent().unwrap(), &f.change.repo.common).unwrap();
        let (ok, _) = crate::git::run(
            Some(&reopened.dir),
            &["hash-object", "-w", "--stdin-paths"],
            Some(blobs.as_bytes()),
        )
        .unwrap();
        assert!(ok);
        reopened.maintain();
        assert!(
            reopened.maintaining.is_none(),
            "persisted marker prevents re-maintaining after restart within the day"
        );

        // The pair last checked outlives a restart.
        let saved: Change =
            serde_json::from_str(&serde_json::to_string(&f.change).unwrap()).unwrap();
        assert!(saved.checked.is_some());
        assert_eq!(saved.checked, f.change.checked);
    }
}
