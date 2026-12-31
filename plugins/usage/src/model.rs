//! Pure data model for the Usage plugin: provider quotas and account limits.

use serde::{Deserialize, Serialize};

/// Complete usage snapshot built from worker data and local caches.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageSnapshot {
    pub as_of_ms: i64,
    pub claude_accounts: Vec<ClaudeAccount>,
    /// This computer's Antigravity.
    pub agy: AgyUsage,
    /// Antigravity as the owner's other computers read it.
    pub agy_elsewhere: Vec<AgyReading>,
    pub codex: CodexUsage,
    pub omp_accounts: Vec<OmpAccount>,
}

/// One rate-limit window on a provider account.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LimitWindow {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of_ms: Option<i64>,
}

/// Non-reversible hash fingerprint of account/org identifiers used only for
/// matching readings on the same account; never serialized or rendered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccountKey {
    pub account_hash: Option<u128>,
    pub org_hash: Option<u128>,
}

impl AccountKey {
    /// Whether both are one account in one organization; none when they don't tell.
    pub fn same(&self, other: &Self) -> Option<bool> {
        let differ = |a: Option<u128>, b: Option<u128>| Some(a? != b?);
        match (
            differ(self.account_hash, other.account_hash),
            differ(self.org_hash, other.org_hash),
        ) {
            (Some(true), _) | (_, Some(true)) => Some(false),
            (Some(false), _) => Some(true),
            _ => None,
        }
    }
}

/// One Claude subscription's plan and limits; `source` and `person` say where it was first read,
/// for matching alone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaudeAccount {
    pub source: AccountSource,
    /// The email of its login, where it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<String>,
    #[serde(skip)]
    pub account_key: AccountKey,
    pub limits: Vec<LimitWindow>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountSource {
    #[default]
    Own,
    Coordinator,
    Person,
}

/// Antigravity (Google) quota from `agy usage --json` or `agent_info`, per model tier.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgyUsage {
    pub state: SourceState,
    /// The email of its login, where it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<String>,
    pub tiers: Vec<AgyTier>,
}

/// What one harness on another computer read of its Antigravity login.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgyReading {
    pub computer: String,
    pub harness: String,
    /// The email of its login, where it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub limits: Vec<LimitWindow>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceState {
    #[default]
    Unchecked,
    Ready,
    Unavailable,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AgyTier {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<String>,
    pub limits: Vec<LimitWindow>,
}

/// Codex / ChatGPT plan and rate limits recorded by Codex rollouts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CodexUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<String>,
    pub limits: Vec<LimitWindow>,
}

/// One provider account recorded in `omp-limits.json` or reported by a live `omp` session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OmpAccount {
    pub provider: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of_ms: Option<i64>,
    #[serde(skip)]
    pub source: Option<AccountSource>,
    #[serde(skip)]
    pub account_key: AccountKey,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<String>,
    pub limits: Vec<LimitWindow>,
}
