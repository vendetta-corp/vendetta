//! Git, read only: where an agent's repo is, and everything else in the
//! plugin's own bare mirror of it, fetched as `vendetta sandbox fetch` reads a
//! clone (`file://`, upload-pack only), so nothing of the repo's config or
//! hooks runs. Each revision a change saw stays pinned in the mirror.

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// No git call runs longer: below the main loop's heartbeat limit.
const LIMIT: Duration = Duration::from_secs(60);
/// How often a mirror drops loose objects nothing reaches and packs the rest.
const MAINTAIN_EVERY: Duration = Duration::from_secs(60 * 60);
/// The longest one maintenance step runs, in its own thread, off the main loop.
const MAINTAIN_LIMIT: Duration = Duration::from_secs(10 * 60);
/// Maintenance, in order: loose objects nothing reaches, an hour old so none a
/// fetch is still writing; then the loose rest and small packs rolled into
/// fewer, one thread and bounded delta memory so it stays small.
const MAINTAIN: [&[&str]; 2] = [
    &["prune", "--expire=1.hour.ago"],
    &[
        "-c",
        "pack.threads=1",
        "-c",
        "pack.windowMemory=64m",
        "repack",
        "-d",
        "-l",
        "-q",
        "--geometric=2",
    ],
];
/// The most any one git call's output is read.
const MAX_OUTPUT: usize = 64 * 1024 * 1024;

/// What the plugin's own git calls never do, whatever a config says.
const SAFE: [&str; 6] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.pager=cat",
];

/// Git's cache of unpacked delta bases, from its 96 MiB: a merge check over a
/// repo the size of Vendetta's peaks at 230 MB with it, 150 MB at this, as fast.
const SMALL: [&str; 2] = ["-c", "core.deltaBaseCacheLimit=16m"];

/// Runs git with `args`, feeding `input`; its stdout, or why it failed.
/// `status` lets a caller read a plain yes/no exit.
pub(crate) fn run(
    dir: Option<&Path>,
    args: &[&str],
    input: Option<&[u8]>,
) -> Result<(bool, Vec<u8>)> {
    run_with(command(dir, args), args, input, LIMIT)
}

/// Runs `command`, git with `args`, as [`run`] does, for at most `limit`.
fn run_with(
    mut command: Command,
    args: &[&str],
    input: Option<&[u8]>,
    limit: Duration,
) -> Result<(bool, Vec<u8>)> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().context("Running git")?;
    let writer = input.map(|input| {
        let mut stdin = child.stdin.take().expect("piped");
        let input = input.to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&input);
        })
    });
    let mut stdout = child.stdout.take().expect("piped");
    let reader = thread::spawn(move || {
        let mut out = Vec::new();
        let _ = (&mut stdout).take(MAX_OUTPUT as u64).read_to_end(&mut out);
        out
    });
    let mut stderr = child.stderr.take().expect("piped");
    let errors = thread::spawn(move || {
        let mut out = String::new();
        let _ = (&mut stderr).take(16 * 1024).read_to_string(&mut out);
        out
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            bail!("git {} took too long", args.first().unwrap_or(&""));
        }
        thread::sleep(Duration::from_millis(5));
    };
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let out = reader.join().unwrap_or_default();
    let errors = errors.join().unwrap_or_default();
    if !status.success() && status.code() != Some(1) {
        bail!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            errors.lines().next().unwrap_or("failed")
        );
    }
    Ok((status.success(), out))
}

/// Git with `args`, as every call of the plugin's runs it.
fn command(dir: Option<&Path>, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    if let Some(dir) = dir {
        command.arg("-C").arg(dir);
    }
    command
        .args(SAFE)
        .args(SMALL)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    command
}

/// Runs git `first` fed `input`, its output streamed into git `second`, and returns the
/// second's: what passes between them is never held here, so it has no cap (a range's
/// patches run past a hundred megabytes, where `run`'s cap cut git off mid-write).
pub(crate) fn piped(
    dir: Option<&Path>,
    first: &[&str],
    input: &[u8],
    second: &[&str],
) -> Result<Vec<u8>> {
    let mut producer = command(dir, first)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Running git")?;
    let between = producer.stdout.take().expect("piped");
    let mut consumer = match command(dir, second)
        .stdin(Stdio::from(between))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(consumer) => consumer,
        Err(error) => {
            let _ = producer.kill();
            let _ = producer.wait();
            return Err(error).context("Running git");
        }
    };
    let mut stdin = producer.stdin.take().expect("piped");
    let input = input.to_vec();
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let drain = |stream: Option<std::process::ChildStderr>| {
        thread::spawn(move || {
            let mut out = String::new();
            if let Some(mut stream) = stream {
                let _ = (&mut stream).take(16 * 1024).read_to_string(&mut out);
            }
            out
        })
    };
    let (first_errors, second_errors) =
        (drain(producer.stderr.take()), drain(consumer.stderr.take()));
    let mut stdout = consumer.stdout.take().expect("piped");
    let reader = thread::spawn(move || {
        let mut out = Vec::new();
        let _ = (&mut stdout).take(MAX_OUTPUT as u64).read_to_end(&mut out);
        out
    });
    let start = Instant::now();
    let (mut first_status, mut second_status) = (None, None);
    while first_status.is_none() || second_status.is_none() {
        if first_status.is_none() {
            first_status = producer.try_wait()?;
        }
        if second_status.is_none() {
            second_status = consumer.try_wait()?;
        }
        if start.elapsed() > LIMIT {
            for child in [&mut producer, &mut consumer] {
                let _ = child.kill();
                let _ = child.wait();
            }
            bail!("git {} took too long", first.first().unwrap_or(&""));
        }
        thread::sleep(Duration::from_millis(5));
    }
    let _ = writer.join();
    let out = reader.join().unwrap_or_default();
    for (args, status, errors) in [
        (first, first_status, first_errors.join().unwrap_or_default()),
        (
            second,
            second_status,
            second_errors.join().unwrap_or_default(),
        ),
    ] {
        if !status.is_some_and(|status| status.success()) {
            bail!(
                "git {}: {}",
                args.first().unwrap_or(&""),
                errors.lines().next().unwrap_or("failed")
            );
        }
    }
    Ok(out)
}

fn text(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).into_owned()
}

/// A work tree as an agent sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The repo's common directory: the same for all its worktrees.
    pub common: PathBuf,
    pub top: PathBuf,
    /// The checked-out branch; `None` when detached.
    pub branch: Option<String>,
}

/// Where `dir` is in git, read with `rev-parse`, which runs nothing.
pub fn place(dir: &Path) -> Result<Place> {
    let (ok, out) = run(
        Some(dir),
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--show-toplevel",
            "--abbrev-ref",
            "HEAD",
        ],
        None,
    )?;
    ensure!(ok, "{} is not in a git work tree", dir.display());
    let out = text(out);
    let mut lines = out.lines();
    let common = PathBuf::from(lines.next().context("No git directory")?);
    let top = PathBuf::from(lines.next().context("No work tree")?);
    let branch = lines
        .next()
        .filter(|branch| *branch != "HEAD")
        .map(str::to_owned);
    Ok(Place {
        common,
        top,
        branch,
    })
}

/// Where a work tree is, from its files alone: `.git` a folder, or a
/// worktree's file naming its git folder and, through `commondir`, the
/// repo's. Refused when the common folder is not beside an ancestor of the
/// work tree, so a claimed work tree cannot name another repo.
pub fn place_from_files(top: &Path, branch: Option<String>) -> Result<Place> {
    let dot = top.join(".git");
    let common = if dot.is_dir() {
        dot
    } else {
        let link = std::fs::read_to_string(&dot)
            .with_context(|| format!("{} is not a work tree", top.display()))?;
        let gitdir = link
            .trim()
            .strip_prefix("gitdir: ")
            .context("Not a work tree's .git file")?;
        let gitdir = top.join(gitdir);
        let common = std::fs::read_to_string(gitdir.join("commondir")).context("No commondir")?;
        let common = gitdir.join(common.trim());
        std::fs::canonicalize(&common).context("No common git folder")?
    };
    let owner = common.parent().context("No repo folder")?;
    ensure!(
        common.file_name().is_some_and(|n| n == ".git") && top.starts_with(owner),
        "{} names a repo outside its work tree",
        top.display()
    );
    let branch = match branch {
        Some(branch) => Some(branch),
        None => std::fs::read_to_string(common.join("HEAD"))
            .ok()
            .and_then(|head| {
                head.trim()
                    .strip_prefix("ref: refs/heads/")
                    .map(str::to_owned)
            }),
    };
    Ok(Place {
        common,
        top: top.to_path_buf(),
        branch,
    })
}

/// The repo's `origin` remote's URL, from its config file alone.
pub fn origin_url(common: &Path) -> Option<String> {
    let (ok, out) = run(
        None,
        &[
            "config",
            "--file",
            &common.join("config").to_string_lossy(),
            "--get",
            "remote.origin.url",
        ],
        None,
    )
    .ok()?;
    ok.then(|| text(out).trim().to_owned())
        .filter(|url| !url.is_empty())
}

/// The branch `origin/HEAD` names in the repo, read from the ref's file.
pub fn origin_head(common: &Path) -> Option<String> {
    let head = std::fs::read_to_string(common.join("refs/remotes/origin/HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/remotes/origin/")
        .map(str::to_owned)
}

/// A signature of the repo's refs: changes whenever a branch moves.
pub fn refs_stamp(common: &Path) -> u64 {
    let mut hasher = Sha256::new();
    let mut walk = vec![common.join("refs/heads"), common.join("refs/remotes")];
    for file in [common.join("packed-refs"), common.join("HEAD")] {
        stamp(&mut hasher, &file);
    }
    while let Some(dir) = walk.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                walk.push(path);
            } else {
                stamp(&mut hasher, &path);
            }
        }
    }
    let digest = hasher.finalize();
    u64::from_le_bytes(digest[..8].try_into().expect("8 bytes"))
}

fn stamp(hasher: &mut Sha256, path: &Path) {
    if let Ok(meta) = std::fs::metadata(path) {
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update(meta.len().to_le_bytes());
        if let Ok(modified) = meta.modified()
            && let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            hasher.update(since.as_nanos().to_le_bytes());
        }
    }
}

/// A commit as a change lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub time_ms: i64,
    pub subject: String,
}

/// The plugin's bare mirror of one repo.
pub struct Mirror {
    pub dir: PathBuf,
    /// Patch ids by commit, which never change.
    patch_ids: HashMap<String, String>,
    /// When maintenance last started, and its thread.
    maintained: Option<Instant>,
    pub(crate) maintaining: Option<thread::JoinHandle<()>>,
    /// Scratch object stores made so far, each named by its number.
    scratches: u64,
}

impl Mirror {
    /// The mirror of the repo at `common`, under `root`, made when missing.
    pub fn open(root: &Path, common: &Path) -> Result<Self> {
        let digest = Sha256::digest(common.to_string_lossy().as_bytes());
        let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        let dir = root.join(format!("{name}.git"));
        if !dir.join("HEAD").exists() {
            std::fs::create_dir_all(root)?;
            run(
                None,
                &["init", "--quiet", "--bare", &dir.to_string_lossy()],
                None,
            )?;
            // Pinned revisions are reachable; nothing else needs keeping.
            run(Some(&dir), &["config", "gc.auto", "0"], None)?;
        }
        // A scratch store a crash left.
        let _ = std::fs::remove_dir_all(dir.join("scratch"));
        Ok(Self {
            dir,
            patch_ids: HashMap::new(),
            maintained: None,
            maintaining: None,
            scratches: 0,
        })
    }

    /// Starts maintenance in its own thread when none runs and the last
    /// started an hour ago or more, or never.
    pub fn maintain(&mut self) {
        if self
            .maintaining
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
            || self
                .maintained
                .is_some_and(|at| at.elapsed() < MAINTAIN_EVERY)
        {
            return;
        }
        self.maintained = Some(Instant::now());
        let dir = self.dir.clone();
        self.maintaining = thread::Builder::new()
            .name("mirror-maintain".into())
            .spawn(move || {
                for args in MAINTAIN {
                    // A repack reads the whole mirror: in a scope of its own,
                    // its page cache is not the worker's service's.
                    let maintain =
                        vendetta_instance::own_unit(command(Some(&dir), args), "diff-maintain");
                    if let Err(error) = run_with(maintain, args, None, MAINTAIN_LIMIT) {
                        eprintln!("Maintaining {}: {error:#}", dir.display());
                    }
                }
            })
            .ok();
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        let (ok, out) = run(Some(&self.dir), args, None)?;
        ensure!(ok, "git {} found nothing", args.first().unwrap_or(&""));
        Ok(text(out))
    }

    /// Copies the repo's branches and `origin`'s into the mirror; branches gone
    /// there go here too, but never a pinned revision.
    pub fn fetch(&self, common: &Path) -> Result<()> {
        let url = format!("file://{}", common.display());
        let (ok, _) = run(
            Some(&self.dir),
            &[
                "-c",
                "protocol.file.allow=always",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                "--prune",
                "--force",
                &url,
                "+refs/heads/*:refs/heads/*",
                "+refs/remotes/origin/*:refs/remotes/origin/*",
            ],
            None,
        )?;
        ensure!(ok, "Fetching {} failed", common.display());
        Ok(())
    }

    /// The commit `reference` names, if it exists.
    pub fn resolve(&self, reference: &str) -> Option<String> {
        let (ok, out) = run(
            Some(&self.dir),
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{reference}^{{commit}}"),
            ],
            None,
        )
        .ok()?;
        ok.then(|| text(out).trim().to_owned())
            .filter(|sha| !sha.is_empty())
    }

    /// Whether the mirror has the branch.
    pub fn has_branch(&self, branch: &str) -> bool {
        self.resolve(&format!("refs/heads/{branch}")).is_some()
    }

    pub fn merge_base(&self, a: &str, b: &str) -> Result<String> {
        Ok(self.git(&["merge-base", a, b])?.trim().to_owned())
    }

    /// `from..to`, oldest first.
    pub fn commits(&self, from: &str, to: &str) -> Result<Vec<Commit>> {
        let out = self.git(&[
            "log",
            "--reverse",
            "--format=%H%x00%ct%x00%s",
            "--no-show-signature",
            &format!("{from}..{to}"),
        ])?;
        Ok(out
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\0');
                Some(Commit {
                    sha: parts.next()?.to_owned(),
                    time_ms: parts.next()?.parse::<i64>().ok()? * 1000,
                    subject: parts.next().unwrap_or_default().to_owned(),
                })
            })
            .collect())
    }

    /// Each commit's stable patch id: what a rebase or cherry-pick keeps.
    pub fn patch_ids(&mut self, commits: &[String]) -> Result<HashMap<String, String>> {
        let missing: Vec<&String> = commits
            .iter()
            .filter(|sha| !self.patch_ids.contains_key(*sha))
            .collect();
        if !missing.is_empty() {
            let mut input = String::new();
            for sha in &missing {
                input.push_str(sha);
                input.push('\n');
            }
            // The patches stream into patch-id: a range's run past any cap held here.
            let ids = piped(
                Some(&self.dir),
                &["diff-tree", "--stdin", "-p", "--no-color", "-r", "--root"],
                input.as_bytes(),
                &["patch-id", "--stable"],
            )?;
            for line in text(ids).lines() {
                if let Some((id, sha)) = line.split_once(' ') {
                    self.patch_ids.insert(sha.to_owned(), id.to_owned());
                }
            }
            // Empty commits have none; remember that too.
            for sha in missing {
                self.patch_ids.entry(sha.clone()).or_default();
            }
        }
        Ok(commits
            .iter()
            .filter_map(|sha| {
                self.patch_ids
                    .get(sha)
                    .filter(|id| !id.is_empty())
                    .map(|id| (sha.clone(), id.clone()))
            })
            .collect())
    }

    pub fn is_ancestor(&self, commit: &str, of: &str) -> Result<bool> {
        let (ok, _) = run(
            Some(&self.dir),
            &["merge-base", "--is-ancestor", commit, of],
            None,
        )?;
        Ok(ok)
    }

    /// Whether merging `tip` into `base` would change nothing: its content
    /// is in `base` already, however it got there.
    /// The merge's objects go to a scratch store dropped after: kept in the
    /// mirror, every check of every open change against each new base wrote
    /// megabytes nothing ever read.
    pub fn content_in(&mut self, tip: &str, base: &str) -> Result<bool> {
        self.scratches += 1;
        let scratch = self.dir.join("scratch").join(self.scratches.to_string());
        std::fs::create_dir_all(&scratch)?;
        let args = ["merge-tree", "--write-tree", "--no-messages", base, tip];
        let mut merge = command(Some(&self.dir), &args);
        merge
            .env("GIT_OBJECT_DIRECTORY", &scratch)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", self.dir.join("objects"));
        // Hundreds of megabytes at a time: in a scope of its own.
        let merge = vendetta_instance::own_unit(merge, "diff-merge-check");
        let result = run_with(merge, &args, None, LIMIT);
        let _ = std::fs::remove_dir_all(&scratch);
        let (ok, out) = result?;
        if !ok {
            return Ok(false);
        }
        let merged = text(out);
        let merged = merged.lines().next().unwrap_or_default();
        Ok(self.resolve_tree(base).as_deref() == Some(merged))
    }

    fn resolve_tree(&self, commit: &str) -> Option<String> {
        self.git(&["rev-parse", &format!("{commit}^{{tree}}")])
            .ok()
            .map(|tree| tree.trim().to_owned())
    }

    /// Keeps `sha` reachable as `name` (under `refs/changes/`).
    pub fn pin(&self, name: &str, sha: &str) -> Result<()> {
        self.git(&["update-ref", &format!("refs/changes/{name}"), sha])?;
        Ok(())
    }

    /// Drops every pin under `refs/changes/{prefix}`.
    pub fn unpin(&self, prefix: &str) -> Result<()> {
        let refs = self.git(&[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/changes/{prefix}"),
        ])?;
        for name in refs.lines().filter(|name| !name.is_empty()) {
            self.git(&["update-ref", "-d", name])?;
        }
        Ok(())
    }

    /// The unified diff from `from` to `to`, renames found.
    #[cfg(test)]
    pub fn diff(&self, from: &str, to: &str, path: Option<&str>) -> Result<String> {
        let mut args = vec![
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            "-U3",
            from,
            to,
        ];
        if let Some(path) = path {
            args.extend(["--", path]);
        }
        self.git(&args)
    }

    /// The paths `linguist-generated` marks at `commit`.
    pub fn generated(&self, commit: &str, paths: &[&str]) -> Vec<String> {
        if paths.is_empty() {
            return Vec::new();
        }
        let mut input = String::new();
        for path in paths {
            input.push_str(path);
            input.push('\0');
        }
        let source = format!("--source={commit}");
        let Ok((_, out)) = run(
            Some(&self.dir),
            &["check-attr", &source, "-z", "--stdin", "linguist-generated"],
            Some(input.as_bytes()),
        ) else {
            return Vec::new();
        };
        let out = text(out);
        let fields: Vec<&str> = out.split('\0').collect();
        fields
            .chunks(3)
            .filter(|chunk| chunk.len() == 3 && matches!(chunk[2], "set" | "true"))
            .map(|chunk| chunk[0].to_owned())
            .collect()
    }
}

/// The tree of no files, for a commit without a parent.
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// Past this many files git finds no renames: they are too costly.
const RENAME_LIMIT: &str = "-l1000";

/// A file's change as `--name-status` and `--numstat` give it, before any patch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileStat {
    pub path: String,
    pub old_path: Option<String>,
    /// `A`, `M`, `D`, `R`, `C`, `T`.
    pub letter: char,
    pub add: u32,
    pub del: u32,
    pub binary: bool,
}

/// A commit with its author and size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitStat {
    pub sha: String,
    pub author: String,
    pub time_ms: i64,
    pub subject: String,
    pub add: u32,
    pub del: u32,
}

/// `--name-status -z` and `--numstat -z` output read together, in order.
pub fn file_stats(names: &str, numbers: &str) -> Vec<FileStat> {
    let mut files = Vec::new();
    let mut fields = names.split('\0').filter(|f| !f.is_empty());
    while let Some(status) = fields.next() {
        let letter = status.chars().next().unwrap_or('M');
        let (old_path, path) = if matches!(letter, 'R' | 'C') {
            let (Some(old), Some(new)) = (fields.next(), fields.next()) else {
                break;
            };
            (Some(old.to_owned()), new.to_owned())
        } else {
            let Some(path) = fields.next() else { break };
            (None, path.to_owned())
        };
        files.push(FileStat {
            path,
            old_path,
            letter,
            add: 0,
            del: 0,
            binary: false,
        });
    }
    let mut counts: HashMap<String, (u32, u32, bool)> = HashMap::new();
    let mut fields = numbers.split('\0');
    while let Some(head) = fields.next() {
        let mut parts = head.splitn(3, '\t');
        let (Some(add), Some(del), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        // A rename names its paths in the next two fields.
        let path = if rest.is_empty() {
            let _old = fields.next();
            fields.next().unwrap_or_default().to_owned()
        } else {
            rest.to_owned()
        };
        let binary = add == "-" && del == "-";
        counts.insert(
            path,
            (add.parse().unwrap_or(0), del.parse().unwrap_or(0), binary),
        );
    }
    for file in &mut files {
        if let Some((add, del, binary)) = counts.get(&file.path) {
            (file.add, file.del, file.binary) = (*add, *del, *binary);
        }
    }
    files
}

/// A path as a pathspec that means only itself.
pub fn literal(path: &str) -> String {
    format!(":(literal){path}")
}

impl Mirror {
    /// The files `from..to` changes, with their counts: no patch is read.
    pub fn file_stats(&self, from: &str, to: &str) -> Result<Vec<FileStat>> {
        let names = self.git(&[
            "diff",
            "--no-ext-diff",
            "-M",
            RENAME_LIMIT,
            "--name-status",
            "-z",
            from,
            to,
        ])?;
        let numbers = self.git(&[
            "diff",
            "--no-ext-diff",
            "-M",
            RENAME_LIMIT,
            "--numstat",
            "-z",
            from,
            to,
        ])?;
        Ok(file_stats(&names, &numbers))
    }

    /// The patch of just these files, `from..to`.
    pub fn patches(&self, from: &str, to: &str, paths: &[&str]) -> Result<String> {
        if paths.is_empty() {
            return Ok(String::new());
        }
        let mut args: Vec<String> = [
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            RENAME_LIMIT,
            "-U3",
            from,
            to,
            "--",
        ]
        .iter()
        .map(|a| (*a).to_owned())
        .collect();
        args.extend(paths.iter().map(|path| literal(path)));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.git(&args)
    }

    /// `from..to`'s commits, newest first, each with its author and counts.
    pub fn commit_stats(&self, from: &str, to: &str) -> Result<Vec<CommitStat>> {
        let out = self.git(&[
            "log",
            "--no-show-signature",
            "--format=%x01%H%x00%an%x00%ct%x00%s",
            "--numstat",
            "--no-renames",
            &format!("{from}..{to}"),
        ])?;
        Ok(out
            .split('\u{1}')
            .filter(|chunk| !chunk.trim().is_empty())
            .filter_map(|chunk| {
                let mut lines = chunk.lines();
                let mut head = lines.next()?.splitn(4, '\0');
                let sha = head.next()?.to_owned();
                let author = head.next()?.to_owned();
                let time_ms = head.next()?.parse::<i64>().ok()? * 1000;
                let subject = head.next().unwrap_or_default().to_owned();
                let (mut add, mut del) = (0, 0);
                for line in lines {
                    let mut parts = line.split('\t');
                    add += parts
                        .next()
                        .and_then(|n| n.parse::<u32>().ok())
                        .unwrap_or(0);
                    del += parts
                        .next()
                        .and_then(|n| n.parse::<u32>().ok())
                        .unwrap_or(0);
                }
                Some(CommitStat {
                    sha,
                    author,
                    time_ms,
                    subject,
                    add,
                    del,
                })
            })
            .collect())
    }

    /// How many commits `from..to` has.
    pub fn count(&self, from: &str, to: &str) -> Result<u32> {
        Ok(self
            .git(&["rev-list", "--count", &format!("{from}..{to}")])?
            .trim()
            .parse()?)
    }

    /// The commits of `tip` on none of `origin`'s branches.
    pub fn not_on_remote(&self, tip: &str) -> Result<std::collections::HashSet<String>> {
        Ok(self
            .git(&["rev-list", tip, "--not", "--remotes=origin"])?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// A commit's first parent, or the empty tree for a root commit.
    pub fn parent(&self, sha: &str) -> String {
        self.resolve(&format!("{sha}^"))
            .unwrap_or_else(|| EMPTY_TREE.to_owned())
    }
}

/// A web page for the repo whose remote is `url`, when it is a forge's.
pub fn web_base(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let (host, path) = if let Some(rest) = url.strip_prefix("https://") {
        rest.split_once('/')?
    } else if let Some(rest) = url.strip_prefix("ssh://") {
        let rest = rest.rsplit_once('@').map_or(rest, |(_, rest)| rest);
        let (host, path) = rest.split_once('/')?;
        (host.split(':').next()?, path)
    } else if let Some((user_host, path)) = url.split_once(':') {
        (user_host.rsplit_once('@')?.1, path)
    } else {
        return None;
    };
    // Credentials never go into a link.
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let ok = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._~/".contains(c))
    };
    (ok(host) && ok(path) && !path.contains("..")).then(|| format!("https://{host}/{path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_numbers_read_together() {
        let names = "M\0src/a.rs\0R090\0old.rs\0new.rs\0A\0img.png\0";
        let numbers =
            "3\t1\tsrc/a.rs\0".to_owned() + "2\t2\t\0old.rs\0new.rs\0" + "-\t-\timg.png\0";
        let files = file_stats(names, &numbers);
        assert_eq!(files.len(), 3);
        assert_eq!((files[0].add, files[0].del, files[0].letter), (3, 1, 'M'));
        assert_eq!(files[1].old_path.as_deref(), Some("old.rs"));
        assert_eq!((files[1].path.as_str(), files[1].add), ("new.rs", 2));
        assert!(files[2].binary && files[2].letter == 'A');
        assert_eq!(literal("a b"), ":(literal)a b");
    }

    #[test]
    fn remotes_become_web_links_without_credentials() {
        assert_eq!(
            web_base("https://user:tok@git.example.dev/me/app.git").as_deref(),
            Some("https://git.example.dev/me/app")
        );
        assert_eq!(
            web_base("git@github.com:me/app.git").as_deref(),
            Some("https://github.com/me/app")
        );
        assert_eq!(
            web_base("ssh://git@git.example.dev:2222/me/app").as_deref(),
            Some("https://git.example.dev/me/app")
        );
        assert_eq!(web_base("/srv/repos/app"), None);
        assert_eq!(web_base("https://h/../x"), None);
    }
}
