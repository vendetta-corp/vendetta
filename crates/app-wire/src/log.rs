//! Chats read from the message log (docs/app-protocol.md, "The message log"): the answers to `log`,
//! which the kit's `LogBook` takes and keeps.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// A place in one computer's log. An app gives it back as it got it.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogPlace {
    pub epoch: String,
    pub rev: Rev,
    pub seen: Rev,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<LogEpoch>,
}

/// An earlier epoch of a log, and its last change.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogEpoch {
    pub epoch: String,
    pub until: Rev,
}

/// What the `worker` of a person who shares chats begins with; the rest is their name.
const PERSON: &str = "person:";

/// Whose chats `worker` names, where someone shares them. An app keeps nothing of those on the device.
pub fn shared_by(worker: &str) -> Option<&str> {
    worker.strip_prefix(PERSON)
}

/// A computer whose chats can be read here: `computers`' answer lists them.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogComputer {
    /// Its worker's ID, empty for one with no coordinator; `person:NAME` for who shares chats.
    pub worker: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Where its log stands; absent while there is nothing of it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<LogPlace>,
    /// It can't be reached: its chats are as they were then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<Millis>,
    /// Its log can't be read now; the others can.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// How many logs it lost are read here with it: with another number than before its chats are
    /// listed again.
    #[serde(default)]
    pub earlier: u32,
}

/// `computers`' answer.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogComputers {
    pub computers: Vec<LogComputer>,
    /// Who shares chats could not be asked for: those not here may still.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partly: bool,
}

/// A kept chat, whatever its age.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogChat {
    pub id: String,
    pub harness: String,
    /// Its conversation's name, the one its live chat has as `fleet_key`: the same after a log is
    /// lost and made anew, when `id` is another. Absent for a chat with no conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub created: Millis,
    /// Its newest row's place, and when that was said.
    pub n: Rev,
    pub ts: Millis,
    /// Read up to this place.
    pub read_n: Rev,
}

/// `chats`' answer: the last active first.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogChats {
    pub chats: Vec<LogChat>,
    /// There are more: ask again with `after`, the last one's `ts` and `id`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

/// One row of a chat, whole, as it is now.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogRow {
    pub chat: String,
    /// Its name in the chat, which never changes.
    pub key: Rev,
    /// Its place, from 1 on without holes; absent while a message waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<Rev>,
    pub rev: Rev,
    /// What the harness's record of it is called, the same however often it is read: a tool call's
    /// key, as its line in a running turn has it and `tool_detail` takes it; of anything else, an
    /// ID only compared with a live message's `sources`. A message given to the agent has its own
    /// from the start, also while it waits. Absent on what neither says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// `message`, `reply`, `thinking`, `tool`, `question`, `approval` (a plan), `answer`, `file`,
    /// `decision`, `notice` or `place`.
    pub kind: String,
    /// Of a message: `waiting`, `given`, `read`, `cancelled`, `refused` or `may_have_arrived`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The key of the row it replies to or answers, or whose call it decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Rev>,
    /// What a message was sent under: the `client_id` of one an app sent and that was saved before its
    /// agent got it, else an ID of the log's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    pub ts: Millis,
    /// What it said was deleted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub erased: bool,
    /// What to draw, its ID `CHAT.KEY`; absent for a row that draws no message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
    /// The tool's name, or what a notice says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A tool call's whole line, `⏺ Bash(cargo test)`, as a running turn shows it but without its
    /// key, which is the row's `source`. Absent where only the tool's name is known. Of a group's
    /// notice: what it says, as a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// How a tool call ended; absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<bool>,
    /// Of a `decision`: how a permission dialog ended; `ts` says when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<LogDecision>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<LogFile>,
}

/// How a permission dialog ended. What the call was given is on the call's own row alone, which
/// `about` names. A subagent's call has no row in the chat: then `about` is absent, and the row's
/// `name` is the tool. A dialog nobody is known to have answered has no row.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogDecision {
    /// The call's key: its row's `source`, and the card's `call`. Absent where it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    pub allowed: bool,
    /// `owner`, here or in the agent's terminal, or `rule`, one the owner or the harness set, with
    /// nobody asked. Of any other, say only what was decided.
    pub by: String,
}

/// A chat's place in the log.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChatInLog {
    /// Its computer, as `computers` names it; empty for one with no coordinator.
    pub worker: String,
    /// `LogChat::id`.
    pub chat: String,
}

/// What a list says of a chat with a `log`, which an app may never have opened: in the snapshot's
/// `lines` and the `chat_line` event, whole each time. What is live is not in it, as an app has
/// that of every chat: it says a running turn's newest words and an open card in place of `preview`.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChatLine {
    pub topic: String,
    /// The newest message outside a folded routine run, or at all in a chat of those alone, in one
    /// line; absent while there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// When that was said, else when the chat was made.
    pub active_ms: Millis,
    /// Messages past what was read that count, in a muted chat only what sounds despite that. All
    /// of them, live ones too: an app adds none.
    pub unread: u32,
    /// Rows are read up to this place of `log_chat`; `Topic::read` still marks what is no row.
    pub read_n: Rev,
    /// The place of the chat's newest row in `log_chat`, 0 while it has none: what "Mark as read"
    /// from a list sends as `n`, also for a chat never opened on the device.
    pub newest_n: Rev,
    /// The chat in the log all this is of, its `LogChat::id`.
    pub log_chat: String,
}

/// A stored picture or file, read with `file`.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogFile {
    pub hash: String,
    pub size: Rev,
    pub mime: String,
}

/// `page`'s answer.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogPage {
    /// Oldest first; on the newest page those still waiting for a place come last.
    pub rows: Vec<LogRow>,
    /// There are older rows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    pub at: LogPlace,
}

/// `changes`' answer.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogChanges {
    /// The log asked has not come as far as the app has: keep what is there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub behind: bool,
    /// The place is not one of this log: read its chats anew.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub anew: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<LogRow>,
    /// Every chat described anew or with new rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chats: Vec<LogChat>,
    /// The deleted chats' IDs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<String>,
    /// Ask after this next; at once with `more`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<LogPlace>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// As a computer's `earlier`, with `at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<u32>,
}

/// `file`'s answer.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogFilePart {
    /// Base64, 512 KB at most; empty past its end, absent when it is not here (yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_decision_row_keeps_its_wire_shape() {
        let row = json!({
            "chat": "c", "key": 9, "n": 9, "rev": 30, "source": "k0123456789ab:decision",
            "kind": "decision", "about": 7, "ts": 1000,
            "decision": {"call": "k0123456789ab", "allowed": false, "by": "owner"}});
        let read: LogRow = serde_json::from_value(row.clone()).unwrap();
        assert_eq!(serde_json::to_value(read).unwrap(), row);
    }

    #[test]
    fn a_message_names_its_rows_and_its_call_only_where_it_has_them() {
        let mut message = Message::new("1".into(), None, Sender::Agent, 1, Kind::Text, "".into());
        let bare = serde_json::to_value(&message).unwrap();
        assert!(bare.get("sources").is_none() && bare.get("call").is_none());
        message.sources = vec!["a/0".into(), String::new()];
        message.call = Some("k0123456789ab".into());
        let named = serde_json::to_value(&message).unwrap();
        assert_eq!(named["sources"], json!(["a/0", ""]));
        assert_eq!(named["call"], "k0123456789ab");
    }

    /// One word an app doesn't know must not cost it the page.
    #[test]
    fn a_page_with_an_unknown_decision_is_read() {
        let row = serde_json::json!({"chat": "c", "key": 1, "n": 1, "rev": 1, "kind": "decision",
            "ts": 5, "decision": {"allowed": true, "by": "person"}});
        let row: LogRow = serde_json::from_value(row).unwrap();
        let decision = row.decision.unwrap();
        assert_eq!((decision.call, decision.by.as_str()), (None, "person"));
    }
}
