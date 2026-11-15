//! A work tree's uncommitted changes: staged, unstaged, and untracked, as the
//! owner's Uncommitted view shows them. Never a revision, a comment's commit,
//! or merged state. Read only: git lists what changed by its index and file
//! stats (no fsmonitor, hooks, optional locks, or untracked cache), blobs come
//! raw from `cat-file`, files are read as bytes, and the diff is git's own run
//! outside any repo on copies, so no filter, textconv, or external diff runs.

use crate::{
    diff::{self, File},
    git,
};
use anyhow::{Context, Result};
use std::{
    collections::{BTreeMap, HashMap},
    io::Read,
    path::{Path, PathBuf},
};

/// The most files one view reads.
const MAX_FILES: usize = 300;
/// The most of one file read; past it the file is listed, not diffed.
const MAX_FILE: u64 = 1024 * 1024;
/// The most read across every file.
const MAX_TOTAL: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Staged,
    Unstaged,
    Untracked,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
            Self::Untracked => "untracked",
        }
    }
}

/// One file as the view lists it.
#[derive(Clone, Debug)]
pub struct WorkFile {
    pub path: String,
    pub kind: Kind,
    pub add: u32,
    pub del: u32,
    pub binary: bool,
    /// Too large to read, or past the view's bounds: listed only.
    pub skipped: bool,
    pub hunks: Option<File>,
}

/// What the work tree held when read.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub head: String,
    pub at_ms: i64,
    pub files: Vec<WorkFile>,
    /// Files changed beyond those read.
    pub more: usize,
}

/// Every filter driver the repo's config names: git may run one wherever it
/// reads a file's content to compare it, attributes or not.
fn filters(top: &Path) -> Vec<String> {
    let Ok((_, out)) = git::run(
        Some(top),
        &["config", "--null", "--get-regexp", r"^filter\."],
        None,
    ) else {
        return Vec::new();
    };
    let mut names: Vec<String> = out
        .split(|b| *b == 0)
        .filter_map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            let key = entry.split('\n').next()?;
            let name = key.strip_prefix("filter.")?.rsplit_once('.')?.0;
            (!name.is_empty()).then(|| name.to_owned())
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

fn git_in(top: &Path, args: &[&str]) -> Result<Vec<u8>> {
    // Each configured filter's commands, blank: none runs.
    let blank: Vec<String> = filters(top)
        .iter()
        .flat_map(|name| {
            ["clean=", "smudge=", "process=", "required=false"]
                .map(|field| format!("filter.{name}.{field}"))
        })
        .flat_map(|setting| ["-c".to_owned(), setting])
        .collect();
    // Attributes from the empty tree, none from the user's file: no filter
    // applies even where git reads a file's content to compare it.
    let source = format!("--attr-source={}", git::EMPTY_TREE);
    let mut all = vec![
        source.as_str(),
        "-c",
        "core.attributesFile=/dev/null",
        "-c",
        "core.untrackedCache=false",
        "-c",
        "core.preloadIndex=false",
        "-c",
        "status.showUntrackedFiles=all",
    ];
    all.extend(blank.iter().map(String::as_str));
    all.extend_from_slice(args);
    let (ok, out) = git::run(Some(top), &all, None)?;
    anyhow::ensure!(ok, "git {} failed in the work tree", args[0]);
    Ok(out)
}

fn paths(out: &[u8]) -> Vec<String> {
    out.split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect()
}

/// `--name-status -z` as (letter, path) pairs.
fn named(out: &[u8]) -> Vec<(char, String)> {
    let fields = paths(out);
    fields
        .chunks(2)
        .filter(|pair| pair.len() == 2)
        .map(|pair| (pair[0].chars().next().unwrap_or('M'), pair[1].clone()))
        .collect()
}

/// Reads a file's bytes, at most `MAX_FILE`; `None` when it is too large or not
/// a plain file (a directory, a submodule); a symlink reads as its target.
fn read_file(path: &Path) -> Option<Option<Vec<u8>>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(path).ok()?;
        return Some(Some(target.to_string_lossy().into_owned().into_bytes()));
    }
    if !meta.is_file() {
        return None;
    }
    if meta.len() > MAX_FILE {
        return Some(None);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_FILE)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(Some(bytes))
}

fn binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|b| *b == 0)
}

/// HEAD's copy of each path, raw: no filter runs.
fn head_blobs(top: &Path, paths: &[String]) -> Result<HashMap<String, Vec<u8>>> {
    let mut input = String::new();
    for path in paths {
        input.push_str("HEAD:");
        input.push_str(path);
        input.push('\n');
    }
    let (_, out) = git::run(Some(top), &["cat-file", "--batch"], Some(input.as_bytes()))?;
    let mut blobs = HashMap::new();
    let mut rest = out.as_slice();
    for path in paths {
        let Some(end) = rest.iter().position(|b| *b == b'\n') else {
            break;
        };
        let header = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 1..];
        if header.ends_with("missing") {
            continue;
        }
        let size: usize = header
            .rsplit(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        if rest.len() < size {
            break;
        }
        blobs.insert(path.clone(), rest[..size].to_vec());
        rest = &rest[(size + 1).min(rest.len())..];
    }
    Ok(blobs)
}

/// The unified diff of two byte strings, as git makes it outside any repo.
fn diff_bytes(scratch: &Path, old: &[u8], new: &[u8]) -> Result<Option<File>> {
    let (a, b) = (scratch.join("a"), scratch.join("b"));
    std::fs::write(&a, old)?;
    std::fs::write(&b, new)?;
    let (_, out) = git::run(
        Some(scratch),
        &[
            "-c",
            "core.attributesFile=/dev/null",
            "diff",
            "--no-index",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "-U3",
            "a",
            "b",
        ],
        None,
    )?;
    Ok(diff::parse(&String::from_utf8_lossy(&out))
        .into_iter()
        .next())
}

/// Reads the work tree at `top`.
pub fn read(top: &Path, scratch_root: &Path, now_ms: i64) -> Result<Snapshot> {
    let (ok, head) = git::run(
        Some(top),
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        None,
    )?;
    let head = if ok {
        String::from_utf8_lossy(&head).trim().to_owned()
    } else {
        String::new()
    };
    let staged = if head.is_empty() {
        Vec::new()
    } else {
        named(&git_in(
            top,
            &[
                "diff-index",
                "--cached",
                "--no-renames",
                "--name-status",
                "-z",
                "HEAD",
            ],
        )?)
    };
    let unstaged = named(&git_in(
        top,
        &["diff-files", "--no-renames", "--name-status", "-z"],
    )?);
    let untracked = paths(&git_in(
        top,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )?);
    // The work tree's copy is what the owner reads: unstaged wins over staged.
    let mut listed: BTreeMap<String, (Kind, char)> = BTreeMap::new();
    for (letter, path) in staged {
        listed.insert(path, (Kind::Staged, letter));
    }
    for (letter, path) in unstaged {
        listed.insert(path, (Kind::Unstaged, letter));
    }
    for path in untracked {
        listed.entry(path).or_insert((Kind::Untracked, 'A'));
    }
    let more = listed.len().saturating_sub(MAX_FILES);
    let chosen: Vec<(String, Kind, char)> = listed
        .into_iter()
        .take(MAX_FILES)
        .map(|(path, (kind, letter))| (path, kind, letter))
        .collect();
    let tracked: Vec<String> = chosen
        .iter()
        .filter(|(_, kind, _)| *kind != Kind::Untracked)
        .map(|(path, _, _)| path.clone())
        .collect();
    let blobs = if head.is_empty() {
        HashMap::new()
    } else {
        head_blobs(top, &tracked)?
    };
    let scratch = tempdir(scratch_root)?;
    let mut total = 0u64;
    let mut files = Vec::new();
    for (path, kind, letter) in chosen {
        let old = blobs.get(&path).cloned().unwrap_or_default();
        let new = if letter == 'D' {
            Some(Some(Vec::new()))
        } else {
            read_file(&top.join(&path))
        };
        let Some(new) = new else { continue };
        let mut file = WorkFile {
            path: path.clone(),
            kind,
            add: 0,
            del: 0,
            binary: false,
            skipped: false,
            hunks: None,
        };
        match new {
            None => file.skipped = true,
            Some(new) => {
                total += (old.len() + new.len()) as u64;
                if total > MAX_TOTAL || old.len() as u64 > MAX_FILE {
                    file.skipped = true;
                } else if binary(&old) || binary(&new) {
                    file.binary = true;
                } else if old == new {
                    // Its stats changed, not its content.
                    continue;
                } else if let Some(mut parsed) = diff_bytes(&scratch.0, &old, &new)? {
                    parsed.path = path.clone();
                    parsed.old_path = None;
                    parsed.status = match (letter, kind) {
                        (_, Kind::Untracked) | ('A', _) => diff::Status::Added,
                        ('D', _) => diff::Status::Deleted,
                        _ => diff::Status::Modified,
                    };
                    file.add = parsed.add;
                    file.del = parsed.del;
                    file.hunks = Some(parsed);
                }
            }
        }
        files.push(file);
    }
    Ok(Snapshot {
        head,
        at_ms: now_ms,
        files,
        more,
    })
}

/// A scratch folder of the plugin's own, removed when dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tempdir(root: &Path) -> Result<Scratch> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = root.join(format!(
        "work-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).context("Making a scratch folder")?;
    Ok(Scratch(dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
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
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn staged_unstaged_and_untracked_read_without_running_filters_or_hooks() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(repo.join("b.txt"), "bee\n").unwrap();
        std::fs::write(repo.join("gone.txt"), "x\n").unwrap();
        std::fs::write(
            repo.join(".gitattributes"),
            "*.txt filter=witness diff=witness\n",
        )
        .unwrap();
        std::fs::write(repo.join(".git/info/attributes"), "*.txt filter=witness\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "start"]);
        // A filter, a textconv, and a monitor that leave a witness if run.
        let witness = temp.path().join("ran");
        let script = temp.path().join("run.sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\ntouch {}\ncat\n", witness.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        for key in [
            "filter.witness.clean",
            "filter.witness.smudge",
            "diff.witness.textconv",
            "core.fsmonitor",
        ] {
            git(&repo, &["config", key, &script.to_string_lossy()]);
        }
        std::fs::write(repo.join("a.txt"), "one\ntwo, changed\n").unwrap();
        std::fs::write(repo.join("b.txt"), "bees\n").unwrap();
        git(&repo, &["add", "b.txt"]);
        std::fs::remove_file(repo.join("gone.txt")).unwrap();
        std::fs::write(repo.join("new.txt"), "fresh\n").unwrap();
        std::fs::write(repo.join("blob.bin"), [0u8, 1, 2, 0]).unwrap();
        let _ = std::fs::remove_file(&witness);
        let snapshot = read(&repo, temp.path(), 5).unwrap();
        assert!(!witness.exists(), "a filter, textconv, or monitor ran");
        let by: HashMap<&str, &WorkFile> = snapshot
            .files
            .iter()
            .map(|f| (f.path.as_str(), f))
            .collect();
        assert_eq!(by["a.txt"].kind, Kind::Unstaged);
        assert_eq!((by["a.txt"].add, by["a.txt"].del), (1, 1));
        assert_eq!(by["b.txt"].kind, Kind::Staged);
        assert_eq!(
            by["gone.txt"].hunks.as_ref().unwrap().status,
            diff::Status::Deleted
        );
        assert_eq!(by["new.txt"].kind, Kind::Untracked);
        assert_eq!(
            by["new.txt"].hunks.as_ref().unwrap().status,
            diff::Status::Added
        );
        assert!(by["blob.bin"].binary);
        assert_eq!(snapshot.head.len(), 40);
        // Nothing of the repo changed: no index refresh was written.
        let index = std::fs::metadata(repo.join(".git/index"))
            .unwrap()
            .modified()
            .unwrap();
        read(&repo, temp.path(), 6).unwrap();
        assert_eq!(
            std::fs::metadata(repo.join(".git/index"))
                .unwrap()
                .modified()
                .unwrap(),
            index
        );
    }
}
