//! Group chats (docs/app-protocol.md, "Group chats"): who is in one, who was asked what, and who
//! wrote a message of it. Words an app may come to know later are plain text here, so one it
//! doesn't know costs it nothing but that word.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// The owner's number in every group; a member's, or a person's, is 1 or more.
pub const GROUP_OWNER: u32 = 0;

/// What the `worker` of a group begins with that a person is in and the host keeps; the rest is the
/// group's id. Each is a log of its own, whose rows leave out what is for the owner alone.
const OF_HOST: &str = "group:";

/// The group whose rows `worker` names, where the host keeps it for this person.
pub fn group_of_host(worker: &str) -> Option<&str> {
    worker.strip_prefix(OF_HOST)
}

/// The `worker` of the log that has the groups the coordinator keeps, and nothing else.
pub const LOG_OF_GROUPS: &str = "coordinator";

/// The `worker` of the group `id`.
pub fn log_of_group(id: &str) -> String {
    format!("{OF_HOST}{id}")
}

/// The most agents in a group at once.
pub const GROUP_MOST: u32 = 8;

/// The most people in a group at once.
pub const GROUP_MOST_PEOPLE: u32 = 32;

/// A group as it is now.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicGroup {
    /// The number of who reads it here: 0 for the owner, else a person of the host, who changes
    /// nobody in it and is told of no other's asks.
    #[serde(default, skip_serializing_if = "is_owner")]
    pub you: u32,
    /// For the owner also those that left, by which their messages are named.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<GroupMember>,
    /// The people beside the owner, for the owner also those that left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<GroupPerson>,
    /// Who was asked in its newest messages, and in any older one all that waits, runs or is held.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<GroupAsk>,
    /// The sandbox its agents work in; absent for one of agents outside every sandbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// For the owner, whom the project its agents work in is shared with, by display name: they read
    /// those agents' own chats, with what the group asks them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_by: Vec<String>,
    /// Who keeps the group can't be reached: a message waits on the device, and nothing else can
    /// be done with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub away: bool,
    /// Why it is away for longer, as a sentence: it can't go to the coordinator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rests: Option<String>,
    /// Why nothing can be done with it but deleting it, as a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_use: Option<String>,
}

fn is_owner(no: &u32) -> bool {
    *no == GROUP_OWNER
}

/// A person of the host in a group.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GroupPerson {
    /// Never another's or a member's in this group.
    pub no: u32,
    /// What the group calls them.
    pub name: String,
    /// Their name in the list of people here; for the owner alone, absent for one of another computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
}

/// `group_people`'s answer: whom the owner can add to a group.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GroupPeople {
    #[serde(default)]
    pub people: Vec<GroupInvite>,
}

#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GroupInvite {
    /// As `group_add_person` names them.
    pub person: String,
    pub name: String,
}

/// A group's member, also one that left.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GroupMember {
    /// Never another's in this group.
    pub no: u32,
    /// What the group calls it.
    pub name: String,
    /// Its own chat; absent while there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// Absent for a person.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub harness: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
    /// Something asked of it waits or runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy: bool,
    /// What holds that up: `working` (on something else), `question` and `approval` (its own chat
    /// has the card), `limit`, `exited`, `cleared` or `no_input`. A person is told only `turn` (it
    /// has not begun) and `owner` (it asks its owner something).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<String>,
    /// When the usage limit it waits for ends, where known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_ms: Option<Millis>,
}

/// One member asked by one message.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GroupAsk {
    /// The place of the message in the group's chat (`InGroup::n`).
    pub row: Rev,
    /// Who asks.
    pub from: u32,
    pub member: u32,
    /// `waiting`, `held` (the owner lets it answer), `given`, `answered`, `own_chat` (it answered in
    /// its own chat alone), `unanswered`, `cancelled` or `may_have_arrived`.
    pub state: String,
    /// Why it ended without an answer: `owner` or `author` (who took it back), `stopped`, `outdated`,
    /// `left`, `lost`, `interrupted`, `error`, `exited`, `cleared`, `not_started`, `moved` or
    /// `deleted`; for a person `failed` stands for the most of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// It can be asked again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
}

/// What a message of a group says beside its words.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct InGroup {
    /// Its place in the group's chat, by which an ask names it.
    pub n: Rev,
    /// Who wrote it.
    pub by: u32,
    /// Whom it names or answers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<u32>,
    /// It was longer: the rest is in its writer's own chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// What the group calls who wrote it, for a person: they are told only who is in it now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// It answers a message from before this person came.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub re_earlier: bool,
    /// Its files that stay with the owner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withheld: Vec<GroupFile>,
    /// How many files an agent linked in it, which stay with the owner.
    #[serde(default, skip_serializing_if = "is_none")]
    pub linked: u32,
}

fn is_none(count: &u32) -> bool {
    *count == 0
}

/// A file of a group's message that this person can't open.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GroupFile {
    pub mime: String,
    pub size: Rev,
}
