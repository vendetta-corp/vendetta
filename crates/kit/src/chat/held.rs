//! The owner's messages until they are seen to have arrived: each stays with its `send`, waits while
//! the server is away, however long, and goes at each connection under the same ID, which runs once,
//! in its chat, in the order written.
use super::{
    Chat,
    state::{Effect, UNKNOWN, sort_key},
};
use crate::models::{Delivery, Message, Sender, Topic};
use serde_json::{Value, json};
use vendetta_app_wire as wire;

/// What a message waits for while its server, or its chat's computer, can't be reached.
pub const AWAY: &str = "Its chat can't be reached. It goes by itself once it can.";
/// What a message in a group waits for while who keeps the group can't be reached.
pub const AWAY_GROUP: &str = "The group can't be reached. Messages go by themselves once it can.";
/// How long one refused by a group that doesn't look away rests before it goes again.
const REST_MS: u32 = 2_000;
/// What one waits for in a chat whose agent has not started yet.
pub const STARTING: &str = "Its agent is still starting. It goes by itself once that is ready.";
/// What one waits for whose earlier ones go first.
pub const BEHIND: &str = "It goes after the ones before it.";

/// Why one the server lost, of which this device keeps nothing, is the owner's to send again.
const NOT_SENT: &str = "Not sent";

/// A send to write now.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub client_id: String,
    pub topic: Option<String>,
    /// The `send` as it goes, but for its attachments, which the app keeps.
    pub frame: Value,
}

/// How long a server that can't judge a send's `ago_ms` (`Features::send_age`) surely knows its ID.
const KNOWN_MS: i64 = 23 * 60 * 60 * 1000;
/// After how many connections that ended with it written and not answered a message waits for its
/// owner: it may be what ends them.
const TRIES: u32 = 3;
/// The `ago_ms` of one first written later than now: a clock was set back since, and nobody knows.
const LONG_AGO_MS: i64 = 10 * 365 * 24 * 60 * 60 * 1000;

impl Topic {
    /// What a message waits for while the chat takes none: its agent starts, or who keeps the group
    /// is away. Once this is none again, the app sends what waits ([`Chat::held`]).
    pub fn waits_for(&self) -> Option<&'static str> {
        let is_away = self.group_chat.as_ref().is_some_and(|group| group.away);
        let start = self.start.is_some().then_some(STARTING);
        start.or(is_away.then_some(AWAY_GROUP))
    }
}

impl Message {
    /// Whether it waits on this device, on no server: Cancel discards it here.
    pub fn is_held(&self) -> bool {
        self.is_unsent() && self.receipt == Some(wire::Receipt::Waiting)
    }

    /// Whether it is the owner's, to be sent, and was never written.
    fn is_unsent(&self) -> bool {
        self.keeps() && self.delivery == Some(Delivery::Sending) && self.went_to.is_empty()
    }

    /// Whether this device keeps it, to send again under its ID at each connection, until it is
    /// seen to have arrived: at its row, its outcome, or what became of it.
    pub fn keeps(&self) -> bool {
        self.from == Sender::Owner
            && self.unsent.is_some()
            && !matches!(
                self.delivery,
                Some(Delivery::Failed | Delivery::Accepted | Delivery::Rejected)
            )
            && !matches!(
                self.receipt,
                Some(wire::Receipt::Read | wire::Receipt::Cancelled | wire::Receipt::Dropped)
            )
    }

    /// Whether it goes at this connection.
    fn goes(&self) -> bool {
        self.is_held() || self.due && self.keeps()
    }

    /// What this device keeps of `held` goes on in the server's copy of it.
    pub(super) fn keep_as(&mut self, held: &Message) {
        self.unsent.clone_from(&held.unsent);
        self.device.clone_from(&held.device);
        (self.first_ms, self.due, self.unheard) = (held.first_ms, held.due, held.unheard);
        self.let_go();
    }

    /// Once it has arrived, nothing more is kept of it. A failed one's is, for Send again.
    pub(super) fn let_go(&mut self) {
        if !self.keeps() && self.delivery != Some(Delivery::Failed) {
            self.unsent = None;
            (self.first_ms, self.due, self.unheard) = (None, false, 0);
        }
    }

    /// Whether it goes by itself no more: its server never answered it.
    pub(super) fn is_given_up(&self) -> bool {
        self.keeps() && self.unheard >= TRIES
    }

    /// The connection ended, or the app starts: once written, it goes again at the next one. A
    /// server from before `send_age` (not `judged`) says itself which of those it took it lost.
    pub(super) fn is_due(&mut self, judged: bool) -> bool {
        let sending = self.delivery == Some(Delivery::Sending);
        let written = self.keeps() && !self.is_unsent();
        self.due |= written && (judged || sending);
        written
    }

    /// It is a new message, `new_id`, its files' local names with it: its row, if it had one, is the
    /// old one's.
    pub(super) fn rename(&mut self, client_id: &str, new_id: &str) {
        self.log_chat = None;
        self.sources.clear();
        self.said_ms.clear();
        self.id = format!("local-{new_id}");
        self.client_id = Some(new_id.to_owned());
        let old = format!("local-{client_id}-");
        for blob in &mut self.blobs {
            if let Some(rest) = blob.id.strip_prefix(&old) {
                blob.id = format!("local-{new_id}-{rest}");
            }
        }
        (self.first_ms, self.device, self.unheard) = (None, None, 0);
        if let Some(mut frame) =
            (self.unsent.as_deref()).and_then(|frame| serde_json::from_str::<Value>(frame).ok())
        {
            frame["client_id"] = json!(new_id);
            self.unsent = Some(frame.to_string());
        }
    }

    /// It goes no more by itself, for `why`.
    pub(super) fn fail(&mut self, why: &str) {
        self.due = false;
        self.delivery = Some(Delivery::Failed);
        self.error = Some(why.to_owned());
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
    /// Keeps the `send` of a message put in its chat, until it is seen to have arrived.
    pub fn keep_send(&mut self, client_id: &str, frame: &Value) {
        let mut frame = frame.clone();
        if let Some(fields) = frame.as_object_mut() {
            // Their bytes are the app's to keep.
            fields.remove("attachments");
        }
        self.update_local(client_id, |m| m.unsent = Some(frame.to_string()));
    }

    /// Whether this device still keeps a message ([`Message::keeps`]).
    pub fn keeps(&self, client_id: &str) -> bool {
        self.find_send(client_id).is_some_and(Message::keeps)
    }

    /// Whether a message is here and needs nothing kept: it arrived, or was refused. One found
    /// nowhere may be in chats not loaded.
    pub fn is_settled(&self, client_id: &str) -> bool {
        let settled = |m: &Message| !m.keeps() && m.delivery != Some(Delivery::Failed);
        self.find_send(client_id).is_some_and(settled)
    }

    /// How long before `now_ms` a message was first written, for its `send`'s `ago_ms`; none for
    /// one that goes for the first time.
    pub fn ago(&self, client_id: &str, now_ms: i64) -> Option<i64> {
        let ago = now_ms - self.find_send(client_id)?.first_ms?;
        Some(if ago < 0 { LONG_AGO_MS } else { ago })
    }

    /// The server lost these, by client ID, before they ran, and says so on a connection that goes
    /// on: each goes again as if never written. One this device doesn't keep shows as not sent.
    pub(super) fn lost(&mut self, sends: &[Value]) {
        for client_id in sends.iter().filter_map(|lost| lost["client_id"].as_str()) {
            let Some(kept) = self.find_send(client_id).map(Message::keeps) else {
                continue;
            };
            self.update_local(client_id, |m| {
                let unheard = matches!(m.delivery, Some(Delivery::Queued | Delivery::Delivered));
                if !kept && !unheard {
                    return;
                }
                (m.receipt, m.reason, m.cancellable) = (None, None, false);
                (m.first_ms, m.due, m.unheard) = (None, kept, 0);
                m.went_to.clear();
                m.delivery = Some(if kept {
                    Delivery::Sending
                } else {
                    Delivery::Failed
                });
                m.error = (!kept).then(|| NOT_SENT.to_owned());
            });
        }
    }

    /// Whether Send again sends a message as a new one: its row says that it may have arrived, so
    /// under its own ID it runs no more.
    pub fn goes_anew(&self, client_id: &str) -> bool {
        self.find_local(client_id).is_some_and(|m| {
            m.delivery == Some(Delivery::Failed) && m.went_to.iter().any(|to| to == UNKNOWN)
        })
    }

    /// The owner sends a failed message again, as it first went: it goes after what the chat has by
    /// now, as `new_id` where it [goes anew](Self::goes_anew). False for one of which too little is kept.
    pub fn again(&mut self, client_id: &str, new_id: &str, now_ms: i64) -> bool {
        let is_new = self.goes_anew(client_id);
        let failed = |m: &&Message| m.delivery == Some(Delivery::Failed);
        let Some(message) = self.find_local(client_id).filter(failed) else {
            return false;
        };
        let k = super::key(message.topic.as_deref());
        // An earlier version kept no more than what shows.
        let shown = || {
            let mut frame = json!({"type": "send", "client_id": client_id});
            if !message.text.is_empty() {
                frame["text"] = json!(message.text);
            }
            if let Some(reply) = &message.reply_to {
                frame["reply_to"] = json!(reply);
            }
            if let Some(item) = &message.progress_item {
                frame["progress_item"] = json!({"plan": item.plan, "item": item.item});
            }
            frame.to_string()
        };
        if message.lost_its_page() || message.unsent.is_none() && message.page_marks.is_some() {
            return false;
        }
        let frame = message.unsent.clone().unwrap_or_else(shown);
        self.update_local(client_id, |m| {
            m.unsent = Some(frame);
            m.delivery = Some(Delivery::Sending);
            (m.error, m.refusal) = (None, None);
            (m.due, m.unheard, m.ts) = (true, 0, now_ms);
            if is_new {
                m.rename(client_id, new_id);
                m.went_to.clear();
            }
        });
        if let Some(list) = self.state.messages.get_mut(&k) {
            list.sort_by_key(sort_key);
            self.changes.chat(&k).reordered = true;
        }
        true
    }

    /// The server can't be reached: the message waits. False for one not kept by [`Self::keep_send`],
    /// or already written, which goes again once it can.
    pub fn hold(&mut self, client_id: &str) -> bool {
        if !self.find_send(client_id).is_some_and(Message::is_unsent) {
            if self.keeps(client_id) {
                self.update_local(client_id, |m| m.due = true);
            }
            return false;
        }
        self.update_local(client_id, |m| m.wait(AWAY));
        true
    }

    /// What a message to a chat that takes none yet waits for.
    fn waits_for(&self, topic: Option<&str>) -> Option<&'static str> {
        self.state.topics.get(topic?)?.waits_for()
    }

    /// The server refused it as its chat takes none yet: it waits, as if never written. `None` for
    /// one that doesn't. No frame may follow that says its group is back, as that was heard before
    /// the refusal or nothing ever was: it goes again by itself after a rest.
    pub(super) fn hold_for_start(&mut self, client_id: &str) -> Option<Vec<Effect>> {
        let sent = self.find_send(client_id).filter(|m| m.keeps());
        let topic = sent.and_then(|m| self.state.topics.get(m.topic.as_deref()?));
        // That a group is away may be heard only after this.
        let group = topic.and_then(|topic| topic.group_chat.as_ref().map(|_| AWAY_GROUP));
        let waits = topic.and_then(Topic::waits_for);
        let why = waits.or(group)?;
        let again = topic.filter(|_| waits.is_none());
        let again = again.map(|topic| Effect::SendAgain {
            topic: topic.id.clone(),
            after_ms: REST_MS,
        });
        self.lost(&[json!({"client_id": client_id})]);
        self.update_local(client_id, |m| m.wait(why));
        Some(again.into_iter().collect())
    }

    /// Whether a message waits for its chat to take one, or its turn behind an earlier one of
    /// its chat that waits; it then shows so.
    pub fn hold_behind(&mut self, client_id: &str) -> bool {
        let Some(message) = self.find_local(client_id).filter(|m| m.is_unsent()) else {
            return false;
        };
        if let Some(why) = self.waits_for(message.topic.as_deref()) {
            self.update_local(client_id, |m| m.wait(why));
            return true;
        }
        let list = self.list(&super::key(message.topic.as_deref()));
        let before = list.iter().take_while(|m| m.id != message.id);
        let behind = before.into_iter().any(Message::goes);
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

    /// The messages to write at this connection, in the order written, each with its chat's ID now. One whose chat
    /// the server doesn't list waits on, and shows in [`Self::unplaced`].
    pub fn held(&self) -> Vec<Held> {
        let mut waiting: Vec<&Message> = (self.state.messages.values().flatten())
            .filter(|m| m.goes() && self.waits_for(m.topic.as_deref()).is_none())
            .collect();
        waiting.sort_by_key(|m| sort_key(m));
        let held = waiting.into_iter().filter_map(|m| {
            let client_id = m.client_id.clone()?;
            let mut frame: Value = serde_json::from_str(m.unsent.as_deref()?).ok()?;
            frame["topic"] = json!(m.topic);
            if let Some(reply) = frame["reply_to"].as_str() {
                frame["reply_to"] = json!(self.replied(m.topic.as_deref(), reply));
            }
            Some(Held {
                client_id,
                topic: m.topic.clone(),
                frame,
            })
        });
        held.collect()
    }

    /// A message that waited goes now; its chat's others wait for it. False, not confirmed, for one its server may no longer know
    /// and would run twice.
    pub fn go(&mut self, client_id: &str, now_ms: i64) -> bool {
        let ago = self.ago(client_id, now_ms);
        let Some(message) = self.find_send(client_id) else {
            return false;
        };
        let known = self.state.features.send_age
            || ago.is_none_or(|ago| ago < KNOWN_MS) && message.device == self.state.device;
        if ago.is_some() && !known {
            self.fail_local(client_id, super::UNCONFIRMED);
            // The owner's to send again, as if for the first time.
            self.update_local(client_id, |m| m.first_ms = None);
            return false;
        }
        self.update_local(client_id, |m| {
            m.stop_waiting();
            m.due = false;
        });
        let Some(message) = self.find_local(client_id) else {
            return true;
        };
        let list = self.list(&super::key(message.topic.as_deref()));
        let rest: Vec<String> = (list.iter().filter(|m| m.is_held()))
            .filter_map(|m| m.client_id.clone())
            .collect();
        for next in rest {
            self.hold_next(&next);
        }
        true
    }
}
