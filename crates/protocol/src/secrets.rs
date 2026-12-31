//! Secrets (docs/protocol.md, "Secrets"; docs/dev/plans/secrets.md): a
//! password manager plugin serves `secrets-SCHEME` to the worker alone; the
//! worker holds the policy, grants, approvals, and audit, and serves agents,
//! the owner, and plugins. No type here holds a value but [`SecretValue`],
//! whose `Debug` never shows it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
pub use vendetta_credentials::{DEFAULT_FIELD, SecretRef, SecretSource, service_for, valid_scheme};

/// What a provider's service name starts with; the scheme follows.
pub const SERVICE_PREFIX: &str = "secrets-";

/// Methods a provider serves, declared with `callers: []` (the worker's alone).
pub const STATUS: &str = "status";
pub const SEARCH: &str = "search";
pub const DESCRIBE: &str = "describe";
pub const REVEAL: &str = "reveal";
pub const SAVE: &str = "save";
/// `update {vault, item, fields, reason}`: rewrites fields of an item the
/// caller's plugin saved. Only a provider that keeps items per owner
/// serves it, and only for a call the worker or coordinator makes on behalf
/// of that plugin (`Caller::on_behalf` is [`on_behalf_of`]).
pub const UPDATE: &str = "update";
/// `urls {vault, item}`: the login URLs an item lists, for a fill's origin
/// check. A provider that lists none answers `secrets_failed`.
pub const URLS: &str = "urls";

/// The worker's methods.
pub const SECRET_STATUS: &str = "secret_status";
pub const SECRET_SEARCH: &str = "secret_search";
pub const SECRET_REQUEST: &str = "secret_request";
pub const SECRET_REVEAL: &str = "secret_reveal";
pub const SECRET_SAVE: &str = "secret_save";
/// `secret_save_check {vault, title, ...}`: whether a save would be taken, and
/// the owner's approval of it, before the command that mints its value runs.
pub const SECRET_SAVE_CHECK: &str = "secret_save_check";
pub const SECRET_REQUESTS: &str = "secret_requests";
pub const SECRET_DECIDE: &str = "secret_decide";
pub const SECRET_GRANTS: &str = "secret_grants";
pub const SECRET_REVOKE: &str = "secret_revoke";
pub const SECRET_AUDIT: &str = "secret_audit";
pub const SECRET_POLICY: &str = "secret_policy";
pub const SECRET_POLICY_SET: &str = "secret_policy_set";
pub const SECRET_POLICY_CONFIRM: &str = "secret_policy_confirm";
pub const SECRET_CONFIG: &str = "secret_config";
/// What a supervised plugin of the worker, or of the coordinator, calls to
/// save, update and read items of its own, and to declare the references
/// it reads (docs/protocol.md, "Plugin secrets").
pub const PLUGIN_SECRET_SAVE: &str = "plugin_secret_save";
pub const PLUGIN_SECRET_UPDATE: &str = "plugin_secret_update";
pub const PLUGIN_SECRET_READ: &str = "plugin_secret_read";
pub const PLUGIN_SECRET_REFERENCES: &str = "plugin_secret_references";
/// `secret_confirmed {reference}`: a coordinator's plugin's reference, as its
/// Master's worker confirmed it.
pub const SECRET_CONFIRMED: &str = "secret_confirmed";
/// `secret_approvals_confirmed {off}`: whether the owner confirmed that a
/// coordinator's plugins show approval cards again.
pub const SECRET_APPROVALS_CONFIRMED: &str = "secret_approvals_confirmed";
pub const SECRET_CALLER: &str = "secret_caller";
pub const SECRET_FILL: &str = "secret_fill";
/// `secret_ask {label, ...}`: a value only the owner has now, such as a 2FA
/// code, typed on the agent's card.
pub const SECRET_ASK: &str = "secret_ask";
/// `secret_confirm {...}`: an agent asks the owner to confirm config's
/// secrets on its card.
pub const SECRET_CONFIRM: &str = "secret_confirm";
/// `secret_run {method, params?, ...}`: an agent asks the owner to run an
/// owner-only method on its card, and gets the result once they approve.
pub const SECRET_RUN: &str = "secret_run";
/// The event (topic `secrets`).
pub const EVENT: &str = "secrets";

/// The largest value, in bytes: an SSH key fits.
pub const MAX_VALUE: usize = 16 * 1024;
/// References in one request, reveal, or save's fields.
pub const MAX_REFERENCES: usize = 8;
/// A reason's characters, as kept in the audit.
pub const MAX_REASON: usize = 200;
/// An ask's label's characters.
pub const MAX_LABEL: usize = 80;
/// How long an ask's answer waits for its agent's command after the owner
/// gave it.
pub const ANSWER_KEPT_MS: u64 = 5 * 60 * 1000;
/// How long a request waits for the owner before it expires.
pub const REQUEST_LIFETIME_MS: u64 = 10 * 60 * 1000;
/// How long a call waits for the owner's decision when it names no `wait_ms`,
/// and the longest it may name.
pub const DEFAULT_WAIT_MS: u64 = 90 * 1000;
pub const MAX_WAIT_MS: u64 = REQUEST_LIFETIME_MS;
/// A project grant's minutes when the decision names none, and at most.
pub const DEFAULT_PROJECT_MINUTES: u32 = 8 * 60;
pub const MAX_PROJECT_MINUTES: u32 = 7 * 24 * 60;
/// Search results at most.
pub const MAX_SEARCH: usize = 50;
/// Audit entries kept, newest first.
pub const AUDIT_KEPT: usize = 10_000;

/// A secret's value. Serialized as its text; `Debug` shows only its length,
/// so a value in a struct never reaches a log through `{:?}`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "SecretValue({} bytes)", self.0.len())
    }
}

/// An error's code, the text a `service_reply` or a worker method's error
/// starts with; the rest of the text, if any, never names a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
pub enum ErrorCode {
    /// No plugin serves `secrets-SCHEME`; the worker waited as long as it could.
    #[serde(rename = "secrets_unavailable")]
    Unavailable,
    /// The provider's vault is locked (a keyring, a desktop session).
    #[serde(rename = "secrets_locked")]
    Locked,
    /// The provider is not signed in; the owner signs in.
    #[serde(rename = "secrets_signed_out")]
    SignedOut,
    #[serde(rename = "secrets_not_found")]
    NotFound,
    /// A name matched more than one vault or item; use the provider's id.
    #[serde(rename = "secrets_ambiguous")]
    Ambiguous,
    /// The item has no such field.
    #[serde(rename = "secrets_no_field")]
    NoField,
    /// The vault takes no new items from this provider's session.
    #[serde(rename = "secrets_read_only")]
    ReadOnly,
    #[serde(rename = "secrets_too_large")]
    TooLarge,
    /// The owner said no, or the vault is not one agents see.
    #[serde(rename = "secrets_denied")]
    Denied,
    /// The owner has not decided within the call's wait; the request stays open
    /// until it expires, and a later call with its id picks the decision up.
    #[serde(rename = "secrets_pending")]
    Pending,
    /// The request expired undecided, or its grant ended.
    #[serde(rename = "secrets_expired")]
    Expired,
    /// A fill's page is not on a site the item lists.
    #[serde(rename = "secrets_origin")]
    Origin,
    /// A save named a title the vault already holds.
    #[serde(rename = "secrets_exists")]
    Exists,
    /// What the owner typed cannot be sealed to the worker whose agent asks:
    /// nothing was sent, and the request is open still.
    #[serde(rename = "secrets_unsealed")]
    Unsealed,
    /// Any other provider failure, worded without the provider's own output.
    #[serde(rename = "secrets_failed")]
    Failed,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unavailable => "secrets_unavailable",
            Self::Locked => "secrets_locked",
            Self::SignedOut => "secrets_signed_out",
            Self::NotFound => "secrets_not_found",
            Self::Ambiguous => "secrets_ambiguous",
            Self::NoField => "secrets_no_field",
            Self::ReadOnly => "secrets_read_only",
            Self::TooLarge => "secrets_too_large",
            Self::Denied => "secrets_denied",
            Self::Exists => "secrets_exists",
            Self::Pending => "secrets_pending",
            Self::Expired => "secrets_expired",
            Self::Origin => "secrets_origin",
            Self::Unsealed => "secrets_unsealed",
            Self::Failed => "secrets_failed",
        }
    }

    /// What it means, for a failure that says nothing more.
    pub fn words(self) -> &'static str {
        match self {
            Self::Unavailable => "the password manager is not running or cannot be reached",
            Self::Locked => "the password manager is locked; the owner unlocks it",
            Self::SignedOut => "the password manager is signed out; the owner signs in",
            Self::NotFound => "no such vault or item that you may use",
            Self::Ambiguous => "more than one matches that name; use the id",
            Self::NoField => "the item has no such field",
            Self::ReadOnly => "the vault takes no new items",
            Self::TooLarge => "a value is over 16 KiB",
            Self::Denied => "the owner said no",
            Self::Exists => "the vault holds that title already",
            Self::Pending => "the owner has not decided yet",
            Self::Expired => "the request ended: it expired, or was used or revoked",
            Self::Origin => "the page is not on a site the item lists",
            Self::Unsealed => "what was typed cannot be sealed to the agent's worker",
            Self::Failed => "the password manager failed; `vendetta secret status` shows its state",
        }
    }

    /// The code an error's text starts with (`CODE` or `CODE: words`).
    pub fn of(error: &str) -> Option<Self> {
        let code = error.split(':').next()?.trim();
        serde_json::from_value(serde_json::Value::String(code.to_owned())).ok()
    }
}

// ---- The provider's service ----

/// `status {}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderStatus {
    /// The provider as the owner knows it, such as "Proton Pass".
    pub name: String,
    pub state: ProviderState,
    /// The signed-in account's name, shown to the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Every vault this provider's session reaches; the worker filters.
    #[serde(default)]
    pub vaults: Vec<Vault>,
}

impl ProviderStatus {
    /// Provider `name` as a failed status read leaves it: locked or signed
    /// out when the error says so, else Error.
    pub fn failed(name: String, error: &anyhow::Error) -> Self {
        let state = match ErrorCode::of(&format!("{error:#}")) {
            Some(ErrorCode::Locked) => ProviderState::Locked,
            Some(ErrorCode::SignedOut) => ProviderState::SignedOut,
            _ => ProviderState::Error,
        };
        Self {
            name,
            state,
            account: None,
            vaults: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderState {
    Ready,
    Locked,
    SignedOut,
    /// Any other failure; the provider's own output stays in the plugin.
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vault {
    /// The provider's stable id.
    pub id: String,
    pub name: String,
    /// The session may create items in it.
    pub writable: bool,
}

/// `search {query, vaults?, limit}`: items whose title matches `query`; a
/// provider may match usernames and URLs too. Metadata only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    pub query: String,
    /// Vault ids to search; `None` searches every vault, which only the owner's
    /// calls and an `agent_vaults` of `SCHEME://*` ask for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vaults: Option<Vec<String>>,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchResult {
    pub items: Vec<Item>,
}

/// An item's metadata: never a value, never a note's text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// The provider's stable id, unique within its vault.
    pub id: String,
    pub vault: VaultName,
    pub title: String,
    /// `login`, `note`, `card`, `ssh_key`, `custom`, or the provider's own.
    pub kind: String,
    /// The fields it holds values in, by name, such as `password`.
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VaultName {
    pub id: String,
    pub name: String,
}

/// `describe {reference}`: the item a reference names and the field it reads,
/// checked to exist. `secrets_ambiguous` rather than a first match.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DescribeArgs {
    pub reference: SecretRef,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Described {
    pub item: Item,
    pub field: String,
}

/// `reveal {vault, item, field, reason}`, by ids as `describe` gave them.
/// `reason` is the provider's audit context (Proton Pass's
/// `PROTON_PASS_AGENT_REASON`), never a value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevealArgs {
    pub vault: String,
    pub item: String,
    pub field: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Revealed {
    pub value: SecretValue,
}

/// `save {vault, title, ...}`: a new item in vault `vault` (an id), values in
/// `fields`. Never updates an existing item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveArgs {
    pub vault: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
    /// Field name to value; `password` for a token.
    pub fields: BTreeMap<String, SecretValue>,
    /// Non-secret provenance: what minted it, scopes, expiry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub reason: String,
}

/// Field names a Proton Pass login keeps for itself.
const LOGIN_FIELDS: [&str; 8] = [
    "title", "note", "username", "email", "url", "urls", "totp", "totp_uri",
];

/// Whether a saved Proton Pass login takes a value in field `name`: `password`, or
/// one it does not keep for itself, with no `.` (pass-cli's section separator).
pub fn login_takes_field(name: &str) -> bool {
    !name.contains('.') && !LOGIN_FIELDS.contains(&name.to_lowercase().as_str())
}

/// Whether `name` may name a `local://` vault, whose file it names too.
pub fn valid_local_vault(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    pub item: Item,
    /// The item is there without the `note` it was to have: adding it failed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub note_missing: bool,
}

/// What a call "on behalf of" a plugin names as `Caller::on_behalf`: the
/// worker or coordinator sets it from the plugin's connection, never from
/// a request. A provider that keeps owners records it at `save`, answers
/// `reveal` of that plugin's items only to it, and `update` to it alone.
pub fn on_behalf_of(plugin: &str) -> String {
    format!("plugin:{plugin}")
}

/// `update {vault, item, fields, reason}`, by ids as `describe` gave them:
/// each named field is replaced (or added), the others are kept. Answered
/// with [`Saved`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateArgs {
    pub vault: String,
    pub item: String,
    pub fields: BTreeMap<String, SecretValue>,
    pub reason: String,
}

/// `plugin_secret_save {vault, title, fields, reason?}`: a new item in
/// `vault` (`SCHEME://VAULT`, a provider that serves `update` here), kept for
/// the calling plugin. `secrets_exists` when the vault holds the title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginSecretSaveArgs {
    pub vault: String,
    pub title: String,
    pub fields: BTreeMap<String, SecretValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginSecretSaveAnswer {
    pub reference: SecretRef,
}

/// `plugin_secret_update {reference, fields, reason?}`: an item the calling
/// plugin saved; each named field is replaced or added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginSecretUpdateArgs {
    pub reference: SecretRef,
    pub fields: BTreeMap<String, SecretValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `plugin_secret_read {reference, wait_ms?}`: a field of an item the calling
/// plugin saved, or of one it declared with `plugin_secret_references` that
/// the owner confirmed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginSecretReadArgs {
    pub reference: SecretRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
}

/// A reference a plugin reads that it did not save, and what it is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginReference {
    pub reference: SecretRef,
    /// Whose it is, as the confirmation shows it, such as `mcp:brave`.
    pub owner: String,
}

/// `plugin_secret_references {references}`: every reference the calling
/// plugin reads now, replacing what it declared before. The owner confirms
/// them with `vendetta secret confirm`, as config's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginSecretReferencesArgs {
    pub references: Vec<PluginReference>,
}

/// `secret_confirmed {reference}`: from a coordinator's plugin relayed to the
/// worker, whether the owner confirmed the reference it declared.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretConfirmedArgs {
    pub reference: SecretRef,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretConfirmedAnswer {
    pub confirmed: bool,
}

/// `secret_approvals_confirmed {off}`: from a coordinator, every plugin of
/// its own whose cards were off and are on in `coordinator.toml` again, by its
/// name there, with the id of that off. The worker has the owner confirm each,
/// in place of any it was told before, and answers which they did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApprovalsConfirmedArgs {
    pub off: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApprovalsConfirmedAnswer {
    pub confirmed: Vec<String>,
}

/// `urls {vault, item}`, by the ids `describe` gave.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UrlsArgs {
    pub vault: String,
    pub item: String,
    /// The provider's audit context, as `reveal`'s.
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ItemUrls {
    pub urls: Vec<String>,
}

// ---- The worker's methods ----

/// `secret_status {}`: each provider and the vaults the caller may use
/// (agents: those `agent_vaults` names; the owner and plugins: all).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatusAnswer {
    pub providers: Vec<ProviderSummary>,
    pub yolo: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderSummary {
    pub scheme: String,
    pub plugin: String,
    pub status: ProviderStatus,
    /// Of `status.vaults`, those agents see.
    #[serde(default)]
    pub agent_vaults: Vec<String>,
}

/// `secret_search {query, scheme?, limit?}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretSearchArgs {
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretSearchAnswer {
    pub items: Vec<Found>,
}

/// An item as the caller names it next: its reference (names, the default
/// field) and what the provider says of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Found {
    pub reference: SecretRef,
    pub item: Item,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Save,
    /// A value the owner types on the card (`secret_ask`).
    Ask,
    /// Config's secrets, confirmed on the card (`secret_confirm`).
    Confirm,
}

/// How long an owner's yes lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// One reveal or save.
    Once,
    /// The requesting conversation, across resumes, until it is deleted.
    Session,
    /// Every agent of the requester's project, for `minutes`.
    Project,
    /// An allow entry for the item and the requester's project: kept in the
    /// app's policy until the owner removes it. Reads only.
    Always,
}

/// `secret_request {references, reason?, command?, wait_ms?, request?}`: asks
/// for a read grant without any value. A save asks in `secret_save` itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretRequestArgs {
    pub references: Vec<SecretRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    // The command `vendetta secret exec` runs, shown on the card, never kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    // How long to wait for the owner, at most [`MAX_WAIT_MS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    // A request this caller made before, to wait on again rather than ask anew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretRequestAnswer {
    pub state: RequestState,
    /// The open request's id, while `pending`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// What covers the call: a grant's id, or how no grant was needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted: Option<GrantedBy>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    Granted,
    Pending,
    Denied,
    Expired,
}

/// What let a call through: an owner's grant, an allow entry, the YOLO
/// switch, the owner calling, or the owner's config.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "by", rename_all = "snake_case", deny_unknown_fields)]
pub enum GrantedBy {
    Grant {
        grant: String,
    },
    Allow,
    Yolo,
    Owner,
    /// The owner's terminal read a vault agents do not see with `any_vault`.
    AnyVault,
    Config,
}

impl GrantedBy {
    /// One grant alone.
    pub fn grant(grant: impl Into<String>) -> Self {
        Self::Grant {
            grant: grant.into(),
        }
    }
}

/// `secret_reveal {references, ...}`: `secret_request`'s arguments; the
/// values once granted. Only `vendetta secret exec` calls it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretRevealArgs {
    pub references: Vec<SecretRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    // The owner's terminal only: read a vault agents do not see without a
    // card, audited as `any_vault`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub any_vault: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretRevealAnswer {
    pub values: Vec<RevealedValue>,
    pub granted: GrantedBy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevealedValue {
    pub reference: SecretRef,
    pub value: SecretValue,
}

/// `secret_caller {}`: a token naming the calling agent's process, which a
/// filler (`[secrets] fillers`) hands back in `secret_fill`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CallerAnswer {
    pub token: String,
}

/// `secret_fill {caller, reference | ask, origin, ...}`: one value for a
/// filler to type into the page at `origin` for the agent `caller` names:
/// an item's, under that agent's grants, once `origin` is on a site the item
/// lists; or one the owner types on a card labelled `ask`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretFillArgs {
    pub caller: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<SecretRef>,
    /// An ask's label, in place of `reference`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    /// The page's URL or origin; only its scheme and host are used.
    pub origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretFillAnswer {
    pub value: SecretValue,
    pub granted: GrantedBy,
}

/// `secret_ask {label, reason?, command?, wait_ms?, request?}`: a value the
/// owner types on the agent's card, for one command. Never granted without
/// the owner; given once, then gone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretAskArgs {
    // What the owner is asked for, such as "GitHub 2FA code": the agent's
    // words, at most [`MAX_LABEL`] characters.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    // The command `vendetta secret ask` runs, shown on the card, never kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    // An earlier ask of this caller's, to pick up its answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretAskAnswer {
    pub value: SecretValue,
}

/// `secret_confirm {subject?, wait_ms?, request?}`: an agent asks the owner to
/// confirm config's secrets, or `[owner] agents_may`, as they wait now; answered as `secret_request` is,
/// `granted` with no `request` when nothing waits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretConfirmArgs {
    // What to confirm: config's secrets unless it says otherwise.
    #[serde(default, skip_serializing_if = "ConfirmSubject::is_secrets")]
    pub subject: ConfirmSubject,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// `secret_run {method, params?, wait_ms?, request?}`: an agent asks the
/// owner to run an owner-only method with these arguments. Its card shows
/// both; the method runs, once, only when the owner allows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretRunArgs {
    pub method: String,
    /// The method's arguments, an object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    // An earlier run's request, with the same `method` and `params`, to pick up its answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// `secret_run`'s answer: the card's state, and the method's result once it ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretRunAnswer {
    pub state: RequestState,
    /// The card's request id, whatever its state: to pick the answer up again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// What the method answered, `granted` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
}

/// What a failed `secret_save`'s error ends with when the worker still holds
/// the value: the request to save it with follows.
pub const KEPT: &str = "the value waits 10 minutes in the worker's memory as request ";

/// `secret_save {vault, title, fields, ...}`: a new item. The values stay in
/// the worker's memory while the owner decides or after a failure, never on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretSaveArgs {
    // Absent: the one provider with that vault.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    /// A vault name or id.
    pub vault: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
    pub fields: BTreeMap<String, SecretValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    // Only keep the values, as after a failed save.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hold: bool,
}

/// `secret_save`'s, with the fields' names alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretSaveCheckArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    pub vault: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
    pub fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    // Ask the owner now if the save needs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ask: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretSaveCheckAnswer {
    pub scheme: String,
    pub vault: VaultName,
    // The worker holds `request`'s values already.
    pub held: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretSaveAnswer {
    pub reference: SecretRef,
    pub item: Item,
    pub granted: GrantedBy,
    /// As [`Saved::note_missing`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub note_missing: bool,
}

/// An open request, as approval cards show it (`secret_requests {}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretRequest {
    pub id: String,
    pub access: Access,
    pub at_ms: u64,
    pub expires_ms: u64,
    pub requester: Actor,
    /// What a read asks for, as the provider described it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<RequestedItem>,
    /// Where a save goes and the names of the fields it writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save: Option<SaveTarget>,
    /// What an ask wants the owner to type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<AskTarget>,
    /// What a confirmation applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<ConfirmTarget>,
    /// The agent's words, untrusted, shown as text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The command it will run, cut to 200 characters; memory only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The choices the card offers, the first the default.
    pub scopes: Vec<Scope>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestedItem {
    pub reference: SecretRef,
    pub provider: String,
    pub vault: String,
    pub title: String,
    pub kind: String,
    pub field: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveTarget {
    pub provider: String,
    pub scheme: String,
    /// The vault the agent named.
    pub vault: VaultName,
    pub title: String,
    pub fields: Vec<String>,
    /// The vaults the owner may pick instead: those agents see that the
    /// provider's session writes, the agent's first.
    pub vaults: Vec<VaultName>,
}

/// An ask: its label, the agent's words, and for a fill the page it goes to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskTarget {
    pub label: String,
    /// A fill's page, `SCHEME://HOST[:PORT]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// What a confirmation card confirms.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmSubject {
    /// Config's `[secrets]`, its `{ secret }` references, and new providers.
    #[default]
    Secrets,
    /// `[owner] agents_may`, what agents may do in the owner's place, and the
    /// coordinator's changed launch settings.
    OwnerAgents,
    /// One owner-only method an agent asked to run (`secret_run`), with the
    /// arguments it asked for.
    Command,
}

impl ConfirmSubject {
    pub fn is_secrets(&self) -> bool {
        *self == Self::Secrets
    }

    /// What the card names, after "asks you to confirm".
    pub fn title(self) -> &'static str {
        match self {
            Self::Secrets => "config's secrets",
            Self::OwnerAgents => "what agents may do",
            Self::Command => "a command only you may run",
        }
    }
}

/// What waits as `hash` names it, each change a line, in the worker's words:
/// for config's secrets, what `vendetta secret confirm` lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfirmTarget {
    #[serde(default, skip_serializing_if = "ConfirmSubject::is_secrets")]
    pub subject: ConfirmSubject,
    /// What the card names: `subject`'s title.
    pub title: String,
    pub hash: String,
    pub changes: Vec<ConfigChange>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigChange {
    pub title: String,
    pub detail: String,
}

/// Who asked or acted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Actor {
    Agent(AgentRef),
    /// A plugin reading a reference in its own config table at `path`.
    Plugin {
        name: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        path: Vec<String>,
    },
    Owner,
    /// The worker itself, for what waits in its own settings: no call makes
    /// one. A list of every worker's names it, and the others whose card
    /// shows the very same.
    Worker {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<AlsoOn>,
    },
}

impl Actor {
    /// The workers whose own settings a card waits in, by name, each one of
    /// them: none for one alone that has no name.
    pub fn computers(&self) -> Vec<String> {
        let Actor::Worker { name, also } = self else {
            return Vec::new();
        };
        let named = name.clone().filter(|name| !name.trim().is_empty());
        let own = named.or_else(|| (!also.is_empty()).then(|| "this computer".to_owned()));
        let others = also.iter().map(|other| other.name.clone());
        own.into_iter().chain(others).collect()
    }
}

/// Another worker one card stands for, and that worker's own request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlsoOn {
    pub request: String,
    pub name: String,
}

/// When a request that stays until it is decided would end: year 9999.
pub const UNTIL_DECIDED_MS: u64 = 253_402_300_799_000;

/// What names `changes`, word for word.
pub fn changes_hash(changes: &[ConfigChange]) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for change in changes {
        for text in [&change.title, &change.detail] {
            digest.update((text.len() as u64).to_le_bytes());
            digest.update(text);
        }
    }
    format!("{:x}", digest.finalize())
}

/// The id of the request a worker raises itself for what `hash` names
/// ([`changes_hash`]): a yes to it counts for those words alone.
pub fn raised_request_id(hash: &str) -> String {
    format!("r-{}", hash.get(..16).unwrap_or(hash))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentRef {
    pub conversation_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The container sandbox it runs in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    /// The person whose agent it is, on the admin's worker for a shared vault.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// The name of the worker it runs on, when that is another than the one asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
}

/// Whether `id` is one a worker gives its own requests: `r-` and 16 hex digits.
pub fn valid_request_id(id: &str) -> bool {
    id.strip_prefix("r-").is_some_and(|hex| {
        hex.len() == 16 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// `secret_requests {request?}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestsArgs {
    /// This one alone, if it is open: for one of this worker's own, no other
    /// worker is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// `secret_decide {request, allow, scope?, minutes?}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecideArgs {
    pub request: String,
    pub allow: bool,
    // One of the request's `scopes`; its first when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    // A `project` grant's minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    // A save's vault, by id, one of its `save.vaults`; the agent's when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<String>,
    // An ask's answer, which allowing one needs; nothing else takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<SecretValue>,
    // The other workers' requests the card showed itself to stand for
    // (`requester.also`): each is decided the same, by its own worker.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
}

/// What one of the owner's workers adds as `passed` to the `secret_requests` and
/// `secret_decide` it asks of another over the coordinator's link, and nobody else.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Passed {
    /// The plugin that asks there: the rules of the worker asked for one of its
    /// name hold. None: the owner's terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PassedPlugin>,
    /// An ask's `value`, sealed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sealed: Option<SealedAnswer>,
}

/// A plugin with `approves_secrets`, as its worker knows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PassedPlugin {
    pub name: String,
    /// It is the app plugin.
    pub apps: bool,
}

/// An ask's answer on its way to the worker that asks: only it can open it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SealedAnswer {
    /// The answer under a key made for it, base64.
    pub data: String,
    /// That key, sealed to the worker, base64.
    pub key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecideAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
    // With `also`: the workers that did not take the decision, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missed: Vec<Missed>,
}

/// A worker a decision for several did not reach.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Missed {
    pub request: String,
    pub why: String,
}

/// An owner's yes that outlives one call, kept in `secrets/grants.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub id: String,
    pub subject: Subject,
    pub access: Access,
    pub scope: Scope,
    pub items: Vec<GrantItem>,
    pub created_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<u64>,
    /// The request it answered.
    pub request: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Subject {
    Conversation {
        key: String,
    },
    Project {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        person: Option<String>,
    },
}

/// A read grant names an item and field; a save grant only a vault.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GrantItem {
    pub scheme: String,
    pub vault_id: String,
    pub vault: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GrantsAnswer {
    pub grants: Vec<Grant>,
}

/// What `secret_requests {}` answers: the open requests, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestsAnswer {
    pub requests: Vec<SecretRequest>,
    /// The other workers that did not answer: a request of theirs may be open
    /// still.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unanswered: Vec<SilentWorker>,
    /// Why this caller is given no other worker's requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withheld: Option<String>,
}

impl RequestsAnswer {
    /// The worker that did not answer, when `request` is one of its.
    pub fn silent(&self, request: &str) -> Option<&SilentWorker> {
        let (worker, _) = crate::prompt_worker(request)?;
        self.unanswered.iter().find(|silent| silent.id == worker)
    }
}

/// Another worker that did not answer, and why, in the owner's words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SilentWorker {
    pub id: String,
    pub name: String,
    pub why: String,
    /// It, or the coordinator, was asked and did not answer: ask again later.
    /// One that was not linked is told of by an event once it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
}

/// What a method that only acts answers: `secret_revoke`,
/// `secret_policy_set`, and `secret_policy_confirm`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DoneAnswer {}

/// `secret_revoke {grant}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevokeArgs {
    pub grant: String,
}

/// One line of `secrets/audit.jsonl`: who, what, when, how, never a value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuditEntry {
    /// Rises by one per entry.
    pub seq: u64,
    pub at_ms: u64,
    pub action: AuditAction,
    pub actor: Actor,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<AuditItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted: Option<GrantedBy>,
    /// The other grants a read of several items relied on. Only this worker's audit has
    /// them: what goes to another side names one grant.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// The program `exec` ran (its file name alone, never its arguments).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// A fill's page, as `SCHEME://HOST[:PORT]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// `ask` or `confirm` for those requests and their decisions and use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
    /// An ask's label, the agent's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The person whose call used a vault the admin shares, on the admin's
    /// audit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// `ok`, or the error's code; `sent` for an answer on its way to a sandbox, whose
    /// outcome is an entry of its own.
    pub outcome: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditAction {
    Reveal,
    Save,
    Request,
    Allow,
    Deny,
    Expire,
    Revoke,
    Policy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuditItem {
    pub scheme: String,
    pub vault: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

/// `secret_audit {before?, limit?}`: newest first, entries with `seq` below
/// `before`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuditArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuditAnswer {
    pub entries: Vec<AuditEntry>,
    pub more: bool,
}

/// What agents may see and use without asking: config's `[secrets]`, and the
/// same shape set from the apps (`secret_policy_set`). The two add up.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    /// Every request granted without asking; still audited, still never shown.
    #[serde(default)]
    pub yolo: bool,
    /// Vaults agents see, search, and may ask for: `SCHEME://VAULT` or
    /// `SCHEME://*`. None by default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_vaults: Vec<VaultSelector>,
    /// Of those, vaults agents save new items into without asking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub save_vaults: Vec<VaultSelector>,
    /// Items agents read without asking.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<AllowEntry>,
    /// Approval cards by messaging platform (`telegram`, `discord`): `false`
    /// turns that platform's off. Off in config's or the apps' part, or in the
    /// platform's own `secret_approvals`, wins.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub approvals: BTreeMap<String, bool>,
    /// systemd user units whose processes may call `secret_fill`, such as
    /// `brave-mcp.service`; on macOS, launchd job labels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fillers: Vec<String>,
}

/// An item agents read without asking: every field, or the one its reference
/// names; in every project, or those listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AllowEntry {
    pub item: SecretRef,
    /// The projects whose agents read it without asking; every project when left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
}

/// `SCHEME://VAULT`, or `SCHEME://*` for every vault of the provider.
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
pub struct VaultSelector {
    pub scheme: String,
    /// `None` for every vault.
    pub vault: Option<String>,
}

impl VaultSelector {
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let (scheme, vault) = text
            .split_once("://")
            .ok_or_else(|| anyhow::anyhow!("A vault is SCHEME://VAULT or SCHEME://*"))?;
        anyhow::ensure!(valid_scheme(scheme), "Invalid secret provider scheme");
        if vault == "*" {
            return Ok(Self {
                scheme: scheme.to_owned(),
                vault: None,
            });
        }
        anyhow::ensure!(
            !vault.contains('/'),
            "A vault is SCHEME://VAULT or SCHEME://*"
        );
        // A vault name is checked as a reference's is: decoded, bounded.
        let reference = SecretRef::parse(&format!("{scheme}://{vault}/-"))?;
        Ok(Self {
            scheme: scheme.to_owned(),
            vault: Some(reference.vault().to_owned()),
        })
    }

    /// Its text, when a reference can hold its vault: a provider may name one
    /// longer than that, or with control characters.
    pub fn written(&self) -> Option<String> {
        match &self.vault {
            None => Some(format!("{}://*", self.scheme)),
            // A vault named `*` is written so it never reads as every vault.
            Some(vault) if vault == "*" => Some(format!("{}://%2A", self.scheme)),
            Some(vault) => {
                let reference = SecretRef::new(&self.scheme, vault, "-", None).ok()?;
                reference.to_string().strip_suffix("/-").map(str::to_owned)
            }
        }
    }
}

/// Fails, so `to_string` panics, on a vault that was not parsed and has no
/// [`VaultSelector::written`] form: ask for that one instead.
impl fmt::Display for VaultSelector {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&self.written().ok_or(fmt::Error)?)
    }
}

impl TryFrom<String> for VaultSelector {
    type Error = anyhow::Error;

    fn try_from(text: String) -> anyhow::Result<Self> {
        Self::parse(&text)
    }
}

impl From<VaultSelector> for String {
    fn from(selector: VaultSelector) -> Self {
        selector.to_string()
    }
}

/// `secret_policy {}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyView {
    /// What applies now: the confirmed config's and the app's together.
    pub effective: Policy,
    /// Config's `[secrets]` as last confirmed by the owner.
    pub config: Policy,
    /// What the apps set (`secrets/policy.json`).
    pub app: Policy,
    /// The config as it reads now, when its `[secrets]` loosens the confirmed
    /// one or it names a `{ secret }` reference the confirmed one did not:
    /// waits for `secret_policy_confirm`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_pending: Option<PendingConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PendingConfig {
    pub hash: String,
    pub policy: Policy,
    /// Every `{ secret = REF }` in the config as it reads now; those not in
    /// the confirmed config are `new`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<ConfigReference>,
    /// Providers serving a scheme now that the owner has not confirmed:
    /// any but Vendetta's own Proton Pass plugin (`pass`), run as shipped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<ProviderClaim>,
}

/// A `{ secret = REF }` at `path` in `[plugins.PLUGIN]`, with the
/// `command` that table runs, confirmed together: a changed command needs
/// confirming again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigReference {
    pub plugin: String,
    pub path: Vec<String>,
    pub reference: SecretRef,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    #[serde(default)]
    pub new: bool,
}

/// A plugin serving `secrets-SCHEME`, with the command its table runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderClaim {
    pub scheme: String,
    pub plugin: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
}

/// `secret_policy_set {policy}`: replaces the app's part.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicySetArgs {
    pub policy: Policy,
}

/// `secret_policy_confirm {hash}`: applies config's `[secrets]` and its
/// `{ secret }` references as `config_pending` showed them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyConfirmArgs {
    pub hash: String,
}

/// `secret_config {reference}`: the value of a `{ secret = REF }` that the
/// calling plugin's own `[plugins.NAME]` table names, at a path the owner
/// confirmed it at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigSecretArgs {
    pub reference: SecretRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigSecretAnswer {
    pub value: SecretValue,
}

/// The `secrets` event: what to read again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretsEvent {
    pub changed: Vec<Changed>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Changed {
    /// `secret_requests`.
    Requests,
    /// `secret_grants`.
    Grants,
    /// `secret_audit`.
    Audit,
    /// `secret_policy`.
    Policy,
    /// `secret_status`.
    Providers,
}

#[cfg(test)]
mod tests;
