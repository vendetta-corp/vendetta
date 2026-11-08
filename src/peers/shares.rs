//! Which container projects this person shares, and with whom: `shares.json`
//! in the state directory, kept like mutes. A share is the whole project, in
//! full; the sharer's worker checks every call a peer makes against these.

use anyhow::{Context, Result, ensure};
use muxscope_protocol::machine_identity;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

const FILE: &str = "shares.json";
const LOCK: &str = "shares.lock";
/// The most shares the store keeps.
const LIMIT: usize = 1024;
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Share {
    pub id: String,
    /// The container project shared, every conversation of it, now and later.
    pub project: String,
    /// The person's name.
    pub person: String,
    pub created_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shares {
    #[serde(default)]
    pub shares: Vec<Share>,
}

impl Shares {
    /// The share that lets `person` see a conversation of a machine, by its
    /// conversation or process key: its project's.
    pub fn covering(&self, person: &str, keys: &[&str]) -> Option<&Share> {
        let machine = keys
            .iter()
            .find_map(|key| machine_identity(key).map(|(name, _)| name))?;
        self.shares
            .iter()
            .find(|share| share.person == person && share.project == machine)
    }

    /// Each person who sees a conversation, with the share that lets them.
    pub fn given(&self, keys: &[&str]) -> Vec<&Share> {
        let mut people: Vec<&str> = self
            .shares
            .iter()
            .map(|share| share.person.as_str())
            .collect();
        people.sort_unstable();
        people.dedup();
        people
            .into_iter()
            .filter_map(|person| self.covering(person, keys))
            .collect()
    }

    /// Adds a share, or gives back the same one (same person and project).
    pub fn add(&mut self, share: Share) -> Result<Share> {
        ensure!(
            muxscope_protocol::valid_person_name(&share.person),
            "Invalid person name"
        );
        ensure!(
            muxscope_protocol::valid_machine_name(&share.project),
            "not_container: only container projects can be shared"
        );
        if let Some(existing) = self
            .shares
            .iter()
            .find(|existing| existing.person == share.person && existing.project == share.project)
        {
            return Ok(existing.clone());
        }
        ensure!(self.shares.len() < LIMIT, "Too many shares");
        self.shares.push(share.clone());
        Ok(share)
    }

    /// Removes the shares `keep` refuses; whether any went.
    pub fn retain(&mut self, keep: impl Fn(&Share) -> bool) -> bool {
        let before = self.shares.len();
        self.shares.retain(keep);
        self.shares.len() != before
    }
}

/// A new share id.
pub fn new_id() -> Result<String> {
    Ok(format!(
        "s-{}",
        &muxscope_protocol::process::uuid()?.replace('-', "")[..12]
    ))
}

fn directory() -> PathBuf {
    muxscope_protocol::state_directory()
}

/// Every share, reread only when the file changes. Unreadable is none: a
/// share that cannot be read lets nobody see anything.
pub fn current() -> Arc<Shares> {
    current_in(&directory())
}

fn current_in(dir: &Path) -> Arc<Shares> {
    type Cache = Option<(PathBuf, Option<(SystemTime, u64)>, Arc<Shares>)>;
    static CACHE: Mutex<Cache> = Mutex::new(None);
    let stamp = fs::metadata(dir.join(FILE))
        .ok()
        .and_then(|meta| Some((meta.modified().ok()?, meta.len())));
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached_dir, cached, shares)) = cache.as_ref()
        && cached_dir == dir
        && *cached == stamp
    {
        return shares.clone();
    }
    let shares = Arc::new(read(dir).unwrap_or_default());
    *cache = Some((dir.to_owned(), stamp, shares.clone()));
    shares
}

/// Changes the saved shares under their lock; saves only what `change`
/// accepted, and only when it changed something.
pub fn update<T>(change: impl FnOnce(&mut Shares) -> Result<T>) -> Result<T> {
    update_in(&directory(), change)
}

fn update_in<T>(dir: &Path, change: impl FnOnce(&mut Shares) -> Result<T>) -> Result<T> {
    muxscope_protocol::private_state_directory(dir)?;
    let lock = muxscope_protocol::open_state_file(dir, LOCK, true)?;
    lock.lock()?;
    let before = read(dir)?;
    let mut shares = before.clone();
    let result = change(&mut shares)?;
    if shares != before {
        write(dir, &shares)?;
    }
    Ok(result)
}

fn read(dir: &Path) -> Result<Shares> {
    let file = match muxscope_protocol::open_state_file(dir, FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Shares::default());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_BYTES,
        "Saved shares exceed their size limit"
    );
    serde_json::from_slice(&raw).context("Invalid saved shares")
}

fn write(dir: &Path, shares: &Shares) -> Result<()> {
    let raw = serde_json::to_vec_pretty(shares)?;
    let temporary = dir.join(format!(
        "{}.shares.tmp",
        muxscope_protocol::process::uuid()?
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(&raw)?;
        file.sync_all()?;
        fs::rename(&temporary, dir.join(FILE))?;
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(machine: &str, session: &str) -> String {
        let inner = muxscope_protocol::serialized_key("conversation", &["claude", session]);
        muxscope_protocol::machine_key(machine, &inner).unwrap()
    }

    fn share(id: &str, project: &str) -> Share {
        Share {
            id: id.into(),
            project: project.into(),
            person: "ana".into(),
            created_ms: 1,
        }
    }

    #[test]
    fn a_project_share_covers_its_conversations_only() {
        let a = conversation("groceries", "a");
        let other = conversation("site", "a");
        let mut shares = Shares::default();
        shares.add(share("s1", "groceries")).unwrap();
        assert_eq!(shares.covering("ana", &[&a]).unwrap().id, "s1");
        assert!(shares.covering("bob", &[&a]).is_none());
        assert!(shares.covering("ana", &[&other]).is_none());
        // A host conversation is never covered.
        let host = muxscope_protocol::serialized_key("conversation", &["claude", "a"]);
        assert!(shares.covering("ana", &[&host]).is_none());
        // Sharing the same again gives the same share back.
        assert_eq!(shares.add(share("s2", "groceries")).unwrap().id, "s1");
        assert_eq!(shares.given(&[&a]).len(), 1);
        assert!(
            shares
                .add(share("s3", "not a machine"))
                .unwrap_err()
                .to_string()
                .starts_with("not_container")
        );
    }

    #[test]
    fn the_store_is_private() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        update_in(dir, |shares| shares.add(share("s1", "groceries"))).unwrap();
        let named = conversation("groceries", "x");
        assert!(current_in(dir).covering("ana", &[&named]).is_some());
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join(FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
}
