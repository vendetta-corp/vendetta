//! Group chats (docs/app-protocol.md, "Group chats"): who is in one, who was asked what, and who
//! wrote a message of it. Words an app may come to know later are plain text here, so one it
//! doesn't know costs it nothing but that word.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// The owner's number in every group; a member's is 1 or more.
pub const GROUP_OWNER: u32 = 0;

/// The most agents in a group at once.
pub const GROUP_MOST: u32 = 8;

/// A group as it is now.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicGroup {
    /// Also those that left, by which their messages are named.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<GroupMember>,
    /// Who was asked in its newest messages, and in any older one all that waits, runs or is held.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<GroupAsk>,
    /// The sandbox its agents work in; absent for one of agents outside every sandbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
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
    pub harness: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
    /// Something asked of it waits or runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy: bool,
    /// What holds that up: `working` (on something else), `question` and `approval` (its own chat
    /// has the card), `limit`, `exited`, `cleared` or `no_input`.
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
    /// Why it ended without an answer: `owner`, `stopped`, `outdated`, `left`, `lost`,
    /// `interrupted`, `error`, `exited`, `cleared`, `not_started`, `moved` or `deleted`.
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
}
