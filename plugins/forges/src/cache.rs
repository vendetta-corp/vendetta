//! The item cache on disk (`forges/cache.json` in the person's state folder,
//! 0600): each repo's items, ETag, and last read, and each host's login, so
//! a restart shows the page at once. No token, body, or comment. A file of
//! another version, too large, or unreadable is ignored.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_forge::{Item, RepoId, poll, web_link};

pub const FILE: &str = "forges/cache.json";
const VERSION: u32 = 1;
/// A larger cache is neither written nor read.
pub const MAX_BYTES: usize = 8 << 20;
/// Changes are written at most this often; see [`save_every`].
pub const SAVE_EVERY: Duration = Duration::from_secs(30);

/// [`SAVE_EVERY`], or `VENDETTA_TEST_FORGE_SAVE_EVERY_MS`, which only tests set.
pub fn save_every() -> Duration {
    std::env::var("VENDETTA_TEST_FORGE_SAVE_EVERY_MS")
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(SAVE_EVERY, Duration::from_millis)
}

pub fn path() -> PathBuf {
    vendetta_protocol::state_directory().join(FILE)
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    accounts: BTreeMap<String, String>,
    repos: Vec<StoredRepo>,
}

#[derive(Serialize, Deserialize)]
struct StoredRepo {
    repo: RepoId,
    items: Vec<Item>,
    etag: Option<String>,
    read_ms: Option<u64>,
}

/// What a cache held.
#[derive(Default)]
pub struct Loaded {
    pub accounts: BTreeMap<String, String>,
    pub repos: BTreeMap<RepoId, poll::Repo>,
}

/// The cache at `path`, or nothing when it is missing, of another version,
/// or bad.
pub fn load(path: &Path) -> Option<Loaded> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let stored: Stored = serde_json::from_slice(&bytes).ok()?;
    if stored.version != VERSION {
        return None;
    }
    let repos = stored
        .repos
        .into_iter()
        .take(poll::MAX_REPOS)
        .map(|stored| {
            let items = stored
                .items
                .into_iter()
                .filter(|item| item.repo == stored.repo && web_link(&item.url))
                .collect();
            (
                stored.repo,
                poll::Repo::restored(items, stored.etag, stored.read_ms),
            )
        })
        .collect();
    Some(Loaded {
        accounts: stored.accounts,
        repos,
    })
}

/// Writes the cache to `path`, replacing it whole.
pub fn save(
    path: &Path,
    accounts: &BTreeMap<String, String>,
    repos: &BTreeMap<RepoId, poll::Repo>,
) -> Result<()> {
    let stored = Stored {
        version: VERSION,
        accounts: accounts.clone(),
        repos: repos
            .iter()
            .map(|(repo, cache)| StoredRepo {
                repo: repo.clone(),
                items: cache.items.clone(),
                etag: cache.etag.clone(),
                read_ms: cache.read_ms,
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&stored)?;
    // One writer at a time: the saver and the last save on the way out.
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _writing = WRITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure!(
        bytes.len() <= MAX_BYTES,
        "The cache would be {} bytes; not written",
        bytes.len()
    );
    let folder = path.parent().context("The cache has no folder")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let temporary = path.with_extension("json.tmp");
    let _ = fs::remove_file(&temporary);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    // No fsync: it can stall for seconds on a busy disk, and a torn file
    // is ignored on load.
    file.write_all(&bytes)?;
    drop(file);
    fs::rename(&temporary, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use vendetta_forge::{Checks, ForgeKind, ItemKind, ItemState, PullStatus, Review};

    fn item(repo: &RepoId, number: u64, url: &str) -> Item {
        Item {
            forge: ForgeKind::Forgejo,
            repo: repo.clone(),
            number,
            kind: ItemKind::Issue,
            state: ItemState::Open,
            title: format!("Item {number}"),
            author: "me".into(),
            assignees: vec![],
            labels: vec![],
            url: url.into(),
            updated_ms: 1,
            draft: false,
            status: None,
        }
    }

    fn repo() -> RepoId {
        RepoId {
            host: "git.example.dev".into(),
            path: "me/app".into(),
        }
    }

    #[test]
    fn a_saved_cache_loads_with_its_validators_and_schedule() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(FILE);
        let repo = repo();
        let mut cache = poll::Repo::default();
        cache.record(
            1_000,
            Ok(vendetta_forge::Listing::Items {
                items: vec![item(&repo, 1, "https://git.example.dev/me/app/issues/1")],
                etag: Some("\"a\"".into()),
            }),
        );
        cache.failures = 3;
        let accounts = BTreeMap::from([("git.example.dev".to_owned(), "me".to_owned())]);
        save(&path, &accounts, &BTreeMap::from([(repo.clone(), cache)])).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!path.with_extension("json.tmp").exists());

        let loaded = load(&path).unwrap();
        assert_eq!(loaded.accounts, accounts);
        let cache = &loaded.repos[&repo];
        assert_eq!(cache.items.len(), 1);
        assert_eq!(cache.etag.as_deref(), Some("\"a\""));
        assert_eq!(cache.read_ms, Some(1_000));
        assert_eq!(cache.next_ms, 1_000 + poll::REFRESH_MS);
        assert_eq!((cache.failures, cache.error.is_none()), (0, true));
        assert!(!cache.due(1_000 + poll::REFRESH_MS - 1));
        assert!(cache.due(1_000 + poll::REFRESH_MS));

        // A 304 after a restart keeps the cached items.
        let mut cache = cache.clone();
        assert!(!cache.record(400_000, Ok(vendetta_forge::Listing::NotModified)));
        assert_eq!(cache.items.len(), 1);
    }

    #[test]
    fn open_pulls_keep_their_ci_and_review_across_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(FILE);
        let repo = repo();
        let mut pull = item(&repo, 7, "https://git.example.dev/me/app/pulls/7");
        pull.kind = ItemKind::Pull;
        let status = PullStatus {
            checks: Some(Checks::Failed),
            review: Some(Review::ChangesRequested),
            reviewers: vec!["me".into()],
        };
        let mut cache = poll::Repo::default();
        cache.record(
            1_000,
            Ok(vendetta_forge::Listing::Items {
                items: vec![pull.clone()],
                etag: Some("\"a\"".into()),
            }),
        );
        assert!(cache.record_pulls(1_000, Ok(BTreeMap::from([(7, status.clone())]))));
        save(
            &path,
            &BTreeMap::new(),
            &BTreeMap::from([(repo.clone(), cache)]),
        )
        .unwrap();

        let mut cache = load(&path).unwrap().repos.remove(&repo).unwrap();
        assert_eq!(cache.items[0].status.as_ref(), Some(&status));
        assert_eq!(cache.statuses.get(&7), Some(&status));
        // A changed listing before CI is read again keeps it on the pull.
        pull.title = "Renamed".into();
        assert!(cache.record(
            400_000,
            Ok(vendetta_forge::Listing::Items {
                items: vec![pull],
                etag: Some("\"b\"".into()),
            }),
        ));
        assert_eq!(cache.items[0].status.as_ref(), Some(&status));
    }

    #[test]
    fn a_bad_old_or_foreign_file_is_ignored() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("cache.json");
        assert!(load(&path).is_none(), "missing");
        fs::write(&path, b"{not json").unwrap();
        assert!(load(&path).is_none(), "bad");
        fs::write(&path, br#"{"version":0,"accounts":{},"repos":[]}"#).unwrap();
        assert!(load(&path).is_none(), "old");
        fs::write(&path, br#"{"version":1,"accounts":{},"repos":[]}"#).unwrap();
        assert!(load(&path).is_some());
        let link = folder.path().join("link.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(load(&link).is_none(), "a link is not followed");
        fs::write(&path, vec![b' '; MAX_BYTES + 1]).unwrap();
        assert!(load(&path).is_none(), "too large");
    }

    #[test]
    fn items_that_do_not_belong_or_link_elsewhere_are_dropped() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("cache.json");
        let repo = repo();
        let other = RepoId {
            host: "git.example.dev".into(),
            path: "me/other".into(),
        };
        let cache = poll::Repo::restored(
            vec![
                item(&repo, 1, "https://git.example.dev/me/app/issues/1"),
                item(&repo, 2, "javascript:alert(1)"),
                item(&other, 3, "https://git.example.dev/me/other/issues/3"),
            ],
            None,
            None,
        );
        save(
            &path,
            &BTreeMap::new(),
            &BTreeMap::from([(repo.clone(), cache)]),
        )
        .unwrap();
        let loaded = load(&path).unwrap();
        let numbers: Vec<u64> = loaded.repos[&repo].items.iter().map(|i| i.number).collect();
        assert_eq!(numbers, [1]);
        assert!(loaded.repos[&repo].due(0), "never read: due at once");
    }
}
