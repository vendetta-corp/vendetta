//! Which repos the page lists: each project's folder's git remotes
//! (`list_tmux_sessions`, the projects the apps' New agent offers), read
//! with `git config`, bounded in time.

use std::{
    collections::BTreeMap,
    io::Read,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use vendetta_forge::{RepoId, parse_remote};

const GIT_TIME: Duration = Duration::from_secs(5);

/// The remotes' URLs of the repository at `dir`, `origin` first; none when
/// it is not one or git takes too long.
pub fn remotes(dir: &Path) -> Vec<String> {
    let Ok(mut child) = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["config", "--get-regexp", r"^remote\..*\.url$"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Vec::new();
    };
    let deadline = Instant::now() + GIT_TIME;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Vec::new();
            }
        }
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    parse_config(&out)
}

/// `remote.NAME.url URL` lines, `origin`'s first.
fn parse_config(text: &str) -> Vec<String> {
    let mut urls: Vec<(bool, String)> = text
        .lines()
        .filter_map(|line| {
            let (key, url) = line.split_once(' ')?;
            Some((key != "remote.origin.url", url.trim().to_owned()))
        })
        .collect();
    urls.sort_by_key(|(other, _)| *other);
    urls.into_iter().map(|(_, url)| url).collect()
}

/// Each repo some project's folder names as a remote, to that project: the
/// first project by name wins a repo two share.
pub fn map(projects: &[(String, String)]) -> BTreeMap<RepoId, String> {
    let mut sorted = projects.to_vec();
    sorted.sort();
    let mut repos = BTreeMap::new();
    for (name, cwd) in sorted {
        for url in remotes(Path::new(&cwd)) {
            if let Some(repo) = parse_remote(&url) {
                repos.entry(repo).or_insert_with(|| name.clone());
            }
        }
    }
    repos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_comes_first() {
        let text = "remote.upstream.url https://github.com/up/app\nremote.origin.url git@github.com:me/app.git\n";
        assert_eq!(
            parse_config(text),
            ["git@github.com:me/app.git", "https://github.com/up/app"]
        );
    }

    #[test]
    fn a_folder_that_is_no_repository_has_no_remotes() {
        assert!(remotes(Path::new("/")).is_empty());
    }
}
