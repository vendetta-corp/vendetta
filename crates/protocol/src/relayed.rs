//! What a harness answers that the worker passes on to clients as it is: a
//! transcript's replies, progress, and history; a conversation's usage; its
//! slash commands; a native bridge's approvals and sub-agents. The harness
//! SDK re-exports each; a change to any is a change to its contract.

use crate::{FinalReference, MessageImage};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One completed reply read from a transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<MessageImage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_reference: Option<FinalReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_run: Option<String>,
}

/// One user prompt or assistant reply from a transcript. Who sent a prompt
/// is the worker's to say, from its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryEntry {
    pub owner: bool,
    pub text: String,
    pub ts_ms: i64,
    /// Stable for the same record, so repeated reads identify it.
    pub key: u64,
    /// The agent's text between steps, not a final reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub response: bool,
    /// The agent's readable thinking, a response of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thinking: bool,
    /// A final reply's reference anchor, over all its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

pub use vendetta_app_wire::{Subagent, SubagentStatus, ToolCall};

/// What became of a prompt after its settlement, as the helper saw it.
pub use crate::rpc::plugins::Delivery;

/// A permission dialog as the Mod describes it: which call asks, the first
/// line of each string field of its input, and why Claude asks.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Approval {
    pub id: String,
    pub tool: String,
    pub input: BTreeMap<String, String>,
    /// The command, or an edit's text and replacement, a write's content,
    /// whole as far as the Mod clips them, for the owner deciding.
    #[serde(default)]
    pub full: BTreeMap<String, String>,
    pub reason: Option<String>,
}

impl Approval {
    pub fn validate(&self) -> Result<()> {
        let line = |text: &str, chars: usize| {
            text.chars().count() <= chars && !text.chars().any(|c| c.is_control())
        };
        ensure!(
            self.id.len() == 32
                && self
                    .id
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "Invalid approval id"
        );
        ensure!(
            !self.tool.is_empty() && line(&self.tool, 128),
            "Invalid approval tool"
        );
        ensure!(
            self.input.len() <= 16
                && self
                    .input
                    .iter()
                    .all(|(key, value)| !key.is_empty() && line(key, 64) && line(value, 200)),
            "Invalid approval input"
        );
        ensure!(
            self.full.iter().all(|(key, value)| {
                matches!(
                    key.as_str(),
                    "command" | "old_string" | "new_string" | "content"
                ) && value.chars().count() <= 2000
                    && !value
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
            }),
            "Invalid approval text"
        );
        ensure!(
            self.reason
                .as_deref()
                .is_none_or(|reason| line(reason, 300)),
            "Invalid approval reason"
        );
        Ok(())
    }
}

/// One conversation's model, context, usage, and plan limits. Each part is
/// absent when the harness does not record it. Only numbers and model names;
/// message text never.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Info {
    pub provider: String,
    pub supported: bool,
    /// When the newest record read was written.
    pub as_of_ms: Option<i64>,
    pub model: Option<Model>,
    pub context: Option<ContextUse>,
    pub session: Option<Session>,
    pub limits: Vec<Limit>,
    pub plan: Option<String>,
    pub credits: Option<Credits>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// Who serves the model, when the harness serves several.
    pub provider: Option<String>,
    /// That vendor as people write it, which apps show for the model.
    pub provider_name: Option<String>,
    pub effort: Option<String>,
    pub detail: Option<String>,
}

/// Tokens the conversation occupies now, and the model's window when known.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextUse {
    pub used: u64,
    pub window: Option<u64>,
}

/// Tokens of every response the transcript records, summed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// Input read uncached.
    pub input: u64,
    /// Output, reasoning included.
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `output` spent reasoning, when recorded.
    pub reasoning: Option<u64>,
    pub cost_usd: Option<f64>,
    pub responses: u64,
}

/// One rate-limit window of the account's plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub name: String,
    /// The model or feature it applies to, when not to all use.
    pub scope: Option<String>,
    pub used_percent: f64,
    pub window_minutes: Option<u64>,
    pub resets_at_ms: Option<i64>,
    /// When the harness last learned it.
    pub as_of_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Credits {
    pub balance: Option<String>,
    pub unlimited: bool,
}

/// A model the harness's own picker offers: what `--model` takes, and its
/// name as the harness shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OfferedModel {
    pub id: String,
    pub name: String,
    /// The login it runs on; absent: every login its harness runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<crate::LoginProvider>,
    /// Set when only that source of its login has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<crate::rpc::ui::LoginSource>,
}

impl OfferedModel {
    /// A model shown by its id.
    pub fn named_by_id(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            name: id.clone(),
            id,
            login: None,
            source: None,
        }
    }
}

/// One slash command as a client offers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Exactly what follows the `/`.
    pub name: String,
    pub description: String,
    /// The argument hint, when the harness has one.
    #[serde(default)]
    pub hint: Option<String>,
    /// `builtin`, `user`, `project`, `plugin`, `skill`, `mcp`, `extension`, or `prompt`.
    pub source: String,
}
