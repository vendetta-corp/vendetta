//! Notes between the people of a shared chat (docs/app-protocol.md, "Notes
//! between people"): the sharer's worker keeps them; this router reads a chat's
//! after the worker reports a change and hands each new one to the transport,
//! once, in that chat. Nothing here reaches an agent. A note written since this
//! plugin started is live (posted, and pushed to whom it mentions); older ones
//! are read back for the app only.

use super::Router;
use crate::PersonNote;
use serde_json::json;
use std::collections::{HashMap, HashSet};

/// The most chats read in one tick; the rest stay due.
const READS_PER_TICK: usize = 6;

pub(super) struct PersonNotes {
    /// Chats the worker reported a change in, by conversation key.
    due: HashSet<String>,
    /// Every shared chat is read again: at start, after a resync or a share changed.
    all_due: bool,
    /// The newest note handed on, by conversation key.
    seen: HashMap<String, u64>,
    /// This person's name, read once.
    me: Option<String>,
    /// Notes at or after this are live.
    started_ms: i64,
    /// The chats shared either way, as the router last synced them.
    shared: Vec<String>,
}

impl Default for PersonNotes {
    fn default() -> Self {
        Self {
            due: HashSet::new(),
            all_due: true,
            seen: HashMap::new(),
            me: None,
            started_ms: chrono::Utc::now().timestamp_millis(),
            shared: Vec::new(),
        }
    }
}

impl PersonNotes {
    pub(super) fn changed(&mut self, conversation_key: String) {
        self.due.insert(conversation_key);
    }

    pub(super) fn reread_all(&mut self) {
        self.all_due = true;
    }

    pub(super) fn set_shared(&mut self, shared: Vec<String>) {
        self.shared = shared;
    }
}

impl Router {
    /// The live chat bound to a conversation.
    fn note_destination(&self, conversation_key: &str) -> Option<crate::Destination> {
        self.state
            .topics
            .iter()
            .rev()
            .find(|topic| {
                topic.conversation_key == conversation_key && !topic.deleted && !topic.superseded
            })
            .and_then(|topic| topic.destination.clone())
    }

    /// Reads the notes of chats that changed and hands on each new one. A
    /// failed read is retried on a later tick; a note is never handed on twice.
    pub(super) fn deliver_person_notes(&mut self) {
        if self.observed.inbox().is_none() {
            return;
        }
        // Read only from what the router already holds: no call unless a
        // chat is due or new.
        let shared: Vec<String> = self
            .person_notes
            .shared
            .iter()
            .filter(|key| self.note_destination(key).is_some())
            .cloned()
            .collect();
        let new_chat = shared
            .iter()
            .any(|key| !self.person_notes.seen.contains_key(key));
        if !self.person_notes.all_due && self.person_notes.due.is_empty() && !new_chat {
            return;
        }
        if self.person_notes.me.is_none() {
            let Ok(people) = self.call("people", json!({})) else {
                return;
            };
            let Some(me) = people["me"]["name"].as_str() else {
                return;
            };
            self.person_notes.me = Some(me.to_owned());
        }
        let mut wanted: Vec<String> = if self.person_notes.all_due {
            self.person_notes.all_due = false;
            self.person_notes.seen.retain(|key, _| shared.contains(key));
            shared.clone()
        } else {
            Vec::new()
        };
        for key in &shared {
            if !self.person_notes.seen.contains_key(key) && !wanted.contains(key) {
                wanted.push(key.clone());
            }
        }
        for key in std::mem::take(&mut self.person_notes.due) {
            if shared.contains(&key) && !wanted.contains(&key) {
                wanted.push(key);
            }
        }
        let later = wanted.split_off(wanted.len().min(READS_PER_TICK));
        self.person_notes.due.extend(later);
        for key in wanted {
            let notes = match self
                .call("person_notes", json!({"conversation_key": key}))
                .and_then(|value| {
                    Ok(serde_json::from_value::<Vec<PersonNote>>(
                        value["notes"].clone(),
                    )?)
                }) {
                Ok(notes) => notes,
                Err(_) => {
                    self.person_notes.due.insert(key);
                    continue;
                }
            };
            self.hand_on_notes(&key, notes);
        }
    }

    fn hand_on_notes(&mut self, key: &str, mut notes: Vec<PersonNote>) {
        let Some(destination) = self.note_destination(key) else {
            return;
        };
        let me = self.person_notes.me.clone().unwrap_or_default();
        let seen = *self.person_notes.seen.entry(key.to_owned()).or_insert(0);
        notes.retain(|note| note.id > seen && note.valid());
        notes.sort_by_key(|note| note.id);
        for note in notes {
            let live = note.at_ms >= self.person_notes.started_ms;
            // A note is handed on once, shown or not: never posted twice.
            self.person_notes.seen.insert(key.to_owned(), note.id);
            if self.commit_or_skip() {
                let _ =
                    self.transport
                        .unrecorded()
                        .show_person_note(&destination, &note, live, &me);
            }
        }
    }
}
