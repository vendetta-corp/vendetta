//! A group's rows in the message log, as the keeper writes and reads them.

use crate::group::{No, OWNER, PersonIs};
use serde::{Deserialize, Serialize};
use std::fmt;

/// What somebody wrote. Its `Debug` says only how long it is, as that may reach a log line.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Words(pub String);

impl fmt::Debug for Words {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        write!(out, "{} bytes", self.0.len())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Message,
    Reply,
    Notice,
}

/// What a row is of: one of the same source is the same row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Source {
    pub id: String,
    pub part: String,
}

impl Source {
    /// A message of `from`, by the id its app gave it: each writer has ids of their own.
    pub fn send(from: No, id: &str) -> Self {
        match from {
            OWNER => Self::of(format!("send:{id}"), ""),
            // No app's id has a colon.
            from => Self::of(format!("send:{from}:{id}"), ""),
        }
    }

    /// The app's id of a message, where `from` wrote it.
    pub fn sent_as(source: &str, from: No) -> Option<&str> {
        source.strip_prefix(&Self::send(from, "").id)
    }

    /// A reply of a turn, by its name in the member's chat.
    pub fn reply(turn: &str, part: &str) -> Self {
        Self::of(format!("turn:{turn}"), part)
    }

    pub(crate) fn own_chat(turn: &str) -> Self {
        Self::of(format!("turn:{turn}:own"), "")
    }

    pub(crate) fn event(id: &str) -> Self {
        Self::of(format!("event:{id}"), "")
    }

    fn of(id: String, part: &str) -> Self {
        Self {
            id,
            part: part.to_owned(),
        }
    }
}

/// A row to append.
#[derive(Clone, Debug)]
pub struct Draft {
    pub kind: Kind,
    pub source: Source,
    pub at_ms: i64,
    pub text: Words,
    pub data: Data,
}

/// A row of the log.
#[derive(Clone, Debug)]
pub struct Row {
    pub n: i64,
    pub at_ms: i64,
    pub text: Words,
    /// Empty where it can't be read: such a row asks nobody and changes nothing.
    pub data: Data,
}

/// What a row says beside its words, as JSON in the log.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<No>,
    /// Whom it names or answers, by the names as they were when it was written down.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<No>,
    /// The row it answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub re: Option<i64>,
    /// The turn it is a reply of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    /// The reply was longer.
    #[serde(skip_serializing_if = "is_default")]
    pub cut: bool,
    /// How many files came with it.
    #[serde(skip_serializing_if = "is_default")]
    pub files: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub what: Option<Was>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub who: Option<Who>,
    /// The person who stopped it, by their name then. Such a notice is `to` the owner when it ended
    /// what they had asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

impl Data {
    /// What a notice says to the owner; none where the row is something else.
    pub fn notice(&self) -> Option<String> {
        use crate::call::NoMember;
        let who = self.who.clone().unwrap_or_default();
        let name = &who.name;
        Some(match self.what? {
            Was::Joined => format!("{name} joined"),
            Was::Left => match who.why {
                None => format!("{name} left"),
                Some(why) => {
                    let why = match why {
                        NoMember::Shared => "another person shares it",
                        NoMember::Gone => "its chat is gone",
                        NoMember::NoTranscripts => "its messages are not kept",
                        NoMember::Place => "it works in another place now",
                        NoMember::Computer => "its computer left",
                        NoMember::AlreadyIn => "it is in the group already",
                    };
                    format!("{name} left: {why}")
                }
            },
            Was::Renamed => format!("{} is now {name}", who.was),
            Was::Cleared => format!("{name} began a new conversation and reads the group anew"),
            Was::Stopped => {
                let by = self.by.as_deref().unwrap_or("You");
                let what = if name.is_empty() { "the group" } else { name };
                format!("{by} stopped {what}")
            }
            Was::OwnChat => format!("{name} answered in its own chat"),
        })
    }
}

/// What a notice tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Was {
    Joined,
    Left,
    Renamed,
    /// It went on in a new conversation and reads the group anew.
    Cleared,
    /// All of the group, or `who` alone.
    Stopped,
    /// It answered in its own chat.
    OwnChat,
}

/// The member or person a notice is about, with what the notice changes of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Who {
    pub no: No,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub agent: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub harness: String,
    /// Who a person that joined is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<PersonIs>,
    /// They read all that was said before, too.
    #[serde(skip_serializing_if = "is_default")]
    pub all: bool,
    /// Its name before.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub was: String,
    /// Why it left, unless the owner took it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<crate::call::NoMember>,
}

pub(crate) fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}
