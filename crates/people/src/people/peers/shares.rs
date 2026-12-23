//! Which sandbox projects this person shares, and with whom: `shares.json`
//! in the state directory, kept like mutes. A share is the whole project, in
//! full; the sharer's worker checks every call a peer makes against these.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use vendetta_agents::agents::kept::Store;
use vendetta_protocol::sandbox_identity;

/// The most shares the store keeps.
const LIMIT: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Share {
    pub id: String,
    /// The sandbox project shared, every conversation of it, now and later.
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
    /// The share that lets `person` see a conversation of a sandbox, by its
    /// conversation or process key: its project's.
    pub fn covering(&self, person: &str, keys: &[&str]) -> Option<&Share> {
        let sandbox = keys
            .iter()
            .find_map(|key| sandbox_identity(key).map(|(name, _)| name))?;
        self.shares
            .iter()
            .find(|share| share.person == person && share.project == sandbox)
    }

    /// Whether a sandbox project is shared with `person`, by one of its keys
    /// or as `sandbox:NAME`.
    pub fn reaches(&self, person: &str, to: &str) -> bool {
        let project = to.strip_prefix("sandbox:");
        self.covering(person, &[to]).is_some()
            || self
                .shares
                .iter()
                .any(|share| share.person == person && Some(share.project.as_str()) == project)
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
            vendetta_protocol::valid_person_name(&share.person),
            "Invalid person name"
        );
        ensure!(
            vendetta_protocol::valid_sandbox_name(&share.project),
            "not_sandbox: only sandbox projects can be shared"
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
        &vendetta_protocol_rt::process::uuid()?.replace('-', "")[..12]
    ))
}

vendetta_instance::instance_local! {
    static SHARES: Store<Shares> = Store::new("shares.json", "shares.lock", "shares")
        .max_bytes(1024 * 1024)
        .pretty();
}

/// Every share, reread only when the file changes. Unreadable is none: a
/// share that cannot be read lets nobody see anything.
pub fn current() -> Arc<Shares> {
    SHARES.current()
}

/// Changes the saved shares under their lock; saves only what `change`
/// accepted, and only when it changed something.
pub fn update<T>(change: impl FnOnce(&mut Shares) -> Result<T>) -> Result<T> {
    SHARES.update(change)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(sandbox: &str, session: &str) -> String {
        let inner = vendetta_protocol::serialized_key("conversation", &["claude", session]);
        vendetta_protocol::sandbox_key(sandbox, &inner).unwrap()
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
        let host = vendetta_protocol::serialized_key("conversation", &["claude", "a"]);
        assert!(shares.covering("ana", &[&host]).is_none());
        // Sharing the same again gives the same share back.
        assert_eq!(shares.add(share("s2", "groceries")).unwrap().id, "s1");
        assert_eq!(shares.given(&[&a]).len(), 1);
        assert!(
            shares
                .add(share("s3", "not a sandbox"))
                .unwrap_err()
                .to_string()
                .starts_with("not_sandbox")
        );
    }

    #[test]
    fn the_store_is_private() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        SHARES
            .update_in(dir, |shares| shares.add(share("s1", "groceries")))
            .unwrap();
        let named = conversation("groceries", "x");
        assert!(
            SHARES
                .checked_in(dir)
                .unwrap()
                .covering("ana", &[&named])
                .is_some()
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("shares.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
}
