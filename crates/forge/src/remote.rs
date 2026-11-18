//! Git remotes as repos: `https://HOST/PATH(.git)`, `ssh://[USER@]HOST[:PORT]/PATH`,
//! and `[USER@]HOST:PATH`. Credentials and ports never reach a [`RepoId`].

use crate::RepoId;

/// The repo a remote names, or none for a local path, an unknown scheme, or
/// a path that is not `OWNER/REPO` (at least two segments).
pub fn parse_remote(url: &str) -> Option<RepoId> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let (authority, path) = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("ssh://"))
        .or_else(|| url.strip_prefix("git+ssh://"))
    {
        rest.split_once('/')?
    } else if url.contains("://") || url.starts_with('/') || url.starts_with('.') {
        return None;
    } else {
        // scp-like: [USER@]HOST:PATH.
        let (authority, path) = url.split_once(':')?;
        (authority, path.trim_start_matches('/'))
    };
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host.split(':').next()?.to_ascii_lowercase();
    let host_ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    let segments: Vec<&str> = path.split('/').collect();
    let segment_ok = |part: &&str| {
        !part.is_empty()
            && *part != "."
            && *part != ".."
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-._~".contains(c))
    };
    (host_ok && segments.len() >= 2 && segments.iter().all(segment_ok)).then(|| RepoId {
        host,
        path: segments.join("/"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(host: &str, path: &str) -> Option<RepoId> {
        Some(RepoId {
            host: host.into(),
            path: path.into(),
        })
    }

    #[test]
    fn remotes_of_every_shape_name_their_repo() {
        let app = repo("github.com", "ana/app");
        for url in [
            "https://github.com/ana/app",
            "https://github.com/ana/app.git",
            "https://github.com/ana/app/",
            "https://user:secret@github.com/ana/app.git",
            "ssh://git@github.com/ana/app.git",
            "ssh://git@GitHub.com:22/ana/app",
            "git+ssh://git@github.com/ana/app",
            "git@github.com:ana/app.git",
            "github.com:ana/app",
        ] {
            assert_eq!(parse_remote(url), app, "{url}");
        }
        assert_eq!(
            parse_remote("git@gitlab.com:group/sub/app.git"),
            repo("gitlab.com", "group/sub/app")
        );
        assert_eq!(
            parse_remote("ssh://git@git.example.dev:2222/me/vendetta.git"),
            repo("git.example.dev", "me/vendetta")
        );
    }

    #[test]
    fn local_paths_and_odd_remotes_name_none() {
        for url in [
            "",
            "/srv/git/app.git",
            "../app",
            "file:///srv/git/app",
            "https://github.com/app",
            "https://github.com/ana/../app",
            "git@github.com:ana",
            "https://bad host/ana/app",
            "https://github.com/ana/a%20b",
        ] {
            assert_eq!(parse_remote(url), None, "{url}");
        }
    }
}
