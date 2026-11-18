//! A forge in memory, for tests and for `[plugins.forges] fake = true`,
//! which lets the surfaces draw the page with no host or token.

use crate::{
    Checks, Comment, Detail, Forge, ForgeError, ForgeKind, Item, ItemKind, ItemState, ListQuery,
    Listing, PullStatus, RepoId, Review,
};
use std::collections::BTreeMap;

/// Serves `items` for any repo they name. Each listing's ETag is the
/// generation: unchanged since the caller's, it answers `NotModified`.
pub struct Fake {
    pub kind: ForgeKind,
    pub host: String,
    pub account: String,
    pub items: Vec<Item>,
    /// What [`Forge::pulls`] answers, by repo path and number.
    pub statuses: BTreeMap<(String, u64), PullStatus>,
    /// Bumped on each change to `items`, or set to make the next lists fail.
    pub generation: u64,
    pub fail: Option<ForgeError>,
    pub calls: usize,
}

impl Fake {
    pub fn new(kind: ForgeKind, host: &str, account: &str) -> Self {
        Self {
            kind,
            host: host.to_owned(),
            account: account.to_owned(),
            items: Vec::new(),
            statuses: BTreeMap::new(),
            generation: 1,
            fail: None,
            calls: 0,
        }
    }

    /// The fake plugin's sample: a few issues and pulls in each of `repos`,
    /// open, closed, merged, some the account's.
    pub fn sample(kind: ForgeKind, host: &str, account: &str, repos: &[&str], now_ms: u64) -> Self {
        let mut fake = Self::new(kind, host, account);
        let titles = [
            (
                ItemKind::Issue,
                ItemState::Open,
                "Crash when the config is empty",
            ),
            (
                ItemKind::Pull,
                ItemState::Open,
                "Retry uploads on a dropped link",
            ),
            (
                ItemKind::Issue,
                ItemState::Open,
                "Dark mode colours in the sidebar",
            ),
            (ItemKind::Pull, ItemState::Merged, "Faster startup"),
            (ItemKind::Issue, ItemState::Closed, "Typo in the README"),
            (
                ItemKind::Pull,
                ItemState::Open,
                "Sidebar keyboard shortcuts",
            ),
        ];
        let labels: [&[&str]; 6] = [
            &["bug"],
            &["network"],
            &["bug", "ui"],
            &[],
            &["docs"],
            &["ui"],
        ];
        for (r, path) in repos.iter().enumerate() {
            let repo = RepoId {
                host: host.to_owned(),
                path: (*path).to_owned(),
            };
            for (i, (item_kind, state, title)) in titles.iter().enumerate() {
                let number = (i + 1) as u64;
                let segment = match (kind, item_kind) {
                    (_, ItemKind::Issue) => "issues",
                    (ForgeKind::Gitlab, ItemKind::Pull) => "-/merge_requests",
                    (ForgeKind::Github, ItemKind::Pull) => "pull",
                    (ForgeKind::Forgejo, ItemKind::Pull) => "pulls",
                };
                fake.items.push(Item {
                    forge: kind,
                    url: format!("{}/{segment}/{number}", repo.web_url()),
                    repo: repo.clone(),
                    number,
                    kind: *item_kind,
                    state: *state,
                    title: (*title).to_owned(),
                    author: if i % 2 == 0 { account } else { "ana" }.to_owned(),
                    assignees: if i == 2 {
                        vec![account.to_owned()]
                    } else {
                        vec![]
                    },
                    labels: labels[i].iter().map(|label| (*label).to_owned()).collect(),
                    updated_ms: now_ms.saturating_sub(((r * 6 + i) as u64 + 1) * 3_600_000),
                    draft: false,
                    status: None,
                });
            }
            fake.statuses.insert(
                ((*path).to_owned(), 2),
                PullStatus {
                    checks: Some(if r % 2 == 0 {
                        Checks::Failed
                    } else {
                        Checks::Passed
                    }),
                    review: Some(Review::ChangesRequested),
                    reviewers: vec![],
                },
            );
            fake.statuses.insert(
                ((*path).to_owned(), 6),
                PullStatus {
                    checks: Some(Checks::Pending),
                    review: Some(Review::Required),
                    reviewers: vec![account.to_owned()],
                },
            );
        }
        fake
    }
}

impl Forge for Fake {
    fn kind(&self) -> ForgeKind {
        self.kind
    }

    fn host(&self) -> &str {
        &self.host
    }

    fn account(&mut self) -> Result<String, ForgeError> {
        match &self.fail {
            Some(error) => Err(error.clone()),
            None => Ok(self.account.clone()),
        }
    }

    fn list(
        &mut self,
        repo: &RepoId,
        query: &ListQuery,
        etag: Option<&str>,
    ) -> Result<Listing, ForgeError> {
        self.calls += 1;
        if let Some(error) = &self.fail {
            return Err(error.clone());
        }
        let tag = format!("\"{}\"", self.generation);
        if etag == Some(tag.as_str()) {
            return Ok(Listing::NotModified);
        }
        let mut items: Vec<Item> = self
            .items
            .iter()
            .filter(|item| &item.repo == repo)
            .filter(|item| {
                item.state == ItemState::Open || item.updated_ms >= query.closed_since_ms
            })
            .cloned()
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.updated_ms));
        let mut counts = [0usize; 2];
        items.retain(|item| {
            let count = &mut counts[item.kind as usize];
            *count += 1;
            *count <= query.limit
        });
        Ok(Listing::Items {
            items,
            etag: Some(tag),
        })
    }

    fn pulls(
        &mut self,
        repo: &RepoId,
        numbers: &[u64],
    ) -> Result<BTreeMap<u64, PullStatus>, ForgeError> {
        if let Some(error) = &self.fail {
            return Err(error.clone());
        }
        Ok(numbers
            .iter()
            .filter_map(|number| {
                let status = self.statuses.get(&(repo.path.clone(), *number))?;
                Some((*number, status.clone()))
            })
            .collect())
    }

    /// A sample description and two comments, the newest from the account.
    fn detail(&mut self, item: &Item) -> Result<Detail, ForgeError> {
        self.calls += 1;
        if let Some(error) = &self.fail {
            return Err(error.clone());
        }
        let body = match item.kind {
            ItemKind::Issue => format!(
                "<!-- What happened? -->\n{}.\n\nSteps:\n1. Start the app\n2. Open the sidebar\n\nSeen on `main`.",
                item.title
            ),
            ItemKind::Pull => format!("{}.\n\nCloses #1.", item.title),
        };
        let comments = vec![
            Comment {
                author: "ana".into(),
                created_ms: item.updated_ms.saturating_sub(2 * 3_600_000),
                text: "I can see this too.\nOnly after an update.".into(),
            },
            Comment {
                author: self.account.clone(),
                created_ms: item.updated_ms,
                text: "Looking at it.".into(),
            },
        ];
        Ok(Detail::new(&body, comments, 2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poll::Repo;

    #[test]
    fn the_fake_lists_by_repo_and_answers_its_etag() {
        let mut fake = Fake::sample(
            ForgeKind::Forgejo,
            "git.example.dev",
            "me",
            &["me/a", "me/b"],
            100 * 3_600_000,
        );
        let repo = RepoId {
            host: "git.example.dev".into(),
            path: "me/a".into(),
        };
        let query = ListQuery {
            closed_since_ms: 0,
            limit: 2,
        };
        let mut cache = Repo::default();
        let first = fake.list(&repo, &query, None);
        assert!(cache.record(0, first));
        assert_eq!(cache.items.len(), 4, "two of each kind");
        let all = ListQuery {
            closed_since_ms: 0,
            limit: 100,
        };
        let mut full = Repo::default();
        full.record(0, fake.list(&repo, &all, None));
        let open = full.open_pulls();
        assert_eq!(open, [2, 6]);
        assert!(full.record_pulls(0, fake.pulls(&repo, &open)));
        let pr = full.items.iter().find(|item| item.number == 6).unwrap();
        assert_eq!(pr.mine(Some("me")), ["review"]);
        assert!(!full.record_pulls(0, fake.pulls(&repo, &open)), "unchanged");
        assert!(cache.items.iter().all(|item| item.repo == repo));
        assert!(
            cache.items[0]
                .url
                .starts_with("https://git.example.dev/me/a/")
        );
        let again = fake.list(&repo, &query, cache.etag.as_deref());
        assert_eq!(again, Ok(Listing::NotModified));
        fake.fail = Some(ForgeError::Unauthorized);
        assert_eq!(fake.account(), Err(ForgeError::Unauthorized));
        assert_eq!(fake.calls, 3);
    }
}
