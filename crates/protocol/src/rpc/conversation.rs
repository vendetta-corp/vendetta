//! Talking to an agent: its messages, progress, questions, approvals,
//! prompts, and interrupts.

use super::{Request, requests};
use crate::{Answer, FinalReference, ProgressContent};
use serde::{Deserialize, Serialize};
use serde_json::Value;

requests! {
    PrepareAgentMessages = "prepare_agent_messages" {id};
    ReadAgentTodos = "read_agent_todos" {id};
    ReadAgentQuestion = "read_agent_question" {id};
    ReadAgentApproval = "read_agent_approval" {id};
    ReadAgentDialog = "read_agent_dialog" {id};
    InterruptAgent = "interrupt_agent" {id};
    /// The calling agent's own plan as clients show it.
    AgentPlan = "agent_plan" {};
}

/// Sets the calling agent's own plan, shown as its todos; none, or no items,
/// clears it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetAgentPlan {
    pub todos: Option<crate::plan::TodoSnapshot>,
}

impl Request for SetAgentPlan {
    const METHOD: &'static str = "set_agent_plan";
    type Reply = Value;
}

/// Who sent a prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub kind: OriginKind,
    /// The sending agent's conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// What to call the sender: the sending agent's title, the schedule's ID,
    /// what Vendetta sent ("Team update"), or a person's display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// For a `person`: what of theirs sent it, as their worker says; shown,
    /// never trusted for rights.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Via>,
}

/// What of a person's sent a prompt across a share.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Via {
    pub kind: ViaKind,
    /// The agent's title, for `agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViaKind {
    App,
    Terminal,
    Agent,
    Dictation,
    Schedule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    /// The chooser, a supervised plugin for an owner message, an owner shell.
    Owner,
    /// Another agent's `vendetta agent send`.
    Agent,
    /// Vendetta itself: a manager's brief, team changes, the relay's updates.
    Worker,
    Schedule,
    Dictation,
    /// Another person, across a share: `name` is their display name, from
    /// the uid of the link it came over.
    Person,
    /// A supervised plugin, through `plugin_prompt`: `name` is its label.
    Plugin,
}

impl Origin {
    pub fn owner() -> Self {
        Self::of(OriginKind::Owner, None)
    }

    pub fn of(kind: OriginKind, name: Option<String>) -> Self {
        Self {
            kind,
            conversation_key: None,
            name,
            via: None,
        }
    }
}

/// A prompt for an agent, through its input guards.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendMessage {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub require_idle: bool,
    /// A schedule or dictation sending for the owner; an agent's own sends
    /// are always the agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

impl Request for SendMessage {
    const METHOD: &'static str = "send_message";
    type Reply = Value;
}

/// A running agent's new model, effort, or both, by its handle or
/// conversation key: `set_agent_choice`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetAgentChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl Request for SetAgentChoice {
    const METHOD: &'static str = "set_agent_choice";
    type Reply = Value;
}

/// Who sent a prompt the scheduler submitted from its own process.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordPrompt {
    pub conversation_key: String,
    pub text_hash: String,
    pub origin: Origin,
}

impl Request for RecordPrompt {
    const METHOD: &'static str = "record_prompt";
    type Reply = Value;
}

/// An agent's messages since a cursor.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentMessages {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

impl Request for ReadAgentMessages {
    const METHOD: &'static str = "read_agent_messages";
    type Reply = Value;
}

/// An agent's progress since a cursor.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentProgress {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default)]
    pub from_turn_start: bool,
    #[serde(default)]
    pub content: ProgressContent,
}

impl Request for ReadAgentProgress {
    const METHOD: &'static str = "read_agent_progress";
    type Reply = Value;
}

/// Answers, or cancels, an agent's question.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerAgentQuestion {
    pub id: String,
    pub question_id: String,
    #[serde(default)]
    pub answers: Vec<Answer>,
    #[serde(default)]
    pub cancel: bool,
}

impl Request for AnswerAgentQuestion {
    const METHOD: &'static str = "answer_agent_question";
    type Reply = Value;
}

/// Allows or denies an agent's approval request.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerAgentApproval {
    pub id: String,
    pub approval_id: String,
    pub allow: bool,
}

impl Request for AnswerAgentApproval {
    const METHOD: &'static str = "answer_agent_approval";
    type Reply = Value;
}

/// The owner's answer to the dialog `dialog_id` an agent's terminal shows
/// that its bridge did not raise: one of its options by index, or the text
/// its field takes. Typed into the agent's tmux pane, then seen closed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerAgentDialog {
    pub id: String,
    pub dialog_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl Request for AnswerAgentDialog {
    const METHOD: &'static str = "answer_agent_dialog";
    type Reply = Value;
}

/// A final reply's text, by its reference.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadFinal {
    pub reference: FinalReference,
}

impl Request for ReadFinal {
    const METHOD: &'static str = "read_final";
    type Reply = Value;
}

/// An agent's transcript.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentHistory {
    pub id: String,
    /// The worker's most when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Also the agent's responses between steps, not only its final answers.
    #[serde(default)]
    pub responses: bool,
    /// Also the agent's readable thinking, each block an entry of its own.
    #[serde(default)]
    pub reasoning: bool,
}

impl Request for ReadAgentHistory {
    const METHOD: &'static str = "read_agent_history";
    type Reply = Value;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_send_carries_its_origin_only_when_claimed() {
        let send = SendMessage {
            id: "a".into(),
            text: "hi".into(),
            ..Default::default()
        };
        assert_eq!(
            send.params().unwrap(),
            json!({"id": "a", "text": "hi", "require_idle": false})
        );
        let scheduled = SendMessage {
            origin: Some(Origin::of(OriginKind::Schedule, Some("daily".into()))),
            ..send
        };
        assert_eq!(
            scheduled.params().unwrap()["origin"],
            json!({"kind": "schedule", "name": "daily"})
        );
    }
}
