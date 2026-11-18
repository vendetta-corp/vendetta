//! GitLab: `/projects/ENCODED_PATH/issues` and `/merge_requests`, open, and
//! changed since the window (closed issues; closed or merged MRs), 100 a
//! page, newest first.

use crate::http::{self, Api, Chain};
use serde::Deserialize;
use vendetta_forge::{
    Forge, ForgeError, ForgeKind, Item, ItemKind, ItemState, ListQuery, Listing, RepoId,
};

const PER_PAGE: usize = 100;

pub struct Gitlab {
    host: String,
    api: Api,
}

impl Gitlab {
    pub fn new(host: String, api: Api) -> Self {
        Self { host, api }
    }
}

#[derive(Deserialize)]
pub(crate) struct User {
    #[serde(default)]
    username: String,
}

#[derive(Deserialize)]
pub(crate) struct Entry {
    iid: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    state: String,
    author: Option<User>,
    #[serde(default)]
    assignees: Option<Vec<User>>,
    #[serde(default)]
    labels: Option<Vec<String>>,
    #[serde(default)]
    web_url: String,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    draft: Option<bool>,
    #[serde(default)]
    work_in_progress: Option<bool>,
}

impl Entry {
    pub(crate) fn item(self, repo: &RepoId, kind: ItemKind) -> Option<Item> {
        let state = match self.state.as_str() {
            "opened" => ItemState::Open,
            "merged" if kind == ItemKind::Pull => ItemState::Merged,
            _ => ItemState::Closed,
        };
        let page = match kind {
            ItemKind::Issue => "issues",
            ItemKind::Pull => "merge_requests",
        };
        Some(Item {
            forge: ForgeKind::Gitlab,
            repo: repo.clone(),
            number: self.iid,
            kind,
            state,
            draft: kind == ItemKind::Pull
                && (self.draft.unwrap_or(false) || self.work_in_progress.unwrap_or(false)),
            title: self.title,
            author: self.author.map(|user| user.username).unwrap_or_default(),
            assignees: self
                .assignees
                .unwrap_or_default()
                .into_iter()
                .map(|user| user.username)
                .collect(),
            labels: self.labels.unwrap_or_default(),
            url: self
                .web_url
                .starts_with("https://")
                .then_some(self.web_url)
                .unwrap_or_else(|| format!("{}/-/{page}/{}", repo.web_url(), self.iid)),
            updated_ms: http::parse_time(&self.updated_at)?,
        })
    }
}

/// Open issues, issues closed since the window, open MRs, and MRs changed
/// since it (the open ones among those are dropped: the first list has them).
pub(crate) fn chains(repo: &RepoId, query: &ListQuery) -> Vec<Chain> {
    let project = http::segment(&repo.path);
    let since = http::format_time(query.closed_since_ms);
    let order = format!("order_by=updated_at&sort=desc&per_page={PER_PAGE}");
    [
        format!("/projects/{project}/issues?state=opened&{order}"),
        format!("/projects/{project}/issues?state=closed&updated_after={since}&{order}"),
        format!("/projects/{project}/merge_requests?state=opened&{order}"),
        format!("/projects/{project}/merge_requests?state=all&updated_after={since}&{order}"),
    ]
    .into_iter()
    .map(|path| Chain { path })
    .collect()
}

pub(crate) fn listing(
    repo: &RepoId,
    query: &ListQuery,
    lists: Vec<Vec<Entry>>,
    etag: Option<String>,
) -> Listing {
    let mut lists = lists.into_iter().enumerate().map(|(index, list)| {
        let kind = if index < 2 {
            ItemKind::Issue
        } else {
            ItemKind::Pull
        };
        list.into_iter()
            .filter_map(|entry| entry.item(repo, kind))
            .collect::<Vec<_>>()
    });
    let mut next = || lists.next().unwrap_or_default();
    let (open_issues, closed_issues, open_pulls, changed_pulls) = (next(), next(), next(), next());
    let mut items = http::assemble(open_issues, closed_issues, query);
    items.extend(http::assemble(open_pulls, changed_pulls, query));
    items.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    Listing::Items { items, etag }
}

impl Forge for Gitlab {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Gitlab
    }

    fn host(&self) -> &str {
        &self.host
    }

    fn account(&mut self) -> Result<String, ForgeError> {
        self.api.account("/user", "username")
    }

    fn list(
        &mut self,
        repo: &RepoId,
        query: &ListQuery,
        etag: Option<&str>,
    ) -> Result<Listing, ForgeError> {
        let chains = chains(repo, query);
        match http::read_chains::<Entry>(&mut self.api, &chains, PER_PAGE, query.limit, etag)? {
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
            host: "gitlab.com".into(),
            path: "team/sub/app".into(),
        }
    }

    /// The shapes GitLab's issues and merge_requests lists answer, trimmed.
    const ISSUES: &str = r#"[
      {"id": 501, "iid": 3, "project_id": 7, "title": "Login loops", "state": "opened",
       "author": {"id": 1, "username": "ana", "name": "Ana"},
       "assignees": [{"username": "Me"}], "labels": ["bug", "p1"],
       "web_url": "https://gitlab.com/team/sub/app/-/issues/3",
       "updated_at": "2026-11-18T10:20:30.123Z", "description": "long"}
    ]"#;

    const MRS: &str = r#"[
      {"iid": 3, "title": "Draft: fix login", "state": "opened", "draft": true,
       "author": {"username": "me"}, "assignees": [], "labels": [],
       "web_url": "https://gitlab.com/team/sub/app/-/merge_requests/3",
       "updated_at": "2026-11-18T11:00:00Z"},
      {"iid": 2, "title": "Faster start", "state": "merged", "draft": false,
       "author": {"username": "me"}, "web_url": "https://gitlab.com/team/sub/app/-/merge_requests/2",
       "updated_at": "2026-11-10T11:00:00Z"},
      {"iid": 1, "title": "Ancient", "state": "closed",
       "author": {"username": "bo"}, "web_url": "https://gitlab.com/team/sub/app/-/merge_requests/1",
       "updated_at": "2026-01-10T11:00:00Z"}
    ]"#;

    #[test]
    fn issues_and_merge_requests_parse_into_items() {
        let issues: Vec<Entry> = serde_json::from_str(ISSUES).unwrap();
        let open_mrs: Vec<Entry> = serde_json::from_str(MRS).unwrap();
        let changed_mrs: Vec<Entry> = serde_json::from_str(MRS).unwrap();
        let query = ListQuery {
            closed_since_ms: http::parse_time("2026-10-19T00:00:00Z").unwrap(),
            limit: 100,
        };
        let Listing::Items { items, .. } = listing(
            &repo(),
            &query,
            vec![issues, vec![], open_mrs, changed_mrs],
            Some("\"a\"".into()),
        ) else {
            panic!()
        };
        let summary: Vec<_> = items
            .iter()
            .map(|item| (item.reference(), item.kind, item.state, item.draft))
            .collect();
        assert_eq!(
            summary,
            [
                ("!3".into(), ItemKind::Pull, ItemState::Open, true),
                ("#3".into(), ItemKind::Issue, ItemState::Open, false),
                ("!2".into(), ItemKind::Pull, ItemState::Merged, false),
            ],
            "each MR once; one closed before the window left out"
        );
        assert_eq!(items[1].labels, ["bug", "p1"]);
        assert_eq!(items[1].mine(Some("me")), ["assigned"]);
        assert_eq!(
            items[0].draft().lines().next(),
            Some("MR !3 in team/sub/app: Draft: fix login")
        );
    }

    #[test]
    fn the_project_path_is_one_encoded_segment() {
        let query = ListQuery {
            closed_since_ms: 0,
            limit: 100,
        };
        let first = &chains(&repo(), &query)[0].path;
        assert_eq!(
            first,
            "/projects/team%2Fsub%2Fapp/issues?state=opened&order_by=updated_at&sort=desc&per_page=100"
        );
    }
}
