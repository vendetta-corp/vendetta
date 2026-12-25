//! Muted agents: conversations whose turns, questions, and approvals reach
//! the owner nowhere, or reach their manager instead. Kept like teams: by
//! conversation key, the process key until the provider names one, across
//! restarts and resumes.
use crate::agents::kept::Store;
use anyhow::{Result, ensure};
use std::{collections::BTreeSet, sync::Arc, time::SystemTime};

/// The most muted conversations the store keeps.
const LIMIT: usize = 4096;

pub type Mutes = BTreeSet<String>;

/// Whether either key of an agent, its conversation's or its process's, is muted.
pub fn muted(mutes: &Mutes, conversation: &str, process: &str) -> bool {
    mutes.contains(conversation) || mutes.contains(process)
}

/// Mutes or unmutes `keys`; whether anything changed.
pub fn set(mutes: &mut Mutes, keys: &[String], muted: bool) -> Result<bool> {
    let before = mutes.len();
    for key in keys {
        ensure!(!key.is_empty(), "An agent to mute needs a conversation");
        if muted {
            mutes.insert(key.clone());
        } else {
            mutes.remove(key);
        }
    }
    ensure!(mutes.len() <= LIMIT, "Too many muted agents");
    Ok(mutes.len() != before)
}

vendetta_instance::instance_local! {
    static MUTES: Store<Mutes> = Store::new("mutes.json", "mutes.lock", "mutes");
}

/// When the saved mutes last changed, as far as the file tells.
pub fn stamp() -> Option<(SystemTime, u64)> {
    MUTES.stamp()
}

/// Every muted key, reread only when the file changes, with the agents
/// starting muted in a team (`joining`). Unreadable is none.
pub fn current() -> Arc<Mutes> {
    crate::agents::joining::mutes(|| MUTES.current())
}

/// Changes the saved mutes under their lock; saves only what `change`
/// accepted, and only when it changed something. On a worker joined to a
/// coordinator, the coordinator's, as `teams::update`.
pub fn update<T>(change: impl FnMut(&mut Mutes) -> Result<T>) -> Result<T> {
    crate::agents::shared::update(&MUTES, crate::agents::shared::MUTES, change)
}

/// [`update`] for one made again later when it is not taken now: it never waits.
pub fn update_now<T>(change: impl FnMut(&mut Mutes) -> Result<T>) -> Result<T> {
    let none = std::time::Duration::ZERO;
    crate::agents::shared::update_within(&MUTES, crate::agents::shared::MUTES, none, change)
}

/// The saved mutes, as the coordinator's copy arrives.
pub fn store() -> &'static Store<Mutes> {
    &MUTES
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::kept::{forget, rename};

    fn keys(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn mutes_follow_a_process_key_to_its_conversation_and_forget_drops_keys() {
        let mut mutes = Mutes::new();
        assert!(set(&mut mutes, &keys(&["process-a", "b"]), true).unwrap());
        assert!(!set(&mut mutes, &keys(&["b"]), true).unwrap(), "again");
        assert!(muted(&mutes, "conv-a", "process-a"));
        assert!(rename(&mut mutes, &[("process-a".into(), "conv-a".into())]));
        assert!(muted(&mutes, "conv-a", "process-other"));
        assert!(!rename(&mut mutes, &[("absent".into(), "x".into())]));
        assert!(set(&mut mutes, &keys(&["b"]), false).unwrap());
        assert!(forget(&mut mutes, |key| key == "conv-a"));
        assert!(mutes.is_empty());
        assert!(set(&mut mutes, &keys(&["c", ""]), true).is_err());
    }

    #[test]
    fn the_store_is_private_and_saves_only_accepted_changes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = &temp.path().join("state");
        MUTES
            .update_in(dir, |mutes| set(mutes, &keys(&["a"]), true))
            .unwrap();
        assert!(
            MUTES
                .update_in(dir, |mutes| set(mutes, &keys(&["b", ""]), true))
                .is_err()
        );
        assert_eq!(MUTES.read(dir).unwrap(), Mutes::from(["a".to_owned()]));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("mutes.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
}
