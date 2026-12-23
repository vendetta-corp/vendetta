//! Where a plugin comes from: `OWNER/REPO[/SUBDIR]` on GitHub,
//! `HOST/OWNER/REPO[/SUBDIR]` on any forge, or any git URL or local path,
//! with `//SUBDIR` after it. Fetching one is `plugins::install`'s.

use crate::project_identity::{refused, split_login};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use vendetta_protocol::shared_keys::user_info;

/// Any of it may be shown but `login`, which is never serialized: a record or
/// the config, which keep it, are written with [`Source::given`].
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(from = "Kept")]
pub struct Source {
    /// As the owner gave it, without its login.
    pub text: String,
    /// The repository, without its login: two sources with one `url` are the
    /// same repository's.
    pub url: String,
    /// The plugin's folder in the repository.
    pub subdir: Option<String>,
    /// A branch or tag; the default branch when none.
    #[serde(rename = "ref")]
    pub git_ref: Option<String>,
    /// The user info the owner gave in the URL, which fetching it takes.
    #[serde(skip)]
    pub login: Option<String>,
}

/// A source as a record keeps it: its `text` with its login.
#[derive(Deserialize)]
struct Kept {
    text: String,
    url: String,
    subdir: Option<String>,
    #[serde(rename = "ref")]
    git_ref: Option<String>,
}

impl From<Kept> for Source {
    fn from(kept: Kept) -> Self {
        let (text, login) = split(&kept.text);
        Self {
            text,
            url: split(&kept.url).0,
            subdir: kept.subdir,
            git_ref: kept.git_ref,
            login,
        }
    }
}

/// A source's `text` without its login, and that login.
fn split(text: &str) -> (String, Option<String>) {
    match scheme(text) {
        Some(_) => split_login(text),
        None => (text.to_owned(), None),
    }
}

/// The scheme of a URL git clones, in any case, and what follows its `://`.
fn scheme(text: &str) -> Option<(String, &str)> {
    let (scheme, rest) = text.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    ["https", "http", "ssh", "git", "file"]
        .contains(&scheme.as_str())
        .then_some((scheme, rest))
}

/// `git@host:path`.
fn scp_like(text: &str) -> bool {
    text.split_once(':').is_some_and(|(user_host, _)| {
        user_host.contains('@') && !user_host.contains('/') && scheme(text).is_none()
    })
}

/// A relative path that stays inside its folder: no `..`, no leading `/`.
pub fn inside(path: &str) -> bool {
    let path = path.strip_prefix("./").unwrap_or(path);
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn checked_subdir(subdir: &str) -> Result<Option<String>> {
    let subdir = subdir.trim_matches('/');
    if subdir.is_empty() {
        return Ok(None);
    }
    ensure!(
        inside(subdir),
        "{}: a folder in the repository",
        refused(subdir)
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
        ensure!(
            !text.starts_with('-'),
            "{}: not a repository",
            refused(text)
        );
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
        let scheme = scheme(text).map(|(scheme, _)| scheme);
        if scheme.is_some() || scp_like(text) || local {
            ensure!(
                local || scheme.as_deref() == Some("file") || !text.contains(char::is_whitespace),
                "{}: a git URL holds no white space",
                refused(text)
            );
            let (text, login) = split(text);
            let start = scheme.as_ref().map_or(0, |scheme| scheme.len() + 3);
            let (url, subdir) = match text[start..].find("//") {
                Some(at) => (
                    &text[..start + at],
                    checked_subdir(&text[start + at + 2..])?,
                ),
                None => (text.as_str(), None),
            };
            let url = if local {
                let path = match url.strip_prefix("~/") {
                    Some(rest) => std::path::PathBuf::from(
                        vendetta_protocol_rt::dirs::var_os("HOME").context("No HOME")?,
                    )
                    .join(rest),
                    None => std::path::absolute(url)?,
                };
                format!("file://{}", path.display())
            } else if let Some(scheme) = scheme {
                // Git takes a scheme in lower case alone.
                format!("{scheme}{}", &url[scheme.len()..])
            } else {
                url.to_owned()
            };
            return Ok(Self {
                url,
                subdir,
                text,
                git_ref,
                login,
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
            "{}: OWNER/REPO, HOST/OWNER/REPO, or a git URL",
            refused(text)
        );
        let host = parts[0].contains(['.', ':']);
        let (host, rest) = if host {
            (parts[0], &parts[1..])
        } else {
            ("github.com", &parts[..])
        };
        ensure!(
            rest.len() >= 2,
            "{}: OWNER/REPO, HOST/OWNER/REPO, or a git URL",
            refused(text)
        );
        let repo = rest[1].strip_suffix(".git").unwrap_or(rest[1]);
        Ok(Self {
            text: text.to_owned(),
            url: format!("https://{host}/{}/{repo}.git", rest[0]),
            subdir: checked_subdir(&rest[2..].join("/"))?,
            git_ref,
            login: None,
        })
    }

    /// Without a login of its own, it has what the newest item of the same
    /// repository and folder was given with ([`Source::known`]), as a listing
    /// shows that one.
    pub fn signed_in(mut self, known: impl IntoIterator<Item = (Self, i64)>) -> Self {
        if self.login.is_none() {
            self.login = known
                .into_iter()
                .filter(|(known, _)| known.same(&self))
                .max_by_key(|(_, at)| *at)
                .and_then(|(known, _)| known.login);
        }
        self
    }

    /// Whether both name one folder of one repository.
    fn same(&self, other: &Self) -> bool {
        self.url == other.url && self.subdir == other.subdir
    }

    /// What one plugin or workflow was given with, and when it was installed:
    /// the source its config names, and the one it was `installed` from unless
    /// the config names that too, with a login or none.
    pub fn known(configured: Option<Self>, installed: Option<(Self, i64)>) -> Vec<(Self, i64)> {
        let at = installed.as_ref().map_or(0, |(_, at)| *at);
        let named = |source: &Self| configured.as_ref().is_some_and(|c| c.same(source));
        let installed = installed.filter(|(installed, _)| !named(installed));
        let configured = configured.map(|configured| (configured, at));
        configured.into_iter().chain(installed).collect()
    }

    /// As the owner gave it, its login too: for a record and the config.
    pub fn given(&self) -> String {
        self.with_login(&self.text)
    }

    /// What git clones.
    pub fn fetched(&self) -> String {
        self.with_login(&self.url)
    }

    fn with_login(&self, url: &str) -> String {
        match (&self.login, url.split_once("://")) {
            (Some(login), Some((scheme, rest))) => {
                let rest = user_info(rest).map_or(rest, |at| &rest[at + 1..]);
                format!("{scheme}://{login}@{rest}")
            }
            _ => url.to_owned(),
        }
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
    fn a_source_is_shown_and_its_errors_said_without_user_info() {
        let source = parse("https://me:pw@127.0.0.1:1/me/notes//docs");
        assert_eq!(source.fetched(), "https://me:pw@127.0.0.1:1/me/notes");
        assert_eq!(source.text, "https://127.0.0.1:1/me/notes//docs");
        // Nothing listens there.
        let staging = tempfile::tempdir().unwrap();
        let error = crate::install::fetch::stage(&source, staging.path(), false)
            .err()
            .unwrap();
        let error = format!("{error:#}");
        assert!(error.contains("https://127.0.0.1:1/me/notes"), "{error}");
        assert!(!error.contains("me:pw"), "{error}");
    }

    #[test]
    fn a_refused_source_is_named_without_its_user_info() {
        for (bad, named) in [
            ("ftp://me:invented-pw@h.dev/o/r", "…@h.dev/o/r: OWNER/REPO"),
            ("me:invented-pw@h.dev/o/r", "…@h.dev/o/r: OWNER/REPO"),
            ("-u=https://me:invented-pw@h.dev/o/r", "…@h.dev/o/r: not"),
            (
                "https://h.dev/o//../https://me:invented-pw@h.dev",
                "…@h.dev: a folder",
            ),
            ("https://me:invented-pw @h.dev/o/r", "…@h.dev/o/r: a git"),
            ("https://me:a invented-pw@h.dev/o/r", "…@h.dev/o/r: a git"),
            ("https://h.dev/o/my notes", "https://h.dev/o/my notes: a"),
        ] {
            let error = Source::parse(bad, None).unwrap_err().to_string();
            assert!(error.starts_with(named), "{error}");
            assert!(!error.contains("invented-pw"), "{error}");
        }
    }

    #[test]
    fn a_urls_scheme_is_read_in_any_case_and_its_user_info_holds_no_folder() {
        for (written, fetched, text) in [
            (
                "HTTPS://me:pw@h.dev/o/r//docs",
                "https://me:pw@h.dev/o/r",
                "HTTPS://h.dev/o/r//docs",
            ),
            (
                "https://me:a//b@h.dev/o/r//docs",
                "https://me:a//b@h.dev/o/r",
                "https://h.dev/o/r//docs",
            ),
            (
                "ssh://git:pw@h.dev/o/r//docs",
                "ssh://git:pw@h.dev/o/r",
                "ssh://git@h.dev/o/r//docs",
            ),
        ] {
            let source = parse(written);
            assert_eq!(source.fetched(), fetched);
            assert_eq!(source.text, text);
            assert_eq!(source.subdir.as_deref(), Some("docs"));
            assert_eq!(source.given(), written);
        }
        assert_eq!(
            parse("/srv/my notes//docs").url,
            "file:///srv/my notes",
            "a folder's name may hold white space"
        );
    }

    #[test]
    fn a_source_is_written_without_its_login_and_read_from_a_record_with_it() {
        let source = parse("https://me:invented-pw@h.dev/o/r");
        let mut kept = serde_json::to_value(&source).unwrap();
        assert!(!kept.to_string().contains("invented-pw"), "{kept}");
        kept["text"] = source.given().into();
        assert_eq!(serde_json::from_value::<Source>(kept).unwrap(), source);
        // One written before `url` lost it.
        let older = serde_json::json!({"text": source.given(), "url": source.fetched()});
        assert_eq!(serde_json::from_value::<Source>(older).unwrap(), source);
    }

    #[test]
    fn a_source_without_a_login_has_the_newest_of_its_own_folder() {
        let known = || {
            [
                ("https://me:other@h.dev/o/other", 9),
                ("https://me:new@h.dev/o/r//a", 2),
                ("https://me:old@h.dev/o/r//a", 1),
                ("https://h.dev/o/r//a", 3),
                ("https://me:b@h.dev/o/r//b", 4),
                ("https://me:older@h.dev/o/r//b", 3),
                ("https://h.dev/o/r//none", 5),
            ]
            .map(|(text, at)| (parse(text), at))
        };
        for (text, login) in [
            ("https://h.dev/o/r//a", None),
            ("https://h.dev/o/r//b", Some("me:b")),
            ("https://h.dev/o/r//none", None),
            ("https://h.dev/o/r//c", None),
            ("https://me:mine@h.dev/o/r//a", Some("me:mine")),
            ("h.dev/o/r", None),
        ] {
            let source = parse(text).signed_in(known());
            assert_eq!(source.login.as_deref(), login, "{text}");
        }
    }

    #[test]
    fn an_items_config_says_the_login_of_the_folder_it_names() {
        let known = |configured: Option<&str>| {
            let installed = parse("https://me:kept@h.dev/o/r");
            Source::known(configured.map(parse), Some((installed, 7)))
        };
        let kept = (parse("https://me:kept@h.dev/o/r"), 7);
        assert_eq!(known(None), std::slice::from_ref(&kept));
        for same in ["https://me:new@h.dev/o/r", "https://h.dev/o/r"] {
            assert_eq!(known(Some(same)), [(parse(same), 7)]);
        }
        for other in ["https://me:new@h.dev/o/other", "https://h.dev/o/r//docs"] {
            assert_eq!(known(Some(other)), [(parse(other), 7), kept.clone()]);
        }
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
