//! Notes between the people of a shared chat (docs/app-protocol.md, "Notes
//! between people"): the sharer's worker keeps them, and says which of a note's
//! people this one is; this router reads a chat's
//! after the worker reports a change and hands each new one to the transport,
//! once, in that chat. Nothing here reaches an agent. A note written since this
//! plugin started is live (posted, and pushed to whom it mentions); older ones
//! are read back for the app only.

use super::{Router, delivery_diagnostics};
use crate::PersonNote;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};
use vendetta_protocol::{peer_identity, worker_identity};

/// The most chats read in one tick; the rest stay due.
const READS_PER_TICK: usize = 6;
/// When a chat whose notes could not be read is read again, without news of it.
const RETRY: Duration = Duration::from_secs(30);

pub(super) struct PersonNotes {
    /// Chats the worker reported a change in, by conversation key.
    due: HashSet<String>,
    /// Every shared chat is read again: at start, after a resync or a share changed.
    all_due: bool,
    /// The newest note handed on, by conversation key.
    seen: HashMap<String, u64>,
    /// Chats whose read failed, and when.
    failed: HashMap<String, Instant>,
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
            failed: HashMap::new(),
            started_ms: chrono::Utc::now().timestamp_millis(),
            shared: Vec::new(),
        }
    }
}

impl PersonNotes {
    pub(super) fn changed(&mut self, conversation_key: String) {
        self.failed.remove(&conversation_key);
        self.due.insert(conversation_key);
    }

    pub(super) fn reread_all(&mut self) {
        self.failed.clear();
        self.all_due = true;
    }

    /// A chat listed again, such as one whose worker is back, is read again.
    pub(super) fn set_shared(&mut self, shared: Vec<String>) {
        let listed: HashSet<&String> = self.shared.iter().collect();
        let back = shared.iter().filter(|key| !listed.contains(key)).cloned();
        let back: Vec<String> = back.collect();
        self.failed.retain(|key, _| !back.contains(key));
        self.due.extend(back);
        self.shared = shared;
    }
}

/// Who keeps a chat's notes, of what a coordinator's plugin is given: a worker, or the person
/// whose chat that worker relays.
fn keeper(key: &str) -> Option<(&str, Option<&str>)> {
    let (worker, own) = worker_identity(key)?;
    Some((worker, peer_identity(own).map(|(person, _)| person)))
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
    /// failed read is tried again on news of the chat, or after [`RETRY`]; a
    /// note is never handed on twice.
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
        let state = &mut self.person_notes;
        let all = std::mem::take(&mut state.all_due);
        if all {
            state.seen.retain(|key, _| shared.contains(key));
        }
        state.due.retain(|key| shared.contains(key));
        state.failed.retain(|key, at| {
            // Its time is up: read again below.
            shared.contains(key) && at.elapsed() < RETRY
        });
        let wanted: Vec<&String> = shared
            .iter()
            .filter(|key| all || state.due.contains(*key) || !state.seen.contains_key(*key))
            .filter(|key| !state.failed.contains_key(*key))
            .collect();
        state.due.extend(wanted.iter().map(|key| (*key).clone()));
        for key in wanted.into_iter().take(READS_PER_TICK) {
            // Who keeps its notes did not answer for a chat before it.
            if self.person_notes.failed.contains_key(key) {
                continue;
            }
            let read = self
                .call("person_notes", json!({"conversation_key": key}))
                .and_then(|value| {
                    Ok(serde_json::from_value::<Vec<PersonNote>>(
                        value["notes"].clone(),
                    )?)
                });
            let unanswered = match read {
                Ok(notes) => {
                    self.person_notes.due.remove(key);
                    self.hand_on_notes(key, notes);
                    continue;
                }
                Err(error) => delivery_diagnostics::unanswered(&error),
            };
            let silent = keeper(key).filter(|_| unanswered);
            let state = &mut self.person_notes;
            for other in &shared {
                if other == key || silent.is_some() && keeper(other) == silent {
                    state.failed.insert(other.clone(), Instant::now());
                }
            }
        }
    }

    fn hand_on_notes(&mut self, key: &str, mut notes: Vec<PersonNote>) {
        let Some(destination) = self.note_destination(key) else {
            return;
        };
        let seen = *self.person_notes.seen.entry(key.to_owned()).or_insert(0);
        notes.retain(|note| note.id > seen && note.valid());
        notes.sort_by_key(|note| note.id);
        for note in notes {
            let live = note.at_ms >= self.person_notes.started_ms;
            // A note is handed on once, shown or not: never posted twice.
            self.person_notes.seen.insert(key.to_owned(), note.id);
            if self.commit_or_skip() {
                let _ = self
                    .transport
                    .unrecorded()
                    .show_person_note(&destination, &note, live);
            }
        }
    }
}
