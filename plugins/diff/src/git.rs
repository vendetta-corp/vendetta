//! Git, read only: where an agent's repo is, and everything else in the
//! plugin's own bare mirror of it, fetched as `vendetta sandbox fetch` reads a
//! clone (`file://`, upload-pack only), so nothing of the repo's config or
//! hooks runs. Each revision a change saw stays pinned in the mirror.

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};
use vendetta_protocol_rt::child::LastingChild;

/// No git call runs longer: below the main loop's heartbeat limit, and what `vendetta diff` waits.
pub(crate) const LIMIT: Duration = Duration::from_secs(60);
const _: () = assert!(LIMIT.as_secs() < vendetta_protocol::rpc::plugins::COMMAND_TIME.as_secs());
/// Parallel git calls reading a range's per-commit counts, and the fewest commits one reads.
const NUMSTAT_JOBS: usize = 4;
const NUMSTAT_MIN: usize = 25;
/// How long a git call out of time has to clear its locks away before it is killed: one
/// killed at once clears nothing. One told while it moves refs may still leave a lock
/// ([`Mirror::unlock`]).
const LAST_WORDS: Duration = Duration::from_millis(500);

thread_local! {
    /// When every git call this thread makes ends, whatever its own limit ([`within`]).
    static UNTIL: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Does `work`, none of whose git calls runs past `until`.
pub(crate) fn within<T>(until: Instant, work: impl FnOnce() -> T) -> T {
    let before = UNTIL.replace(Some(until));
    let done = work();
    UNTIL.set(before);
    done
}

/// `limit`, or what [`within`] leaves of it.
fn left(limit: Duration) -> Duration {
    UNTIL.get().map_or(limit, |until| {
        limit.min(until.saturating_duration_since(Instant::now()))
    })
}

/// A git call that ran out of time and was ended.
#[derive(Debug)]
struct CutOff(String);

impl std::fmt::Display for CutOff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "git {} took too long", self.0)
    }
}

impl std::error::Error for CutOff {}

/// How often a mirror drops loose objects nothing reaches and packs the rest.
const MAINTAIN_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// Loose objects (`count` from `git count-objects -v`) past which maintenance runs.
pub(crate) const MAINTAIN_LOOSE: u64 = 256;
/// Pack files (`packs` from `git count-objects -v`) past which maintenance runs.
pub(crate) const MAINTAIN_PACKS: u64 = 8;
/// Stamp file inside a bare mirror recording when maintenance last started.
const MAINTAINED_MARKER: &str = "vendetta-maintained";
/// Held, shared, by every git call that writes the mirror's refs, for as long as it runs.
const WRITING: &str = "vendetta-writing";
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

/// [`run`] with environment variables set and its own time limit: for the
/// calls that read or write another object store or index than the repo's.
pub(crate) fn run_env(
    dir: Option<&Path>,
    args: &[&str],
    input: Option<&[u8]>,
    env: &[(&str, &std::ffi::OsStr)],
    limit: Duration,
) -> Result<(bool, Vec<u8>)> {
    let mut git = command(dir, args);
    for (key, value) in env {
        git.env(key, value);
    }
    run_with(git, args, input, limit)
}

/// Runs `command`, git with `args`, as [`run`] does, for at most `limit`.
fn run_with(
    mut command: Command,
    args: &[&str],
    input: Option<&[u8]>,
    limit: Duration,
) -> Result<(bool, Vec<u8>)> {
    command.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    run_on(command, args, input, limit)
}

/// [`run_with`], the command's stdin already set: piped when it takes `input`.
fn run_on(
    mut command: Command,
    args: &[&str],
    input: Option<&[u8]>,
    limit: Duration,
) -> Result<(bool, Vec<u8>)> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    // A fetch or repack cut by a restart would be for nothing, or leave locks behind.
    let mut child = LastingChild::spawn(&mut command).context("Running git")?;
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
    let Some(status) = child.wait_until(Instant::now() + left(limit))? else {
        child.end(LAST_WORDS);
        bail!(CutOff((*args.first().unwrap_or(&"")).to_owned()));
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
    let mut git = command(dir, first);
    git.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut producer = LastingChild::spawn(&mut git).context("Running git")?;
    let between = producer.stdout.take().expect("piped");
    let mut git = command(dir, second);
    git.stdin(Stdio::from(between))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut consumer = LastingChild::spawn(&mut git).context("Running git")?;
    // Its own copy of the read end: left open, the first would write on once the second is gone.
    drop(git);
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
    let deadline = Instant::now() + left(LIMIT);
    let (Some(first_status), Some(second_status)) = (
        producer.wait_until(deadline)?,
        consumer.wait_until(deadline)?,
    ) else {
        bail!("git {} took too long", first.first().unwrap_or(&""));
    };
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
        if !status.success() {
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

/// The web page of the repo's `origin` remote, from its config file alone;
/// empty for a remote with none, as a folder.
pub fn origin_page(common: &Path) -> Option<String> {
    let (ok, out) = run(
        None,
        &[
            "config",
            "--file",
            &common.join("config").to_string_lossy(),
            "--get-all",
            "remote.origin.url",
        ],
        None,
    )
    .ok()?;
    // The URL git fetches from, where it has several: the first after the last
    // empty one, which clears those before it.
    let out = ok.then(|| text(out))?;
    let url = out.lines().rev().take_while(|url| !url.is_empty()).last();
    url.map(|url| web_base(url).unwrap_or_default())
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

/// Object store counts reported by `git count-objects -v`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ObjectCounts {
    pub loose: u64,
    pub packs: u64,
}

fn parse_count_objects(text: &str) -> ObjectCounts {
    let mut counts = ObjectCounts::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let Ok(value) = value.trim().parse::<u64>() else {
            continue;
        };
        match key.trim() {
            "count" => counts.loose = value,
            "packs" => counts.packs = value,
            _ => {}
        }
    }
    counts
}

/// The plugin's bare mirror of one repo.
pub struct Mirror {
    pub dir: PathBuf,
    /// Patch ids by commit, which never change.
    patch_ids: HashMap<String, String>,
    /// When maintenance last started, and its thread.
    maintained: Option<SystemTime>,
    pub(crate) maintaining: Option<thread::JoinHandle<()>>,
    /// Scratch object stores made so far, each named by its number.
    scratches: u64,
    /// The branches the repo and its remotes had when last fetched, as whole refs
    /// with their tips; none before.
    branches: Option<HashMap<String, String>>,
    /// The repo's refs as they were just before that ([`refs_stamp`]).
    stamp: Option<u64>,
    /// Commits asked about since the branches last moved: whether none holds them.
    loose: HashMap<String, bool>,
    /// Asking failed since last fetched: the rest are not asked for one by one.
    loose_error: Option<String>,
    /// A call writing refs was cut off, and may have left locks behind; so may any
    /// before the plugin started, which nobody remembers.
    cut_off: bool,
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
        let maintained = std::fs::metadata(dir.join(MAINTAINED_MARKER))
            .and_then(|meta| meta.modified())
            .ok();
        Ok(Self {
            dir,
            patch_ids: HashMap::new(),
            maintained,
            maintaining: None,
            scratches: 0,
            branches: None,
            stamp: None,
            loose: HashMap::new(),
            loose_error: None,
            cut_off: true,
        })
    }

    /// Reads loose object and pack counts from `git count-objects -v`.
    pub(crate) fn count_objects(&self) -> Result<ObjectCounts> {
        Ok(parse_count_objects(&self.git(&["count-objects", "-v"])?))
    }

    /// Starts maintenance in its own thread when none runs, at least a day
    /// has passed since the last, and loose objects or pack count passed
    /// their threshold.
    pub fn maintain(&mut self) {
        if self
            .maintaining
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
            || self
                .maintained
                .is_some_and(|at| at.elapsed().is_ok_and(|elapsed| elapsed < MAINTAIN_EVERY))
        {
            return;
        }
        let Ok(counts) = self.count_objects() else {
            return;
        };
        if counts.loose < MAINTAIN_LOOSE && counts.packs < MAINTAIN_PACKS {
            return;
        }
        self.maintained = Some(SystemTime::now());
        let _ = std::fs::write(self.dir.join(MAINTAINED_MARKER), b"");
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

    fn writing(&self) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join(WRITING))
    }

    /// Runs git with `args`, which writes the mirror's refs. It holds [`WRITING`] as its
    /// stdin, so the lock lasts just as long as it does, its writer gone or not.
    fn write_refs(&mut self, args: &[&str]) -> Result<bool> {
        self.unlock();
        let writing = self.writing()?;
        writing
            .try_lock_shared()
            .context("The mirror is being cleared")?;
        let mut git = command(Some(&self.dir), args);
        git.stdin(Stdio::from(writing));
        let ran = run_on(git, args, None, LIMIT);
        if ran.as_ref().is_err_and(|error| error.is::<CutOff>()) {
            self.cut_off = true;
            self.unlock();
        }
        ran.map(|(ok, _)| ok)
    }

    /// Removes the ref locks a cut-off call left, on which every later fetch would
    /// fail: only when no call writing refs still runs, this plugin's or one an ended
    /// plugin left, as a lock may be that one's. Else before the next write.
    ///
    /// These are all a fetch here can leave that stop the next: `HEAD` is locked with the
    /// branch it names, and a config, shallow or `FETCH_HEAD` lock is never waited for.
    fn unlock(&mut self) {
        if !self.cut_off {
            return;
        }
        let Ok(writing) = self.writing() else {
            return;
        };
        if writing.try_lock().is_err() {
            return;
        }
        for left in ["HEAD.lock", "packed-refs.lock", "packed-refs.new"] {
            let _ = std::fs::remove_file(self.dir.join(left));
        }
        let mut walk = vec![self.dir.join("refs")];
        while let Some(dir) = walk.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    walk.push(path);
                } else if path.extension().is_some_and(|end| end == "lock") {
                    // No ref is ever named so: git refuses it.
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        self.cut_off = false;
    }

    fn refs_snapshot(&self) -> Result<String> {
        self.git(&["for-each-ref", "--format=%(refname)%00%(objectname)"])
    }

    /// Copies the repo's branches and its remotes' into the mirror; branches gone
    /// there go here too, but never a pinned revision. Returns whether any ref
    /// was added, updated, or pruned.
    pub fn fetch(&mut self, common: &Path) -> Result<bool> {
        let stamp = refs_stamp(common);
        let before = self.refs_snapshot()?;
        let url = format!("file://{}", common.display());
        let ok = self.write_refs(&[
            "-c",
            "protocol.file.allow=always",
            // The user's config may ask for one: it takes a lock of its own.
            "-c",
            "fetch.writeCommitGraph=false",
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--prune",
            "--force",
            &url,
            "+refs/heads/*:refs/heads/*",
            "+refs/remotes/*:refs/remotes/*",
        ])?;
        ensure!(ok, "Fetching {} failed", common.display());
        let after = self.refs_snapshot()?;
        let branches: HashMap<String, String> = after
            .lines()
            .filter_map(|line| line.split_once('\0'))
            .filter(|(name, _)| {
                name.starts_with("refs/heads/") || name.starts_with("refs/remotes/")
            })
            .map(|(name, tip)| (name.to_owned(), tip.to_owned()))
            .collect();
        self.loose_error = None;
        // Against the last fetch that ended, not `before`: one cut short moved refs too.
        if self.branches.as_ref() != Some(&branches) {
            self.loose.clear();
        }
        self.branches = Some(branches);
        self.stamp = Some(stamp);
        Ok(before != after)
    }

    /// [`Self::fetch`], unless no ref of the repo moved since the last: told from its
    /// files, with no git call. A repo that keeps its refs in tables is always fetched.
    pub fn fetch_moved(&mut self, common: &Path) -> Result<()> {
        if self.stamp != Some(refs_stamp(common)) || common.join("reftable").exists() {
            self.fetch(common)?;
        }
        Ok(())
    }

    /// Where a branch, as a whole ref, was when last fetched: from memory, as every open
    /// change asks at each move. Only what no branch can be called is asked of git.
    pub fn tip(&self, reference: &str) -> Option<String> {
        match &self.branches {
            Some(branches) if !reference.contains(['~', '^', ':', '{']) => {
                branches.get(reference).cloned()
            }
            _ => self.resolve(reference),
        }
    }

    /// Whether neither the repo nor a remote of its had a branch of this name
    /// when last fetched. Never fetched, not known gone.
    pub fn unnamed(&self, branch: &str) -> bool {
        self.branches.as_ref().is_some_and(|branches| {
            !branches.contains_key(&format!("refs/heads/{branch}"))
                && !branches.keys().any(|name| {
                    name.strip_prefix("refs/remotes/")
                        .and_then(|name| name.split_once('/'))
                        .is_some_and(|(_, name)| name == branch)
                })
        })
    }

    /// Learns in one call which of `commits` no branch holds, local or on a remote.
    pub fn read_loose<'a>(&mut self, commits: impl Iterator<Item = &'a str>) -> Result<()> {
        if let Some(error) = &self.loose_error {
            bail!("{error}");
        }
        let unknown: Vec<&str> = commits
            .filter(|commit| !self.loose.contains_key(*commit))
            .collect();
        for unknown in unknown.chunks(1000) {
            // One the mirror lacks is left out, so it never reads as on no branch.
            let mut args = vec!["rev-list", "--ignore-missing"];
            args.extend(unknown);
            args.extend(["--not", "--branches", "--remotes"]);
            let out = match self.git(&args) {
                Ok(out) => out,
                Err(error) => {
                    self.loose_error = Some(format!("{error:#}"));
                    return Err(error);
                }
            };
            let loose: HashSet<&str> = out.lines().collect();
            for commit in unknown {
                self.loose
                    .insert((*commit).to_owned(), loose.contains(commit));
            }
        }
        Ok(())
    }

    /// Whether no branch holds `commit`: a renamed branch, one built on it, and
    /// any remote's copy still do.
    pub fn on_no_branch(&mut self, commit: &str) -> Result<bool> {
        if !self.loose.contains_key(commit) {
            self.read_loose(std::iter::once(commit))?;
        }
        Ok(self.loose[commit])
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
    pub fn pin(&mut self, name: &str, sha: &str) -> Result<()> {
        let ok = self.write_refs(&["update-ref", &format!("refs/changes/{name}"), sha])?;
        ensure!(ok, "git update-ref kept no {name}");
        Ok(())
    }

    /// Drops every pin under `refs/changes/{prefix}`.
    pub fn unpin(&mut self, prefix: &str) -> Result<()> {
        let refs = self.git(&[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/changes/{prefix}"),
        ])?;
        for name in refs.lines().filter(|name| !name.is_empty()) {
            let ok = self.write_refs(&["update-ref", "-d", name])?;
            ensure!(ok, "git update-ref dropped no {name}");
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

/// A commit with its author.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Logged {
    pub sha: String,
    pub author: String,
    pub time_ms: i64,
    pub subject: String,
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

    /// `from..to`'s commits, newest first, with author and subject.
    pub fn commit_list(&self, from: &str, to: &str, limit: Duration) -> Result<Vec<Logged>> {
        let (ok, out) = run_env(
            Some(&self.dir),
            &[
                "log",
                "--no-show-signature",
                "--format=%H%x00%an%x00%ct%x00%s",
                &format!("{from}..{to}"),
            ],
            None,
            &[],
            limit,
        )?;
        ensure!(ok, "git log found nothing");
        let out = text(out);
        Ok(out
            .lines()
            .filter_map(|line| {
                let mut head = line.splitn(4, '\0');
                Some(Logged {
                    sha: head.next()?.to_owned(),
                    author: head.next()?.to_owned(),
                    time_ms: head.next()?.parse::<i64>().ok()? * 1000,
                    subject: head.next().unwrap_or_default().to_owned(),
                })
            })
            .collect())
    }

    /// Lines added and removed by each of `shas` (a merge or an empty commit
    /// has none), read by at most [`NUMSTAT_JOBS`] git calls at once.
    pub fn commit_counts(
        &self,
        shas: &[String],
        limit: Duration,
    ) -> Result<HashMap<String, (u32, u32)>> {
        let size = shas.len().div_ceil(NUMSTAT_JOBS).max(NUMSTAT_MIN);
        let dir = self.dir.as_path();
        let outs: Vec<Result<String>> = thread::scope(|scope| {
            let jobs: Vec<_> = shas
                .chunks(size)
                .map(|chunk| {
                    scope.spawn(move || {
                        let input = chunk.join("\n") + "\n";
                        let (ok, out) = run_env(
                            Some(dir),
                            &[
                                "diff-tree",
                                "--stdin",
                                "--numstat",
                                "--no-renames",
                                "-r",
                                "--root",
                                "-z",
                            ],
                            Some(input.as_bytes()),
                            &[],
                            limit,
                        )?;
                        ensure!(ok, "git diff-tree found nothing");
                        Ok(text(out))
                    })
                })
                .collect();
            jobs.into_iter()
                .map(|job| {
                    job.join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect()
        });
        let mut counts: HashMap<String, (u32, u32)> =
            shas.iter().map(|sha| (sha.clone(), (0, 0))).collect();
        for out in outs {
            let out = out?;
            let mut current: Option<String> = None;
            // `-z`: records end in NUL, so a path with a newline stays one record;
            // a stat record has tabs, the commit id before its records has none.
            for record in out.split('\0') {
                if !record.contains('\t') {
                    current = Some(record.trim().to_owned());
                    continue;
                }
                if let Some(total) = current.as_ref().and_then(|sha| counts.get_mut(sha)) {
                    let mut parts = record.split('\t');
                    total.0 += parts
                        .next()
                        .and_then(|n| n.parse::<u32>().ok())
                        .unwrap_or(0);
                    total.1 += parts
                        .next()
                        .and_then(|n| n.parse::<u32>().ok())
                        .unwrap_or(0);
                }
            }
        }
        Ok(counts)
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

    #[test]
    fn a_changes_remote_is_its_origins_page_without_user_info() {
        let dir = tempfile::tempdir().unwrap();
        let config = |url: &str| {
            let text = format!("[remote \"origin\"]\n\turl = {url}\n");
            std::fs::write(dir.path().join("config"), text).unwrap();
            origin_page(dir.path())
        };
        let page = config("https://me:pw@git.example.dev/me/app.git").unwrap();
        assert_eq!(page, "https://git.example.dev/me/app");
        // Read again from a change's record.
        assert_eq!(web_base(&page), Some(page));
        assert_eq!(config("http://me:pw@h.dev/me/app").as_deref(), Some(""));
        // Another to push to as well: git fetches from the first.
        let two = config("https://h.dev/me/app\n\turl = https://h.dev/mirror/app");
        assert_eq!(two.as_deref(), Some("https://h.dev/me/app"));
        // An empty one clears those before it.
        let new = config("https://h.dev/me/old\n\turl =\n\turl = https://h.dev/me/new");
        assert_eq!(new.as_deref(), Some("https://h.dev/me/new"));
        std::fs::write(dir.path().join("config"), "").unwrap();
        assert_eq!(origin_page(dir.path()), None);
    }

    #[test]
    fn count_objects_parses_loose_and_pack_counts() {
        let sample = "\
count: 372
size: 72232
in-pack: 2251
packs: 8
size-pack: 238659
prune-packable: 198
garbage: 0
size-garbage: 0
";
        assert_eq!(
            parse_count_objects(sample),
            ObjectCounts {
                loose: 372,
                packs: 8,
            }
        );
    }

    #[test]
    fn only_the_locks_a_cut_off_call_left_in_the_mirror_are_cleared() {
        use std::os::unix::ffi::OsStrExt;
        let temp = tempfile::tempdir().unwrap();
        let common = temp.path().join("repo.git");
        let git = |args: &[&str]| {
            let (ok, out) = run(Some(&common), args, None).unwrap();
            assert!(ok, "git {args:?}");
            text(out).trim().to_owned()
        };
        std::fs::create_dir(&common).unwrap();
        git(&["init", "-q", "--bare"]);
        let commit = |message: &str| {
            let who = ["-c", "user.name=T", "-c", "user.email=t@example.invalid"];
            let made = ["commit-tree", EMPTY_TREE, "-m", message];
            git(&["hash-object", "-w", "-t", "tree", "/dev/null"]);
            let sha = git(&[&who[..], &made[..]].concat());
            git(&["update-ref", "refs/heads/team/work", &sha]);
        };
        commit("one");
        let mut mirror = Mirror::open(&temp.path().join("mirrors"), &common).unwrap();
        mirror.fetch(&common).unwrap();
        commit("two");

        // As the owner's have it: HEAD names a branch that moves.
        let head = ["symbolic-ref", "HEAD", "refs/heads/team/work"];
        assert!(run(Some(&mirror.dir), &head, None).unwrap().0);
        let locks = [
            mirror.dir.join("refs/heads/team/work.lock"),
            mirror.dir.join("HEAD.lock"),
            mirror.dir.join("packed-refs.lock"),
            mirror.dir.join("packed-refs.new"),
            common.join("refs/heads/team/other.lock"),
        ];
        let leave = || {
            locks
                .each_ref()
                .map(|lock| std::fs::write(lock, "").unwrap())
        };
        let left = || locks.each_ref().map(|lock| lock.exists());
        let cleared = [false, false, false, false, true];
        // Blocks until it is ended, on a pipe nobody writes to.
        let pipe = temp.path().join("pipe");
        let path = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: a live NUL-terminated path, which mkfifo does not keep.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let cut_off = |mirror: &mut Mirror| {
            let args = ["hash-object", "--no-filters", &pipe.to_string_lossy()];
            let ended = within(Instant::now(), || mirror.write_refs(&args));
            assert!(ended.unwrap_err().is::<CutOff>());
        };

        // A fetch that failed of itself: whose lock it met nobody knows.
        leave();
        assert!(mirror.fetch(&common).is_err());
        assert_eq!(left(), [true; 5]);
        // One cut off while another call still writes refs: the lock may be that one's.
        let other = mirror.writing().unwrap();
        other.lock_shared().unwrap();
        cut_off(&mut mirror);
        assert!(mirror.fetch(&common).is_err());
        assert_eq!(left(), [true; 5]);
        // That one ended: the next fetch clears them and works. The repo's own stay.
        drop(other);
        assert!(mirror.fetch(&common).unwrap());
        assert_eq!(left(), cleared);
        // With no other, they go as soon as the call is cut off.
        leave();
        cut_off(&mut mirror);
        assert_eq!(left(), cleared);

        // Left before the plugin last ended: a new one clears them too, but not while a
        // call the ended one started still writes.
        leave();
        commit("three");
        let mut mirror = Mirror::open(&temp.path().join("mirrors"), &common).unwrap();
        let other = mirror.writing().unwrap();
        other.lock_shared().unwrap();
        assert!(mirror.fetch(&common).is_err());
        assert_eq!(left(), [true; 5]);
        drop(other);
        assert!(mirror.fetch(&common).unwrap());
        assert_eq!(left(), cleared);
        // A commit graph's lock is never met, though the config asks for one.
        let graphs = mirror.dir.join("objects/info/commit-graphs");
        std::fs::create_dir_all(&graphs).unwrap();
        std::fs::write(graphs.join("commit-graph-chain.lock"), "").unwrap();
        let asks = ["config", "fetch.writeCommitGraph", "true"];
        assert!(run(Some(&mirror.dir), &asks, None).unwrap().0);
        commit("four");
        assert!(mirror.fetch(&common).unwrap());
    }
}
