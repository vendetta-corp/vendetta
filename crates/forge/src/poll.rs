//! When each repo is read again: every [`REFRESH`] while the page has an
//! audience, with the last validator so an unchanged repo costs a 304, and
//! backing off on rate limits and failures. The plugin keeps one [`Repo`]
//! per repo, in memory and in the plugin's cache on disk.

use crate::{ForgeError, Item, ItemKind, ItemState, Listing, PullStatus};
use std::collections::BTreeMap;

/// How often a repo is read.
pub const REFRESH_MS: u64 = 5 * 60 * 1000;
/// A refresh the owner asks for skips a repo read this recently; see [`min_refresh_ms`].
pub const MIN_REFRESH_MS: u64 = 30 * 1000;

/// [`MIN_REFRESH_MS`], or `VENDETTA_TEST_FORGE_MIN_REFRESH_MS`, which only tests set.
pub fn min_refresh_ms() -> u64 {
    vendetta_instance::var("VENDETTA_TEST_FORGE_MIN_REFRESH_MS")
        .ok()
        .and_then(|millis| millis.parse().ok())
        .unwrap_or(MIN_REFRESH_MS)
}
/// Backoff after a failure doubles from this, up to [`MAX_BACKOFF_MS`].
pub const BACKOFF_MS: u64 = 60 * 1000;
pub const MAX_BACKOFF_MS: u64 = 60 * 60 * 1000;
/// Closed and merged items are listed back this far.
pub const CLOSED_DAYS: u64 = 30;
/// At most this many items of each kind per repo.
pub const LIMIT: usize = 100;
/// At most this many open pulls per repo have their CI and review read.
pub const MAX_PULL_STATUSES: usize = 50;
/// At most this many repos are read; the rest are named in the log.
pub const MAX_REPOS: usize = 64;

/// One repo's cache and schedule.
#[derive(Clone, Debug, Default)]
pub struct Repo {
    pub items: Vec<Item>,
    pub etag: Option<String>,
    /// When the items were last read (or confirmed unchanged).
    pub read_ms: Option<u64>,
    pub next_ms: u64,
    pub failures: u32,
    /// Why the last read failed, for the page and the log.
    pub error: Option<ForgeError>,
    /// The open pulls' CI and review, by number, as last read.
    pub statuses: BTreeMap<u64, PullStatus>,
}

impl Repo {
    /// A repo as a cache on disk kept it: read again when a read at
    /// `read_ms` would next be due, with its validator; the open pulls' CI
    /// and review as the items carry them, until read again.
    pub fn restored(items: Vec<Item>, etag: Option<String>, read_ms: Option<u64>) -> Self {
        let mut repo = Self {
            items,
            etag,
            read_ms,
            next_ms: read_ms.map_or(0, |read| read.saturating_add(REFRESH_MS)),
            ..Self::default()
        };
        repo.statuses = repo
            .items
            .iter()
            .filter(|item| item.kind == ItemKind::Pull && item.state == ItemState::Open)
            .filter_map(|item| Some((item.number, item.status.clone()?)))
            .collect();
        let mut items = std::mem::take(&mut repo.items);
        repo.apply(&mut items);
        repo.items = items;
        repo
    }

    pub fn due(&self, now_ms: u64) -> bool {
        now_ms >= self.next_ms
    }

    /// The owner's Refresh, asked at `asked_ms`: read it at the next pass,
    /// unless it was read within [`min_refresh_ms`] before that or since, or
    /// is backing off. A pass may take longer than that: judged when it is
    /// over, a repo it read after the Refresh would be read twice.
    pub fn hurry(&mut self, asked_ms: u64) {
        let recent = self
            .read_ms
            .is_some_and(|read| asked_ms.saturating_sub(read) < min_refresh_ms());
        if self.failures == 0 && !recent {
            self.next_ms = asked_ms;
        }
    }

    /// The open pulls whose CI and review to read: newest first, at most
    /// [`MAX_PULL_STATUSES`].
    pub fn open_pulls(&self) -> Vec<u64> {
        let mut pulls: Vec<&Item> = self
            .items
            .iter()
            .filter(|item| item.kind == ItemKind::Pull && item.state == ItemState::Open)
            .collect();
        pulls.sort_by_key(|item| std::cmp::Reverse(item.updated_ms));
        pulls
            .into_iter()
            .take(MAX_PULL_STATUSES)
            .map(|item| item.number)
            .collect()
    }

    fn apply(&self, items: &mut [Item]) {
        for item in items {
            item.status = match (item.kind, item.state) {
                (ItemKind::Pull, ItemState::Open) => self.statuses.get(&item.number).cloned(),
                _ => None,
            };
        }
    }

    /// Takes the open pulls' CI and review; whether the items changed. A
    /// failure keeps the last ones, and a rate limit delays the next read.
    pub fn record_pulls(
        &mut self,
        now_ms: u64,
        outcome: Result<BTreeMap<u64, PullStatus>, ForgeError>,
    ) -> bool {
        match outcome {
            Ok(statuses) => {
                self.statuses = statuses;
                let mut items = self.items.clone();
                self.apply(&mut items);
                let changed = items != self.items;
                self.items = items;
                changed
            }
            Err(ForgeError::RateLimited { retry_at_ms }) => {
                let at = retry_at_ms.unwrap_or(now_ms + BACKOFF_MS);
                self.next_ms = self.next_ms.max(at);
                false
            }
            Err(_) => false,
        }
    }

    /// Takes a read's outcome; whether the items changed.
    pub fn record(&mut self, now_ms: u64, outcome: Result<Listing, ForgeError>) -> bool {
        match outcome {
            Ok(listing) => {
                self.read_ms = Some(now_ms);
                self.next_ms = now_ms + REFRESH_MS;
                self.failures = 0;
                self.error = None;
                match listing {
                    Listing::NotModified => false,
                    Listing::Items { mut items, etag } => {
                        self.etag = etag;
                        self.apply(&mut items);
                        let changed = items != self.items;
                        self.items = items;
                        changed
                    }
                }
            }
            Err(error) => {
                self.failures = self.failures.saturating_add(1);
                let backoff = (BACKOFF_MS << (self.failures - 1).min(10)).min(MAX_BACKOFF_MS);
                self.next_ms = match &error {
                    ForgeError::RateLimited {
                        retry_at_ms: Some(at),
                    } => (*at).max(now_ms + MIN_REFRESH_MS),
                    _ => now_ms + backoff,
                };
                if error == ForgeError::NotFound {
                    self.items.clear();
                    self.etag = None;
                }
                self.error = Some(error);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_wait_their_turn_and_back_off() {
        let mut repo = Repo::default();
        assert!(repo.due(0));
        assert!(!repo.record(1_000, Ok(Listing::NotModified)));
        assert_eq!(repo.next_ms, 1_000 + REFRESH_MS);
        repo.hurry(2_000);
        assert!(!repo.due(2_000), "read 1 s ago");
        repo.hurry(1_000 + MIN_REFRESH_MS);
        assert!(repo.due(1_000 + MIN_REFRESH_MS));

        // Asked while a long pass went on, which read it since: read already.
        let (asked, read) = (100_000, 101_000);
        repo.record(read, Ok(Listing::NotModified));
        repo.hurry(asked);
        assert!(!repo.due(read + 2 * MIN_REFRESH_MS));

        repo.record(10_000, Err(ForgeError::Other("timeout".into())));
        assert_eq!(repo.next_ms, 10_000 + BACKOFF_MS);
        repo.record(20_000, Err(ForgeError::Unauthorized));
        assert_eq!(repo.next_ms, 20_000 + 2 * BACKOFF_MS);
        repo.hurry(10_000_000);
        assert!(!repo.due(20_001), "Refresh never cuts a backoff short");
        for _ in 0..20 {
            repo.record(0, Err(ForgeError::Other("x".into())));
        }
        assert_eq!(repo.next_ms, MAX_BACKOFF_MS);

        repo.record(
            0,
            Err(ForgeError::RateLimited {
                retry_at_ms: Some(5_000_000),
            }),
        );
        assert_eq!(repo.next_ms, 5_000_000);
        repo.record(0, Ok(Listing::NotModified));
        assert_eq!((repo.failures, repo.error.is_none()), (0, true));
    }

    #[test]
    fn a_listing_replaces_the_items_and_says_when_they_changed() {
        let mut repo = Repo::default();
        let listing = || Listing::Items {
            items: vec![],
            etag: Some("\"a\"".into()),
        };
        assert!(!repo.record(0, Ok(listing())), "empty to empty");
        assert_eq!(repo.etag.as_deref(), Some("\"a\""));
    }
}
