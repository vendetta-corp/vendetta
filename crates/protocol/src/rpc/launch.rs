//! Creating and resuming agents.

use super::{off, request, requests};
use crate::Profile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

requests! {
    /// Resumes a history entry's conversation.
    ResumeAgent = "resume_agent" {id};
}

/// Where a new agent starts: a tmux Agents window, or a new terminal window.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    #[default]
    Tmux,
    Terminal,
}

/// A launch's model and effort; `None` leaves the provider's own default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Choice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl Choice {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none()
    }
}

/// Starts an agent on this worker's host or one of its machines.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateAgent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Its working directory. With `project` empty too, a chat: in Chats, in
    /// a folder Vendetta makes, named from `name`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    /// The project session whose Agents tab shows it; empty takes the cwd's
    /// git root's, or Chats outside any repository.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// The project's record (`list_projects`): with it, `cwd` may be empty,
    /// and the agent starts in its checkout on `place`, cloned there first
    /// when it can be.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_id: String,
    /// Where it runs: `host` or a machine; the project's `default_place`
    /// when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// A folder inside the checkout, relative, for a launch by `project_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
    /// The box of `[machines.boxes]` the project's own container place is
    /// made on, when this launch makes it; this computer when absent.
    #[serde(rename = "box", default, skip_serializing_if = "Option::is_none")]
    pub on_box: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_profile: Option<Profile>,
    #[serde(default)]
    pub placement: Placement,
    /// The terminal host, when not `[launch] host`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The provider's model; its default when absent, or for an agent a
    /// manager creates, `[harnesses.PROVIDER] team`'s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The provider's effort, as `model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Start a manager, briefed with its team and `task` once it takes input.
    #[serde(default, skip_serializing_if = "off")]
    pub manager: bool,
    /// The conversations the new manager manages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    /// The owner's request for the new manager.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// What the new manager's agents run with, by provider.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub team: BTreeMap<String, Choice>,
    /// A first prompt for a new agent (not a manager, whose is `task`): sent
    /// once it takes input, through `send_message`'s guards, never replayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The new conversation goes once idle for `[auto_delete] ephemeral_after`.
    #[serde(default, skip_serializing_if = "off")]
    pub ephemeral: bool,
    /// The first message names files on this computer, which a project
    /// machine's agent cannot read: refused there.
    #[serde(default, skip_serializing_if = "off")]
    pub files: bool,
    /// Photos sent with the first message, as `send_image` takes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<crate::MessageImage>,
    /// Check the first message, start the agent, and answer at once with its
    /// `process_key`, sending nothing: the caller delivers the message with
    /// [`DeliverFirst`].
    #[serde(default, skip_serializing_if = "off")]
    pub defer_prompt: bool,
    /// Check everything a launch would, start nothing, and answer
    /// `{checked: true}`.
    #[serde(default, skip_serializing_if = "off")]
    pub check_only: bool,
}

request!(CreateAgent = "create_agent");

/// One bounded wait for an agent `create_agent {defer_prompt}` started to
/// take input, then its first message sent once, through `send_message`'s
/// guards. Never retried by the worker: a caller asks again only after an
/// outcome that sent nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliverFirst {
    /// The launch receipt's `process_key`, or the conversation key a
    /// previous reply named.
    pub agent: String,
    /// The receipt's `server_key` and `pane`, which find the agent while
    /// discovery names another process in its pane.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<crate::MessageImage>,
    /// How long this call waits, at most 15000.
    pub wait_ms: u64,
}

request!(DeliverFirst = "deliver_first" => Delivered);

/// What became of one [`DeliverFirst`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FirstOutcome {
    /// The agent took the first message.
    Sent,
    /// The agent takes input, and there was no message to send.
    Ready,
    /// Still starting; nothing was sent.
    Waiting,
    /// A provider dialog in its terminal waits for the owner; nothing was sent.
    NeedsYou,
    /// Its process is gone; nothing was sent.
    Gone,
    /// It takes input but refused the message; nothing was sent.
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Delivered {
    pub outcome: FirstOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The agent's conversation, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
}
