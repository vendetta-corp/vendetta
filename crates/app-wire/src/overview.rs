//! Overview dashboard agents, messages, tasks, project colors, and todo progress.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OverviewAgent {
    /// An ended conversation's `conversation_key`, which `resume` takes.
    pub id: String,
    pub title: String,
    pub provider: String,
    pub project: String,
    pub state: TopicState,
    /// What it is doing or asks, when the provider says.
    pub detail: String,
    pub updated_ms: Millis,
    /// Its app chat, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub conversation_key: String,
    /// The owner keeps the conversation: auto-delete never removes it.
    pub kept: bool,
    /// It goes once idle for the server's `ephemeral_after_ms`; its
    /// `deletes_ms`, live or stopped, is when, while it stays idle.
    pub ephemeral: bool,
    /// When auto-delete will remove this stopped conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletes_ms: Option<Millis>,
    /// The project sandbox the agent runs in; absent for the host's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<AgentSandbox>,
    /// The project file that declares the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<Declared>,
    /// Another person shares this conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedFrom>,
    /// A live agent's newest prompts, replies, and in-between text, oldest
    /// first, when it has a transcript.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peek: Vec<OverviewMessage>,
    /// A live agent's todo list of its current or last turn, in its chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<TodoProgress>,
    /// The schedule that started this live agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// Muted chats are hidden in Overview unless "Show muted" is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    /// When this agent last replied or finished a turn, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reply_ms: Option<Millis>,
}

/// One message of an overview peek, as one plain paragraph.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OverviewMessage {
    /// The owner's prompt, not the agent's text.
    pub owner: bool,
    /// The agent's text between steps, not a final reply.
    pub response: bool,
    pub text: String,
    pub ts_ms: Millis,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OverviewTask {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_ms: Option<Millis>,
    pub all_day: bool,
    pub deadline: bool,
    pub overdue: bool,
}

/// Every project colour the server keeps, each live project's among them,
/// so lists colour projects with no live agent: what `project_colors` answers.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectColors {
    pub colors: Vec<ProjectColor>,
}

/// A project's own colour, as `canvas_color` set it or the server gave it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectColor {
    pub project: String,
    /// Another person's shared project: their name, which `canvas_color` takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// 0 to 11: hue `45 + 30 × color` degrees.
    pub color: u32,
}

/// How far an agent is through its current turn's todo list.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TodoProgress {
    pub done: u32,
    pub total: u32,
}
