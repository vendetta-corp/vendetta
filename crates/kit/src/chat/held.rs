//! The owner's messages the server never had: each stays with its send until it is written, waits
//! while the server is away, however long, and goes once, in its chat, in the order written.
use super::{Chat, state::sort_key};
use crate::models::{Delivery, Message, Sender};
use serde_json::{Value, json};
use vendetta_app_wire as wire;

/// What a message waits for while its server, or its chat's computer, can't be reached.
pub const AWAY: &str = "Its chat can't be reached. It goes by itself once it can.";
/// What one waits for whose earlier ones go first.
pub const BEHIND: &str = "It goes after the ones before it.";

/// A send to write now.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub client_id: String,
    pub topic: Option<String>,
    /// The `send` as it goes, but for its attachments, which the app keeps.
    pub frame: Value,
}

impl Message {
    /// Whether it waits on this device, on no server: Cancel discards it here.
    pub fn is_held(&self) -> bool {
        self.unsent.is_some() && self.receipt == Some(wire::Receipt::Waiting)
    }

    /// Whether it is the owner's, to be sent, and was never written since.
    fn is_unsent(&self) -> bool {
        self.from == Sender::Owner
            && self.unsent.is_some()
            && self.delivery == Some(Delivery::Sending)
    }

    pub(super) fn wait(&mut self, why: &str) {
        self.receipt = Some(wire::Receipt::Waiting);
        self.cancellable = true;
        self.reason = Some(why.to_owned());
        self.error = None;
    }

    /// It waits on this device no longer: it goes, went, or failed.
    pub(super) fn stop_waiting(&mut self) {
        if self.is_held() {
            self.receipt = None;
            self.cancellable = false;
            self.reason = None;
        }
    }
}

impl Chat {
    /// Keeps the `send` of a message just put in its chat, until it is written. One that was
    /// written before, unanswered, is not kept: it may have run, and is the owner's to send again.
    pub fn keep_send(&mut self, client_id: &str, frame: &Value) {
        let mut frame = frame.clone();
        if let Some(fields) = frame.as_object_mut() {
            // Their bytes are the app's to keep.
            fields.remove("attachments");
        }
        self.update_local(client_id, |m| {
            if m.went_to.is_empty() {
                m.unsent = Some(frame.to_string());
            }
        });
    }

    /// The server can't be reached: the message waits. False for one not kept by [`Self::keep_send`],
    /// or already written.
    pub fn hold(&mut self, client_id: &str) -> bool {
        if !self.find_send(client_id).is_some_and(Message::is_unsent) {
            return false;
        }
        self.update_local(client_id, |m| m.wait(AWAY));
        true
    }

    /// Whether a message waits its turn behind an earlier one of its chat that waits; it then shows so.
    pub fn hold_behind(&mut self, client_id: &str) -> bool {
        let Some(message) = self.find_local(client_id).filter(|m| m.is_unsent()) else {
            return false;
        };
        let list = self.list(&super::key(message.topic.as_deref()));
        let before = list.iter().take_while(|m| m.id != message.id);
        let behind = before.into_iter().any(Message::is_held);
        if behind {
            self.update_local(client_id, |m| m.wait(BEHIND));
        }
        behind
    }

    /// The server answers, and an earlier message of its chat is still on its way: it waits for that one.
    pub fn hold_next(&mut self, client_id: &str) {
        if self
            .find_send(client_id)
            .is_some_and(|m| m.is_held() && m.reason.as_deref() != Some(BEHIND))
        {
            self.update_local(client_id, |m| m.wait(BEHIND));
        }
    }

    /// The messages that wait here, in the order written, each with its chat's ID now. One whose chat
    /// the server doesn't list waits on, and shows in [`Self::unplaced`].
    pub fn held(&self) -> Vec<Held> {
        let mut waiting: Vec<&Message> = (self.state.messages.values().flatten())
            .filter(|m| m.is_held())
            .collect();
        waiting.sort_by_key(|m| sort_key(m));
        let held = waiting.into_iter().filter_map(|m| {
            let client_id = m.client_id.clone()?;
            let mut frame: Value = serde_json::from_str(m.unsent.as_deref()?).ok()?;
            frame["topic"] = json!(m.topic);
            // Its server knows a reply by the chat it is in.
            if let Some(reply) = frame["reply_to"].as_str()
                && let Some(entry) = self.reply_entry(m.topic.as_deref(), reply)
            {
                frame["reply_entry"] = json!(entry);
            }
            Some(Held {
                client_id,
                topic: m.topic.clone(),
                frame,
            })
        });
        held.collect()
    }

    /// A message that waited goes now, and is kept until it is written; its chat's others wait for it.
    pub fn go(&mut self, client_id: &str) {
        self.update_local(client_id, Message::stop_waiting);
        let Some(message) = self.find_local(client_id) else {
            return;
        };
        let list = self.list(&super::key(message.topic.as_deref()));
        let rest: Vec<String> = (list.iter().filter(|m| m.is_held()))
            .filter_map(|m| m.client_id.clone())
            .collect();
        for next in rest {
            self.hold_next(&next);
        }
    }
}
