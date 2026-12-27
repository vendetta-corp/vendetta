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

/// A computer whose chats can be read here: `computers`' answer lists them.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogComputer {
    /// Its worker's ID, empty for one with no coordinator.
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
    /// `message`, `reply`, `thinking`, `tool`, `question`, `approval`, `answer`, `file`, `notice`
    /// or `place`.
    pub kind: String,
    /// Of a message: `waiting`, `given`, `read`, `cancelled`, `refused` or `may_have_arrived`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The key of the row it replies to or answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Rev>,
    /// The ID its device gave a message.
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
    /// How a tool call ended; absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<LogFile>,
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
