//! What this person shares, with whom, and in what role: `shares.json` in
//! the state directory, kept like mutes. Only container projects and their
//! conversations are shareable; the sharer's worker checks every call a
//! peer makes against these.

use anyhow::{Context, Result, ensure};
use muxscope_protocol::{ShareKind, ShareRole, machine_identity};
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
    pub kind: ShareKind,
    /// The container project: the one shared, or the conversation's.
    pub project: String,
    /// The conversation, for a chat share: a machine key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// The person's name.
    pub person: String,
    pub role: ShareRole,
    pub created_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shares {
    #[serde(default)]
    pub shares: Vec<Share>,
}

impl Shares {
    /// The share that lets `person` see a conversation of `machine` (by its
    /// conversation or process key), the strongest role first; a project
    /// share wins a tie, as it covers more.
    pub fn covering(&self, person: &str, keys: &[&str]) -> Option<&Share> {
        let machine = keys
            .iter()
            .find_map(|key| machine_identity(key).map(|(name, _)| name))?;
        self.shares
            .iter()
            .filter(|share| share.person == person && share.project == machine)
            .filter(|share| match share.kind {
                ShareKind::Project => true,
                ShareKind::Chat => share
                    .conversation_key
                    .as_deref()
                    .is_some_and(|key| keys.contains(&key)),
            })
            .max_by_key(|share| (share.role, share.kind == ShareKind::Project))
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

    /// Adds a share, or changes the role of the same one (same person,
    /// kind, and target): its id stays.
    pub fn add(&mut self, mut share: Share) -> Result<Share> {
        ensure!(
            muxscope_protocol::valid_person_name(&share.person),
            "Invalid person name"
        );
        ensure!(
            muxscope_protocol::valid_machine_name(&share.project),
            "not_container: only container projects and their conversations can be shared"
        );
        match share.kind {
            ShareKind::Project => share.conversation_key = None,
            ShareKind::Chat => {
                let key = share
                    .conversation_key
                    .as_deref()
                    .context("A chat share names its conversation")?;
                let (name, inner) = machine_identity(key).context(
                    "not_container: only conversations of container projects can be shared",
                )?;
                ensure!(
                    name == share.project,
                    "not_container: only conversations of container projects can be shared"
                );
                // A process key changes when the provider names the
                // conversation; a share must name what it will stay.
                ensure!(
                    muxscope_protocol::process_identity(inner).is_none(),
                    "share_none: share this chat once its conversation has started"
                );
            }
        }
        if let Some(existing) = self.shares.iter_mut().find(|existing| {
            existing.person == share.person
                && existing.kind == share.kind
                && existing.project == share.project
                && existing.conversation_key == share.conversation_key
        }) {
            existing.role = share.role;
            return Ok(existing.clone());
        }
        ensure!(self.shares.len() < LIMIT, "Too many shares");
        self.shares.push(share.clone());
        Ok(share)
    }

    /// Removes shares `gone` names; whether any went.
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

    fn share(id: &str, kind: ShareKind, key: Option<&str>, role: ShareRole) -> Share {
        Share {
            id: id.into(),
            kind,
            project: "groceries".into(),
            conversation_key: key.map(str::to_owned),
            person: "ana".into(),
            role,
            created_ms: 1,
        }
    }

    #[test]
    fn the_strongest_share_covers_a_conversation() {
        let a = conversation("groceries", "a");
        let b = conversation("groceries", "b");
        let other = conversation("site", "a");
        let mut shares = Shares::default();
        shares
            .add(share(
                "s1",
                ShareKind::Chat,
                Some(&a),
                ShareRole::Collaborator,
            ))
            .unwrap();
        assert_eq!(shares.covering("ana", &[&a]).unwrap().id, "s1");
        assert!(shares.covering("ana", &[&b]).is_none());
        assert!(shares.covering("bob", &[&a]).is_none());
        shares
            .add(share("s2", ShareKind::Project, None, ShareRole::Viewer))
            .unwrap();
        assert_eq!(shares.covering("ana", &[&a]).unwrap().id, "s1");
        assert_eq!(shares.covering("ana", &[&b]).unwrap().id, "s2");
        assert!(shares.covering("ana", &[&other]).is_none());
        // A host conversation is never covered, whatever the project.
        let host = muxscope_protocol::serialized_key("conversation", &["claude", "a"]);
        assert!(shares.covering("ana", &[&host]).is_none());
        // Sharing the same again changes its role and keeps its id.
        let again = shares
            .add(share(
                "s3",
                ShareKind::Project,
                None,
                ShareRole::Collaborator,
            ))
            .unwrap();
        assert_eq!(again.id, "s2");
        assert_eq!(shares.covering("ana", &[&a]).unwrap().id, "s2");
        assert_eq!(shares.given(&[&b]).len(), 1);
    }

    #[test]
    fn only_container_conversations_are_shared() {
        let mut shares = Shares::default();
        let host = muxscope_protocol::serialized_key("conversation", &["claude", "a"]);
        assert!(
            shares
                .add(share("s", ShareKind::Chat, Some(&host), ShareRole::Viewer))
                .unwrap_err()
                .to_string()
                .starts_with("not_container")
        );
        let elsewhere = conversation("site", "a");
        assert!(
            shares
                .add(share(
                    "s",
                    ShareKind::Chat,
                    Some(&elsewhere),
                    ShareRole::Viewer
                ))
                .is_err()
        );
        assert!(
            shares
                .add(share("s", ShareKind::Chat, None, ShareRole::Viewer))
                .is_err()
        );
    }

    #[test]
    fn the_store_is_private() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        let named = conversation("groceries", "x");
        update_in(dir, |shares| {
            shares.add(share(
                "s1",
                ShareKind::Chat,
                Some(&named),
                ShareRole::Viewer,
            ))
        })
        .unwrap();
        assert!(current_in(dir).covering("ana", &[&named]).is_some());
        let process = muxscope_protocol::machine_key(
            "groceries",
            &muxscope_protocol::process_key("b", "claude", 7, "9"),
        )
        .unwrap();
        assert!(
            update_in(dir, |shares| {
                shares.add(share(
                    "s2",
                    ShareKind::Chat,
                    Some(&process),
                    ShareRole::Viewer,
                ))
            })
            .is_err()
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join(FILE)).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
}
