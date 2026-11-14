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

/// The worker's plan for what the owner selected: the terminals to close,
/// the conversations to delete with the topics and chats bound to each, and
/// the selection's scopes, as the worker checks them again before deleting.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanSelection {
    #[serde(default)]
    pub targets: Vec<(crate::deletion::Kind, crate::pane::TerminalRef)>,
    #[serde(default)]
    pub entries: Vec<crate::history::Entry>,
    #[serde(default)]
    pub scopes: Vec<crate::deletion::SelectionScope>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlannedSelection {
    pub plan: crate::deletion::Deletion,
    /// Where each of the plan's topics and chats lives and its name, for
    /// showing it; the plan alone goes back.
    #[serde(default)]
    pub places: Vec<(crate::TopicRef, crate::deletion::Place)>,
}

impl Request for PlanSelection {
    const METHOD: &'static str = "plan_selection";
    type Reply = PlannedSelection;
}
