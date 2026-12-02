//! Deletions: the owner's confirmed deletions, the core's journal, and the
//! auto-delete plan. A plan is the worker's own: clients hand back the one it
//! gave them, as `P` ([`Value`] unless they read it).

use super::{Request, request, requests};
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
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeletionsTransition {
    pub id: String,
    pub expected: DeletionState,
    pub next: DeletionState,
}

request!(DeletionsTransition = "deletions_transition");

/// Carries out a plan the owner confirmed for what they selected.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteSelection<P = Value> {
    pub plan: P,
}

impl<P: Serialize> Request for DeleteSelection<P> {
    const METHOD: &'static str = "delete_selection";
    type Reply = Value;
}

/// Carries out a conversation's deletion plan the owner confirmed.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteHistory<P = Value> {
    /// The plan `plan_history_deletion` gave, as it gave it.
    pub plan: P,
}

impl<P: Serialize> Request for DeleteHistory<P> {
    const METHOD: &'static str = "delete_history";
    type Reply = HistoryDeleted;
}

/// [`DeleteHistory`] carried out.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HistoryDeleted {}

/// The worker's plan for what the owner selected: the terminals to close,
/// the conversations to delete with the topics and chats bound to each, and
/// the selection's scopes, as the worker checks them again before deleting.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanSelection {
    #[serde(default)]
    pub targets: Vec<(crate::deletion::Kind, crate::pane::TerminalRef)>,
    #[serde(default)]
    pub entries: Vec<crate::history::Entry>,
    #[serde(default)]
    pub scopes: Vec<crate::deletion::SelectionScope>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PlannedSelection {
    pub plan: crate::deletion::Deletion,
    /// Where each of the plan's topics and chats lives and its name, for
    /// showing it; the plan alone goes back.
    #[serde(default)]
    pub places: Vec<(crate::TopicRef, crate::deletion::Place)>,
}

request!(PlanSelection = "plan_selection" => PlannedSelection);
