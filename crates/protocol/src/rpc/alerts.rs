//! Alerts, timers, and Live Activities: what they carry, who created them,
//! and `agent_key`, which tells an agent its own conversation for the
//! detached scripts it starts.

use super::request;
use serde::{Deserialize, Serialize};

/// What created an alert or a Live Activity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "AlertOriginKind")]
pub enum OriginKind {
    /// An agent: its chat holds the alert.
    Agent,
    /// A supervised plugin.
    Plugin,
    /// Any other process: its systemd unit or program.
    Process,
}

/// What tapping a root-chat notice opens in the apps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AlertTarget")]
pub struct Target {
    /// `"resources"`, `"project"`, or `"topic"`; unknown kinds show text without a tap.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Who an alert or a Live Activity belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AlertOrigin")]
pub struct Origin {
    pub kind: OriginKind,
    /// The agent's title then, the plugin's name, or the process's unit or
    /// program.
    pub name: String,
    /// The agent's conversation; only for [`OriginKind::Agent`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// The computer that raised it, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
    /// What tapping the notice opens in the apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
}

/// The conversation of the agent among the caller and its ancestors.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentKey {}

request!(AgentKey = "agent_key" => AgentKeyReply);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentKeyReply {
    pub conversation_key: String,
}

/// The sound an alert plays on the owner's devices.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Sound {
    #[default]
    Ping,
    Chime,
    Bell,
    Alarm,
}

/// Where an alert is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlertState {
    Pending,
    Fired,
    Cancelled,
}

/// An alert as `alerts` lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Alert {
    /// Unique and increasing in the order alerts were set, across restarts.
    pub id: u64,
    pub text: String,
    pub sound: Sound,
    /// The conversation of the agent it belongs to; `null` for the root chat.
    pub conversation_key: Option<String>,
    /// What created it; an agent's conversation is `conversation_key`.
    pub origin: Origin,
    pub set_ms: i64,
    pub at_ms: i64,
    pub state: AlertState,
    /// When it fired or was cancelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// The linked worker that holds it, for another worker's alert.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// The worker's own word, which a chat platform that sounds no alerts posts in its root chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub posted: bool,
}

/// Set an alert that sounds on the owner's app devices at `at_ms`, now when
/// absent, at most a day ahead. It belongs to the agent among the caller and
/// its ancestors, else the agent `agent` names, else the supervised plugin,
/// else the caller's process.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetAlert {
    /// One line of 1 to 300 characters.
    pub text: String,
    #[serde(default)]
    pub sound: Sound,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    /// A conversation key, for a caller no agent runs: `VENDETTA_AGENT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The computer that raised it, when another than this worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
    /// What tapping the notice opens in the apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    /// A made host's notification, taken from the coordinator alone: told as
    /// one of this worker's, to `ntfy` and the like, and no alert is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed: Option<Box<super::plugins::Notification>>,
}

request!(SetAlert = "alert" => AlertSet);

/// The alert [`SetAlert`] set.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AlertSet {
    pub id: u64,
    pub at_ms: i64,
    /// The agent's conversation whose chat holds it; `null` for the root chat.
    #[serde(default)]
    pub conversation_key: Option<String>,
    pub origin: Origin,
}

/// Every pending alert and the newest 64 that fired or were cancelled, the
/// most recently changed first; with a coordinator, every linked worker's too.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListAlerts {}

request!(ListAlerts = "alerts" => Alerts);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Alerts {
    #[serde(default)]
    pub alerts: Vec<Alert>,
}

/// Cancel a pending alert so it never sounds; one that fired or was
/// cancelled, or an unknown ID, is refused.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelAlert {
    pub id: u64,
}

request!(CancelAlert = "cancel_alert" => AlertCancelled);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AlertCancelled {
    pub id: u64,
}

/// Whether a Live Activity shows or has ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveState {
    Active,
    Ended,
}

/// A Live Activity on the owner's iPhone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LiveActivity {
    /// `agent:KEY`, `plugin:NAME`, or `root`: who may update and end it.
    pub id: String,
    /// The agent's conversation, whose chat a tap opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// What set it last; an agent's conversation is `conversation_key`.
    pub origin: Origin,
    pub content: vendetta_app_wire::live::Content,
    pub started_ms: i64,
    pub updated_ms: i64,
    pub state: LiveState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// When an ended one leaves the lock screen; absent: at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismiss_ms: Option<i64>,
    /// The linked worker that holds it, for another worker's activity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
}

/// Show the caller's Live Activity: `content` starts or replaces it, `update`
/// changes the one showing. The caller is found as for [`SetAlert`], a live
/// agent alone by `agent`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveSet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<vendetta_app_wire::live::Content>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<vendetta_app_wire::live::Update>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

request!(LiveSet = "live_set" => LiveActivity);

/// End the caller's Live Activity, the caller found as for [`LiveSet`].
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveEnd {
    /// How long its last content stays on the lock screen, at most 4 h;
    /// absent: it leaves at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismiss_after_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

request!(LiveEnd = "live_end" => LiveActivity);

/// The Live Activities showing, then the newest 16 ended; with a
/// coordinator, every linked worker's too.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListLive {}

request!(ListLive = "live" => LiveActivities);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LiveActivities {
    #[serde(default)]
    pub activities: Vec<LiveActivity>,
}
