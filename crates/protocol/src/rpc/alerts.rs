//! What alerts, timers, and Live Activities carry about who created them,
//! and `agent_key`, which tells an agent its own conversation for the
//! detached scripts it starts.

use super::Request;
use serde::{Deserialize, Serialize};

/// What created an alert or a Live Activity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    /// An agent: its chat holds the alert.
    Agent,
    /// A supervised plugin.
    Plugin,
    /// Any other process: its systemd unit or program.
    Process,
}

/// Who an alert or a Live Activity belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub kind: OriginKind,
    /// The agent's title then, the plugin's name, or the process's unit or
    /// program.
    pub name: String,
    /// The agent's conversation; only for [`OriginKind::Agent`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
}

/// The conversation of the agent among the caller and its ancestors.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentKey {}

impl Request for AgentKey {
    const METHOD: &'static str = "agent_key";
    type Reply = AgentKeyReply;
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AgentKeyReply {
    pub conversation_key: String,
}
