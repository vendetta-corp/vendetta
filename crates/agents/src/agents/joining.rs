//! Agents starting in a team: from just before a launch until its team and
//! mute are saved, every reader of the teams and mutes on this worker sees
//! the new agent as they will be saved, so no listing, event, alert, or
//! relay ever finds a member without its manager (docs/dev/teams.md).
//!
//! A local launch's key is its pane root process, known only once the pane
//! exists: until then, readers on other threads wait for it, at most
//! [`WAIT`]. A sandbox launch's key comes back with the sandbox's answer:
//! until then, an agent of that sandbox the host had not listed before is
//! the one joining (`sandbox_member`).
use crate::agents::{mutes::Mutes, teams::Teams};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Condvar, Mutex},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

/// The longest a reader waits for a launch's key: a pane's start.
const WAIT: Duration = Duration::from_secs(5);

struct Entry {
    id: u64,
    thread: ThreadId,
    manager: String,
    muted: bool,
    key: Option<String>,
    /// A sandbox launch: the sandbox, and the keys of its agents before it.
    sandbox: Option<(String, HashSet<String>)>,
}

#[derive(Default)]
struct Pending {
    next: u64,
    entries: Vec<Entry>,
}

vendetta_instance::instance_local! {
    static PENDING: Mutex<Pending> = Mutex::new(Pending {
        next: 0,
        entries: Vec::new(),
    });
}
vendetta_instance::instance_local! {
    static KEYED: Condvar = Condvar::new();
}

/// One agent joining `manager`'s team from its launch; it leaves the
/// overlay when dropped, its team saved or not.
#[must_use]
pub struct Joining {
    id: u64,
}

/// An agent about to launch on this worker joins `manager`'s team, muted
/// when `muted`.
pub fn begin(manager: &str, muted: bool) -> Joining {
    add(manager, muted, None)
}

/// An agent about to launch in sandbox `sandbox`, whose agents the host
/// lists now as `before` (wrapped keys), joins host `manager`'s team, muted.
pub fn begin_in_sandbox(manager: &str, sandbox: &str, before: HashSet<String>) -> Joining {
    add(manager, true, Some((sandbox.to_owned(), before)))
}

fn add(manager: &str, muted: bool, sandbox: Option<(String, HashSet<String>)>) -> Joining {
    let mut pending = PENDING.lock().unwrap();
    pending.next += 1;
    let id = pending.next;
    pending.entries.push(Entry {
        id,
        thread: thread::current().id(),
        manager: manager.to_owned(),
        muted,
        key: None,
        sandbox,
    });
    Joining { id }
}

impl Joining {
    /// The launch's agent is `key`: readers see it in its team from now.
    pub fn keyed(&self, key: &str) {
        let mut pending = PENDING.lock().unwrap();
        if let Some(entry) = pending.entries.iter_mut().find(|entry| entry.id == self.id) {
            entry.key = Some(key.to_owned());
        }
        KEYED.notify_all();
    }
}

impl Joining {
    /// An owned test's pause between the key and the saved team
    /// (`VENDETTA_TEST_JOIN_HOLD_MS`), so its readers meet the agent joining.
    pub fn test_hold(&self) {
        if let Some(hold) = vendetta_instance::var("VENDETTA_TEST_JOIN_HOLD_MS")
            .ok()
            .and_then(|value| value.parse().ok())
        {
            thread::sleep(Duration::from_millis(hold));
        }
    }
}

impl Drop for Joining {
    fn drop(&mut self) {
        let mut pending = PENDING.lock().unwrap();
        pending.entries.retain(|entry| entry.id != self.id);
        KEYED.notify_all();
    }
}

vendetta_instance::instance_local! {
    /// The conversation each process key's agent was last listed under.
    static NAMED: Mutex<HashMap<String, String>> = Mutex::new(HashMap::new());
}
/// Past this many, the conversations of processes long gone are dropped.
const MAX_NAMED: usize = 4096;

/// The keys the team and mute of the agent listed as `conversation` and
/// `process` may be saved under, its conversation's first: a listing whose
/// scan is older knows only its process while a newer one named its
/// conversation, and the saved key follows a moment after that.
pub fn keys(conversation: &str, process: &str) -> Vec<String> {
    // Only for a listing that names none: after `/clear` the process's last
    // known conversation is another one, with a team of its own.
    let conversation = if conversation.is_empty() || conversation == process {
        NAMED.lock().unwrap().get(process).cloned()
    } else {
        Some(conversation.to_owned())
    };
    let mut keys: Vec<String> = conversation.into_iter().collect();
    keys.push(process.to_owned());
    keys.retain(|key| !key.is_empty());
    keys
}

/// A joining agent's process key follows it to the conversation its
/// provider named, as the saved teams' and mutes' keys do.
pub fn rename(named: &[(String, String)]) {
    {
        let mut known = NAMED.lock().unwrap();
        if known.len() > MAX_NAMED {
            known.clear();
        }
        known.extend(named.iter().cloned());
    }
    let mut pending = PENDING.lock().unwrap();
    for entry in &mut pending.entries {
        if let Some((_, conversation)) = named
            .iter()
            .find(|(process, _)| entry.key.as_ref() == Some(process))
        {
            entry.key = Some(conversation.clone());
        }
    }
}

/// The pending entries once every local launch on another thread has its
/// key, or [`WAIT`] passed.
fn settled() -> std::sync::MutexGuard<'static, Pending> {
    let mut pending = PENDING.lock().unwrap();
    let me = thread::current().id();
    let deadline = Instant::now() + WAIT;
    loop {
        let unkeyed = pending
            .entries
            .iter()
            .any(|entry| entry.key.is_none() && entry.sandbox.is_none() && entry.thread != me);
        let left = deadline.saturating_duration_since(Instant::now());
        if !unkeyed || left.is_zero() {
            return pending;
        }
        pending = KEYED.wait_timeout(pending, left).unwrap().0;
    }
}

/// What `stored` reads, with every keyed joining agent in its manager's
/// team. Read under the pending lock: a launch saves its team before it
/// leaves, so a reader that finds it gone reads the saved team.
pub fn teams(stored: impl FnOnce() -> Arc<Teams>) -> Arc<Teams> {
    let pending = settled();
    let stored = stored();
    let mut joined = None;
    for entry in &pending.entries {
        let Some(key) = &entry.key else { continue };
        if stored.manages(&entry.manager, key) {
            continue;
        }
        let teams = joined.get_or_insert_with(|| stored.as_ref().clone());
        // A refused join is the launch's to report; it shows as saved.
        let _ = teams.assign(&entry.manager, std::slice::from_ref(key));
    }
    joined.map_or(stored, Arc::new)
}

/// What `stored` reads, with every keyed joining agent muted, as it will
/// be saved; read under the pending lock, as [`teams`] is.
pub fn mutes(stored: impl FnOnce() -> Arc<Mutes>) -> Arc<Mutes> {
    let pending = settled();
    let stored = stored();
    let mut muted = None;
    for entry in &pending.entries {
        let Some(key) = entry.key.as_ref().filter(|_| entry.muted) else {
            continue;
        };
        if !stored.contains(key) {
            muted
                .get_or_insert_with(|| stored.as_ref().clone())
                .insert(key.clone());
        }
    }
    muted.map_or(stored, Arc::new)
}

/// The host manager whose team the sandbox agent `key` (wrapped) of
/// `sandbox` is joining while its launch has not answered: an agent of that
/// sandbox new since the launch began.
pub fn sandbox_member(sandbox: &str, key: &str) -> Option<String> {
    let pending = PENDING.lock().unwrap();
    pending
        .entries
        .iter()
        .find(|entry| {
            entry.key.is_none()
                && entry
                    .sandbox
                    .as_ref()
                    .is_some_and(|(name, before)| name == sandbox && !before.contains(key))
        })
        .map(|entry| entry.manager.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_listing_without_a_conversation_takes_the_processs_last_known_one() {
        rename(&[("cleared".to_owned(), "c1".to_owned())]);
        assert_eq!(keys("cleared", "cleared"), ["c1", "cleared"]);
        assert_eq!(keys("", "cleared"), ["c1", "cleared"]);
        assert_eq!(keys("c2", "cleared"), ["c2", "cleared"]);
    }

    // One test: the overlay is process-wide.
    #[test]
    fn joining_agents_show_in_their_team_until_saved() {
        let stored = Arc::new(Teams::default());
        let mutes = Arc::new(Mutes::default());
        let joining = begin("manager", true);
        // Its own thread never waits for its key.
        assert_eq!(teams(|| stored.clone()), stored);
        let waiter = vendetta_instance::spawn({
            let stored = stored.clone();
            move || teams(|| stored)
        });
        // sleep-ok: lets the waiter block on the key first; it reads the team either way.
        thread::sleep(Duration::from_millis(50));
        joining.keyed("member");
        let seen = waiter.join().unwrap();
        assert_eq!(seen.managers_of("member"), ["manager"]);
        rename(&[("member".to_owned(), "conversation".to_owned())]);
        assert_eq!(
            teams(|| stored.clone()).managers_of("conversation"),
            ["manager"]
        );
        rename(&[("conversation".to_owned(), "member".to_owned())]);
        assert!(super::mutes(|| mutes.clone()).contains("member"));
        drop(joining);
        assert!(teams(|| stored.clone()).managers_of("member").is_empty());
        assert!(super::mutes(|| mutes.clone()).is_empty());
        // The saved value is read under the pending lock: a launch that saved
        // and left before it was read is in it, one that has not, in the overlay.
        let read = |locked: &mut bool| {
            *locked = PENDING.try_lock().is_err();
        };
        let mut locked = false;
        teams(|| {
            read(&mut locked);
            stored
        });
        assert!(locked, "teams read outside the pending lock");
        let mut locked = false;
        super::mutes(|| {
            read(&mut locked);
            mutes
        });
        assert!(locked, "mutes read outside the pending lock");

        let before: HashSet<String> = ["old".to_owned()].into();
        let sandbox = begin_in_sandbox("manager", "box", before);
        assert_eq!(sandbox_member("box", "new").as_deref(), Some("manager"));
        assert_eq!(sandbox_member("box", "old"), None);
        assert_eq!(sandbox_member("other", "new"), None);
        sandbox.keyed("new");
        assert_eq!(sandbox_member("box", "another"), None);
        assert_eq!(
            teams(|| Arc::new(Teams::default())).managers_of("new"),
            ["manager"]
        );
    }
}
