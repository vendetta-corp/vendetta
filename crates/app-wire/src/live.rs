//! A Live Activity's content and updates as they cross the wire; what the
//! limits are and how an update applies are `vendetta_kit::live`'s.

use serde::{Deserialize, Serialize};

/// The plugin UI's tones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Ask,
    Alarm,
    Ok,
    Accent,
    Muted,
}

/// What an activity shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Content {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// A short badge: "Rest", "Question".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    /// A countdown or count-up the phone runs itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer: Option<Timer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counters: Vec<Counter>,
    /// An SF Symbol name; the widget draws an unknown one as a plain square.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The accent of the island and the icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
    /// The status activity's counts; agents never set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Summary>,
    /// The status activity's open questions and approvals, the longest wait
    /// first; an approval is always among them while one waits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<Ask>,
    /// A failure to answer from the lock screen, set by the phone's own
    /// update, never by the server: shown on the activity until the next push.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// The status activity's usage: one account's weekly and 5-hour
    /// windows, or with several, each one's weekly, the Master's account
    /// first, then in the worker's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<Usage>,
    /// The chat a tap opens; messaging sets it, absent opens the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// What started the activity: the agent's title, or the plugin's or
    /// process's name. Messaging sets it; never on the status activity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// How much of one plan's limit is used: `name` as the apps write the
/// provider, `used` the apps' rounded percent, `window` in a word ("week",
/// "5h"), and when that window resets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub name: String,
    pub used: u32,
    pub window: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    pub value: u32,
    pub total: u32,
}

/// `ends` counts down to that instant; `starts` counts up from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Timer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Counter {
    pub label: String,
    pub value: String,
}

/// The fleet the status activity counts, as the Overview's lanes do.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    /// Agents that need the owner: questions, approvals, and those out of usage.
    pub needs: u32,
    pub working: u32,
    /// Of `needs`, those waiting on an approval.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub approvals: u32,
    /// Of `needs`, those out of usage.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub limited: u32,
}

pub(crate) fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AskKind {
    Question,
    Approval,
}

/// One question or approval the owner can answer from the lock screen: the
/// chat and the message holding its buttons, what it asks, and the buttons a
/// press answers with. `data` is the button's own, pressed as a question
/// card presses it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub kind: AskKind,
    pub topic: String,
    pub message: String,
    /// The agent, as its chat is titled.
    pub agent: String,
    /// The machine the agent runs on, by its short name, where it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The question, or the call an approval is for; absent without a preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// When it was asked, milliseconds: its wait counts up from there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// At most two answers: a question's options, or an approval's Allow once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<AskOption>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskOption {
    pub label: String,
    pub data: String,
}

/// The fields an update may change, and those it clears.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Update {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer: Option<Timer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counters: Option<Vec<Counter>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clear: Vec<String>,
}
