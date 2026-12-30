//! Snapshots, chat lists, pins, workers, pagination, welcome, and history.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// The full state, sent when a device cannot resume from its cursor.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Snapshot {
    pub epoch: String,
    pub seq: Seq,
    pub device: String,
    pub features: Features,
    /// Every harness, in the server's order.
    #[serde(default)]
    pub harnesses: Vec<Harness>,
    pub groups: Vec<Group>,
    pub topics: Vec<Topic>,
    pub messages: Vec<Message>,
    pub root_read: String,
    pub queues: Vec<Queue>,
    /// The Progress of each chat that has one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub progress: Vec<AgentProgress>,
    /// What the list says of each chat with a `log`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<ChatLine>,
    /// The chats whose older messages the server holds past the snapshot's
    /// [`SNAPSHOT_MESSAGES`], by topic, `""` for the root chat: an `older`
    /// request reads them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub older: Vec<String>,
    /// Every owner message that waits for its agent, also one past the
    /// snapshot's messages or from before a restart. One a client holds as
    /// waiting that is not here waits no longer. Always sent: without it a
    /// client knows only of the messages the snapshot carries.
    #[serde(default)]
    pub waiting: Vec<MessageReceipt>,
    /// Every worker of this server's coordinator, which the owner can choose
    /// in a client to connect to instead, with the same token.
    /// Empty from a worker with no coordinator.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workers: Vec<WorkerAddress>,
    /// The id of the worker this endpoint is, while it has a coordinator:
    /// a client paired with it reads another worker's chats read-only while
    /// the coordinator does not hear that worker. Absent on the coordinator's app and on a
    /// worker with no coordinator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_worker: Option<String>,
    /// This server's own address, `https://HOST/`, which its links name: a client
    /// may reach it at another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_base: Option<String>,
    /// The web app's address at that worker's coordinator, where the other
    /// workers' chats are; absent where the coordinator names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_web: Option<String>,
    /// The chat list in the order every client shows it (`list` event).
    #[serde(default, skip_serializing_if = "ChatList::is_empty")]
    pub list: ChatList,
    /// The owner's pins (`pinned` event).
    #[serde(default, skip_serializing_if = "Pinned::is_empty")]
    pub pinned: Pinned,
}

/// The `list` event: every chat in the order every client shows it
/// (docs/app-protocol.md, Chat list), whole, replacing the last. The server
/// computes it; clients never sort it.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChatList {
    /// The Master's chat, above every section; absent when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master: Option<String>,
    /// The projects in order: Chats, pinned projects in pin order, then the rest.
    #[serde(default)]
    pub sections: Vec<ListSection>,
}

impl ChatList {
    pub fn is_empty(&self) -> bool {
        self.master.is_none() && self.sections.is_empty()
    }
}

/// One project's chats in the list.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ListSection {
    /// The group's ID; `ungrouped` for chats in none.
    pub id: String,
    /// The group's name; `Other` for chats in none.
    pub title: String,
    /// Its rows in display order, each manager followed by its team at any depth.
    pub rows: Vec<ListRow>,
}

/// One row of a section: a chat, and where it sits.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ListRow {
    /// The chat's topic ID. A chat with several managers has a row beneath each.
    pub topic: String,
    /// How many managers above it the row is listed beneath, 0 to 8; its
    /// manager is the nearest row above it one level up.
    pub depth: u32,
    /// The group it sorts in among its siblings; a reorder moves it only within it.
    pub band: ListBand,
    /// On a top-level row of a member none of whose managers share its
    /// project: its oldest manager's chat, which the row reads "Managed by".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
    /// On a nested row whose chat's project differs from its manager's: the
    /// row shows the chat's project.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub elsewhere: bool,
}

/// The groups a project's agents, and each team's members, are listed in,
/// top to bottom (docs/protocol.md, List order); a chat is in the first that matches.
#[typeshare]
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ListBand {
    /// In the owner's pins.
    Pinned,
    /// A project file declares it.
    Declared,
    /// Any other not exited.
    #[default]
    Live,
    Exited,
}

/// The `pinned` event: the owner's pins, both lists whole, replacing the last.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Pinned {
    /// Pinned agents' chats, as topic IDs, in the order pinned.
    #[serde(default)]
    pub agents: Vec<String>,
    /// Pinned projects by title (`NAME · SHARER` for a shared one), in pin order.
    #[serde(default)]
    pub projects: Vec<String>,
}

impl Pinned {
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty() && self.projects.is_empty()
    }
}

/// A worker of the coordinator, and where its app endpoint answers.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkerAddress {
    pub id: String,
    pub name: String,
    /// Its OS, as `std::env::consts::OS` names it (`linux`, `macos`).
    #[serde(default)]
    pub os: String,
    /// The owner's pick: a built-in icon's name or one emoji
    /// (`vendetta_protocol::worker_icon`); absent, the default for `os`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Set for a run's worker: its kind, whose name and mark its chats carry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunKind>,
    /// Its `wss://…/v1`, on the coordinator's app only; absent for a worker
    /// with no app endpoint, which no app can choose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Whether the coordinator hears it now.
    pub state: WorkerState,
    /// `unreachable` because its Vendetta is older than the coordinator's:
    /// linked, and to be updated first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_update: bool,
    /// No chat starts there nor moves there: the coordinator's own computer, unless its
    /// config lets agents run there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_agents: bool,
}

/// Whether the coordinator hears a worker, as its registry says.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkerState {
    Linked,
    /// Its chats take no input until it links again.
    Unreachable,
}

/// The newest messages of each chat a snapshot carries.
pub const SNAPSHOT_MESSAGES: usize = 20;

/// The project Vendetta makes and keeps itself: the Master's and every chat
/// started without a project. Every list shows it right below the Master.
pub const CHATS: &str = "Chats";
/// The most messages one `older` reply carries.
pub const MAX_OLDER: usize = 100;

/// A client's request for a chat's messages before one it holds, as when
/// the owner scrolls up past them or a snapshot left a gap.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Older {
    pub request: String,
    /// Absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// A message ID: messages ordered before it are read, whether or not the
    /// server still holds it. Empty: the chat's newest.
    pub before: String,
    /// At most [`MAX_OLDER`]; 50 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// The reply to `older`, to that connection alone and without `seq`: up to
/// `limit` messages before `before`, oldest first, and whether the server
/// holds older ones still.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OlderResult {
    pub request: String,
    /// Absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub before: String,
    pub messages: Vec<Message>,
    pub more: bool,
}

/// A resumed connection; missed events follow.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Welcome {
    pub epoch: String,
    pub seq: Seq,
    pub device: String,
    pub features: Features,
    #[serde(default)]
    pub harnesses: Vec<Harness>,
    /// As the snapshot's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workers: Vec<WorkerAddress>,
    /// As the snapshot's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_worker: Option<String>,
    /// As the snapshot's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_base: Option<String>,
    /// As the snapshot's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_web: Option<String>,
    /// The chat list now, as the snapshot's; the missed events follow it.
    #[serde(default, skip_serializing_if = "ChatList::is_empty")]
    pub list: ChatList,
}

/// What a conversation link opens: what `agents` `conversation` answers.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LinkedChat {
    /// The app chat of the conversation the link names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// The conversation in the message log, also where no app chat has it. The reply a link names
    /// is the row whose message has its `anchor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<ChatInLog>,
    /// Without either, why, in words to show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A conversation from Vendetta's activity history.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HistoryEntry {
    /// A handle valid until the server lists history again.
    pub id: String,
    pub title: String,
    pub provider: String,
    pub project: String,
    pub state: TopicState,
    pub updated_ms: Millis,
    /// The app chat of this conversation, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// Vendetta's identity for the conversation as this endpoint sees it.
    pub conversation_key: String,
    /// The agent is muted, by the owner or its manager: History lists it
    /// below the rest, and searches rank it after them.
    pub muted: bool,
    /// The owner keeps the conversation: auto-delete never removes it.
    pub kept: bool,
    /// It goes once idle for the server's `ephemeral_after_ms`; its
    /// `deletes_ms`, live or stopped, is when, while it stays idle.
    pub ephemeral: bool,
    /// When auto-delete will remove this stopped conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletes_ms: Option<Millis>,
    /// The project sandbox the agent runs in; absent for the host's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<AgentSandbox>,
    /// The project file that declares the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<Declared>,
    /// Another person shares this conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedFrom>,
    /// Its picture, as its chat's `avatar` would be: the owner's for its
    /// chat, else the one drawn for the conversation (`generated`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<Avatar>,
}
