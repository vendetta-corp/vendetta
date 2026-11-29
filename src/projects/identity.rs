//! A repository's identity (docs/dev/projects.md): the checkout a folder is in,
//! and the id of the project it belongs to, read from the repository's own
//! files, never by running git. The id is `git:` and the origin's normalized
//! URL, else the default branch's upstream remote's; a repository with no
//! remote is `local:PLACE:DIGEST`, of its common directory.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The most a repository's `config`, `HEAD`, or `.git` file read here may hold.
const MAX_FILE: u64 = 256 * 1024;
/// A remote that is another repository on this computer is followed this far.
const MAX_HOPS: usize = 4;

/// The checkout a folder is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    /// Its working tree's top: the checkout, or the worktree.
    pub top: PathBuf,
    /// The repository's common directory, shared by all its worktrees.
    pub common: PathBuf,
    /// Its own git directory, holding its `HEAD`: a worktree's is apart.
    pub git: PathBuf,
}

impl Root {
    /// The folder of the repository's main checkout: what it is named after.
    pub fn main_top(&self) -> PathBuf {
        if self.common.file_name().is_some_and(|name| name == ".git") {
            self.common
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default()
        } else {
            // A bare repository: named after itself.
            self.common.clone()
        }
    }
}

fn read(path: &Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let mut text = String::new();
    file.take(MAX_FILE).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The checkout `cwd` is in: the nearest folder holding `.git`, a folder or a
/// worktree's file naming its git directory.
pub fn root(cwd: &Path) -> Option<Root> {
    if !cwd.is_absolute() {
        return None;
    }
    let top = cwd.ancestors().find(|dir| dir.join(".git").exists())?;
    let dot_git = top.join(".git");
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let text = read(&dot_git)?;
        let named = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
        if named.is_absolute() {
            named
        } else {
            top.join(named)
        }
    };
    let git = git_dir.clone();
    let common = match read(&git_dir.join("commondir")) {
        Some(text) => {
            let named = PathBuf::from(text.trim());
            if named.is_absolute() {
                named
            } else {
                git_dir.join(named)
            }
        }
        None => git_dir,
    };
    let common = common.canonicalize().unwrap_or(common);
    Some(Root {
        top: top.to_path_buf(),
        common,
        git,
    })
}

/// The branch the checkout has out, from its `HEAD`; a detached one's
/// commit, shortened. None when `HEAD` is unreadable.
pub fn branch(root: &Root) -> Option<String> {
    let head = read(&root.git.join("HEAD"))?;
    let head = head.trim();
    if let Some(name) = head.strip_prefix("ref:") {
        let name = name.trim();
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        return (!name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control))
            .then(|| name.to_owned());
    }
    (head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit())).then(|| head[..7].to_owned())
}

/// One `[section "sub"]` of a git config, as `(section, subsection, key, value)`
/// lines; enough of git's format for remotes and branches.
fn entries(text: &str) -> Vec<(String, String, String, String)> {
    let mut found = Vec::new();
    let (mut section, mut sub) = (String::new(), String::new());
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
            match header.split_once(char::is_whitespace) {
                Some((name, rest)) => {
                    section = name.to_ascii_lowercase();
                    sub = rest.trim().trim_matches('"').to_owned();
                }
                None => match header.split_once('.') {
                    Some((name, rest)) => {
                        section = name.to_ascii_lowercase();
                        sub = rest.to_owned();
                    }
                    None => {
                        section = header.to_ascii_lowercase();
                        sub.clear();
                    }
                },
            }
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('"').to_owned();
            found.push((
                section.clone(),
                sub.clone(),
                key.trim().to_ascii_lowercase(),
                value,
            ));
        }
    }
    found
}

fn get<'a>(
    config: &'a [(String, String, String, String)],
    section: &str,
    sub: &str,
    key: &str,
) -> Option<&'a str> {
    config
        .iter()
        .find(|(s, b, k, _)| s == section && b == sub && k == key)
        .map(|(.., value)| value.as_str())
}

/// The remote that names the repository: origin, else its default branch's
/// upstream remote.
pub fn remote_name(common: &Path) -> Option<String> {
    let config = entries(&read(&common.join("config")).unwrap_or_default());
    if get(&config, "remote", "origin", "url").is_some() {
        return Some("origin".into());
    }
    let head = read(&common.join("HEAD"))?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?;
    let remote = get(&config, "branch", branch, "remote")?;
    get(&config, "remote", remote, "url").map(|_| remote.to_owned())
}

/// The URL of [`remote_name`]'s remote.
pub fn remote_url(common: &Path) -> Option<String> {
    let remote = remote_name(common)?;
    let config = entries(&read(&common.join("config")).unwrap_or_default());
    get(&config, "remote", &remote, "url").map(str::to_owned)
}

/// A small file of the repository's, such as a ref, bounded.
pub fn read_small(path: &Path) -> Option<String> {
    read(path)
}

/// A remote URL as an id's: host lower-cased, no scheme, credentials, port,
/// or `.git`, so a repository's https, ssh, and `git@HOST:` remotes are one.
/// `None` for one that names a folder on this computer.
pub fn normalize(url: &str) -> Option<String> {
    let url = url.trim();
    let (authority, path) = match url.split_once("://") {
        Some((scheme, rest)) => {
            if scheme.eq_ignore_ascii_case("file") {
                return None;
            }
            match rest.split_once('/') {
                Some((authority, path)) => (authority, path),
                None => (rest, ""),
            }
        }
        // scp form, `[user@]host:path`, never a path with a slash before the colon.
        None => {
            let (authority, path) = url.split_once(':')?;
            if authority.is_empty() || authority.contains('/') {
                return None;
            }
            (authority, path)
        }
    };
    let host = authority.rsplit('@').next()?;
    let host = match host.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => host,
    };
    let host = host.to_ascii_lowercase();
    let path = path.trim_matches('/');
    let path = path
        .strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/');
    if host.is_empty() || path.is_empty() || path.split('/').any(|part| part == "..") {
        return None;
    }
    Some(format!("{host}/{path}"))
}

/// The project id of the repository at `root`, on `place`.
pub fn id(root: &Root, place: &str) -> String {
    let mut common = root.common.clone();
    for _ in 0..MAX_HOPS {
        let Some(url) = remote_url(&common) else {
            break;
        };
        if let Some(normalized) = normalize(&url) {
            return format!("git:{normalized}");
        }
        // Another repository on this computer: the project is that one's.
        let folder = PathBuf::from(url.strip_prefix("file://").unwrap_or(&url));
        let Some(next) = folder
            .is_absolute()
            .then(|| self::root(&folder).map(|root| root.common))
            .flatten()
            .or_else(|| folder.join("HEAD").is_file().then(|| folder.clone()))
        else {
            break;
        };
        let next = next.canonicalize().unwrap_or(next);
        if next == common {
            break;
        }
        common = next;
    }
    local(&common, place)
}

/// The id of a repository with no remote, by its common folder: what
/// [`id`] gives one, and a machine's clone keeps once its folder here is
/// no repository any more.
pub fn local(common: &Path, place: &str) -> String {
    let digest = Sha256::digest(common.to_string_lossy().as_bytes());
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("local:{place}:{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repositorys_remotes_normalize_to_one_id() {
        let same = [
            "https://git.Example.dev/owner/repo.git",
            "https://user:secret@git.example.dev/owner/repo",
            "ssh://git@git.example.dev:2222/owner/repo.git",
            "git@git.example.dev:owner/repo.git",
            "git.example.dev:owner/repo/",
        ];
        for url in same {
            assert_eq!(
                normalize(url).as_deref(),
                Some("git.example.dev/owner/repo"),
                "{url}"
            );
        }
        for local in [
            "/home/u/repo",
            "file:///home/u/repo",
            "../repo",
            "x/y:z",
            "https://h/",
            "https://h/../x",
        ] {
            assert_eq!(normalize(local), None, "{local}");
        }
    }

    #[test]
    fn a_local_repositorys_id_is_its_common_folders_so_it_can_be_kept_without_it() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().canonicalize().unwrap().join("solo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        let found = id(&root(&repo).unwrap(), "host");
        assert!(found.starts_with("local:host:"), "{found}");
        // What a machine's clone keeps once this folder is no repository.
        assert_eq!(found, local(&repo.join(".git"), "host"));
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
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
        assert!(status.status.success(), "{args:?}: {status:?}");
    }

    #[test]
    fn worktrees_and_folder_remotes_are_one_project() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&repo, &["worktree", "add", "-q", "-b", "side", "../side"]);
        let main = root(&repo.join("src")).unwrap();
        let side = root(&base.join("side")).unwrap();
        assert_eq!(main.top, repo);
        assert_eq!(side.top, base.join("side"));
        assert_eq!(side.common, main.common);
        assert_eq!(side.main_top(), repo);
        // Each has its own branch out, read from its own HEAD.
        assert_eq!(branch(&side).as_deref(), Some("side"));
        let main_branch = branch(&main).unwrap();
        assert!(
            main_branch == "main" || main_branch == "master",
            "{main_branch}"
        );
        git(&base.join("side"), &["checkout", "-q", "--detach"]);
        let detached = branch(&side).unwrap();
        assert_eq!(detached.len(), 7);
        assert!(
            detached.chars().all(|c| c.is_ascii_hexdigit()),
            "{detached}"
        );
        // No remote: local to its place, the same for both worktrees.
        let local = id(&main, "host");
        assert!(local.starts_with("local:host:"), "{local}");
        assert_eq!(id(&side, "host"), local);
        // A clone of it, by folder, joins it; with an origin, both are that.
        git(&base, &["clone", "-q", repo.to_str().unwrap(), "copy"]);
        let copy = root(&base.join("copy")).unwrap();
        assert_eq!(id(&copy, "host"), local);
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "git@git.example.dev:owner/repo.git",
            ],
        );
        assert_eq!(id(&main, "host"), "git:git.example.dev/owner/repo");
        assert_eq!(id(&copy, "host"), "git:git.example.dev/owner/repo");
        // No origin, but the default branch's upstream.
        let other = base.join("other");
        std::fs::create_dir_all(&other).unwrap();
        git(&other, &["init", "-q"]);
        git(&other, &["remote", "add", "up", "https://h.dev/a/b"]);
        git(&other, &["config", "branch.main.remote", "up"]);
        assert_eq!(id(&root(&other).unwrap(), "host"), "git:h.dev/a/b");
        assert!(root(Path::new("relative")).is_none());
    }
}
