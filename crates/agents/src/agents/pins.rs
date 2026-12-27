//! The owner's pins: agents by conversation key in the order pinned, and
//! projects by name in the owner's pin order, synced across the coordinator,
//! every worker, and every app (web, iOS, TUI). Kept as the manual order is:
//! by conversation key (process key until named), across restarts and resumes.
use crate::agents::kept::Store;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::SystemTime};

/// The most pinned agents.
pub const AGENTS: usize = 256;
/// The most pinned projects.
pub const PROJECTS: usize = 64;

/// What the owner pinned.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pins {
    /// Conversation keys, in the order pinned.
    pub agents: Vec<String>,
    /// Project names, in the owner's pin order.
    pub projects: Vec<String>,
}

impl Pins {
    /// Pins agent `key` at the end, or unpins it. Returns whether anything
    /// changed; refuses pinning past [`AGENTS`].
    pub fn agent(&mut self, key: &str, pinned: bool) -> Result<bool> {
        ensure!(!key.is_empty(), "An agent to pin needs a conversation");
        let at = self.agents.iter().position(|known| known == key);
        match (pinned, at) {
            (true, Some(_)) | (false, None) => Ok(false),
            (true, None) => {
                ensure!(
                    self.agents.len() < AGENTS,
                    "At most {AGENTS} agents are pinned; unpin one first"
                );
                self.agents.push(key.to_owned());
                Ok(true)
            }
            (false, Some(at)) => {
                self.agents.remove(at);
                Ok(true)
            }
        }
    }

    /// Pins project `name` before the pinned project `before`, else at the
    /// end; a pinned one named with `before` moves there (to the end when
    /// `before` is not pinned). Unpins it when `pinned` is false. Returns
    /// whether anything changed; refuses an empty name and pinning past
    /// [`PROJECTS`].
    pub fn project(&mut self, name: &str, pinned: bool, before: Option<&str>) -> Result<bool> {
        ensure!(!name.is_empty(), "A project to pin needs a name");
        let at = self.projects.iter().position(|known| known == name);
        if !pinned {
            let Some(at) = at else {
                return Ok(false);
            };
            self.projects.remove(at);
            return Ok(true);
        }
        if at.is_some() && before.is_none() {
            return Ok(false);
        }
        ensure!(
            at.is_some() || self.projects.len() < PROJECTS,
            "At most {PROJECTS} projects are pinned; unpin one first"
        );
        let previous = self.projects.clone();
        self.projects.retain(|known| known != name);
        let place = before
            .filter(|before| *before != name)
            .and_then(|before| self.projects.iter().position(|known| known == before))
            .unwrap_or(self.projects.len());
        self.projects.insert(place, name.to_owned());
        Ok(self.projects != previous)
    }

    /// Replaces process keys with their conversations' keys, keeping order
    /// and avoiding duplicates. Returns whether anything changed.
    pub fn rename(&mut self, pairs: &[(String, String)]) -> bool {
        crate::agents::order::rename(&mut self.agents, pairs)
    }

    /// Drops agents matching `drop`. Returns whether anything changed.
    pub fn forget(&mut self, drop: impl Fn(&str) -> bool) -> bool {
        crate::agents::order::forget(&mut self.agents, drop)
    }

    /// Moves project `from`'s pin to `to`, in its place. Returns whether
    /// anything changed.
    pub fn rename_project(&mut self, from: &str, to: &str) -> bool {
        if from == to || to.is_empty() {
            return false;
        }
        let Some(at) = self.projects.iter().position(|known| known == from) else {
            return false;
        };
        if self.projects.iter().any(|known| known == to) {
            self.projects.remove(at);
        } else {
            self.projects[at] = to.to_owned();
        }
        true
    }
}

vendetta_instance::instance_local! {
    static PINS: Store<Pins> = Store::new("pins.json", "pins.lock", "pins");
}

/// When the saved pins last changed, as far as the file tells.
pub fn stamp() -> Option<(SystemTime, u64)> {
    PINS.stamp()
}

/// The saved pins, reread only when the file changes. Unreadable is none.
pub fn current() -> Arc<Pins> {
    PINS.current()
}

/// Changes the saved pins under their lock, as `order::update`: on a worker
/// joined to a coordinator, the coordinator's copy.
pub fn update<T>(change: impl FnMut(&mut Pins) -> Result<T>) -> Result<T> {
    crate::agents::shared::update(&PINS, crate::agents::shared::PINS, change)
}

/// [`update`] for one made again later when it is not taken now: it never waits.
pub fn update_now<T>(change: impl FnMut(&mut Pins) -> Result<T>) -> Result<T> {
    let none = std::time::Duration::ZERO;
    crate::agents::shared::update_within(&PINS, crate::agents::shared::PINS, none, change)
}

/// The saved pins store, as the coordinator's copy arrives.
pub fn store() -> &'static Store<Pins> {
    &PINS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(pins: &Pins) -> Vec<&str> {
        pins.projects.iter().map(String::as_str).collect()
    }

    #[test]
    fn agents_pin_at_the_end_and_unpin_once() {
        let mut pins = Pins::default();
        assert!(pins.agent("a", true).unwrap());
        assert!(pins.agent("b", true).unwrap());
        assert!(!pins.agent("a", true).unwrap());
        assert_eq!(pins.agents, ["a", "b"]);
        assert!(pins.agent("a", false).unwrap());
        assert!(!pins.agent("a", false).unwrap());
        assert!(!pins.agent("unknown", false).unwrap());
        assert_eq!(pins.agents, ["b"]);
        assert!(pins.agent("", true).is_err());
    }

    #[test]
    fn projects_pin_before_another_and_move_when_named_again() {
        let mut pins = Pins::default();
        assert!(pins.project("web", true, None).unwrap());
        assert!(pins.project("ios", true, None).unwrap());
        assert!(pins.project("kit", true, Some("ios")).unwrap());
        assert_eq!(names(&pins), ["web", "kit", "ios"]);
        // Named again: moves before `before`; without it, stays.
        assert!(pins.project("ios", true, Some("web")).unwrap());
        assert_eq!(names(&pins), ["ios", "web", "kit"]);
        assert!(!pins.project("ios", true, None).unwrap());
        assert!(!pins.project("ios", true, Some("web")).unwrap());
        // A `before` not pinned: the end.
        assert!(pins.project("ios", true, Some("nowhere")).unwrap());
        assert_eq!(names(&pins), ["web", "kit", "ios"]);
        assert!(pins.project("new", true, Some("nowhere")).unwrap());
        assert_eq!(names(&pins), ["web", "kit", "ios", "new"]);
        assert!(pins.project("kit", false, None).unwrap());
        assert!(!pins.project("kit", false, None).unwrap());
        assert_eq!(names(&pins), ["web", "ios", "new"]);
        assert!(pins.project("", true, None).is_err());
        assert!(pins.project("", false, None).is_err());
    }

    #[test]
    fn limits_refuse_one_more_and_change_nothing() {
        let mut pins = Pins::default();
        for index in 0..AGENTS {
            pins.agent(&format!("a{index}"), true).unwrap();
        }
        for index in 0..PROJECTS {
            pins.project(&format!("p{index}"), true, None).unwrap();
        }
        let full = pins.clone();
        assert!(pins.agent("one-more", true).is_err());
        assert!(pins.project("one-more", true, None).is_err());
        assert_eq!(pins, full);
        // Moving a pinned one at the limit is no new pin.
        assert!(pins.project("p3", true, Some("p0")).unwrap());
        assert_eq!(pins.projects[0], "p3");
    }

    #[test]
    fn renames_follow_conversations_and_projects_and_forget_drops() {
        let mut pins = Pins {
            agents: vec!["proc-1".into(), "conv-2".into(), "conv-1".into()],
            projects: vec!["old".into(), "other".into()],
        };
        assert!(pins.rename(&[("proc-1".into(), "conv-1".into())]));
        assert_eq!(pins.agents, ["conv-1", "conv-2"]);
        assert!(pins.forget(|key| key == "conv-2"));
        assert!(!pins.forget(|key| key == "conv-2"));
        assert_eq!(pins.agents, ["conv-1"]);
        assert!(pins.rename_project("old", "new"));
        assert_eq!(names(&pins), ["new", "other"]);
        assert!(!pins.rename_project("absent", "x"));
        // Renamed onto a pinned name: one pin stays, the target's.
        assert!(pins.rename_project("new", "other"));
        assert_eq!(names(&pins), ["other"]);
    }
}
