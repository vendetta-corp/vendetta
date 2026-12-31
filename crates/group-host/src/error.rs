//! Why a call of the owner's was not done. The code before the colon is the wire's.

use std::fmt;
use vendetta_groups::{NoMember, Refused};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The request itself is wrong: what of it.
    Invalid(&'static str),
    None,
    /// It is out of use: a damaged file, or a log that can't be read.
    Unusable,
    Deleted,
    /// A worker brings a group that is kept here already.
    There,
    Failed,
    NoRoom,
    TooLong,
    Full,
    AlreadyIn,
    /// No such person is on that host.
    NoPerson,
    ManyPeople,
    TooFast,
    TooManyWait,
    TooLarge,
    OtherPlace,
    NotIn,
    NoMessage,
    NotNow,
    /// This agent can be no member, and why.
    NoMember(String, NoMember),
    /// Groups are switched off where this agent runs.
    Off(String),
    /// The Vendetta there knows no groups.
    Older(String),
    /// Its worker can't say now whether this agent can be a member.
    Unreachable(String),
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        out.write_str(match self {
            Self::Invalid(what) => return write!(out, "group_invalid: {what}"),
            Self::None => "group_none: There is no such group here",
            Self::Unusable => {
                "group_unusable: This group can't be used: its file or the message log can't be read"
            }
            Self::Deleted => "group_deleted: This group was deleted",
            Self::There => "group_there: This group is kept here already",
            Self::Failed => "group_failed: That could not be saved. Try again",
            Self::NoRoom => "group_no_room: The disk is almost full: nothing new is kept",
            Self::TooLong => "group_too_long: The message is too long for a group",
            Self::Full => "group_full: A group has at most 8 agents",
            Self::AlreadyIn => "group_already_in: This one is in the group already",
            Self::NoPerson => "group_no_person: There is no such person on that computer",
            Self::ManyPeople => "group_people_full: A group has at most 32 people",
            Self::TooFast => "group_too_fast: A person writes at most 10 messages a minute",
            Self::TooManyWait => "group_too_many: At most 8 messages of a person wait, and 8 more are held",
            Self::TooLarge => {
                "group_too_large: The files of a person's message are 8 MiB together at most"
            }
            Self::OtherPlace => {
                "group_other_place: Agents in a sandbox share a group only with others of that sandbox"
            }
            Self::NotIn => "group_not_in: This one is not in the group",
            Self::NoMessage => "group_no_message: The message that this answers is not in the group",
            Self::NotNow => "group_not_now: There is nothing to change about that message now",
            Self::NoMember(agent, why) => {
                let why = match why {
                    NoMember::Shared => "shared: Another person shares it",
                    NoMember::Gone => "gone: Its chat is not there",
                    NoMember::NoTranscripts => "no_transcripts: Its messages are not kept",
                    NoMember::Place => "place: It works in another place",
                    NoMember::Computer => "computer: Its computer left",
                    NoMember::AlreadyIn => "already_in: It is in the group already",
                };
                return write!(out, "group_no_member: {agent}: {why}");
            }
            Self::Off(agent) => {
                return write!(out, "group_no_member: {agent}: off: Groups are switched off there");
            }
            Self::Older(agent) => {
                return write!(out, "group_no_member: {agent}: older: Its computer needs an update");
            }
            Self::Unreachable(agent) => {
                return write!(out, "group_unreachable: {agent} can't be asked now");
            }
        })
    }
}

impl std::error::Error for Error {}

impl From<Refused> for Error {
    fn from(why: Refused) -> Self {
        match why {
            Refused::Failed => Self::Failed,
            Refused::TooLong => Self::TooLong,
            Refused::Full => Self::Full,
            Refused::ManyPeople => Self::ManyPeople,
            Refused::TooFast => Self::TooFast,
            Refused::TooManyWait => Self::TooManyWait,
            Refused::TooLarge => Self::TooLarge,
            Refused::AlreadyIn => Self::AlreadyIn,
            Refused::OtherPlace => Self::OtherPlace,
            Refused::NotIn => Self::NotIn,
            Refused::NoMessage => Self::NoMessage,
            Refused::NotNow => Self::NotNow,
        }
    }
}

impl From<vendetta_groups::Failed> for Error {
    fn from(_: vendetta_groups::Failed) -> Self {
        Self::Failed
    }
}
