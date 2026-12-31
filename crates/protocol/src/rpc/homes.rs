//! Where a conversation lives that was moved from one of the owner's computers to another: the
//! coordinator keeps it, and tells each worker of those it has, or had.

use super::request;
use crate::{reach::NAMES, worker_identity, worker_key};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What a refusal starts with, of a conversation that goes on at another computer.
pub const CHAT_MOVED: &str = "chat_moved";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HomeState {
    /// Waiting for its agent to finish its turn or background work before stopping it and moving.
    Waiting,
    /// Nobody writes: its home has not said yet that it has all of it.
    Moving,
    Settled,
}

/// How a move handles a running agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MoveStop {
    /// Stop an idle agent at once; wait for a running turn, question, approval, or background work.
    #[default]
    WhenDone,
    /// Stop the agent now even if a turn or background work is running.
    Now,
}

/// What a `waiting` move is waiting for before stopping the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MoveWaiting {
    /// A turn, question, or approval is in progress.
    Turn,
    /// The turn ended, and background work (jobs or sub-agents) is still running.
    Background,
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
    /// It was deleted where it lived. This is kept until what is left at the others is gone too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// While `waiting`: stop the agent immediately even if in a turn or running background work.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub now: bool,
    /// While `waiting`: the move was asked for a manager (refuse if the owner keeps the chat).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub for_manager: bool,
}

impl ChatHome {
    /// The worker that has it now: while it waits or moves, still the one it leaves.
    pub fn place(&self) -> &str {
        let leaves = (self.state != HomeState::Settled).then(|| self.past.last());
        leaves.flatten().unwrap_or(&self.home)
    }

    /// The keys it had at the other computers it lived at.
    pub fn earlier(&self) -> impl Iterator<Item = String> {
        let others = self.past.iter().filter(|past| *past != self.place());
        others.filter_map(|past| worker_key(past, &self.conversation))
    }

    /// `key`, the conversation's as a computer's (`worker:ID:KEY`), as that of the one that has it
    /// now; none where it names that one, or a computer this says nothing of.
    pub fn present(&self, key: &str) -> Option<String> {
        let (worker, own) = worker_identity(key)?;
        let place = self.place();
        let known = self.home == worker || self.past.iter().any(|past| past == worker);
        (own == self.conversation && known && place != worker)
            .then(|| worker_key(place, own))
            .flatten()
    }

    /// Whether worker `id` had it, or is still to have it. Of any other this says nothing.
    pub fn is_not_at(&self, id: &str) -> bool {
        if self.home == id {
            return self.state != HomeState::Settled;
        }
        self.past.iter().any(|past| past == id)
    }
}

/// Has the call that gave `params` name each conversation in them as `present` says it is named now.
pub fn redirect(params: &mut Value, present: impl Fn(&str) -> Option<String>) {
    let follow = |key: &mut Value| {
        if let Some(now) = key.as_str().and_then(&present) {
            *key = Value::String(now);
        }
    };
    for name in NAMES.iter().chain(&["conversation_keys", "managed_by"]) {
        match params.get_mut(*name) {
            Some(Value::Array(keys)) => keys.iter_mut().for_each(follow),
            Some(key) => follow(key),
            None => {}
        }
    }
}

/// Has a listing's entry name those that the conversation had before too: what was made with one,
/// as a link, opens it.
pub fn note_early(entry: &mut Value, keys: impl Iterator<Item = String>) {
    if let Some(entry) = entry.as_object_mut()
        && let Some(early) = entry
            .entry("early_keys")
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
    {
        for key in keys.map(Value::String) {
            if !early.contains(&key) {
                early.push(key);
            }
        }
    }
}

/// What the refusals of a move start with whose copy lacks something, or may: the owner is told
/// which, and may have it moved all the same.
pub const COPY_LACKS: &str = "copy_lacks";
pub const COPY_UNCLEAR: &str = "copy_unclear";
/// What the refusal of a move starts with whose copy lacks the file the chat goes on from
/// ([`ChatState`]): nothing goes on without it, whatever the owner knows.
pub const COPY_CANNOT: &str = "copy_cannot";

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
    /// How to handle a running agent: `when_done` (default) or `now`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<MoveStop>,
}

/// `home_ready {conversation, term, stood}`: the computer the chat is leaving has ended its agent
/// and the move can advance from `waiting` to `moving`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeReady {
    pub conversation: String,
    pub term: i64,
    pub stood: ChatStood,
}

/// `home_waiting {conversation, term, waiting}`: updates what a `waiting` move is waiting on.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeWaiting {
    pub conversation: String,
    pub term: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<MoveWaiting>,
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
    /// What its owner set for it there; none when that can't be told.
    pub marks: Option<ChatMarks>,
    /// What its agent was started with there; none when that computer could not be asked.
    pub launch: Option<ChatLaunch>,
}

/// What a computer keeps of a chat for its owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMarks {
    /// The name they gave it.
    pub name: Option<String>,
    pub kept: bool,
    pub ephemeral: bool,
}

/// What a resume of a chat runs its agent with, beside what its computer gives each.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChatLaunch {
    /// Its model and effort, as its harness's arguments.
    pub choice: Vec<String>,
    /// It has others too, which another computer can't take over.
    pub others: bool,
    /// It runs without a terminal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub headless: bool,
    /// The login its owner picked for it as it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<super::ui::AgentLogin>,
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
    /// What a `waiting` move is waiting on: `turn` or `background`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<MoveWaiting>,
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
    /// When `runs` is true, what the agent is doing right now: none if safely idle,
    /// `turn` if in a turn, question, or approval, `background` if background work runs after a turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<MoveWaiting>,
    /// Whether the owner keeps it: only they move it then.
    pub kept: bool,
    /// Whether a project's file says where it runs.
    pub declared: bool,
    /// Whether it is the Master's.
    pub master: bool,
    /// Its own files with something in them, without those it shares with its project's others.
    pub files: Vec<ChatFile>,
    /// What it is started with when it goes on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<ChatLaunch>,
    /// What it goes on from, of a harness that doesn't go on from the transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ChatState>,
}

/// The file a chat goes on from, of a harness that keeps one beside the transcript.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChatState {
    /// Its name among the chat's files.
    pub name: String,
    /// Which form its harness wrote it in: an older harness can't read a later one.
    pub format: u64,
    /// The version of the harness there; empty when that can't be told.
    pub version: String,
    /// It is too large to be copied, so that the chat goes on nowhere else.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub too_large: bool,
}

/// Whether the asked worker can go on with a chat, asked before its agent is stopped where it is. A
/// refusal says what is to be done first.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatTakes {
    /// The chat's conversation_key.
    pub agent: String,
    /// What it goes on from, as its computer has it, or its copy; none of a harness that goes on
    /// from the transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ChatState>,
}

request!(ChatTakes = "chat_takes" => ChatTaken);

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ChatTaken {
    pub takes: bool,
}

/// A message that waited for a chat at a computer it no longer lives at, handed on by that one: it is
/// given here, once, whatever came of the answer.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TakeWaiting {
    /// The chat's conversation_key.
    pub agent: String,
    /// The id it was saved under, and is saved under here.
    pub request: String,
    /// As its agent gets it.
    pub text: String,
    /// What the worker keeps with a message that waits.
    pub kept: Value,
}

request!(TakeWaiting = "take_waiting" => WaitingTaken);

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct WaitingTaken {
    pub saved: bool,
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
    /// Only give up a move under way; when not moving, begin nothing and answer how it stands.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_moving: bool,
    /// How to handle a running agent: `when_done` (default) stops an idle agent and waits for a
    /// working one; `now` stops a working one immediately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<MoveStop>,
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
    /// What a `waiting` move is waiting on: `turn` or `background`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<MoveWaiting>,
    /// Why the move does not go on now; it is tried again by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}
