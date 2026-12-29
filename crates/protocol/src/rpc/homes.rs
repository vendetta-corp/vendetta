//! Where a conversation lives that was moved from one of the owner's computers to another: the
//! coordinator keeps it, and tells each worker of those it has, or had.

use super::request;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What a refusal starts with, of a conversation that goes on at another computer.
pub const CHAT_MOVED: &str = "chat_moved";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CopyKnown {
    CopyLacks,
    CopyUnclear,
}

/// What a refusal starts with of a move whose chat's project the coordinator can't tell: the owner
/// says which it is, as the folder a chat names proves nothing.
pub const PROJECT_UNKNOWN: &str = "project_unknown";

/// `home_move {chat, to, term, knowing?, project?}`: `chat` is to live at worker `to`.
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
    /// The id of its project, where the owner had to say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Asked for its manager: refused of a chat the owner keeps, as a deletion is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub for_manager: bool,
}

/// `home_settle {conversation, term}`: the asking worker has all of it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeSettle {
    pub conversation: String,
    pub term: i64,
}

/// `home_about {conversation, term}`, asked by the worker it moves to: what that needs besides the
/// copy itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeAbout {
    /// The project the coordinator knows the chat by; none for one in no project.
    pub project: Option<String>,
    pub title: Option<String>,
    /// The name of the computer it leaves.
    pub from: String,
}

/// `home_trouble {conversation, term, why}`: the asking worker can't go on with the move for now, and
/// tries again by itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeTrouble {
    pub conversation: String,
    pub term: i64,
    pub why: String,
}

/// `home_stands {chat}`: where the conversation `worker:ID:KEY` lives by now.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeAsked {
    pub chat: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeStands {
    /// None of one that never moved.
    pub home: Option<ChatHome>,
    /// The name of the computer it lives at, or moves to.
    pub name: String,
    /// Why the move does not go on now.
    pub trouble: Option<String>,
}

/// Whether a chat of the asked worker's own stands still, and what files its harness has of it now:
/// the coordinator asks before it notes a move.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatStands {
    /// The agent's conversation_key.
    pub agent: String,
}

request!(ChatStands = "chat_stands" => ChatStood);

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ChatStood {
    /// Whether its agent runs.
    pub runs: bool,
    /// Whether the owner keeps it: only they move it then.
    pub kept: bool,
    /// Whether a project's file says where it runs.
    pub declared: bool,
    /// Whether it is the Master's.
    pub master: bool,
    /// Its own files with something in them, without those it shares with its project's others.
    pub files: Vec<ChatFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChatFile {
    pub name: String,
    pub size: u64,
    /// When it was written last, in nanoseconds.
    pub modified: i64,
}

/// Has a chat go on at another of the owner's computers, or says where it does.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveAgent {
    /// The agent's conversation_key.
    pub agent: String,
    /// The computer's name; none only asks how it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// What the refusal said of the copy, when it is to move all the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowing: Option<CopyKnown>,
    /// The id of its project, when it was refused `project_unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

request!(MoveAgent = "move_agent" => AgentMoved);

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AgentMoved {
    pub agent: String,
    /// The computer it lives at, or moves to.
    pub computer: String,
    /// None of one that never moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<HomeState>,
    /// Why the move does not go on now; it is tried again by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}
