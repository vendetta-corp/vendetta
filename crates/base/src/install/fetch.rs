//! A source fetched into a staging folder, and its commit: what plugins and
//! workflows both review before the owner confirms. Nothing is built or
//! read here; the folder goes when the `Staged` does, unless moved first.

use super::source::Source;
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};

/// A clone in a staging folder.
pub struct Staged {
    pub source: Source,
    pub commit: String,
    /// The clone: moved into place by an install, else removed on drop.
    pub dir: PathBuf,
}

impl Staged {
    /// The source's folder in the clone.
    pub fn folder(&self) -> PathBuf {
        self.source.folder(&self.dir)
    }

    pub fn short_commit(&self) -> &str {
        &self.commit[..self.commit.len().min(12)]
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Clones `source` into a new folder in `staging`, with its folder checked.
pub fn stage(source: &Source, staging: &Path, quiet: bool) -> Result<Staged> {
    stage_at(source, None, staging, quiet)
}

/// As [`stage`], at `commit` when given: a full commit, 40 hex digits.
pub fn stage_at(
    source: &Source,
    commit: Option<&str>,
    staging: &Path,
    quiet: bool,
) -> Result<Staged> {
    if let Some(commit) = commit {
        ensure!(
            full_commit(commit),
            "{commit} is no full commit: give its 40 hex digits"
        );
    }
    let dir = super::tempfile_in(staging, "clone")?;
    let mut staged = Staged {
        source: source.clone(),
        commit: String::new(),
        dir,
    };
    staged.commit = fetch(source, &staged.dir, quiet)?;
    if let Some(commit) = commit
        && !staged.commit.starts_with(commit)
    {
        staged.commit = check_out(source, &staged.dir, commit, quiet)?;
    }
    ensure!(
        staged.folder().is_dir(),
        "{} has no folder {}",
        source.url,
        source.subdir.as_deref().unwrap_or_default()
    );
    Ok(staged)
}

/// Removes what runs that ended left in `staging` over a day ago.
pub fn sweep(staging: &Path) {
    let Ok(entries) = std::fs::read_dir(staging) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > std::time::Duration::from_secs(24 * 3600));
        if old {
            let path = entry.path();
            let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
        }
    }
}

/// Whether `commit` is a full commit: 40 lowercase hex digits.
pub fn full_commit(commit: &str) -> bool {
    commit.len() == 40
        && commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Fetches `commit` into the clone at `into` and checks it out: the commit.
fn check_out(source: &Source, into: &Path, commit: &str, quiet: bool) -> Result<String> {
    ensure!(
        !commit.is_empty() && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "{commit} is no commit"
    );
    let git = |args: &[&str]| -> Vec<String> {
        let mut argv: Vec<String> = vec!["git".into(), "-C".into(), into.to_string_lossy().into()];
        argv.extend(args.iter().map(|arg| (*arg).to_owned()));
        argv
    };
    let fetched = super::run(
        &git(&["fetch", "--quiet", "--depth", "1", "origin", commit]),
        None,
        super::FETCH_TIME,
        quiet,
    )
    .or_else(|_| {
        // A server that fetches only what it advertises.
        super::run(
            &git(&["fetch", "--quiet", "--unshallow", "origin"]),
            None,
            super::FETCH_TIME,
            quiet,
        )
    });
    fetched.with_context(|| format!("Fetching {} at {commit}", source.url))?;
    super::run(
        &git(&["checkout", "--quiet", "--detach", commit]),
        None,
        super::FETCH_TIME,
        quiet,
    )
    .with_context(|| format!("{} has no commit {commit}", source.url))?;
    let output = vendetta_instance::command("git")
        .arg("-C")
        .arg(into)
        .args(["rev-parse", "HEAD"])
        .output()?;
    let head = String::from_utf8(output.stdout)?.trim().to_owned();
    ensure!(
        head.starts_with(commit),
        "{} has no commit {commit}",
        source.url
    );
    Ok(head)
}

/// Clones `source` into `into` (absent), its default branch or `ref`, and
/// gives the commit.
fn fetch(source: &Source, into: &std::path::Path, quiet: bool) -> Result<String> {
    let mut argv: Vec<String> = ["git", "clone", "--quiet", "--depth", "1", "--no-tags"]
        .map(str::to_owned)
        .into();
    if let Some(git_ref) = &source.git_ref {
        argv.extend(["--branch".into(), git_ref.clone()]);
    }
    argv.extend([
        "--".into(),
        source.url.clone(),
        into.to_string_lossy().into_owned(),
    ]);
    super::run(&argv, None, super::FETCH_TIME, quiet)
        .with_context(|| format!("Fetching {}", source.url))?;
    let output = vendetta_instance::command("git")
        .args(["-C"])
        .arg(into)
        .args(["rev-parse", "HEAD"])
        .output()?;
    ensure!(output.status.success(), "{}: no commit", source.url);
    let commit = String::from_utf8(output.stdout)?.trim().to_owned();
    ensure!(
        commit.len() >= 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "{}: no commit",
        source.url
    );
    Ok(commit)
}
