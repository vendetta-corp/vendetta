//! Interactive question, approval, and secret card wire types.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct QuestionOption {
    pub number: u32,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub recommended: bool,
    pub selected: bool,
    /// The button data that picks this option.
    pub data: String,
}

/// One page of a native question menu.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Question {
    /// The page's place among several questions; absent on the review page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    /// The review page lists every answer before submitting.
    pub review: bool,
    pub prompt: String,
    pub multi: bool,
    /// No options: the answer is typed.
    pub freeform: bool,
    pub options: Vec<QuestionOption>,
    /// Custom, note, done, back, submit, and cancel, in that order.
    pub actions: Vec<Button>,
    /// The custom answer and note given so far.
    pub extras: Vec<String>,
    /// Picking an option answers at once.
    pub submits_on_pick: bool,
    /// The menu takes no more answers: answered, cancelled, or resolved in the
    /// agent's terminal. Its buttons are gone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolved: bool,
    /// How it can be answered from here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answerable: Option<Answerable>,
}

/// How an approval or question can be answered from here, and why not.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Answerable {
    pub by: AnswerBy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<UnanswerableReason>,
}

impl Answerable {
    pub const NOW: Self = Self {
        by: AnswerBy::Now,
        reason: None,
    };

    pub fn message(reason: UnanswerableReason) -> Self {
        Self {
            by: AnswerBy::Message,
            reason: Some(reason),
        }
    }

    pub fn no_longer(reason: UnanswerableReason) -> Self {
        Self {
            by: AnswerBy::NoLonger,
            reason: Some(reason),
        }
    }
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnswerBy {
    /// In the agent's live session: its buttons, or a reply to the card.
    Now,
    /// Only by sending a message: the agent exited, and a message resumes
    /// its conversation.
    Message,
    /// Not at all any more.
    NoLonger,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnanswerableReason {
    /// The agent exited.
    Exited,
    /// Another process took the conversation over.
    Restarted,
    /// Vendetta restarted and lost it; one still open is asked again.
    VendettaRestarted,
    /// It closed or changed in the agent's terminal.
    Closed,
    /// It was answered already.
    Answered,
    /// Vendetta cannot reach the agent's live session.
    Unreachable,
}

/// What the owner answered to an agent's question, once the agent took it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Answered {
    /// Cancelled instead of answered.
    pub cancelled: bool,
    pub items: Vec<AnsweredItem>,
}

/// One question of an answer, as asked, with what was picked or typed.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnsweredItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub question: String,
    /// The options picked, in their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    Active,
    Done,
    Blocked,
    Abandoned,
}

/// How the owner's answer to a permission dialog ended.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    /// Allowed once: the agent makes the call again, which then runs.
    Allowed,
    Denied,
    /// Closed without an answer from here: in the terminal, or it went away.
    Closed,
}

/// What Always allow does on a permission dialog that offers it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AlwaysAllow {
    /// What is allowed from then on, and where that is saved: shown with it.
    pub says: String,
    /// What its press sends.
    pub data: String,
}

/// A provider's permission dialog, on the message holding its Allow and
/// Deny buttons: the call it asks about, and how it ended.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    /// The tool, as the provider names it: `Bash`, `Edit`.
    pub tool: String,
    /// What the call is for, in the agent's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The command, URL, pattern, or other argument it acts on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The file an edit, write, or read touches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The text an edit replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old: Option<String>,
    /// An edit's replacement, or what a write puts in the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
    /// The call's other arguments, `name: value` a line each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    /// Some of the call is not here: too long, or its harness can't say all of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// `code` is the agent's plan, in Markdown: approved, it goes on with exactly that; its
    /// rejection may carry the owner's words.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan: bool,
    /// Why the provider asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The subagent whose call asks, by its task; absent for the agent's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Only the agent's terminal can answer it: the message has no buttons.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terminal: bool,
    /// Absent while the dialog is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<ApprovalDecision>,
    /// How it can be answered from here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answerable: Option<Answerable>,
}

/// What a secret request asks for: to read items, to save a new one, a
/// value the owner types, or to confirm config's secrets or what agents may
/// do in the owner's place.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SecretAccess {
    Read,
    Save,
    Ask,
    Confirm,
}

/// Text the owner typed for a secret ask: serialized as itself, its `Debug`
/// only its length, so it never reaches a log through `{:?}`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct SecretText(pub String);

impl std::fmt::Debug for SecretText {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "SecretText({} bytes)", self.0.len())
    }
}

/// What an ask wants the owner to type.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretAsk {
    /// The agent's words, such as "GitHub 2FA code": shown as its own.
    pub label: String,
    /// The page a browser tool types it into, `https://HOST`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// One change a config confirmation applies, in the server's words.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretChange {
    pub title: String,
    pub detail: String,
}

/// What a confirmation applies: config's secrets, or what agents may do in
/// the owner's place.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretConfirm {
    /// What the card names after "asks you to confirm", in the server's words.
    pub title: String,
    pub changes: Vec<SecretChange>,
    /// An owner-only command an agent asked to run: the card says so, and allowing
    /// it is "Allowed", not "Confirmed".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub command: bool,
}

/// How long the owner's yes lasts.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SecretScope {
    /// The requesting conversation, across resumes, until deleted (7 days at most).
    Session,
    /// The one call.
    Once,
    /// Every agent of its project, for the time its choice's label names.
    Project,
    /// Every agent of its project, until the owner removes it from the allow list.
    Always,
}

/// The agent that asks, or the computers that raised the card themselves.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretRequester {
    /// The agent's title.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The container sandbox the agent runs in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// The worker the agent runs on, another than the one that shows this card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// The person whose agent it is, for a vault the admin shares.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// No agent asks: the computers whose own settings wait for the owner, one
    /// card for all with the same change; empty for one that has no name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computers: Option<Vec<String>>,
}

/// An item a read asks for, as its password manager describes it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretItem {
    /// `SCHEME://VAULT/ITEM/FIELD`.
    pub reference: String,
    /// The password manager as the owner knows it: "Proton Pass".
    pub provider: String,
    pub vault: String,
    pub title: String,
    /// `login`, `note`, `card`, `ssh_key`, `custom`, or the provider's own.
    pub kind: String,
    pub field: String,
}

/// A vault a save may go to.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretVault {
    pub id: String,
    pub name: String,
}

/// What a save writes, and where.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretSave {
    pub provider: String,
    /// The new item's title.
    pub title: String,
    /// The fields it writes, by name, such as `password`.
    pub fields: Vec<String>,
    /// The vault the agent named, by ID: the picker's first choice.
    pub vault: String,
    /// The vaults the owner may pick, the agent's first.
    pub vaults: Vec<SecretVault>,
}

/// One way to allow, as a button.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretChoice {
    pub scope: SecretScope,
    /// As the server words it: "This session", "Once", "Project, 8 h", "Always".
    pub label: String,
    pub data: String,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SecretState {
    Allowed,
    Denied,
    /// Undecided for 10 minutes.
    Expired,
    /// Decided elsewhere, in a way this card cannot tell, or ended undecided
    /// (the worker restarted).
    Closed,
}

/// How a secret request ended.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretDecision {
    pub state: SecretState,
    /// An allowed request's scope, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<SecretScope>,
    /// The vault an allowed save went to, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<String>,
}

/// An agent's request for a password manager's secret, on the message
/// holding its buttons. Never a value.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretCard {
    /// The worker's request ID.
    pub request: String,
    pub access: SecretAccess,
    pub requester: SecretRequester,
    /// What a read asks for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<SecretItem>,
    /// What a save writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save: Option<SecretSave>,
    /// What an ask wants typed: its choice's press carries `value`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<SecretAsk>,
    /// What a confirmation applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<SecretConfirm>,
    /// The agent's words, untrusted: shown as plain text, marked as its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The command it will run, cut to 200 characters; the agent's words too.
    /// Only while open: the settling edit drops it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// When it expires undecided; absent for one that waits until it is decided.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<Millis>,
    /// The ways to allow, the first the default.
    pub choices: Vec<SecretChoice>,
    /// Deny's button.
    pub deny: String,
    /// Absent while open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<SecretDecision>,
}
