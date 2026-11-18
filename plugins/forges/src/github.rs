//! GitHub: `/repos/OWNER/REPO/issues` (issues and pulls together), open, and
//! closed since the window, 100 a page. Its token comes from `token`, or,
//! without one, from the `github` plugin's `token` service ([`plugin_token`]).

use crate::http::{self, Api, Chain};
use anyhow::{Context, ensure};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use vendetta_forge::{
    Forge, ForgeError, ForgeKind, Item, ItemKind, ItemState, ListQuery, Listing, RepoId,
};
use vendetta_protocol::Client;

const PER_PAGE: usize = 100;
const SERVICE_TIME: Duration = Duration::from_secs(15);

pub struct Github {
    host: String,
    api: Api,
}

impl Github {
    pub fn new(host: String, api: Api) -> Self {
        Self { host, api }
    }
}

/// Loads the token from the `github` plugin's connection, on a connection of
/// its own (the fetch thread's calls never wait behind the main loop's). The
/// plugin answers only plugin `forges`; it must serve this host.
pub fn plugin_token(host: String) -> http::LoadToken {
    let mut client: Option<Client> = None;
    Box::new(move || {
        if client.as_ref().is_none_or(Client::closed) {
            client = Some(Client::from_env("forges")?);
        }
        let answer = client
            .as_ref()
            .context("no connection")?
            .call_timeout(
                "service_call",
                json!({"service": "github", "method": "token", "args": {}}),
                SERVICE_TIME,
            )
            .context("The github plugin gave no token: connect GitHub in Settings → Connections")?;
        let answer = answer.get("result").unwrap_or(&answer);
        let served = answer["host"].as_str().unwrap_or_default();
        ensure!(
            served == host,
            "The github plugin serves {served}, not {host}"
        );
        answer["token"]
            .as_str()
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
            .context("The github plugin gave no token")
    })
}

#[derive(Deserialize)]
struct Login {
    #[serde(default)]
    login: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Label {
    Named { name: String },
    Text(String),
}

#[derive(Deserialize)]
struct PullMeta {
    merged_at: Option<String>,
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
    #[serde(default)]
    draft: bool,
    pull_request: Option<PullMeta>,
}

impl Issue {
    pub(crate) fn item(self, repo: &RepoId) -> Option<Item> {
        let merged = self
            .pull_request
            .as_ref()
            .is_some_and(|pull| pull.merged_at.is_some());
        let kind = if self.pull_request.is_some() {
            ItemKind::Pull
        } else {
            ItemKind::Issue
        };
        let state = match (self.state.as_str(), merged) {
            ("open", _) => ItemState::Open,
            (_, true) => ItemState::Merged,
            _ => ItemState::Closed,
        };
        let segment = if kind == ItemKind::Pull {
            "pull"
        } else {
            "issues"
        };
        Some(Item {
            forge: ForgeKind::Github,
            repo: repo.clone(),
            number: self.number,
            kind,
            state,
            draft: kind == ItemKind::Pull && self.draft,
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
                .map(|label| match label {
                    Label::Named { name } | Label::Text(name) => name,
                })
                .collect(),
            url: self
                .html_url
                .starts_with("https://")
                .then_some(self.html_url)
                .unwrap_or_else(|| format!("{}/{segment}/{}", repo.web_url(), self.number)),
            updated_ms: http::parse_time(&self.updated_at)?,
        })
    }
}

/// The two listings: open issues and pulls, and those closed since the window.
pub(crate) fn chains(repo: &RepoId, query: &ListQuery) -> Vec<Chain> {
    let path: Vec<String> = repo.path.split('/').map(http::segment).collect();
    let base = format!(
        "/repos/{}/issues?sort=updated&direction=desc&per_page={PER_PAGE}",
        path.join("/")
    );
    let since = http::format_time(query.closed_since_ms);
    vec![
        Chain {
            path: format!("{base}&state=open"),
        },
        Chain {
            path: format!("{base}&state=closed&since={since}"),
        },
    ]
}

/// Each kind's items, as `assemble` fills a kind: open first, then closed.
fn split(open: Vec<Item>, closed: Vec<Item>, query: &ListQuery) -> Vec<Item> {
    let mut items = Vec::new();
    for kind in [ItemKind::Issue, ItemKind::Pull] {
        let of = |list: &[Item]| -> Vec<Item> {
            list.iter()
                .filter(|item| item.kind == kind)
                .cloned()
                .collect()
        };
        items.extend(http::assemble(of(&open), of(&closed), query));
    }
    items
}

impl Forge for Github {
    fn kind(&self) -> ForgeKind {
        ForgeKind::Github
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
        // Both kinds share each listing: room for `limit` of each.
        let want = query.limit * 2;
        let Some((lists, etag)) =
            http::read_chains::<Issue>(&mut self.api, &chains(repo, query), PER_PAGE, want, etag)?
        else {
            return Ok(Listing::NotModified);
        };
        let mut lists = lists.into_iter().map(|list| {
            list.into_iter()
                .filter_map(|issue| issue.item(repo))
                .collect::<Vec<_>>()
        });
        let open = lists.next().unwrap_or_default();
        let closed = lists.next().unwrap_or_default();
        Ok(Listing::Items {
            items: split(open, closed, query),
            etag,
        })
    }
}

#[cfg(test)]
mod tests;
