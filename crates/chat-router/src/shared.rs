//! Chats another person shares with this one (docs/protocol.md, "Shares"):
//! a share that ends takes its chats away, and shared again they come back. Only a share the worker no longer
//! lists for a person it is linked to ends one, seen so twice, apart: a link
//! that just came up, or one out of reach, ends nothing.

use super::Router;
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long a chat stays uncovered by any share, its sharer linked, before
/// it goes.
const ENDED_AFTER: Duration = Duration::from_secs(10);
/// How often an uncovered chat is checked again without an event.
const RECHECK: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Shared {
    /// The worker said shares changed since the last read.
    pub(super) due: bool,
    /// Received chats no share covered at the last read, since when.
    pub(super) uncovered: HashMap<String, Instant>,
    next: Option<Instant>,
}

/// Whether a received share covers this chat: a share of its project, the
/// router's [`crate::shared_project`]. Only whole projects are shared.
fn covered(received: &[Value], person: &str, project: &str) -> bool {
    received.iter().any(|share| {
        share["person"] == person
            && share["project"]
                .as_str()
                .is_some_and(|name| crate::shared_project(person, name) == project)
    })
}

impl Shared {
    /// Read at start: a share may have ended while the plugin was away.
    pub(crate) fn new() -> Self {
        Self {
            due: true,
            ..Self::default()
        }
    }
}

impl Router {
    /// Deletes the chats of shares that ended, once each was seen ended
    /// twice with its sharer linked. A failed read changes nothing.
    pub(super) fn end_shares(&mut self) -> Result<()> {
        let now = Instant::now();
        let watching =
            !self.shared.uncovered.is_empty() && self.shared.next.is_none_or(|next| now >= next);
        if !self.shared.due && !watching {
            return Ok(());
        }
        if !self.state.topics.iter().any(|topic| {
            !topic.deleted
                && topic.destination.is_some()
                && person_of(&topic.conversation_key).is_some()
        }) {
            self.shared.due = false;
            self.shared.uncovered.clear();
            return Ok(());
        }
        let Ok((shares, people)) = self
            .call("shares", json!({}))
            .and_then(|shares| Ok((shares, self.call("people", json!({}))?)))
        else {
            return Ok(());
        };
        self.shared.due = false;
        self.shared.next = Some(now + RECHECK);
        let received = shares["received"].as_array().cloned().unwrap_or_default();
        let linked = |person: &str| {
            people["people"].as_array().is_some_and(|people| {
                people
                    .iter()
                    .any(|entry| entry["name"] == person && entry["state"] == "linked")
            })
        };
        let mut uncovered = HashMap::new();
        let mut ended = Vec::new();
        for (index, topic) in self.state.topics.iter().enumerate() {
            let Some(person) = person_of(&topic.conversation_key) else {
                continue;
            };
            if topic.deleted
                || topic.destination.is_none()
                || topic.pending.is_some()
                || !linked(person)
                || covered(&received, person, &topic.project)
            {
                continue;
            }
            let since = self
                .shared
                .uncovered
                .get(&topic.conversation_key)
                .copied()
                .unwrap_or(now);
            if now.duration_since(since) >= ENDED_AFTER {
                ended.push(index);
            } else {
                uncovered.insert(topic.conversation_key.clone(), since);
            }
        }
        self.shared.uncovered = uncovered;
        // Its record goes with it, leaving no tombstone: a share given again
        // brings a new chat.
        for index in ended.into_iter().rev() {
            self.delete_bound_topic(index, 0)?;
            self.state.topics.remove(index);
            self.save()?;
        }
        Ok(())
    }
}

/// The person who shares the agent of `key`.
fn person_of(key: &str) -> Option<&str> {
    vendetta_protocol::peer_identity(vendetta_protocol::on_its_worker(key))
        .map(|(person, _)| person)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_is_covered_by_a_share_of_its_project() {
        let project = crate::shared_project("ana", "recipes");
        let whole = json!({"person": "ana", "project": "recipes"});
        let other = json!({"person": "carol", "project": "recipes"});
        assert!(covered(&[whole], "ana", &project));
        assert!(!covered(&[other], "ana", &project));
        assert!(!covered(&[], "ana", &project));
        // A project of the same name of this person's own is another group.
        assert!(!covered(
            &[json!({"person": "ana", "project": "recipes"})],
            "ana",
            "recipes"
        ));
    }
}
