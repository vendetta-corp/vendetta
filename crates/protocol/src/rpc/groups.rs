//! Group chats, a member's side: what whoever keeps a group asks of the worker that runs a
//! member's agent (docs/protocol.md, "Group members"). The keeper is the coordinator this worker is
//! joined to, or this worker itself when it is joined to none: nobody else makes these calls.

use super::{
    Request,
    control::Done,
    off,
    people::{StageAgentFile, StagedAgentFile},
    request,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The keeper's calls. The coordinator takes them from no worker: over its link they are its own.
pub const CALLS: [&str; 7] = [
    GroupMember::METHOD,
    GroupTurn::METHOD,
    GroupRead::METHOD,
    GroupStop::METHOD,
    GroupFile::METHOD,
    GroupLeave::METHOD,
    GroupKept::METHOD,
];

/// Where an agent works, as its worker says it. A group has one place for its life, and its members
/// all work there: no text crosses a sandbox's edge.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Place {
    /// The worker's own, outside every sandbox.
    Own {},
    /// One sandbox: its name, and when its record was made, so one made again under its name is
    /// another.
    Sandbox { name: String, created_ms: i64 },
}

/// Whether an agent can be a member of a group, and with `join` that it is one from now on. Asked
/// again it is the same member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupMember {
    /// The agent's conversation_key, or its process_key while it has none.
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<Join>,
}

/// The member an agent becomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Join {
    pub group: String,
    /// The member's number, never used again in its group.
    pub no: u32,
    /// The group's place.
    pub place: Place,
}

request!(GroupMember = "group_member" => MemberState);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MemberState {
    pub ok: bool,
    /// Why it can't be a member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<NoMember>,
    /// The number it has in this group already, when it was to join as another: it stays that one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Its harness's provider ID.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub harness: String,
    /// The conversation_key it has now.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub conversation: String,
    /// It asks the owner before it acts.
    #[serde(default, skip_serializing_if = "off")]
    pub asks_first: bool,
    /// The people who read its own chat, the group's prompts in it included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_with: Vec<String>,
}

/// Why an agent can't be a member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoMember {
    /// It is another person's.
    Shared,
    /// It neither runs nor is in the history.
    Gone,
    /// No message log is kept of its harness.
    NoTranscripts,
    /// It works in another place than the group.
    Place,
}

/// Gives a member a turn. It is saved before the answer, once under `turn`: asked again, it answers
/// how that turn stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupTurn {
    /// The conversation_key the member had last. Where it has another now, a turn that is not known
    /// here is not taken: it stays `unknown`, with the present `conversation`.
    pub agent: String,
    pub group: String,
    pub no: u32,
    /// The turn's id: 16 lowercase hex digits, new and random each time.
    pub turn: String,
    /// The group's prompt.
    pub text: String,
    /// The files its text names, by the paths [`GroupFile`] answered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Starts the member's agent if it has exited; else the turn waits for it.
    #[serde(default, skip_serializing_if = "off")]
    pub starts: bool,
    /// But not one that the owner paused: only a person asks.
    #[serde(default, skip_serializing_if = "off")]
    pub unless_paused: bool,
}

request!(GroupTurn = "group_turn" => TurnRead);

/// How a turn of a member stands, and what came of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupRead {
    /// The conversation_key the member had last.
    pub agent: String,
    pub group: String,
    pub no: u32,
    pub turn: String,
    /// The `part`s of the replies the keeper has: they are left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub have: Vec<String>,
}

request!(GroupRead = "group_read" => TurnRead);

/// Takes a turn back that was not given, for good: one that has not arrived is never taken after
/// this. One that was given is interrupted while it runs, and nothing else ever is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupStop {
    /// The conversation_key the member had last.
    pub agent: String,
    pub group: String,
    pub no: u32,
    pub turn: String,
    /// Leaves one that was given alone.
    #[serde(default, skip_serializing_if = "off")]
    pub only_waiting: bool,
}

request!(GroupStop = "group_stop" => TurnStopped);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnStopped {
    pub state: StopState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StopState {
    /// It was never given and never will be.
    Cancelled,
    /// It was given, and may still run: `group_read` says how it stands.
    Given,
}

/// Writes a piece of a file for a turn that is to come, as `stage_agent_file` does for a message.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupFile {
    /// The conversation_key the member had last.
    pub agent: String,
    pub group: String,
    pub no: u32,
    pub turn: String,
    /// The piece; its `id` says nothing here.
    pub file: StageAgentFile,
}

request!(GroupFile = "group_file" => StagedAgentFile);

/// Ends a membership and takes back what waits for it. Done also where there is none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupLeave {
    pub group: String,
    pub no: u32,
}

request!(GroupLeave = "group_leave" => Done);

/// Names every group the keeper keeps: memberships of its others end, as with [`GroupLeave`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupKept {
    /// All of them, as read from its disk: empty only where it surely keeps none.
    pub groups: Vec<String>,
}

request!(GroupKept = "group_kept" => Done);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnRead {
    pub state: TurnState,
    /// Why it ended without a reply, or never went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<TurnEnd>,
    /// What it waits for, before it is given or while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<TurnWait>,
    /// When the usage limit it waits for ends, where known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_ms: Option<i64>,
    /// The conversation_key the member has now.
    pub conversation: String,
    /// Its final replies the keeper lacks, in their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<TurnReply>,
    /// There are more: ask again.
    #[serde(default, skip_serializing_if = "off")]
    pub more: bool,
    /// Something else was said to it before it answered: the answer is in its own chat alone.
    #[serde(default, skip_serializing_if = "off")]
    pub own_chat: bool,
    /// No reply of this turn can come any more.
    #[serde(default, skip_serializing_if = "off")]
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnState {
    /// This worker has no such turn: `group_turn` has not arrived.
    Unknown,
    Waiting,
    /// Handed to the harness, which has not stored it yet.
    Given,
    Running,
    /// The agent is at rest, and all it wrote was read. A background job may still bring a reply.
    Over,
    Cancelled,
    Refused,
    /// Handed over, and nobody can say what became of it. Never given again.
    MayHaveArrived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnEnd {
    Interrupted,
    Error,
    Exited,
    /// The owner began another conversation in its agent.
    Cleared,
    /// The agent could not be started.
    NotStarted,
    /// Its chat went on to another computer.
    Moved,
    /// Its chat was deleted.
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnWait {
    /// Another turn of the agent's, or what waits before this one.
    Working,
    Question,
    Approval,
    Limit,
    /// The agent runs no more.
    Exited,
    /// Its agent is in another conversation now.
    Cleared,
    /// The agent takes no input now.
    NoInput,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TurnReply {
    /// Its name in the member's chat, which stays.
    pub part: String,
    pub at_ms: i64,
    pub text: String,
    /// The text was longer.
    #[serde(default, skip_serializing_if = "off")]
    pub cut: bool,
    /// How many files it has, which are in the member's own chat.
    #[serde(default, skip_serializing_if = "none")]
    pub files: usize,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde gives a reference")]
fn none(files: &usize) -> bool {
    *files == 0
}
