//! GitLab: `/projects/ENCODED_PATH/issues` and `/merge_requests`, open, and
//! changed since the window (closed issues; closed or merged MRs), 100 a
//! page, newest first.

use crate::http::{self, Api, Chain};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use vendetta_forge::{
    Checks, Comment, Detail, Forge, ForgeError, ForgeKind, Item, ItemKind, ItemState, ListQuery,
    Listing, PullStatus, RepoId, Review,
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
            url: if self.web_url.starts_with("https://") {
                self.web_url
            } else {
                format!("{}/-/{page}/{}", repo.web_url(), self.iid)
            },
            updated_ms: http::parse_time(&self.updated_at)?,
            status: None,
        })
    }
}

/// The open MRs' head pipeline, approval, and reviewers, by iid: one query.
/// Fields every GitLab since 15.6 has.
pub(crate) const PULLS_QUERY: &str = "query($path: ID!, $iids: [String!], $first: Int!) {
  project(fullPath: $path) {
    mergeRequests(iids: $iids, first: $first) {
      nodes {
        iid
        approved
        detailedMergeStatus
        headPipeline { status }
        approvedBy { nodes { username } }
        reviewers { nodes { username } }
      }
    }
  }
}";

/// [`PULLS_QUERY`]'s answer, by iid. Approved only when someone approved
/// and the rules are met (with no rules, `approved` is always true);
/// reviewers who approved are no longer waited on.
pub(crate) fn statuses(data: &serde_json::Value) -> BTreeMap<u64, PullStatus> {
    let logins = |value: &serde_json::Value| -> Vec<String> {
        value["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|user| user["username"].as_str())
            .map(str::to_owned)
            .collect()
    };
    let nodes = data["project"]["mergeRequests"]["nodes"].as_array();
    nodes
        .into_iter()
        .flatten()
        .filter_map(|node| {
            let iid = node["iid"].as_str()?.parse::<u64>().ok()?;
            let checks = match node["headPipeline"]["status"].as_str() {
                Some("SUCCESS") => Some(Checks::Passed),
                Some("FAILED" | "CANCELED") => Some(Checks::Failed),
                Some("SKIPPED") | None => None,
                Some(_) => Some(Checks::Pending),
            };
            let approvers = logins(&node["approvedBy"]);
            let merge_status = node["detailedMergeStatus"].as_str().unwrap_or_default();
            let review = if merge_status == "REQUESTED_CHANGES" {
                Some(Review::ChangesRequested)
            } else if merge_status == "NOT_APPROVED" {
                Some(Review::Required)
            } else if node["approved"].as_bool() == Some(true) && !approvers.is_empty() {
                Some(Review::Approved)
            } else {
                None
            };
            let reviewers = logins(&node["reviewers"])
                .into_iter()
                .filter(|login| !approvers.contains(login))
                .collect();
            Some((
                iid,
                PullStatus {
                    checks,
                    review,
                    reviewers,
                },
            ))
        })
        .collect()
}

/// `/projects/P/issues/IID` or `/merge_requests/IID`: the description and
/// how many people's notes it has.
#[derive(Deserialize)]
pub(crate) struct Single {
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    user_notes_count: usize,
}

/// One of `…/notes`: a person's comment, or (`system`) GitLab's own event.
#[derive(Deserialize)]
pub(crate) struct Note {
    #[serde(default)]
    system: bool,
    author: Option<User>,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
}

/// The item's API path: `/projects/ENCODED/issues/IID` or `…/merge_requests/IID`.
fn item_path(item: &Item) -> String {
    let what = match item.kind {
        ItemKind::Issue => "issues",
        ItemKind::Pull => "merge_requests",
    };
    format!(
        "/projects/{}/{what}/{}",
        http::segment(&item.repo.path),
        item.number
    )
}

/// The people's notes among `notes`, as comments: GitLab's own event notes
/// ("changed the title") are left out.
pub(crate) fn comments(notes: Vec<Note>) -> Vec<Comment> {
    notes
        .into_iter()
        .filter(|note| !note.system)
        .filter_map(|note| {
            Some(Comment {
                author: note.author.map(|user| user.username).unwrap_or_default(),
                created_ms: http::parse_time(&note.created_at)?,
                text: note.body,
            })
        })
        .collect()
}

/// Open issues, issues closed since the window, open MRs, and MRs changed
/// since it (the open ones among those are dropped: the first list has them).
pub(crate) fn chains(repo: &RepoId, query: &ListQuery) -> Vec<Chain> {
    let project = http::segment(&repo.path);
    let since = http::format_time(http::day_start(query.closed_since_ms));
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
    items.sort_by_key(|item| std::cmp::Reverse(item.updated_ms));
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

    fn pulls(
        &mut self,
        repo: &RepoId,
        numbers: &[u64],
    ) -> Result<BTreeMap<u64, PullStatus>, ForgeError> {
        if numbers.is_empty() {
            return Ok(BTreeMap::new());
        }
        let iids: Vec<String> = numbers.iter().map(u64::to_string).collect();
        let url = self.api.graphql_url();
        let data = self.api.graphql(
            &url,
            PULLS_QUERY,
            json!({"path": repo.path, "iids": iids, "first": iids.len()}),
        )?;
        Ok(statuses(&data))
    }

    fn detail(&mut self, item: &Item) -> Result<Detail, ForgeError> {
        let path = item_path(item);
        let single: Single = http::get_json(&mut self.api, &path)?;
        let mut notes = Vec::new();
        if single.user_notes_count > 0 {
            // Newest first, so one page holds the latest among the events.
            notes = http::get_json(
                &mut self.api,
                &format!("{path}/notes?sort=desc&order_by=created_at&per_page={PER_PAGE}"),
            )?;
        }
        Ok(Detail::new(
            single.description.as_deref().unwrap_or_default(),
            comments(notes),
            single.user_notes_count,
        ))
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
    fn the_pulls_query_answers_pipeline_approval_and_reviewers() {
        let data = serde_json::json!({"project": {"mergeRequests": {"nodes": [
            {"iid": "3", "approved": true, "detailedMergeStatus": "MERGEABLE",
             "headPipeline": {"status": "SUCCESS"},
             "approvedBy": {"nodes": [{"username": "bo"}]},
             "reviewers": {"nodes": [{"username": "bo"}, {"username": "me"}]}},
            {"iid": "4", "approved": true, "detailedMergeStatus": "CI_STILL_RUNNING",
             "headPipeline": {"status": "RUNNING"}, "approvedBy": {"nodes": []},
             "reviewers": {"nodes": []}},
            {"iid": "5", "approved": false, "detailedMergeStatus": "NOT_APPROVED",
             "headPipeline": {"status": "FAILED"}},
            {"iid": "6", "detailedMergeStatus": "REQUESTED_CHANGES", "headPipeline": null}
        ]}}});
        let statuses = statuses(&data);
        assert_eq!(
            statuses[&3],
            PullStatus {
                checks: Some(Checks::Passed),
                review: Some(Review::Approved),
                reviewers: vec!["me".into()],
            }
        );
        assert_eq!(
            (statuses[&4].checks, statuses[&4].review),
            (Some(Checks::Pending), None),
            "approved with no rules and no approver is no review"
        );
        assert_eq!(
            (statuses[&5].checks, statuses[&5].review),
            (Some(Checks::Failed), Some(Review::Required))
        );
        assert_eq!(
            (statuses[&6].checks, statuses[&6].review),
            (None, Some(Review::ChangesRequested))
        );
    }

    #[test]
    fn notes_leave_out_gitlab_events() {
        let notes: Vec<Note> = serde_json::from_str(
            r#"[
          {"id": 9, "body": "Fixed on main", "system": false, "author": {"username": "bo"},
           "created_at": "2026-11-18T11:00:00Z"},
          {"id": 8, "body": "changed the title", "system": true, "author": {"username": "bo"},
           "created_at": "2026-11-18T10:30:00Z"},
          {"id": 7, "body": "Seen it too", "system": false, "author": {"username": "ana"},
           "created_at": "2026-11-18T10:00:00Z"}
        ]"#,
        )
        .unwrap();
        let detail = Detail::new("", comments(notes), 2);
        let said: Vec<_> = detail
            .comments
            .iter()
            .map(|c| (c.author.as_str(), c.text.as_str()))
            .collect();
        assert_eq!(said, [("ana", "Seen it too"), ("bo", "Fixed on main")]);
        let mr = Item {
            kind: ItemKind::Pull,
            ..issue_item()
        };
        assert_eq!(
            item_path(&mr),
            "/projects/team%2Fsub%2Fapp/merge_requests/3"
        );
        assert_eq!(
            item_path(&issue_item()),
            "/projects/team%2Fsub%2Fapp/issues/3"
        );
    }

    fn issue_item() -> Item {
        let issues: Vec<Entry> = serde_json::from_str(ISSUES).unwrap();
        issues
            .into_iter()
            .next()
            .unwrap()
            .item(&repo(), ItemKind::Issue)
            .unwrap()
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
