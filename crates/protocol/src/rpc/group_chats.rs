//! Group chats, the owner's side (docs/protocol.md, "Group chats"): what their apps ask of whoever
//! keeps the groups. That is the worker while it is joined to no coordinator. What was said in a
//! group is read as any chat's of the message log (`chat_log_page`), under harness [`HARNESS`] and
//! the group's id as its conversation.

use super::{
    Request,
    group_people::GroupAddPerson,
    groups::Place,
    off,
    people::{StageAgentFile, StagedAgentFile},
    request,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub use super::groups::{TurnEnd, TurnWait};

/// The harness of a group's chat in the message log. No plugin can have this name.
pub const HARNESS: &str = "group";

/// How much of a file goes at once: well within a call's time on a link of 256 kbit/s.
pub const GROUP_PIECE: usize = 256 * 1024;

/// The owner's calls: nobody but them, and the app for them, makes any.
pub const OWNERS: [&str; 13] = [
    GroupList::METHOD,
    GroupCreate::METHOD,
    GroupDelete::METHOD,
    GroupAdd::METHOD,
    GroupAddPerson::METHOD,
    GroupRemove::METHOD,
    GroupRename::METHOD,
    GroupMute::METHOD,
    GroupAttach::METHOD,
    GroupSend::METHOD,
    GroupInterrupt::METHOD,
    GroupAskAgain::METHOD,
    GroupCancelAsk::METHOD,
];

/// Whether `id` can be a group's: 16 lowercase hex digits.
pub fn is_group_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Every group kept here.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupList {}

request!(GroupList = "group_list" => GroupChats);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupChats {
    pub groups: Vec<GroupChat>,
    /// The coordinator's are missing: its group chats are switched off, or it needs an update. One
    /// that is not listed may be there all the same.
    #[serde(default, skip_serializing_if = "super::off")]
    pub partial: bool,
}

/// A group as it is now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupChat {
    pub id: String,
    pub title: String,
    pub created_ms: i64,
    /// The owner is alerted of nothing in it, and nothing of it counts as unread.
    #[serde(default, skip_serializing_if = "super::off")]
    pub muted: bool,
    /// Where all its agents work; none while it is out of use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// Why nothing can be done with it but deleting it. What was said stays readable while the
    /// message log is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_use: Option<OutOfUse>,
    /// Why it can't go to the coordinator that its worker joined, as a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rests: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<GroupMemberIs>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<GroupPersonIn>,
    /// Who was asked in its newest messages, and in any older one all that waits, runs or is held.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<GroupAsk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutOfUse {
    /// Its file cannot be read.
    Damaged,
    /// A later Vendetta wrote its file.
    Newer,
    /// The message log cannot be read now, or lacks what the group's file says was said.
    Log,
    /// It was being handed over to a coordinator that this worker has left since.
    HandedOver,
    /// It is on its way to the coordinator that this worker joined, and goes on there.
    Joining,
}

/// A member, also one that left: what it said stays, and so does its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupMemberIs {
    /// Its number, never another's in this group. The owner is 0.
    pub no: u32,
    pub name: String,
    /// Its conversation_key, or its process_key while it has none.
    pub agent: String,
    pub harness: String,
    #[serde(default, skip_serializing_if = "off")]
    pub left: bool,
    /// Something asked of it waits or runs.
    #[serde(default, skip_serializing_if = "off")]
    pub busy: bool,
    /// What holds that up: with `question` and `approval` the member's own card can be answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<TurnWait>,
    /// When the usage limit it waits for ends, where known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_ms: Option<i64>,
}

/// A person in it, also one that left. `group_remove` and `group_rename` take their `no`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupPersonIn {
    /// Their number, never another's or a member's in this group.
    pub no: u32,
    pub name: String,
    /// Their name on the host.
    pub person: String,
    /// The worker whose person they are; empty where that keeps the group itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub worker: String,
    #[serde(default, skip_serializing_if = "off")]
    pub left: bool,
}

/// One member asked by one message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupAsk {
    /// The number of the message in the group's chat.
    pub row: i64,
    /// Who asks: 0 is the owner.
    pub from: u32,
    pub member: u32,
    pub state: AskIs,
    /// Why it ended without an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<AskEnd>,
    /// It can be asked again: `group_ask_again`.
    #[serde(default, skip_serializing_if = "off")]
    pub again: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AskIs {
    /// Not given to the member yet: `group_cancel_ask` takes it back.
    Waiting,
    /// An agent's or a person's that waits for the owner: `group_ask_again` lets it answer.
    Held,
    /// The member has it.
    Given,
    Answered,
    /// It answered in its own chat alone.
    OwnChat,
    /// It is over, and nothing was said.
    Unanswered,
    Cancelled,
    /// Nobody can say whether it arrived. It is given to nobody again by itself.
    MayHaveArrived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AskEnd {
    /// The owner cancelled it.
    Owner,
    /// The person who wrote it took it back, or left.
    Author,
    /// The owner or a person stopped the group or the member.
    Stopped,
    /// The owner wrote something new.
    Outdated,
    Left,
    /// Its message is gone from the log.
    Lost,
    Interrupted,
    Error,
    Exited,
    /// The owner began another conversation in its agent.
    Cleared,
    /// Its agent could not be started.
    NotStarted,
    Moved,
    /// Its chat was deleted.
    Deleted,
}

impl From<TurnEnd> for AskEnd {
    fn from(end: TurnEnd) -> Self {
        match end {
            TurnEnd::Interrupted => Self::Interrupted,
            TurnEnd::Error => Self::Error,
            TurnEnd::Exited => Self::Exited,
            TurnEnd::Cleared => Self::Cleared,
            TurnEnd::NotStarted => Self::NotStarted,
            TurnEnd::Moved => Self::Moved,
            TurnEnd::Deleted => Self::Deleted,
        }
    }
}

/// An agent to be a member, and what the group calls it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupAgent {
    /// Its conversation_key, or its process_key while it has none.
    pub agent: String,
    /// Its title when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Makes a group, in the place of its first agent. Nothing is made when one of `agents` can't be a
/// member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupCreate {
    /// The new group's id, made by its app: 16 random lowercase hex digits. Asked again it is the
    /// same group.
    pub group: String,
    pub title: String,
    /// 1 to 8 agents.
    pub agents: Vec<GroupAgent>,
}

request!(GroupCreate = "group_create" => GroupChat);

/// Deletes a group and all that was said in it. Its members keep their own chats.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupDelete {
    pub group: String,
}

request!(GroupDelete = "group_delete" => super::plugins::Done);

/// Adds an agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupAdd {
    pub group: String,
    /// Its conversation_key, or its process_key while it has none.
    pub agent: String,
    /// Its title when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

request!(GroupAdd = "group_add" => GroupChat);

/// Takes a member or a person out. What they said stays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupRemove {
    pub group: String,
    pub no: u32,
}

request!(GroupRemove = "group_remove" => GroupChat);

/// Renames a member, a person, or the group itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupRename {
    pub group: String,
    /// The member or person; the group when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
    pub name: String,
}

request!(GroupRename = "group_rename" => GroupChat);

/// Mutes the group for the owner on every device and channel, or no more. A person's own mute is
/// their app's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupMute {
    pub group: String,
    pub muted: bool,
}

request!(GroupMute = "group_mute" => GroupChat);

/// Writes a piece of a file for a message that is to come, as `stage_agent_file` does: the path it
/// answers with the last piece goes into that message's `files`, and is kept a day.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupAttach {
    /// The piece; its `id` says nothing here.
    pub file: StageAgentFile,
}

request!(GroupAttach = "group_attach" => StagedAgentFile);

/// The most files of one message, and those one turn is given.
pub const MAX_FILES: usize = 20;

/// Writes a message of the owner's to a group. It asks whom it names, and whose message it answers.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupSend {
    pub group: String,
    /// The app's id of it: 1 to 64 letters, digits, `-` or `_`. Sent again it is the same message.
    pub client_id: String,
    pub text: String,
    /// The number of the message it answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub re: Option<i64>,
    /// Files that `group_attach` wrote for it, 20 at most.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl std::fmt::Debug for GroupSend {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("GroupSend")
            .field("group", &self.group)
            .field("client_id", &self.client_id)
            .field("text_bytes", &self.text.len())
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

request!(GroupSend = "group_send" => GroupSent);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GroupSent {
    /// The message's number in the group's chat. It is saved.
    pub n: i64,
}

/// Stop: cancels all that waits in a group and ends what runs, or what one member has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupInterrupt {
    pub group: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no: Option<u32>,
}

request!(GroupInterrupt = "group_interrupt" => GroupChat);

/// Lets a member answer what is held, or asks it again what it left without an answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupAskAgain {
    pub group: String,
    pub row: i64,
    pub no: u32,
}

request!(GroupAskAgain = "group_ask_again" => GroupChat);

/// Cancels one ask that waits or is held.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GroupCancelAsk {
    pub group: String,
    pub row: i64,
    pub no: u32,
}

request!(GroupCancelAsk = "group_cancel_ask" => GroupChat);
