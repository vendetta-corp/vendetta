//! Manual agent order: conversation keys in the owner's chosen order,
//! synced across the coordinator, every worker, and every app (web, iOS, TUI).
//! Kept like teams and mutes: by conversation key (process key until named),
//! across restarts and resumes.
use crate::agents::kept::Store;
use anyhow::{Result, ensure};
use std::{collections::HashSet, sync::Arc, time::SystemTime};

/// The most ordered conversations the store keeps.
const LIMIT: usize = 4096;

/// Canonical conversation keys in the owner's chosen order.
pub type Order = Vec<String>;

/// Splices `agents` into `order` in their exact given relative order,
/// preserving all other agents' positions. If any of `agents` are already
/// present in `order`, the reordered slice is inserted at their earliest
/// existing position; otherwise it is appended at the end. Never fails for
/// store size: past `LIMIT`, the oldest entries outside `agents`, first in
/// the list, are trimmed. Returns whether `order` changed.
pub fn set(order: &mut Order, agents: &[String]) -> Result<bool> {
    let mut seen = HashSet::with_capacity(agents.len());
    for key in agents {
        ensure!(!key.is_empty(), "An agent to order needs a conversation");
        ensure!(seen.insert(key.as_str()), "Duplicate agent key in order");
    }
    if agents.is_empty() {
        return Ok(false);
    }
    let before = order.clone();
    let first_existing = order.iter().position(|k| seen.contains(k.as_str()));
    order.retain(|k| !seen.contains(k.as_str()));
    let insert_at = first_existing.unwrap_or(order.len()).min(order.len());
    order.splice(insert_at..insert_at, agents.iter().cloned());
    let mut drop = order.len().saturating_sub(LIMIT);
    order.retain(|k| {
        if drop > 0 && !seen.contains(k.as_str()) {
            drop -= 1;
            return false;
        }
        true
    });
    Ok(*order != before)
}

/// Replaces process keys with their promoted conversation keys, keeping order
/// and avoiding duplicates. Returns whether anything changed.
pub fn rename(order: &mut Order, pairs: &[(String, String)]) -> bool {
    if pairs.is_empty() || order.is_empty() {
        return false;
    }
    let mut changed = false;
    let mut seen = HashSet::with_capacity(order.len());
    let mut next = Vec::with_capacity(order.len());
    for key in order.iter() {
        let mapped = pairs
            .iter()
            .find(|(from, _)| from == key)
            .map(|(_, to)| to)
            .unwrap_or(key);
        if mapped != key {
            changed = true;
        }
        if seen.insert(mapped.clone()) {
            next.push(mapped.clone());
        } else {
            changed = true;
        }
    }
    if changed {
        *order = next;
    }
    changed
}

/// Drops keys matching `drop` from `order`. Returns whether anything changed.
pub fn forget(order: &mut Order, drop: impl Fn(&str) -> bool) -> bool {
    let before = order.len();
    order.retain(|k| !drop(k));
    order.len() != before
}

vendetta_instance::instance_local! {
    static ORDER: Store<Order> = Store::new("order.json", "order.lock", "order");
}

/// When the saved order last changed, as far as the file tells.
pub fn stamp() -> Option<(SystemTime, u64)> {
    ORDER.stamp()
}

/// The saved order, reread only when the file changes. Unreadable is empty.
pub fn current() -> Arc<Order> {
    ORDER.current()
}

/// Changes the saved order under its lock; saves only what `change` accepted,
/// and only when it changed something. On a worker joined to a coordinator,
/// updates the coordinator's copy, as `teams::update` and `mutes::update`.
pub fn update<T>(change: impl FnMut(&mut Order) -> Result<T>) -> Result<T> {
    crate::agents::shared::update(&ORDER, crate::agents::shared::ORDER, change)
}

/// [`update`] for one made again later when it is not taken now: it never waits.
pub fn update_now<T>(change: impl FnMut(&mut Order) -> Result<T>) -> Result<T> {
    let none = std::time::Duration::ZERO;
    crate::agents::shared::update_within(&ORDER, crate::agents::shared::ORDER, none, change)
}

/// The saved order store, as the coordinator's copy arrives.
pub fn store() -> &'static Store<Order> {
    &ORDER
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn set_splices_siblings_at_earliest_slot_and_preserves_other_projects() {
        let mut order = keys(&["p1-a", "p2-x", "p1-b", "p2-y", "p1-c"]);
        assert!(set(&mut order, &keys(&["p1-c", "p1-a", "p1-b"])).unwrap());
        assert_eq!(order, keys(&["p1-c", "p1-a", "p1-b", "p2-x", "p2-y"]));
        // Repeating the same relative order is a no-op.
        assert!(!set(&mut order, &keys(&["p1-c", "p1-a", "p1-b"])).unwrap());
        // New group appends.
        assert!(set(&mut order, &keys(&["p3-1", "p3-2"])).unwrap());
        assert_eq!(
            order,
            keys(&["p1-c", "p1-a", "p1-b", "p2-x", "p2-y", "p3-1", "p3-2"])
        );
    }

    #[test]
    fn rename_and_forget_keep_order_clean() {
        let mut order = keys(&["proc-1", "conv-2", "conv-1"]);
        assert!(rename(&mut order, &[("proc-1".into(), "conv-1".into())]));
        assert_eq!(order, keys(&["conv-1", "conv-2"]));
        assert!(forget(&mut order, |k| k == "conv-2"));
        assert_eq!(order, keys(&["conv-1"]));
        assert!(set(&mut order, &keys(&[""])).is_err());
        assert!(set(&mut order, &keys(&["a", "a"])).is_err());
    }

    #[test]
    fn the_limit_trims_the_oldest_untouched_entries() {
        let mut order: Order = (0..LIMIT).map(|i| format!("old-{i}")).collect();
        // Reordering the first entry at the limit keeps it and trims the
        // oldest others, never the newest or the reordered ones.
        assert!(set(&mut order, &keys(&["old-0", "new-a", "new-b"])).unwrap());
        assert_eq!(order.len(), LIMIT);
        assert_eq!(&order[..3], &keys(&["old-0", "new-a", "new-b"])[..]);
        assert!(!order.contains(&"old-1".to_owned()));
        assert!(!order.contains(&"old-2".to_owned()));
        assert_eq!(order[3], "old-3");
        assert_eq!(order.last().unwrap(), &format!("old-{}", LIMIT - 1));
    }
}
