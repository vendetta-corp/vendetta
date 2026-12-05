//! One-line notes the worker writes for agents' chats, such as a session
//! reloaded to pick up new tools the admin shares. Each router hands on
//! every note written after it started, once, in the chat of the
//! conversation it names, quietly: no sound, push, or unread; a note with no
//! chat goes nowhere.

use super::Router;
use serde::Deserialize;
use serde_json::json;

#[derive(Default)]
pub(super) struct Notes {
    /// The newest note at the last read; `None` until the baseline read,
    /// which hands nothing on.
    seen: Option<u64>,
    /// The worker reported a note since the last read.
    pub(super) due: bool,
}

#[derive(Deserialize)]
pub struct Listed {
    pub id: u64,
    conversation_key: String,
    text: String,
}

impl Router {
    /// Reads the notes after the worker reports one and sends each new note
    /// as a notice. A failed read is retried on the next tick; a notice never
    /// is. Without core events (scripted control) there are none.
    pub(super) fn deliver_notes(&mut self) {
        if self.observed.inbox().is_none() || self.notes.seen.is_some() && !self.notes.due {
            return;
        }
        self.notes.due = false;
        let listed = match self.call("agent_notes", json!({})).and_then(|value| {
            Ok(serde_json::from_value::<Vec<Listed>>(
                value["notes"].clone(),
            )?)
        }) {
            Ok(listed) => listed,
            Err(_) => {
                self.notes.due = true;
                return;
            }
        };
        let newest = listed.iter().map(|note| note.id).max().unwrap_or(0);
        let Some(seen) = self
            .notes
            .seen
            .replace(newest.max(self.notes.seen.unwrap_or(0)))
        else {
            return;
        };
        for note in listed.iter().filter(|note| note.id > seen) {
            if note.text.is_empty() || note.text.chars().count() > 400 {
                continue;
            }
            let destination = self
                .state
                .topics
                .iter()
                .rev()
                .find(|topic| {
                    topic.conversation_key == note.conversation_key
                        && !topic.deleted
                        && !topic.superseded
                })
                .and_then(|topic| topic.destination.clone());
            if let Some(destination) = destination {
                // Never a sound, a push, or an unread (owner, 2026-12-05).
                self.transport.unrecorded().set_quiet(true);
                self.transport.unrecorded().set_note(true);
                let _ = self.notice(&destination, &note.text);
                self.transport.unrecorded().set_note(false);
                self.transport.unrecorded().set_quiet(false);
            }
        }
    }
}
