//! Deletions: the owner's confirmed deletions, the core's journal, and the
//! auto-delete plan. A plan is the worker's own: clients hand back the one it
//! gave them, as `P` ([`Value`] unless they read it).

use super::{Request, requests};
use crate::DeletionState;
use serde::{Deserialize, Serialize};
use serde_json::Value;

requests! {
    DeletionsList = "deletions_list" {};
    DeletionsRecoverPrepared = "deletions_recover_prepared" {};
    AutoDeletePlan = "auto_delete_plan" {};
    /// One exited conversation's deletion plan.
    PlanHistoryDeletion = "plan_history_deletion" {id};
}

/// Moves a confirmed deletion on, if it is still in `expected`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeletionsTransition {
    pub id: String,
    pub expected: DeletionState,
    pub next: DeletionState,
}

impl Request for DeletionsTransition {
    const METHOD: &'static str = "deletions_transition";
    type Reply = Value;
}

/// Carries out a plan the owner confirmed for what they selected.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteSelection<P = Value> {
    pub plan: P,
}

impl<P: Serialize> Request for DeleteSelection<P> {
    const METHOD: &'static str = "delete_selection";
    type Reply = Value;
}

/// Carries out a conversation's deletion plan the owner confirmed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteHistory<P = Value> {
    pub plan: P,
}

impl<P: Serialize> Request for DeleteHistory<P> {
    const METHOD: &'static str = "delete_history";
    type Reply = Value;
}

/// The topics and chats bound to each conversation, and where they live: what
/// a deletion plan the owner confirms lists beside each one.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationTopics {
    pub entries: Vec<crate::history::Entry>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BoundTopics {
    /// One list per entry, in order.
    pub topics: Vec<Vec<(crate::TopicRef, crate::deletion::Place)>>,
}

impl Request for ConversationTopics {
    const METHOD: &'static str = "conversation_topics";
    type Reply = BoundTopics;
}
