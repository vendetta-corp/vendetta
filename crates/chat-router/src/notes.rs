//! One-line notes the worker writes for agents' chats, such as a session
//! reloaded to pick up new tools the admin shares. A router hands on every
//! note written after its first start, once, in the chat of the conversation
//! or process it names, quietly: no sound, push, or unread. One whose chat is
//! not open yet, as a new agent's or the first ones after a restart, waits
//! [`WAIT`] for it, then goes nowhere.

use super::{Destination, Router};
use serde::Deserialize;
use serde_json::json;
use std::time::{Duration, Instant};
use vendetta_protocol::rpc::ui::notes_after;

/// How long a note waits for its chat (`VENDETTA_TEST_NOTE_WAIT_MS`).
const WAIT: Duration = Duration::from_secs(120);
/// The most notes that wait, the newest: as many as the worker keeps.
const WAITING: usize = 64;

#[derive(Default)]
pub(super) struct Notes {
    /// Read since this router started.
    read: bool,
    /// The worker reported a note since the last read.
    pub(super) due: bool,
    /// Taken and not handed on yet, oldest first, each since when.
    waiting: Vec<(Instant, Listed)>,
}

#[derive(Deserialize)]
pub struct Listed {
    pub id: u64,
    conversation_key: String,
    text: String,
}

impl Router {
    /// Reads the notes at the start and after the worker reports one, and
    /// sends each new note as a notice. A failed read is retried on the next
    /// tick; a notice never is. Without core events (scripted control) there
    /// are none.
    pub(super) fn deliver_notes(&mut self) {
        if self.observed.inbox().is_none() {
            return;
        }
        if !self.notes.read || self.notes.due {
            self.take_notes();
        }
        if self.notes.waiting.is_empty() {
            return;
        }
        let wait = vendetta_protocol::timer("NOTE_WAIT", WAIT);
        for (since, note) in std::mem::take(&mut self.notes.waiting) {
            if let Some(destination) = self.chat_noted(&note.conversation_key) {
                // Never a sound, a push, or an unread (owner, 2026-12-05).
                self.transport.unrecorded().set_quiet(true);
                self.transport.unrecorded().set_note(true);
                let _ = self.notice(&destination, &note.text);
                self.transport.unrecorded().set_note(false);
                self.transport.unrecorded().set_quiet(false);
            } else if since.elapsed() < wait {
                self.notes.waiting.push((since, note));
            }
        }
    }

    /// Takes the worker's new notes, the last one's number saved before any
    /// is handed on: none is ever handed on twice.
    fn take_notes(&mut self) {
        self.notes.due = true;
        let Ok(listed) = self.call("agent_notes", json!({})).and_then(|value| {
            Ok(serde_json::from_value::<Vec<Listed>>(
                value["notes"].clone(),
            )?)
        }) else {
            return;
        };
        let newest = listed.iter().map(|note| note.id).max().unwrap_or(0);
        let before = self.state.notes_seen;
        let after = notes_after(&mut self.state.notes_seen, newest);
        if self.state.notes_seen != before && (self.save().is_err() || !self.commit_or_skip()) {
            self.state.notes_seen = before;
            return;
        }
        self.notes.due = false;
        self.notes.read = true;
        let Some(after) = after else { return };
        let now = Instant::now();
        let new = listed.into_iter().filter(|note| {
            note.id > after && !note.text.is_empty() && note.text.chars().count() <= 400
        });
        self.notes.waiting.extend(new.map(|note| (now, note)));
        let over = self.notes.waiting.len().saturating_sub(WAITING);
        self.notes.waiting.drain(..over);
    }

    /// The open chat of the conversation, or of the process, that `key` names:
    /// an agent is known by its process until its provider names a
    /// conversation.
    fn chat_noted(&self, key: &str) -> Option<Destination> {
        let topics = || {
            let topics = self.state.topics.iter().rev();
            topics.filter(|topic| !topic.deleted && !topic.superseded)
        };
        topics()
            .find(|topic| topic.conversation_key == key)
            .or_else(|| topics().find(|topic| topic.process_key == key))
            .and_then(|topic| topic.destination.clone())
    }
}
