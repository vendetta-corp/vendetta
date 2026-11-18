//! Forgejo (and Gitea): `/repos/OWNER/REPO/issues`, `type=issues|pulls`,
//! open, and closed since the window, 50 a page (its cap).

use crate::http::{self, Api, Chain};
use serde::Deserialize;
use vendetta_forge::{
    Forge, ForgeError, ForgeKind, Item, ItemKind, ItemState, ListQuery, Listing, RepoId,
};

const PER_PAGE: usize = 50;

pub struct Forgejo {
    host: String,
    api: Api,
}

impl Forgejo {
    pub fn new(host: String, api: Api) -> Self {
        Self { host, api }
    }
}

#[derive(Deserialize)]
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
            url: self
                .html_url
                .starts_with("https://")
                .then_some(self.html_url)
                .unwrap_or_else(|| format!("{}/issues/{}", repo.web_url(), self.number)),
            updated_ms: http::parse_time(&self.updated_at)?,
        })
    }
}

/// The four listings: open and recently closed issues, then pulls.
pub(crate) fn chains(repo: &RepoId, query: &ListQuery) -> Vec<Chain> {
    let mut parts = repo.path.splitn(2, '/');
    let owner = http::segment(parts.next().unwrap_or_default());
    let name = http::segment(parts.next().unwrap_or_default());
    let since = http::format_time(query.closed_since_ms);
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
    items.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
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
