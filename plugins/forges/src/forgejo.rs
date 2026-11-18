//! Forgejo (and Gitea): `/repos/OWNER/REPO/issues`, `type=issues|pulls`,
//! open, and closed since the window, 50 a page (its cap).

use crate::http::{self, Api, Chain, Got};
use serde::Deserialize;
use std::collections::BTreeMap;
use vendetta_forge::{
    Checks, Comment, Detail, Forge, ForgeError, ForgeKind, Item, ItemKind, ItemState, ListQuery,
    Listing, PullStatus, RepoId, Review, poll,
};

const PER_PAGE: usize = 50;

pub struct Forgejo {
    host: String,
    api: Api,
    /// Each repo's open pulls list, as last read, with its ETag.
    open: BTreeMap<RepoId, (Option<String>, Vec<OpenPull>)>,
    /// A head commit's CI once it finished: a new push is a new commit.
    finished: BTreeMap<(RepoId, String), Option<Checks>>,
    /// A pull's reviews' verdict, at the pull's `updated_at` (a review
    /// moves it).
    reviews: BTreeMap<(RepoId, u64), (String, Option<Review>)>,
}

impl Forgejo {
    pub fn new(host: String, api: Api) -> Self {
        Self {
            host,
            api,
            open: BTreeMap::new(),
            finished: BTreeMap::new(),
            reviews: BTreeMap::new(),
        }
    }

    fn repo_path(repo: &RepoId) -> String {
        let mut parts = repo.path.splitn(2, '/');
        let owner = http::segment(parts.next().unwrap_or_default());
        let name = http::segment(parts.next().unwrap_or_default());
        format!("/repos/{owner}/{name}")
    }

    fn json<T: serde::de::DeserializeOwned>(&mut self, path: &str) -> Result<T, ForgeError> {
        let Got::Body { text, .. } = self.api.get(path, None)? else {
            return Err(ForgeError::Other("HTTP 304 without a validator".into()));
        };
        serde_json::from_str(&text).map_err(|_| ForgeError::Other("the answer is not JSON".into()))
    }

    /// The open pulls, conditional on the last read's ETag.
    fn open_pulls(&mut self, repo: &RepoId) -> Result<Vec<OpenPull>, ForgeError> {
        let path = format!(
            "{}/pulls?state=open&sort=recentupdate&limit={}",
            Self::repo_path(repo),
            poll::MAX_PULL_STATUSES
        );
        let etag = self.open.get(repo).and_then(|(etag, _)| etag.clone());
        match self.api.get(&path, etag.as_deref())? {
            Got::NotModified => Ok(self
                .open
                .get(repo)
                .map(|(_, pulls)| pulls.clone())
                .unwrap_or_default()),
            Got::Body { text, etag } => {
                let pulls: Vec<OpenPull> = serde_json::from_str(&text)
                    .map_err(|_| ForgeError::Other("the answer is not a list".into()))?;
                self.open.insert(repo.clone(), (etag, pulls.clone()));
                Ok(pulls)
            }
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct OpenPull {
    number: u64,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    requested_reviewers: Option<Vec<Login>>,
    head: Option<Head>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Head {
    #[serde(default)]
    sha: String,
}

#[derive(Deserialize)]
pub(crate) struct CombinedStatus {
    #[serde(default)]
    state: String,
    #[serde(default)]
    total_count: u64,
}

impl CombinedStatus {
    /// The CI, and whether it finished.
    pub(crate) fn checks(&self) -> (Option<Checks>, bool) {
        if self.total_count == 0 {
            return (None, false);
        }
        match self.state.as_str() {
            "success" | "warning" => (Some(Checks::Passed), true),
            "failure" | "error" => (Some(Checks::Failed), true),
            _ => (Some(Checks::Pending), false),
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct ReviewEntry {
    user: Option<Login>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    dismissed: bool,
}

/// Each reviewer's last approval or change request, oldest first in the
/// list: any change request wins, then any approval.
pub(crate) fn verdict(reviews: &[ReviewEntry]) -> Option<Review> {
    let mut last: BTreeMap<String, Review> = BTreeMap::new();
    for review in reviews.iter().filter(|review| !review.dismissed) {
        let login = review
            .user
            .as_ref()
            .map(|user| user.login.to_ascii_lowercase())
            .unwrap_or_default();
        match review.state.as_str() {
            "APPROVED" => last.insert(login, Review::Approved),
            "REQUEST_CHANGES" => last.insert(login, Review::ChangesRequested),
            _ => None,
        };
    }
    if last
        .values()
        .any(|review| *review == Review::ChangesRequested)
    {
        Some(Review::ChangesRequested)
    } else if last.is_empty() {
        None
    } else {
        Some(Review::Approved)
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct Login {
    #[serde(default)]
    login: String,
}

#[derive(Deserialize)]
pub(crate) struct Label {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize, Default)]
pub(crate) struct PullMeta {
    #[serde(default)]
    merged: bool,
    #[serde(default)]
    draft: bool,
}

#[derive(Deserialize)]
pub(crate) struct Issue {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    state: String,
    user: Option<Login>,
    #[serde(default)]
    assignees: Option<Vec<Login>>,
    #[serde(default)]
    labels: Option<Vec<Label>>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    updated_at: String,
    pull_request: Option<PullMeta>,
}

impl Issue {
    pub(crate) fn item(self, repo: &RepoId) -> Option<Item> {
        let kind = if self.pull_request.is_some() {
            ItemKind::Pull
        } else {
            ItemKind::Issue
        };
        let pull = self.pull_request.unwrap_or_default();
        let state = match (self.state.as_str(), pull.merged) {
            ("open", _) => ItemState::Open,
            (_, true) => ItemState::Merged,
            _ => ItemState::Closed,
        };
        let title_draft = {
            let lower = self.title.to_ascii_lowercase();
            lower.starts_with("wip:") || lower.starts_with("[wip]")
        };
        Some(Item {
            forge: ForgeKind::Forgejo,
            repo: repo.clone(),
            number: self.number,
            kind,
            state,
            draft: kind == ItemKind::Pull && (pull.draft || title_draft),
            title: self.title,
            author: self.user.map(|user| user.login).unwrap_or_default(),
            assignees: self
                .assignees
                .unwrap_or_default()
                .into_iter()
                .map(|user| user.login)
                .collect(),
            labels: self
                .labels
                .unwrap_or_default()
                .into_iter()
                .map(|label| label.name)
                .collect(),
            url: if self.html_url.starts_with("https://") {
                self.html_url
            } else {
                format!("{}/issues/{}", repo.web_url(), self.number)
            },
            updated_ms: http::parse_time(&self.updated_at)?,
            status: None,
        })
    }
}

/// `/repos/OWNER/REPO/issues/N` (pulls answer here too): the description
/// and the comment count.
#[derive(Deserialize)]
pub(crate) struct Single {
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    comments: usize,
}

/// One of `/issues/N/comments`, which answers every comment, oldest first.
#[derive(Deserialize)]
pub(crate) struct Note {
    user: Option<Login>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
}

pub(crate) fn comments(notes: Vec<Note>) -> Vec<Comment> {
    notes
        .into_iter()
        .filter_map(|note| {
            Some(Comment {
                author: note.user.map(|user| user.login).unwrap_or_default(),
                created_ms: http::parse_time(&note.created_at)?,
                text: note.body,
            })
        })
        .collect()
}

/// The item's API path: `/repos/OWNER/REPO/issues/N`.
fn issue_path(item: &Item) -> String {
    let mut parts = item.repo.path.splitn(2, '/');
    let owner = http::segment(parts.next().unwrap_or_default());
    let name = http::segment(parts.next().unwrap_or_default());
    format!("/repos/{owner}/{name}/issues/{}", item.number)
}

/// The four listings: open and recently closed issues, then pulls.
pub(crate) fn chains(repo: &RepoId, query: &ListQuery) -> Vec<Chain> {
    let mut parts = repo.path.splitn(2, '/');
    let owner = http::segment(parts.next().unwrap_or_default());
    let name = http::segment(parts.next().unwrap_or_default());
    let since = http::format_time(http::day_start(query.closed_since_ms));
    ["issues", "pulls"]
        .into_iter()
        .flat_map(|kind| {
            [
                format!("/repos/{owner}/{name}/issues?state=open&type={kind}&limit={PER_PAGE}"),
                format!(
                    "/repos/{owner}/{name}/issues?state=closed&type={kind}&since={since}&limit={PER_PAGE}"
                ),
            ]
        })
        .map(|path| Chain { path })
        .collect()
}

pub(crate) fn listing(
    repo: &RepoId,
    query: &ListQuery,
    lists: Vec<Vec<Issue>>,
    etag: Option<String>,
) -> Listing {
    let mut lists = lists.into_iter().map(|list| {
        list.into_iter()
            .filter_map(|issue| issue.item(repo))
            .collect::<Vec<_>>()
    });
    let mut next = || lists.next().unwrap_or_default();
    let (open_issues, closed_issues, open_pulls, closed_pulls) = (next(), next(), next(), next());
    let mut items = http::assemble(open_issues, closed_issues, query);
    items.extend(http::assemble(open_pulls, closed_pulls, query));
    items.sort_by_key(|item| std::cmp::Reverse(item.updated_ms));
    Listing::Items { items, etag }
}

impl Forge for Forgejo {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Forgejo
    }

    fn host(&self) -> &str {
        &self.host
    }

    fn account(&mut self) -> Result<String, ForgeError> {
        self.api.account("/user", "login")
    }

    fn list(
        &mut self,
        repo: &RepoId,
        query: &ListQuery,
        etag: Option<&str>,
    ) -> Result<Listing, ForgeError> {
        let chains = chains(repo, query);
        match http::read_chains::<Issue>(&mut self.api, &chains, PER_PAGE, query.limit, etag)? {
            None => Ok(Listing::NotModified),
            Some((lists, etag)) => Ok(listing(repo, query, lists, etag)),
        }
    }

    /// The open pulls list (conditional), then for each pull its head's
    /// combined status until it finishes, and its reviews when it moved.
    fn pulls(
        &mut self,
        repo: &RepoId,
        numbers: &[u64],
    ) -> Result<BTreeMap<u64, PullStatus>, ForgeError> {
        if numbers.is_empty() {
            self.open.remove(repo);
            return Ok(BTreeMap::new());
        }
        let pulls = self.open_pulls(repo)?;
        let base = Self::repo_path(repo);
        let mut statuses = BTreeMap::new();
        for pull in pulls.iter().filter(|pull| numbers.contains(&pull.number)) {
            let sha = pull
                .head
                .as_ref()
                .map(|head| head.sha.clone())
                .unwrap_or_default();
            let checks = match self.finished.get(&(repo.clone(), sha.clone())) {
                Some(checks) => *checks,
                None if sha.is_empty() || !sha.bytes().all(|b| b.is_ascii_hexdigit()) => None,
                None => {
                    let combined: CombinedStatus =
                        self.json(&format!("{base}/commits/{sha}/status"))?;
                    let (checks, done) = combined.checks();
                    if done {
                        self.finished.insert((repo.clone(), sha), checks);
                    }
                    checks
                }
            };
            let key = (repo.clone(), pull.number);
            let reviewed = match self.reviews.get(&key) {
                Some((at, review)) if *at == pull.updated_at => *review,
                _ => {
                    let reviews: Vec<ReviewEntry> =
                        self.json(&format!("{base}/pulls/{}/reviews?limit=50", pull.number))?;
                    let review = verdict(&reviews);
                    self.reviews.insert(key, (pull.updated_at.clone(), review));
                    review
                }
            };
            let reviewers: Vec<String> = pull
                .requested_reviewers
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|user| user.login)
                .filter(|login| !login.is_empty())
                .collect();
            let review = reviewed.or((!reviewers.is_empty()).then_some(Review::Required));
            statuses.insert(
                pull.number,
                PullStatus {
                    checks,
                    review,
                    reviewers,
                },
            );
        }
        // Only this repo's open pulls stay cached.
        let shas: Vec<String> = pulls
            .iter()
            .filter_map(|pull| Some(pull.head.as_ref()?.sha.clone()))
            .collect();
        self.finished
            .retain(|(of, sha), _| of != repo || shas.contains(sha));
        self.reviews
            .retain(|(of, number), _| of != repo || statuses.contains_key(number));
        Ok(statuses)
    }

    fn detail(&mut self, item: &Item) -> Result<Detail, ForgeError> {
        let path = issue_path(item);
        let single: Single = http::get_json(&mut self.api, &path)?;
        let mut notes = Vec::new();
        if single.comments > 0 {
            notes = http::get_json(&mut self.api, &format!("{path}/comments"))?;
        }
        Ok(Detail::new(
            single.body.as_deref().unwrap_or_default(),
            comments(notes),
            single.comments,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> RepoId {
        RepoId {
            host: "git.example.dev".into(),
            path: "me/app".into(),
        }
    }

    /// The shape Forgejo's `/repos/{owner}/{repo}/issues` answers, trimmed.
    const ISSUES: &str = r#"[
      {"id": 901, "number": 12, "title": "Crash on start", "state": "open",
       "user": {"id": 1, "login": "Ana", "full_name": "Ana"},
       "assignees": [{"login": "me"}], "labels": [{"id": 3, "name": "bug", "color": "e11d21"}],
       "html_url": "https://git.example.dev/me/app/issues/12",
       "updated_at": "2026-11-18T10:20:30+02:00", "pull_request": null, "body": "long"},
      {"id": 902, "number": 9, "title": "Old idea", "state": "open",
       "user": {"login": "bo"}, "assignees": null, "labels": [],
       "html_url": "https://git.example.dev/me/app/issues/9",
       "updated_at": "2025-01-01T00:00:00Z"}
    ]"#;

    const PULLS: &str = r#"[
      {"number": 14, "title": "WIP: faster start", "state": "closed",
       "user": {"login": "me"}, "assignees": [], "labels": null,
       "html_url": "https://git.example.dev/me/app/pulls/14",
       "updated_at": "2026-11-17T09:00:00Z",
       "pull_request": {"merged": true, "merged_at": "2026-11-17T09:00:00Z", "draft": false}},
      {"number": 15, "title": "Retry uploads", "state": "closed",
       "user": {"login": "me"}, "html_url": "https://git.example.dev/me/app/pulls/15",
       "updated_at": "2026-11-16T09:00:00Z",
       "pull_request": {"merged": false, "draft": true}}
    ]"#;

    #[test]
    fn issues_and_pulls_parse_into_items() {
        let issues: Vec<Issue> = serde_json::from_str(ISSUES).unwrap();
        let pulls: Vec<Issue> = serde_json::from_str(PULLS).unwrap();
        let query = ListQuery {
            closed_since_ms: http::parse_time("2026-10-19T00:00:00Z").unwrap(),
            limit: 100,
        };
        let Listing::Items { items, etag } =
            listing(&repo(), &query, vec![issues, vec![], vec![], pulls], None)
        else {
            panic!()
        };
        assert_eq!(etag, None);
        let summary: Vec<_> = items
            .iter()
            .map(|item| (item.reference(), item.kind, item.state, item.draft))
            .collect();
        assert_eq!(
            summary,
            [
                ("#12".into(), ItemKind::Issue, ItemState::Open, false),
                ("#14".into(), ItemKind::Pull, ItemState::Merged, true),
                ("#15".into(), ItemKind::Pull, ItemState::Closed, true),
                ("#9".into(), ItemKind::Issue, ItemState::Open, false),
            ]
        );
        let crash = &items[0];
        assert_eq!(crash.author, "Ana");
        assert_eq!(
            (crash.assignees.clone(), crash.labels.clone()),
            (vec!["me".into()], vec!["bug".into()])
        );
        assert_eq!(
            crash.updated_ms,
            http::parse_time("2026-11-18T08:20:30Z").unwrap()
        );
        assert_eq!(crash.mine(Some("ME")), ["assigned"]);
    }

    #[test]
    fn reviews_and_statuses_make_a_verdict() {
        let reviews: Vec<ReviewEntry> = serde_json::from_str(
            r#"[
              {"user": {"login": "bo"}, "state": "REQUEST_CHANGES"},
              {"user": {"login": "cy"}, "state": "APPROVED"},
              {"user": {"login": "bo"}, "state": "COMMENT"},
              {"user": {"login": "bo"}, "state": "APPROVED"}
            ]"#,
        )
        .unwrap();
        assert_eq!(
            verdict(&reviews),
            Some(Review::Approved),
            "bo approved later"
        );
        let changes: Vec<ReviewEntry> = serde_json::from_str(
            r#"[{"user": {"login": "bo"}, "state": "APPROVED"},
               {"user": {"login": "cy"}, "state": "REQUEST_CHANGES"},
               {"user": {"login": "dee"}, "state": "REQUEST_CHANGES", "dismissed": true}]"#,
        )
        .unwrap();
        assert_eq!(verdict(&changes), Some(Review::ChangesRequested));
        assert_eq!(verdict(&changes[2..]), None, "dismissed");
        let status = |text: &str| {
            serde_json::from_str::<CombinedStatus>(text)
                .unwrap()
                .checks()
        };
        assert_eq!(status(r#"{"state": "", "total_count": 0}"#), (None, false));
        assert_eq!(
            status(r#"{"state": "pending", "total_count": 2}"#),
            (Some(Checks::Pending), false)
        );
        assert_eq!(
            status(r#"{"state": "failure", "total_count": 2}"#),
            (Some(Checks::Failed), true)
        );
        assert_eq!(
            status(r#"{"state": "success", "total_count": 1}"#),
            (Some(Checks::Passed), true)
        );
    }

    #[test]
    fn comments_parse_and_the_item_path_names_its_number() {
        let notes: Vec<Note> = serde_json::from_str(
            r#"[
          {"id": 1, "body": "First", "user": {"login": "ana"}, "created_at": "2026-11-18T10:00:00Z"},
          {"id": 2, "body": "Second", "user": null, "created_at": "2026-11-18T11:00:00+01:00"},
          {"id": 3, "body": "Undated", "user": {"login": "bo"}}
        ]"#,
        )
        .unwrap();
        let comments = comments(notes);
        assert_eq!(comments.len(), 2, "an undated comment is left out");
        assert_eq!(
            (comments[0].author.as_str(), comments[1].author.as_str()),
            ("ana", "")
        );
        let issues: Vec<Issue> = serde_json::from_str(ISSUES).unwrap();
        let item = issues.into_iter().next().unwrap().item(&repo()).unwrap();
        assert_eq!(issue_path(&item), "/repos/me/app/issues/12");
    }

    #[test]
    fn chains_ask_for_open_and_recently_closed_of_each_kind() {
        let query = ListQuery {
            closed_since_ms: 0,
            limit: 100,
        };
        let paths: Vec<String> = chains(&repo(), &query)
            .into_iter()
            .map(|c| c.path)
            .collect();
        assert_eq!(
            paths,
            [
                "/repos/me/app/issues?state=open&type=issues&limit=50",
                "/repos/me/app/issues?state=closed&type=issues&since=1970-01-01T00:00:00Z&limit=50",
                "/repos/me/app/issues?state=open&type=pulls&limit=50",
                "/repos/me/app/issues?state=closed&type=pulls&since=1970-01-01T00:00:00Z&limit=50",
            ]
        );
    }
}
