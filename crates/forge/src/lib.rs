//! Issues and pull requests across forges (docs/dev/forges.md): the
//! normalized [`Item`], the [`Forge`] trait each provider implements, repo
//! remotes as [`RepoId`]s, the refresh policy ([`poll`]), and a [`fake`]
//! forge for tests. No HTTP here: each provider brings its own client.

pub mod fake;
pub mod poll;
pub mod remote;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

pub use remote::parse_remote;

/// Which API a host speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForgeKind {
    Github,
    Gitlab,
    Forgejo,
}

impl ForgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitlab => "gitlab",
            Self::Forgejo => "forgejo",
        }
    }

    /// What this forge calls a pull request, for labels and drafts.
    pub fn pull_word(self) -> &'static str {
        match self {
            Self::Gitlab => "MR",
            Self::Github | Self::Forgejo => "PR",
        }
    }

    /// The marker before a pull request's number in its forge's own words:
    /// `!12` on GitLab, `#12` elsewhere.
    pub fn pull_sigil(self) -> char {
        match self {
            Self::Gitlab => '!',
            Self::Github | Self::Forgejo => '#',
        }
    }
}

/// A repository on a host: `path` is `OWNER/REPO`, or GitLab's
/// `GROUP/SUBGROUP/…/REPO`, as the remote names it (case kept).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RepoId {
    pub host: String,
    pub path: String,
}

impl RepoId {
    /// The repository's web page.
    pub fn web_url(&self) -> String {
        format!("https://{}/{}", self.host, self.path)
    }
}

impl fmt::Display for RepoId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.host, self.path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Issue,
    /// A pull request, or GitLab's merge request.
    Pull,
}

impl ItemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Issue => "issue",
            Self::Pull => "pull",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemState {
    Open,
    Closed,
    /// Pulls only.
    Merged,
}

impl ItemState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
            Self::Merged => "merged",
        }
    }
}

/// A pull's CI: its head commit's checks and statuses together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Checks {
    Pending,
    Passed,
    Failed,
}

/// Where a pull's review stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Review {
    Approved,
    ChangesRequested,
    /// Waiting for a review the forge requires.
    Required,
}

/// An open pull's CI and review, read apart from the listing
/// ([`Forge::pulls`]): neither moves a pull's `updated_at` reliably.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullStatus {
    #[serde(default)]
    pub checks: Option<Checks>,
    #[serde(default)]
    pub review: Option<Review>,
    /// Logins asked to review, who have not yet.
    #[serde(default)]
    pub reviewers: Vec<String>,
}

/// An issue or a pull request, as every provider reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub forge: ForgeKind,
    pub repo: RepoId,
    /// The number the forge shows (`#12`, GitLab's `!12` for an MR).
    pub number: u64,
    pub kind: ItemKind,
    pub state: ItemState,
    pub title: String,
    /// Logins.
    pub author: String,
    #[serde(default)]
    pub assignees: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    /// The item's web page, https.
    pub url: String,
    pub updated_ms: u64,
    #[serde(default)]
    pub draft: bool,
    /// Open pulls only, once [`Forge::pulls`] has answered.
    #[serde(default)]
    pub status: Option<PullStatus>,
}

impl Item {
    /// Unique across every forge: `HOST/PATH:KIND:NUMBER`. An issue and a
    /// pull share a number space on GitHub and Forgejo, never on GitLab, so
    /// the kind is part of it.
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.repo, self.kind.as_str(), self.number)
    }

    /// `#12`, or `!12` for a GitLab MR.
    pub fn reference(&self) -> String {
        let sigil = match self.kind {
            ItemKind::Issue => '#',
            ItemKind::Pull => self.forge.pull_sigil(),
        };
        format!("{sigil}{}", self.number)
    }

    /// "Issue", "PR", or "MR".
    pub fn kind_word(&self) -> &'static str {
        match self.kind {
            ItemKind::Issue => "Issue",
            ItemKind::Pull => self.forge.pull_word(),
        }
    }

    /// How the item relates to `account` (a login on its host): the
    /// `mine` facet's values.
    pub fn mine(&self, account: Option<&str>) -> Vec<&'static str> {
        let Some(account) = account else {
            return Vec::new();
        };
        let same = |login: &str| login.eq_ignore_ascii_case(account);
        let mut mine = Vec::new();
        if self.assignees.iter().any(|login| same(login)) {
            mine.push("assigned");
        }
        if same(&self.author) {
            mine.push("authored");
        }
        if self
            .status
            .as_ref()
            .is_some_and(|status| status.reviewers.iter().any(|login| same(login)))
        {
            mine.push("review");
        }
        mine
    }

    /// What forwarding the item to an agent, or starting one on it, puts
    /// in the composer: the owner adds the ask ("fix it") after it.
    pub fn draft(&self) -> String {
        format!(
            "{} {} in {}: {}\n{}\n\n",
            self.kind_word(),
            self.reference(),
            self.repo.path,
            one_line(&self.title),
            self.url
        )
    }
}

/// Whether `url` is a link the apps open and copy: https, at most 2,000
/// characters, no spaces or control characters. Providers' items with any
/// other are dropped.
pub fn web_link(url: &str) -> bool {
    url.len() <= 2000
        && url.len() > "https://".len()
        && url.starts_with("https://")
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a listing asks for: every open item, and those closed or merged
/// since `closed_since_ms`, newest first, at most `limit` of each kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListQuery {
    pub closed_since_ms: u64,
    pub limit: usize,
}

/// A listing: the repo's items, or that nothing changed since `etag`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listing {
    Items {
        items: Vec<Item>,
        /// The validator to send next time (ETag, or Last-Modified), when
        /// the forge gave one.
        etag: Option<String>,
    },
    NotModified,
}

/// Why a call failed, as the refresh policy needs to know it. Never holds a
/// token, a header, or a response body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeError {
    /// The token is missing, expired, or refused: wait for a new one.
    Unauthorized,
    /// 403/429 with a rate limit: nothing before `retry_at_ms` (from
    /// Retry-After or the reset header; else the policy's backoff).
    RateLimited { retry_at_ms: Option<u64> },
    /// The repo does not exist, or the account cannot see it.
    NotFound,
    /// Anything else, in a sentence for the log.
    Other(String),
}

impl fmt::Display for ForgeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => write!(formatter, "the token was refused"),
            Self::RateLimited { .. } => write!(formatter, "rate limited"),
            Self::NotFound => write!(formatter, "not found, or not visible to this account"),
            Self::Other(text) => write!(formatter, "{text}"),
        }
    }
}

impl std::error::Error for ForgeError {}

/// One host's API, with its token. Calls block, each bounded by the
/// provider's own timeout (at most 20 s), and are made from the plugin's
/// fetch thread, never its main loop.
pub trait Forge: Send {
    fn kind(&self) -> ForgeKind;
    fn host(&self) -> &str;
    /// The login the token belongs to, for the `mine` facet.
    fn account(&mut self) -> Result<String, ForgeError>;
    /// A repo's issues and pulls (`query`), conditional on `etag`.
    fn list(
        &mut self,
        repo: &RepoId,
        query: &ListQuery,
        etag: Option<&str>,
    ) -> Result<Listing, ForgeError>;
    /// The CI and review of the repo's open pulls `numbers` (newest first),
    /// by number; a pull it could not read is left out. Asked after each
    /// listing, changed or not.
    fn pulls(
        &mut self,
        _repo: &RepoId,
        _numbers: &[u64],
    ) -> Result<BTreeMap<u64, PullStatus>, ForgeError> {
        Ok(BTreeMap::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn item(forge: ForgeKind, kind: ItemKind, number: u64) -> Item {
        Item {
            forge,
            repo: RepoId {
                host: "git.example.dev".into(),
                path: "team/app".into(),
            },
            number,
            kind,
            state: ItemState::Open,
            title: "Crash  on\nstart".into(),
            author: "Ana".into(),
            assignees: vec!["bo".into()],
            labels: vec![],
            url: format!("https://git.example.dev/team/app/issues/{number}"),
            updated_ms: 1,
            draft: false,
            status: None,
        }
    }

    #[test]
    fn keys_references_and_words_follow_the_forge() {
        let mr = item(ForgeKind::Gitlab, ItemKind::Pull, 7);
        assert_eq!(mr.key(), "git.example.dev/team/app:pull:7");
        assert_eq!((mr.reference().as_str(), mr.kind_word()), ("!7", "MR"));
        let pr = item(ForgeKind::Forgejo, ItemKind::Pull, 7);
        assert_eq!((pr.reference().as_str(), pr.kind_word()), ("#7", "PR"));
        let issue = item(ForgeKind::Gitlab, ItemKind::Issue, 7);
        assert_eq!(
            (issue.reference().as_str(), issue.kind_word()),
            ("#7", "Issue")
        );
        assert_ne!(issue.key(), mr.key());
    }

    #[test]
    fn mine_matches_logins_without_case() {
        let issue = item(ForgeKind::Github, ItemKind::Issue, 1);
        assert_eq!(issue.mine(Some("ana")), ["authored"]);
        assert_eq!(issue.mine(Some("BO")), ["assigned"]);
        assert!(issue.mine(Some("cy")).is_empty());
        assert!(issue.mine(None).is_empty());
        let mut pr = item(ForgeKind::Github, ItemKind::Pull, 2);
        pr.status = Some(PullStatus {
            reviewers: vec!["Cy".into()],
            ..PullStatus::default()
        });
        assert_eq!(pr.mine(Some("cy")), ["review"]);
    }

    #[test]
    fn the_draft_names_the_item_on_one_line_and_leaves_room_to_ask() {
        let issue = item(ForgeKind::Forgejo, ItemKind::Issue, 12);
        assert_eq!(
            issue.draft(),
            "Issue #12 in team/app: Crash on start\nhttps://git.example.dev/team/app/issues/12\n\n"
        );
    }

    #[test]
    fn only_https_links_pass() {
        assert!(web_link("https://github.com/a/b/issues/1"));
        for url in [
            "http://github.com/a",
            "https://",
            "https://a b",
            "javascript:x",
            "https://a\n",
        ] {
            assert!(!web_link(url), "{url}");
        }
    }

    #[test]
    fn items_round_trip() {
        let mut issue = item(ForgeKind::Gitlab, ItemKind::Pull, 3);
        issue.state = ItemState::Merged;
        let text = serde_json::to_string(&issue).unwrap();
        assert!(text.contains(r#""forge":"gitlab""#) && text.contains(r#""state":"merged""#));
        assert_eq!(serde_json::from_str::<Item>(&text).unwrap(), issue);
    }
}
