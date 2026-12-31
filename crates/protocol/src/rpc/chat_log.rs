//! The message log, read: every chat kept, whatever its age. A worker answers from its own log. A
//! coordinator answers its own app, from the workers' copies, each named by `worker`. For the owner
//! and what decides for them, the app, alone: nobody else reads one. Chats another person shares are
//! read from that person's log, whose `worker` names them ([`person_log`]).

use super::request;
use serde::{Deserialize, Serialize};

/// The `worker` of the log of what `person` shares with this one.
pub fn person_log(person: &str) -> String {
    format!("{PERSON}{person}")
}

/// Whose log `worker` names, as [`person_log`] does.
pub fn log_person(worker: &str) -> Option<&str> {
    worker.strip_prefix(PERSON)
}

const PERSON: &str = "person:";

/// The `worker` of the coordinator's own log, which has the group chats it keeps.
pub const COORDINATOR: &str = "coordinator";

/// The kind of a row of a shared chat that stays with its sharer: only its place is told.
pub const WITHHELD: &str = "withheld";

/// The computers whose logs can be read here.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatLog {
    /// The logs of those who share chats with this person instead, one each.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub people: bool,
}

request!(ChatLog = "chat_log" => ChatLogs);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChatLogs {
    #[serde(default)]
    pub computers: Vec<LogComputer>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogComputer {
    /// Its worker's id; empty for a worker with no coordinator. `person:NAME` for what they share,
    /// `coordinator` for the coordinator's own.
    pub worker: String,
    /// Where its log stands; none in a copy that has nothing yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<LogPlace>,
    /// When the computer was last there, if it can't be reached now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of_ms: Option<i64>,
    /// Its copy can't be read now; the others can.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// How many logs it lost are read here with it. Another number than before: list its chats
    /// again, as these name changes to none.
    #[serde(default)]
    pub earlier: u32,
}

/// A place in a log's changes. A reader keeps it as it got it and gives it back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogPlace {
    pub epoch: String,
    pub rev: i64,
    pub seen: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<(String, i64)>,
}

/// The chats of one computer, the last active first: after the one `after` names, up to `limit`
/// (500 at most).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatLogChats {
    #[serde(default)]
    pub worker: String,
    /// The last chat's `at_ms` and `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<(i64, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

request!(ChatLogChats = "chat_log_chats" => LogChats);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogChats {
    #[serde(default)]
    pub chats: Vec<LogChat>,
    #[serde(default)]
    pub more: bool,
}

/// A kept chat, in short.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogChat {
    pub id: String,
    pub harness: String,
    /// Its conversation, as its own worker names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub created_ms: i64,
    /// The place of its newest row, and when that was said.
    pub n: i64,
    pub at_ms: i64,
    /// Read up to here.
    pub read_n: i64,
    /// Its newest message or reply, by what a chat list says of it: outside a run of routine team
    /// updates, unless it has only those. Its text is cut to 2,000 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<LogRow>,
    /// Its queue, in order: what waits for a turn of its own (`waiting`), what is being handed on
    /// (`given`), and what nobody can say arrived (`may_have_arrived`). Never a person's to read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<QueuedRow>,
    /// It has no row but those of its queue, now or before: its messages are in another log.
    #[serde(default, skip_serializing_if = "super::off")]
    pub queue_only: bool,
}

/// A message of a chat's queue.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct QueuedRow {
    /// What `edit_prompt`, `cancel_prompt` and `queue_prompt` name it by.
    pub prompt: String,
    pub text: String,
    pub state: String,
    /// The queue stands still until its owner has it go on.
    #[serde(default, skip_serializing_if = "super::off")]
    pub paused: bool,
}

/// Up to `limit` rows (50, 200 at most) before the place `before`, or the newest. A page of long
/// rows ends sooner.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatLogPage {
    #[serde(default)]
    pub worker: String,
    pub chat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

request!(ChatLogPage = "chat_log_page" => LogPage);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogPage {
    /// Oldest first; on the newest page those still waiting for a place come last.
    #[serde(default)]
    pub rows: Vec<LogRow>,
    /// Whether there are older rows.
    #[serde(default)]
    pub more: bool,
    /// Follow from here.
    pub at: LogPlace,
}

/// One row, whole, as it is now.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogRow {
    pub chat: String,
    /// Its name in the chat, which never changes.
    pub key: i64,
    /// Its place: 1, 2, 3 without holes. None while a message waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n: Option<i64>,
    pub rev: i64,
    /// What names its record: a tool call's key, as its tool line has it; of a message given to its
    /// agent, its `request`, as the send's answer names it; of anything else, what
    /// `read_agent_progress`'s `pieces` and a reply's `record` call it. None for what no record says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// `message`, `reply`, `thinking`, `tool`, `question`, `approval`, `answer`, `file`, `decision`,
    /// `notice` or `place`; `withheld` in a shared chat, for what stays with its sharer.
    pub kind: String,
    /// Of a message: `waiting`, `given`, `read`, `cancelled`, `refused` or `may_have_arrived`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub at_ms: i64,
    /// The key of the row it replies to or answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<i64>,
    /// The id its device gave a message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// What it said was deleted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub erased: bool,
    pub text: String,
    /// What else its kind needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<LogFile>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogFile {
    pub hash: String,
    pub size: i64,
    pub media_type: String,
}

/// One row of a chat: the one `key` names, or the last with a place that was said by `until_ms`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatLogRow {
    #[serde(default)]
    pub worker: String,
    pub chat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
}

request!(ChatLogRow = "chat_log_row" => OneLogRow);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OneLogRow {
    /// None where there is no such row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<LogRow>,
}

/// What is new after a place: whole rows of the chats `open` (32 at most), the others in short.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatLogChanges {
    #[serde(default)]
    pub worker: String,
    pub after: LogPlace,
    #[serde(default)]
    pub open: Vec<String>,
}

request!(ChatLogChanges = "chat_log_changes" => LogChanges);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogChanges {
    /// This copy has not come as far: keep what is there, and ask again when it has more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub behind: bool,
    /// The place is none of this log's, or too long ago: read its chats anew.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub anew: bool,
    #[serde(default)]
    pub rows: Vec<LogRow>,
    /// Every chat described anew or with new rows.
    #[serde(default)]
    pub chats: Vec<LogChat>,
    /// The ids of deleted chats.
    #[serde(default)]
    pub gone: Vec<String>,
    /// Ask after this next; at once with `more`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<LogPlace>,
    #[serde(default)]
    pub more: bool,
    /// As a computer's `earlier`, with `at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<u32>,
}

/// Up to 512 KB of a stored file from `offset` on, base64.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatLogFile {
    #[serde(default)]
    pub worker: String,
    /// The chat whose reply has it, which another person's log asks for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    pub hash: String,
    #[serde(default)]
    pub offset: u64,
}

request!(ChatLogFile = "chat_log_file" => LogFilePart);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LogFilePart {
    /// None when it is not here, as in a copy it has yet to reach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
}
