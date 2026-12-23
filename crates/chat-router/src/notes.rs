//! One-line notes the worker writes for agents' chats, such as a session
//! reloaded to pick up new tools the admin shares. A router hands on every
//! note written after its first start, once, in the chat of the conversation
//! or process it names, quietly: no sound, push, or unread. One whose chat is
//! not open yet, as a new agent's or the first ones after a restart, waits
//! [`WAIT`] for it, over a restart of the router too, then goes nowhere.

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
        let before = (self.state.notes_seen, self.state.notes_waiting.clone());
        if !self.notes.read || self.notes.due {
            self.take_notes();
        }
        if !self.notes.read {
            return;
        }
        let wait = vendetta_protocol::timer("NOTE_WAIT", WAIT);
        let mut ready = Vec::new();
        for (since, note) in std::mem::take(&mut self.notes.waiting) {
            if let Some(destination) = self.chat_noted(&note.conversation_key) {
                ready.push((destination, since, note));
            } else if since.elapsed() < wait {
                self.notes.waiting.push((since, note));
            }
        }
        self.state.notes_waiting = self.notes.waiting.iter().map(|(_, note)| note.id).collect();
        // Saved before any is handed on: none is ever handed on twice. Else
        // all are taken again.
        if (self.state.notes_seen, &self.state.notes_waiting) != (before.0, &before.1)
            && (self.save().is_err() || !self.commit_or_skip())
        {
            (self.state.notes_seen, self.state.notes_waiting) = before;
            let ready = ready.into_iter().map(|(_, since, note)| (since, note));
            self.notes.waiting.extend(ready);
            let kept = &self.state.notes_waiting;
            self.notes
                .waiting
                .retain(|(_, note)| kept.contains(&note.id));
            self.notes.waiting.sort_by_key(|(_, note)| note.id);
            self.notes.read = false;
            return;
        }
        for (destination, _, note) in ready {
            // Never a sound, a push, or an unread (owner, 2026-12-05).
            self.transport.unrecorded().set_quiet(true);
            self.transport.unrecorded().set_note(true);
            let _ = self.notice(&destination, &note.text);
            self.transport.unrecorded().set_note(false);
            self.transport.unrecorded().set_quiet(false);
        }
    }

    /// Takes the worker's new notes, and those that waited for their chat as
    /// this router last ended.
    fn take_notes(&mut self) {
        self.notes.due = true;
        let Ok(listed) = self.call("agent_notes", json!({})).and_then(|value| {
            Ok(serde_json::from_value::<Vec<Listed>>(
                value["notes"].clone(),
            )?)
        }) else {
            return;
        };
        self.notes.due = false;
        self.notes.read = true;
        let newest = listed.iter().map(|note| note.id).max().unwrap_or(0);
        let Some(after) = notes_after(&mut self.state.notes_seen, newest) else {
            return;
        };
        let now = Instant::now();
        let new: Vec<_> = listed
            .into_iter()
            .filter(|note| {
                let held = || {
                    self.notes
                        .waiting
                        .iter()
                        .any(|(_, held)| held.id == note.id)
                };
                note.id > after || self.state.notes_waiting.contains(&note.id) && !held()
            })
            .filter(|note| !note.text.is_empty() && note.text.chars().count() <= 400)
            .map(|note| (now, note))
            .collect();
        self.notes.waiting.extend(new);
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
