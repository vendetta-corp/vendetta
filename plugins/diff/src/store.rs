//! Changes as the plugin keeps them (`<state>/diff/changes.json`): titled
//! views of one branch against a base, each tip they saw a revision pinned
//! in the mirror, whether and how they reached the base, and the anchors
//! and states of the owner's comments (never their text, which lives in the
//! owning agent's transcript).

use crate::git::{Commit, Mirror};
use anyhow::{Context, Result};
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
    #[serde(default)]
    pub branch_gone: bool,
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
        .find(|reference| mirror.resolve(reference).is_some())
    }

    /// Reads the branch again: a new revision when its tip moved, pinned in
    /// the mirror, and whether it reached the base. Whether anything changed.
    pub fn refresh(&mut self, mirror: &mut Mirror, now: i64) -> Result<bool> {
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
                (None, Some(branch)) => mirror.resolve(&format!("refs/heads/{branch}")),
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
        let base_tip = mirror.resolve(&base_ref).context("No base commit")?;
        let tip = match (&self.range, &self.branch) {
            (Some((_, to)), _) => Some(to.clone()),
            (None, Some(branch)) => mirror.resolve(&format!("refs/heads/{branch}")),
            (None, None) => None,
        };
        self.branch_gone = tip.is_none();
        if let Some(tip) = tip
            && self.latest().is_none_or(|latest| latest.tip != tip)
        {
            let merge_base = match &self.range {
                Some((from, _)) => from.clone(),
                None => mirror.merge_base(&base_tip, &tip)?,
            };
            let mut commits: Vec<Commit> = mirror.commits(&merge_base, &tip)?;
            let count = u32::try_from(commits.len()).unwrap_or(u32::MAX);
            commits.drain(..commits.len().saturating_sub(KEPT));
            let ids =
                mirror.patch_ids(&commits.iter().map(|c| c.sha.clone()).collect::<Vec<_>>())?;
            let n = self.latest().map_or(1, |latest| latest.n + 1);
            // Counts only: no patch is read here.
            let stat = mirror.file_stats(&merge_base, &tip)?;
            mirror.pin(&format!("{}/r{n}", self.id), &tip)?;
            self.revisions.push(Revision {
                n,
                tip,
                merge_base,
                base_tip: base_tip.clone(),
                commits: commits
                    .into_iter()
                    .map(|commit| CommitRecord {
                        patch_id: ids.get(&commit.sha).cloned().unwrap_or_default(),
                        sha: commit.sha,
                        subject: commit.subject,
                        time_ms: commit.time_ms,
                    })
                    .collect(),
                count,
                seen_ms: now,
                add: stat.iter().map(|file| file.add).sum(),
                del: stat.iter().map(|file| file.del).sum(),
                files: u32::try_from(stat.len()).unwrap_or(u32::MAX),
            });
            self.keep();
        }
        let pair = self
            .latest()
            .map(|latest| (latest.tip.clone(), base_tip.clone()));
        if self.state != State::Closed
            && self.checked != pair
            && let Some(latest) = self.latest().cloned()
        {
            self.checked = pair;
            let merged = merged(mirror, &latest, &base_tip)?;
            match merged {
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
                    self.merged = Some(Merged {
                        how: how.into(),
                        at_ms: self.merged.as_ref().map_or(now, |m| m.at_ms),
                        landed,
                    });
                    self.state = State::Open;
                }
                // A pull request the forge merged stays merged.
                None if self.merged.as_ref().is_some_and(|m| m.how == "pr") => {}
                None => {
                    self.merged = None;
                    self.state = State::Open;
                }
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
        let mirror = Mirror::open(&temp.path().join("mirrors"), &common).unwrap();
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
            pr: None,
            comments: Vec::new(),
            active_ms: 0,
            checked: None,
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
            self.change.refresh(&mut self.mirror, 1).unwrap()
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
            f.change.refresh(&mut f.mirror, 2).unwrap(),
            "its branch is now gone"
        );
        assert!(f.change.branch_gone);
        assert!(
            !f.change.refresh(&mut f.mirror, 3).unwrap(),
            "and again, nothing"
        );
        assert_eq!(f.change.state, State::Merged);
        assert_eq!(f.change.revisions.len(), 1, "its revision stays pinned");
        // An open change on that base says why, as before.
        let mut open = f.change.clone();
        open.state = State::Open;
        open.id = "open1234".into();
        assert!(open.refresh(&mut f.mirror, 4).is_err());
    }

    #[test]
    fn reading_a_repo_runs_none_of_its_hooks_or_monitors() {
        let f = fixture();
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
        f.mirror.fetch(&f.change.repo.common).unwrap();
        assert!(loose(&f.mirror) > 1);
        f.mirror.maintain();
        f.mirror.maintaining.take().unwrap().join().unwrap();
        assert_eq!(loose(&f.mirror), 0);
        assert!(!path.exists());
        assert!(f.mirror.resolve("refs/heads/feature").is_some());
        f.mirror.maintain();
        assert!(f.mirror.maintaining.is_none(), "not again within the hour");

        // The pair last checked outlives a restart.
        let saved: Change =
            serde_json::from_str(&serde_json::to_string(&f.change).unwrap()).unwrap();
        assert!(saved.checked.is_some());
        assert_eq!(saved.checked, f.change.checked);
    }
}
