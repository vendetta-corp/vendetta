//! What a keeper asks of a member's worker, and what that answers (docs/dev/plans/groups.md, "The
//! calls between the two halves").

use crate::{
    group::{No, Place},
    row::Words,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct Call {
    /// This call's alone in this process.
    pub id: u64,
    pub no: No,
    /// The member's conversation, by its key, as the keeper knows it.
    pub agent: String,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    Join {
        place: Place,
    },
    Leave,
    /// Gives it a turn, once under this id. A worker whose member is in another conversation than
    /// `agent` takes none that it doesn't have: it answers [`TurnState::Unknown`] and which.
    Turn {
        turn: String,
        text: Words,
        /// Starts the agent if it has exited.
        starts: bool,
    },
    Read {
        turn: String,
        /// The replies the keeper has.
        have: Vec<String>,
    },
    /// Cancels a turn that waits, also one that has not arrived, for good. One that was given is
    /// interrupted, unless this is `only_waiting`.
    Stop {
        turn: String,
        only_waiting: bool,
    },
}

#[derive(Clone, Debug)]
pub enum Answer {
    /// It is a member, and in this conversation.
    Joined {
        conversation: String,
    },
    /// It can't be one.
    Refused(NoMember),
    /// Its agent is this other member of the group, as its worker knows.
    IsMember(No),
    /// It is none any more.
    Left,
    Turn(TurnRead),
    Stop(StopState),
    /// This worker has no such member: it moved there, or was forgotten.
    NotMember,
    /// None came, or an error that says nothing of the member. Asked again at the next
    /// [`crate::Keeper::look`].
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopState {
    /// It was never given and never will be.
    Cancelled,
    /// It was given, and may still run.
    Given,
}

/// Why an agent is no member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoMember {
    /// Another person shares it.
    Shared,
    /// Its chat is deleted.
    Gone,
    NoTranscripts,
    /// It works in another place than the group.
    Place,
    /// Its computer left the coordinator.
    Computer,
    /// It is in the group already, by another conversation.
    AlreadyIn,
}

/// How a turn stands at the member's worker, and what came of it.
#[derive(Clone, Debug)]
pub struct TurnRead {
    pub state: TurnState,
    pub why: Option<TurnEnd>,
    pub waits_for: Option<TurnWait>,
    pub resets_ms: Option<i64>,
    /// The conversation the member is in now.
    pub conversation: String,
    /// The final replies the keeper lacks, in order.
    pub replies: Vec<TurnReply>,
    /// There are more: ask again.
    pub more: bool,
    /// The answer is in its own chat alone.
    pub own_chat: bool,
    /// No reply of this turn can come any more.
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnState {
    /// It has not arrived.
    Unknown,
    Waiting,
    Given,
    Running,
    Over,
    Cancelled,
    Refused,
    /// Handed over, and nobody can say what became of it.
    MayHaveArrived,
}

/// Why a turn ended without a reply, or never went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEnd {
    Interrupted,
    Error,
    Exited,
    Cleared,
    NotStarted,
    /// Its chat went on to another computer.
    Moved,
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnWait {
    Working,
    Question,
    Approval,
    Limit,
    Exited,
    /// Its agent is in another conversation now.
    Cleared,
    NoInput,
}

#[derive(Clone, Debug)]
pub struct TurnReply {
    /// Its name in the member's chat, which stays.
    pub part: String,
    pub at_ms: i64,
    pub text: Words,
    pub cut: bool,
    pub files: usize,
}
