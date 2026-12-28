//! Deletions: the owner's confirmed deletions, the core's journal, and the
//! auto-delete plan. A plan is the worker's own: clients hand back the one it
//! gave them, as `P` ([`Value`] unless they read it).

use super::{Request, request};
use crate::DeletionState;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The core's journal of confirmed deletions. Supervised plugins only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeletionsList {
    /// Generation from an earlier `deletions_list` reply: when nothing
    /// changed since, the reply returns `unchanged: true` without `requests`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
}

request!(DeletionsList = "deletions_list" => Deletions);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Deletions {
    #[serde(default)]
    pub requests: Vec<crate::Deletion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unchanged: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Finishes a journalled deletion left `prepared`, looked up by its id.
/// Supervised plugins only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeletionsRecoverPrepared {
    pub id: String,
}

request!(DeletionsRecoverPrepared = "deletions_recover_prepared" => Recovered);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Recovered {
    pub recovered: bool,
}

/// A conversation a worker of the fleet deleted, for the plugins' chats of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeletedConversation {
    /// Its key: as its own worker names it from that worker, wrapped from the coordinator.
    pub conversation: String,
    /// The processes that ran it, as its own worker names them: one it runs
    /// under besides is of its resumption, whose chats stay.
    pub processes: Vec<String>,
}

/// Workers of the fleet deleted these conversations of their own: this worker
/// deletes its plugins' chats of them. Only the coordinator's link asks.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteBoundChats {
    pub deleted: Vec<DeletedConversation>,
    /// The coordinator runs an app: refused while it is not connected here.
    pub app: bool,
}

request!(DeleteBoundChats = "delete_bound_chats" => BoundChatsDeleted);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BoundChatsDeleted {
    /// The chats and topics deleted.
    pub topics: usize,
    /// The conversations whose chats could not be deleted now, by key.
    pub left: Vec<String>,
}

/// Said of a deletion that waits.
pub const DELETED_LATER: &str =
    "Its computer is off or can't be reached; it is deleted once that is back";

/// How far a deletion is that the owner asked for while the agent's worker was
/// off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WaitingState {
    /// Its worker is off: it can be taken back.
    Waits,
    /// Its worker was asked, and is deleting it.
    Sent,
    /// Its worker kept the conversation, and nothing of it was deleted.
    Refused,
}

/// How a Delete is refused that waited too long for another of the same conversation.
pub const DELETE_GOES_ON: &str = "Another Delete of this conversation is still going on";

/// A confirmed deletion's refusal, nothing deleted, as other chats are bound to its
/// conversations by now than were shown.
pub const CHATS_CHANGED: &str = "Topics or chats changed; review a fresh confirmation";

/// How a Delete is refused whose chat changed between its plan and its end.
pub const STOPPED_NOT_DELETED: &str = "It was stopped but not deleted; delete it again";

/// The deletion of a conversation whose worker was off when the owner asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeletionAsked {
    /// When the owner asked.
    pub asked_ms: i64,
    pub state: WaitingState,
    /// Its worker's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
    /// Why its worker kept it, once `refused`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One of [`WaitingDeletions`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaitingDeletion {
    pub conversation_key: String,
    #[serde(flatten)]
    pub deletion: DeletionAsked,
}

/// The deletions the owner asked for while the agents' workers were off, until
/// each worker confirmed its own.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListWaitingDeletions {}

request!(ListWaitingDeletions = "waiting_deletions" => WaitingDeletions);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WaitingDeletions {
    pub deletions: Vec<WaitingDeletion>,
}

/// The owner takes back a deletion that waits, or puts away one that was
/// refused.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TakeBackDeletion {
    /// The conversation's key.
    pub agent: String,
}

request!(TakeBackDeletion = "take_back_deletion" => DeletionTakenBack);

/// What `take_back_deletion` did, or why there was nothing to take back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeletionTakenBack {
    pub taken_back: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What the next auto-delete pass would delete, and why the rest stay;
/// deletes nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutoDeletePlan {}

request!(AutoDeletePlan = "auto_delete_plan" => AutoDeletion);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AutoDeletion {
    pub enabled: bool,
    /// Why `[auto_delete]` cannot be read; then nothing is planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// How long a stopped conversation stays, as configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// How long a stopped ephemeral conversation stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ephemeral_after: Option<String>,
    /// What the next pass deletes.
    #[serde(default)]
    pub delete: Vec<AutoDeleted>,
    /// What stays, and why.
    #[serde(default)]
    pub stay: Vec<AutoDeleted>,
}

/// A stopped conversation as the auto-delete plan shows it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AutoDeleted {
    pub conversation_key: String,
    pub title: String,
    pub project: String,
    pub provider: String,
    pub stopped_ms: i64,
    pub ephemeral: bool,
    /// When auto-delete deletes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletes_ms: Option<i64>,
    /// Why it stays: `next_pass`, `recent`, or what keeps it, such as `kept`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// That reason in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One exited conversation's deletion plan, for the owner to confirm.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanHistoryDeletion {
    /// Its history handle.
    pub id: String,
    /// As [`super::teams::DeleteAgent::unless_kept`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unless_kept: bool,
}

request!(PlanHistoryDeletion = "plan_history_deletion" => HistoryDeletionPlan);

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HistoryDeletionPlan {
    /// What `delete_history` takes back.
    pub plan: HistoryPlan,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub conversation_key: String,
    /// Where each topic and chat bound to it lives, and its name.
    #[serde(default)]
    pub topics: Vec<crate::deletion::Place>,
}

/// A history deletion's plan.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum HistoryPlan {
    /// A project sandbox's conversation.
    Sandbox {
        sandbox: String,
        /// The sandbox's own plan, which goes back to it as it came.
        inner: Value,
        /// This host's topics and chats bound to it.
        host: crate::deletion::Deletion,
    },
    /// A conversation of this host's.
    Here(crate::deletion::Deletion),
}

/// Moves a confirmed deletion on, if it is still in `expected`.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeletionsTransition {
    pub id: String,
    pub expected: DeletionState,
    pub next: DeletionState,
}

request!(DeletionsTransition = "deletions_transition" => super::control::Done);

/// Carries out a plan the owner confirmed for what they selected.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteSelection<P = Value> {
    pub plan: P,
}

impl<P: Serialize> Request for DeleteSelection<P> {
    const METHOD: &'static str = "delete_selection";
    type Reply = SelectionDeleted;
}

/// [`DeleteSelection`] carried out.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SelectionDeleted {
    /// As [`super::agents::Closed::continues`], of one of its conversations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<String>,
}

/// Carries out a conversation's deletion plan the owner confirmed.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteHistory<P = Value> {
    /// The plan `plan_history_deletion` gave, as it gave it.
    pub plan: P,
    /// As [`super::teams::DeleteAgent::unless_kept`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unless_kept: bool,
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
