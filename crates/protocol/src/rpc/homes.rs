//! Where a conversation lives that was moved from one of the owner's computers to another: the
//! coordinator keeps it, and tells each worker of those it has, or had.

use serde::{Deserialize, Serialize};

/// What a refusal starts with, of a conversation that goes on at another computer.
pub const CHAT_MOVED: &str = "chat_moved";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeState {
    /// Nobody writes: its home has not said yet that it has all of it.
    Moving,
    Settled,
}

/// Both ends save it, so a field that a later one added is no error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatHome {
    /// Its key, without any computer's.
    pub conversation: String,
    /// The worker it lives at, or is moving to.
    pub home: String,
    /// One more with every move.
    pub term: i64,
    pub state: HomeState,
    /// The workers it lived at before, the last one last.
    pub past: Vec<String>,
}

impl ChatHome {
    /// Whether worker `id` had it, or is still to have it. Of any other this says nothing.
    pub fn is_not_at(&self, id: &str) -> bool {
        if self.home == id {
            return self.state == HomeState::Moving;
        }
        self.past.iter().any(|past| past == id)
    }
}

/// What the refusals of a move start with whose copy lacks something, or may: the owner is told
/// which, and may have it moved all the same.
pub const COPY_LACKS: &str = "copy_lacks";
pub const COPY_UNCLEAR: &str = "copy_unclear";

/// What the owner was told of the copy and wants moved as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyKnown {
    CopyLacks,
    CopyUnclear,
}

/// `home_move {chat, to, term, knowing?}`: `chat` is to live at worker `to`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeMove {
    /// The conversation as its computer's: `worker:ID:KEY`.
    pub chat: String,
    pub to: String,
    /// The term it has as the asker knows it, 1 of one never moved: another move since is not undone.
    pub term: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowing: Option<CopyKnown>,
}

/// `home_settle {conversation, term}`: the asking worker has all of it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeSettle {
    pub conversation: String,
    pub term: i64,
}
