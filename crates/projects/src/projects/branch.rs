//! A project's `vendetta.toml` as its default branch holds it
//! (docs/dev/projects.md): read from git objects, never the working tree, so
//! a branch or an uncommitted edit changes no declared agent. The branch is
//! the one its remote names (`refs/remotes/REMOTE/HEAD`, else `main` or
//! `master` there), as last fetched; a repository with no remote reads its
//! local `main`, else `master`, else what its main checkout has out. Refs are
//! read from the repository's files; git runs, bounded, only for objects.

use super::identity;
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::Duration,
};

const FILE_NAME: &str = "vendetta.toml";
/// Each object read takes at most this long.
const READ: Duration = Duration::from_secs(5);
/// A fetch takes at most this long.
const FETCH: Duration = Duration::from_secs(30);

/// Where a repository's default branch is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultRef {
    pub common: PathBuf,
    /// The remote it comes from; `None` for a repository with none.
    pub remote: Option<String>,
    pub branch: String,
    pub refname: String,
}

/// The file as one commit of the default branch holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AtCommit {
    pub branch: String,
    pub commit: String,
    /// Its blob id; empty when the commit has no file.
    pub blob: String,
    pub text: Option<String>,
}

fn exists(common: &Path, refname: &str) -> bool {
    resolve(common, refname).is_some()
}

/// The commit a ref names, from its loose file or `packed-refs`, following
/// one symbolic ref.
pub fn resolve(common: &Path, refname: &str) -> Option<String> {
    let mut name = refname.to_owned();
    for _ in 0..2 {
        if let Some(text) = identity::read_small(&common.join(&name)) {
            let text = text.trim();
            if let Some(target) = text.strip_prefix("ref: ") {
                name = target.trim().to_owned();
                continue;
            }
            return valid_oid(text).then(|| text.to_owned());
        }
        let packed = identity::read_small(&common.join("packed-refs")).unwrap_or_default();
        return packed.lines().find_map(|line| {
            let (oid, named) = line.split_once(' ')?;
            (named.trim() == name && valid_oid(oid)).then(|| oid.to_owned())
        });
    }
    None
}

fn valid_oid(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The default branch of the repository whose common directory is `common`.
pub(crate) fn default_ref(common: &Path) -> Option<DefaultRef> {
    let remote = identity::remote_name(common);
    let found = |branch: &str, refname: String| DefaultRef {
        common: common.to_path_buf(),
        remote: remote.clone(),
        branch: branch.to_owned(),
        refname,
    };
    if let Some(remote) = &remote {
        let head = identity::read_small(&common.join(format!("refs/remotes/{remote}/HEAD")));
        let prefix = format!("refs/remotes/{remote}/");
        if let Some(branch) = head
            .as_deref()
            .and_then(|head| head.trim().strip_prefix("ref: "))
            .and_then(|target| target.trim().strip_prefix(&prefix))
        {
            return Some(found(branch, format!("{prefix}{branch}")));
        }
        return ["main", "master"]
            .into_iter()
            .map(|branch| (branch, format!("{prefix}{branch}")))
            .find(|(_, refname)| exists(common, refname))
            .map(|(branch, refname)| found(branch, refname));
    }
    for branch in ["main", "master"] {
        let refname = format!("refs/heads/{branch}");
        if exists(common, &refname) {
            return Some(found(branch, refname));
        }
    }
    let head = identity::read_small(&common.join("HEAD"))?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?.to_owned();
    Some(found(&branch, format!("refs/heads/{branch}")))
}

fn git(common: &Path) -> Command {
    let mut command = vendetta_instance::command("git");
    command
        .arg("--git-dir")
        .arg(common)
        .args(["-c", "core.fsmonitor=", "-c", "core.hooksPath=/dev/null"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY");
    command
}

vendetta_instance::instance_local! {
    /// The same commit's file is read once.
    static READ_CACHE: Mutex<Option<HashMap<(PathBuf, String), AtCommit>>> = Mutex::new(None);
}

/// The file at the default branch of the repository `folder` is in: its
/// text, `None` when the branch has no file or none was fetched yet.
pub fn read(folder: &Path) -> Result<(Option<DefaultRef>, AtCommit)> {
    let root = identity::root(folder).context("Not in a git repository")?;
    let Some(at) = default_ref(&root.common) else {
        return Ok((None, AtCommit::default()));
    };
    let Some(commit) = resolve(&root.common, &at.refname) else {
        return Ok((Some(at), AtCommit::default()));
    };
    let key = (root.common.clone(), commit.clone());
    if let Some(cached) = READ_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(|cache| cache.get(&key))
    {
        return Ok((Some(at), cached.clone()));
    }
    let read = at_commit(&root.common, &at.branch, &commit)?;
    let mut cache = READ_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if cache.len() > 512 {
        cache.clear();
    }
    cache.insert(key, read.clone());
    Ok((Some(at), read))
}

fn at_commit(common: &Path, branch: &str, commit: &str) -> Result<AtCommit> {
    let mut listing = git(common);
    listing.args(["ls-tree", "-l", commit, "--", FILE_NAME]);
    let listed = vendetta_provision::bounded(listing, READ)?;
    ensure!(
        listed.success(),
        "Reading {branch}: {}",
        listed.stderr.trim()
    );
    let mut read = AtCommit {
        branch: branch.to_owned(),
        commit: commit.to_owned(),
        ..AtCommit::default()
    };
    let Some(line) = listed.stdout.lines().next() else {
        return Ok(read);
    };
    // `MODE TYPE OID SIZE\tPATH`
    let (meta, _) = line
        .split_once('\t')
        .context("Unexpected git ls-tree output")?;
    let fields: Vec<&str> = meta.split_whitespace().collect();
    let [mode, kind, oid, size] = fields[..] else {
        bail!("Unexpected git ls-tree output");
    };
    ensure!(
        mode != "120000",
        "{FILE_NAME} is a symbolic link on {branch}; Vendetta reads only a regular file"
    );
    ensure!(kind == "blob", "{FILE_NAME} on {branch} is not a file");
    ensure!(valid_oid(oid), "Unexpected git ls-tree output");
    let size: u64 = size.parse().context("Unexpected git ls-tree output")?;
    ensure!(
        size <= super::file::MAX_FILE,
        "{FILE_NAME} is over 64 KiB on {branch}"
    );
    let mut cat = git(common);
    cat.args(["cat-file", "blob", oid]);
    let blob = vendetta_provision::bounded(cat, READ)?;
    ensure!(
        blob.success(),
        "Reading {FILE_NAME}: {}",
        blob.stderr.trim()
    );
    ensure!(
        blob.stdout.len() as u64 <= super::file::MAX_FILE,
        "{FILE_NAME} is over 64 KiB on {branch}"
    );
    read.blob = oid.to_owned();
    read.text = Some(blob.stdout);
    Ok(read)
}

/// Fetches the default branch from its remote, so a push elsewhere is read.
pub fn fetch(at: &DefaultRef) -> Result<()> {
    let Some(remote) = &at.remote else {
        return Ok(());
    };
    let mut fetch = git(&at.common);
    // A background fetch runs no credential helper: the owner's could start a
    // password manager's client every few minutes per project. A remote
    // that needs a login is fetched by the owner's own git, never here.
    fetch
        .args([
            "-c",
            "credential.helper=",
            "-c",
            "credential.interactive=false",
        ])
        .env("GIT_ASKPASS", "false")
        .env_remove("SSH_ASKPASS")
        .args(["fetch", "--no-tags", "--quiet", remote, &at.branch]);
    // What git says may name the remote as it is written.
    let fetched = vendetta_provision::bounded(fetch, FETCH)
        .map_err(|error| anyhow::anyhow!(identity::without_login(&format!("{error:#}"))))?;
    ensure!(
        fetched.success(),
        "Fetching {remote}/{}: {}",
        at.branch,
        identity::without_login(fetched.stderr.trim())
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_in(dir: &Path, args: &[&str]) {
        let output = vendetta_instance::command("git")
            .args([
                "-c",
                "init.defaultBranch=main",
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
            ])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    }

    /// Git repeats a remote it cannot read, as this one's password with a `/`
    /// makes it, as it is written.
    #[test]
    fn a_failed_fetch_names_the_remote_without_its_user_info() {
        let dir = tempfile::tempdir().unwrap();
        git_in(dir.path(), &["init", "-q"]);
        let url = "http://me:invented/pw@127.0.0.1:1/o/r";
        git_in(dir.path(), &["remote", "add", "origin", url]);
        let error = fetch(&DefaultRef {
            common: dir.path().join(".git"),
            remote: Some("origin".into()),
            branch: "main".into(),
            refname: "refs/remotes/origin/main".into(),
        })
        .unwrap_err()
        .to_string();
        assert!(error.contains("http://127.0.0.1:1/o/r"), "{error}");
        assert!(!error.contains("invented"), "{error}");
    }

    #[test]
    fn the_file_comes_from_the_pushed_default_branch_only() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let upstream = base.join("upstream.git");
        std::fs::create_dir_all(&upstream).unwrap();
        git_in(&upstream, &["init", "-q", "--bare"]);
        let work = base.join("work");
        git_in(&base, &["clone", "-q", upstream.to_str().unwrap(), "work"]);
        // Nothing fetched yet: no branch to read.
        assert_eq!(read(&work).unwrap().1.text, None);
        std::fs::write(work.join(FILE_NAME), "[agents.a]\n").unwrap();
        git_in(&work, &["add", FILE_NAME]);
        git_in(&work, &["commit", "-q", "-m", "one"]);
        // Committed, not pushed: still none, and no branch of origin's yet.
        let (at, read_now) = read(&work).unwrap();
        assert_eq!((read_now.text, at), (None, None));
        git_in(&work, &["push", "-q", "origin", "main"]);
        let (at, pushed) = read(&work).unwrap();
        assert_eq!(pushed.text.as_deref(), Some("[agents.a]\n"));
        assert_eq!((pushed.branch.as_str(), pushed.blob.len()), ("main", 40));
        // An uncommitted edit and another branch change nothing.
        std::fs::write(work.join(FILE_NAME), "edited\n").unwrap();
        git_in(&work, &["switch", "-q", "-c", "side"]);
        assert_eq!(read(&work).unwrap().1.text.as_deref(), Some("[agents.a]\n"));
        // A push from another clone arrives with a fetch.
        let other = base.join("other");
        git_in(&base, &["clone", "-q", upstream.to_str().unwrap(), "other"]);
        std::fs::write(other.join(FILE_NAME), "[agents.b]\n").unwrap();
        git_in(&other, &["commit", "-q", "-am", "two"]);
        git_in(&other, &["push", "-q", "origin", "main"]);
        assert_eq!(read(&work).unwrap().1.text.as_deref(), Some("[agents.a]\n"));
        fetch(&at.unwrap()).unwrap();
        assert_eq!(read(&work).unwrap().1.text.as_deref(), Some("[agents.b]\n"));
    }

    #[test]
    fn a_repository_with_no_remote_reads_its_local_main() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q"]);
        assert_eq!(read(&repo).unwrap().1, AtCommit::default());
        std::fs::write(repo.join(FILE_NAME), "x = 1\n").unwrap();
        git_in(&repo, &["add", FILE_NAME]);
        git_in(&repo, &["commit", "-q", "-m", "one"]);
        git_in(&repo, &["switch", "-q", "-c", "feature"]);
        std::fs::write(repo.join(FILE_NAME), "x = 2\n").unwrap();
        git_in(&repo, &["commit", "-q", "-am", "two"]);
        let (at, read_now) = read(&repo).unwrap();
        assert_eq!(at.unwrap().remote, None);
        assert_eq!(read_now.text.as_deref(), Some("x = 1\n"));
        // A link in its place is refused.
        git_in(&repo, &["switch", "-q", "main"]);
        std::fs::remove_file(repo.join(FILE_NAME)).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", repo.join(FILE_NAME)).unwrap();
        git_in(&repo, &["add", FILE_NAME]);
        git_in(&repo, &["commit", "-q", "-m", "link"]);
        assert!(
            read(&repo)
                .unwrap_err()
                .to_string()
                .contains("symbolic link")
        );
        assert!(read(&temp.path().join("nowhere")).is_err());
    }
}
