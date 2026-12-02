//! Where a plugin comes from: `OWNER/REPO[/SUBDIR]` on GitHub,
//! `HOST/OWNER/REPO[/SUBDIR]` on any forge, or any git URL or local path,
//! with `//SUBDIR` after it.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Source {
    /// As the owner gave it, which `update` fetches again.
    pub text: String,
    /// What git clones.
    pub url: String,
    /// The plugin's folder in the repository.
    #[serde(default)]
    pub subdir: Option<String>,
    /// A branch or tag; the default branch when none.
    #[serde(default, rename = "ref")]
    pub git_ref: Option<String>,
}

fn scheme(text: &str) -> bool {
    ["https://", "http://", "ssh://", "git://", "file://"]
        .iter()
        .any(|scheme| text.starts_with(scheme))
}

/// `git@host:path`.
fn scp_like(text: &str) -> bool {
    text.split_once(':').is_some_and(|(user_host, _)| {
        user_host.contains('@') && !user_host.contains('/') && !scheme(text)
    })
}

fn checked_subdir(subdir: &str) -> Result<Option<String>> {
    let subdir = subdir.trim_matches('/');
    if subdir.is_empty() {
        return Ok(None);
    }
    ensure!(
        super::manifest::inside(subdir),
        "{subdir}: a folder in the repository"
    );
    Ok(Some(subdir.to_owned()))
}

impl Source {
    pub fn parse(text: &str, git_ref: Option<&str>) -> Result<Self> {
        let text = text.trim();
        ensure!(
            !text.is_empty() && text.len() <= 2000 && !text.chars().any(char::is_control),
            "Name a plugin's repository, such as OWNER/REPO"
        );
        ensure!(!text.starts_with('-'), "{text}: not a repository");
        if let Some(git_ref) = git_ref {
            ensure!(
                !git_ref.is_empty()
                    && !git_ref.starts_with('-')
                    && !git_ref.chars().any(|c| c.is_control() || c == ' '),
                "--ref: a branch or tag"
            );
        }
        let git_ref = git_ref.map(str::to_owned);
        // A URL or path, with `//SUBDIR` after it.
        let local = text.starts_with('/') || text.starts_with("./") || text.starts_with("~/");
        if scheme(text) || scp_like(text) || local {
            let start = text.find("://").map_or(0, |at| at + 3);
            let (url, subdir) = match text[start..].find("//") {
                Some(at) => (
                    &text[..start + at],
                    checked_subdir(&text[start + at + 2..])?,
                ),
                None => (text, None),
            };
            let url = if local {
                let path = match url.strip_prefix("~/") {
                    Some(rest) => std::path::PathBuf::from(
                        vendetta_protocol::dirs::var_os("HOME").context("No HOME")?,
                    )
                    .join(rest),
                    None => std::path::absolute(url)?,
                };
                format!("file://{}", path.display())
            } else {
                url.to_owned()
            };
            return Ok(Self {
                text: text.to_owned(),
                url,
                subdir,
                git_ref,
            });
        }
        let parts: Vec<&str> = text.split('/').collect();
        ensure!(
            parts.iter().all(|part| !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
                && *part != "."
                && *part != ".."),
            "{text}: OWNER/REPO, HOST/OWNER/REPO, or a git URL"
        );
        let host = parts[0].contains(['.', ':']);
        let (host, rest) = if host {
            (parts[0], &parts[1..])
        } else {
            ("github.com", &parts[..])
        };
        ensure!(
            rest.len() >= 2,
            "{text}: OWNER/REPO, HOST/OWNER/REPO, or a git URL"
        );
        let repo = rest[1].strip_suffix(".git").unwrap_or(rest[1]);
        Ok(Self {
            text: text.to_owned(),
            url: format!("https://{host}/{}/{repo}.git", rest[0]),
            subdir: checked_subdir(&rest[2..].join("/"))?,
            git_ref,
        })
    }

    /// Clones it into `into` (absent), its default branch or `ref`, and
    /// gives the commit.
    pub fn fetch(&self, into: &std::path::Path, quiet: bool) -> Result<String> {
        let mut argv: Vec<String> = ["git", "clone", "--quiet", "--depth", "1", "--no-tags"]
            .map(str::to_owned)
            .into();
        if let Some(git_ref) = &self.git_ref {
            argv.extend(["--branch".into(), git_ref.clone()]);
        }
        argv.extend([
            "--".into(),
            self.url.clone(),
            into.to_string_lossy().into_owned(),
        ]);
        super::run(&argv, None, super::FETCH_TIME, quiet)
            .with_context(|| format!("Fetching {}", self.url))?;
        let output = std::process::Command::new("git")
            .args(["-C"])
            .arg(into)
            .args(["rev-parse", "HEAD"])
            .output()?;
        ensure!(output.status.success(), "{}: no commit", self.url);
        let commit = String::from_utf8(output.stdout)?.trim().to_owned();
        ensure!(
            commit.len() >= 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "{}: no commit",
            self.url
        );
        Ok(commit)
    }

    /// The plugin's folder in a clone at `checkout`.
    pub fn folder(&self, checkout: &std::path::Path) -> std::path::PathBuf {
        match &self.subdir {
            Some(subdir) => checkout.join(subdir),
            None => checkout.to_path_buf(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Source {
        Source::parse(text, None).unwrap()
    }

    #[test]
    fn short_forms_name_github_or_a_forge_and_a_folder() {
        let github = parse("me/notes");
        assert_eq!(github.url, "https://github.com/me/notes.git");
        assert_eq!(github.subdir, None);
        let forge = parse("git.example.com/me/tools/plugins/notes");
        assert_eq!(forge.url, "https://git.example.com/me/tools.git");
        assert_eq!(forge.subdir.as_deref(), Some("plugins/notes"));
        assert_eq!(parse("me/notes.git").url, "https://github.com/me/notes.git");
    }

    #[test]
    fn urls_and_paths_take_a_folder_after_two_slashes() {
        let url = parse("https://git.example.com/me/tools.git//plugins/notes");
        assert_eq!(url.url, "https://git.example.com/me/tools.git");
        assert_eq!(url.subdir.as_deref(), Some("plugins/notes"));
        let scp = parse("git@example.com:me/notes.git");
        assert_eq!(scp.url, "git@example.com:me/notes.git");
        let local = parse("/srv/notes");
        assert_eq!(local.url, "file:///srv/notes");
    }

    #[test]
    fn a_source_is_refused_for_what_leaves_its_repository() {
        for bad in [
            "me",
            "me/../x",
            "--upload-pack=x/y",
            "https://h/r//../x",
            "",
        ] {
            assert!(Source::parse(bad, None).is_err(), "{bad}");
        }
        assert!(Source::parse("me/notes", Some("--evil")).is_err());
    }
}
