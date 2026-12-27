//! The message log's rows as chat messages, drawn as history's are; and what a chat shows, to
//! compare with them.

use super::{Hub, State, transport::entry_message};
use crate::app_wire as wire;
use serde_json::json;
use vendetta_protocol::rpc::chat_log::LogRow;

/// Whether `row` says `name` in its data.
fn says(row: &LogRow, name: &str) -> bool {
    row.data.as_ref().is_some_and(|data| data[name] == true)
}

/// A final reply's anchor, which links name it by.
pub(crate) fn log_anchor(row: &LogRow) -> Option<String> {
    let last = row.kind == "reply" && !says(row, "interim") && !says(row, "error");
    (last && !row.text.trim().is_empty())
        .then(|| vendetta_protocol::reference::reply_anchor(&row.text))
}

impl Hub {
    /// What `row` draws in the chat `topic`; none where it draws no message.
    pub(crate) fn log_message(
        &self,
        state: &State,
        topic: &Option<String>,
        row: &LogRow,
    ) -> Option<wire::Message> {
        let owner = matches!(row.kind.as_str(), "message" | "answer");
        let thinking = row.kind == "thinking";
        let drawn = owner || thinking || row.kind == "reply";
        // Unshown: it may not be the owner's words, though it stands where those do.
        if !drawn || row.erased || says(row, "command") || says(row, "unshown") {
            return None;
        }
        let origin = row.data.as_ref().map(|data| data["origin"].clone());
        let entry: crate::HistoryEntry = serde_json::from_value(json!({
            "owner": owner, "text": row.text, "ts_ms": row.at_ms, "key": row.key,
            "response": thinking || says(row, "interim"), "thinking": thinking,
            "anchor": log_anchor(row), "origin": origin,
        }))
        .ok()?;
        let said = !row.text.trim().is_empty();
        let message = said.then(|| entry_message(self, state, topic, &entry, Vec::new()));
        // Pictures alone.
        let bare = || {
            let from = match owner {
                true => wire::Sender::Owner,
                false => wire::Sender::Agent,
            };
            let text = String::new();
            let kind = wire::Kind::Text;
            wire::Message::new(String::new(), topic.clone(), from, row.at_ms, kind, text)
        };
        let mut message = (message.flatten()).or_else(|| (!row.files.is_empty()).then(bare))?;
        message.id = format!("{}.{}", row.chat, row.key);
        message.history = true;
        message.reply_to = row.about.map(|key| format!("{}.{key}", row.chat));
        message.client_id = row.request.clone();
        message.receipt = match row.state.as_deref() {
            Some("waiting" | "given") => Some(wire::Receipt::Waiting),
            Some("read") => Some(wire::Receipt::Read),
            Some("refused") => Some(wire::Receipt::Dropped),
            Some("cancelled") => Some(wire::Receipt::Cancelled),
            _ => None,
        };
        Some(message)
    }
}

impl State {
    /// The chat of a conversation of `worker`, as that worker names it.
    pub(crate) fn log_topic(&self, worker: &str, conversation: &str) -> Option<String> {
        let own = worker.is_empty() || self.own_id() == Some(worker);
        let key = match own {
            true => Some(conversation.to_owned()),
            false => vendetta_protocol::worker_key(worker, conversation),
        };
        self.chats.get(&key?).cloned()
    }

    /// The worker whose log this app reads its own chats in.
    pub(crate) fn log_worker(&self) -> String {
        self.own_id().unwrap_or_default().to_owned()
    }

    /// The final replies a chat shows: when each was given, and its anchor.
    pub(crate) fn shown_replies(&self, topic: &str) -> Vec<(i64, String)> {
        let messages = self.messages.get(&Some(topic.to_owned()));
        let messages = messages.into_iter().flatten();
        messages
            .filter_map(|message| Some((message.ts, message.anchor.clone()?)))
            .collect()
    }
}
