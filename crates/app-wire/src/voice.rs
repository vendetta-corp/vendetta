//! Device feature flags, voice call state, and harness listings.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// What the server offers this device.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Features {
    pub personal_hub: bool,
    /// Replies can be read aloud.
    pub narration: bool,
    /// When the computer running narration is off: e.g. `"Voice runs on NAME, which is off"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narration_away: Option<String>,
    /// Replies are rewritten for listening, so clients send them whole.
    pub narration_rewrite: bool,
    /// Voice can be transcribed, which spoken marks need.
    #[serde(default)]
    pub transcription: bool,
    /// When the computer running transcription is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcription_away: Option<String>,
    /// The most voice one send carries, in seconds: one note, or all of a
    /// marked send's clips together. Clients stop recording there and send.
    pub voice_max_seconds: u32,
    /// The VAPID public key (base64url) a browser subscribes to Web Push
    /// with; absent while Web Push is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_push_key: Option<String>,
    /// This device's person is the admin.
    #[serde(default)]
    pub admin: bool,
    /// The server takes the `live` frame and shows Live Activities through
    /// APNs (`[plugins.app.apns]` set).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live_activities: bool,
    /// A voice call can start: `[plugins.app.voice]` names a provider and a
    /// brain. Only the admin's devices get it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub voice_conversation: bool,
    /// The worker still runs a binary an install has since replaced: clients
    /// show a banner asking the owner to restart it. The admin's devices only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worker_outdated: bool,
    /// The hello asked for `deflate: "stream"` and gets it: every frame after
    /// this one is binary, continuing one raw deflate stream (RFC 1951), each
    /// ending at a sync flush with its last four bytes (`00 00 ff ff`) left off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deflate_stream: bool,
    /// The server judges a `send` that comes again by its `ago_ms`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub send_age: bool,
    /// The server takes the `live_text` frame.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live_text: bool,
    /// `agents` `restart` takes `headless` (`true` without a terminal, `false` in one).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restart_headless: bool,
    /// `agents` `restart` takes `login`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restart_login: bool,
    /// Group chats can be made here: absent, an app shows nothing of them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub groups: bool,
}

/// Where a voice call is.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCallPhase {
    /// Waiting for the voice provider's side to connect.
    Connecting,
    Live,
    /// A turn is open and unanswered.
    Thinking,
    Ended,
}

/// Why a voice call ended.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCallEnd {
    /// `voice_stop`.
    Stopped,
    /// The call reached its longest.
    Limit,
    /// The device's connection dropped, or the provider's side never connected.
    Connection,
    /// The voice provider ended it or went away.
    Provider,
    /// The brain ended it or went away.
    Brain,
    /// It could not start.
    Refused,
    /// A newer `voice_start` from the owner.
    Replaced,
    /// The brain hung up when asked to.
    Hangup,
}

/// `voice_start`: opens a voice call; one at a time per owner.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VoiceCallStart {
    pub request: String,
    /// The agent's chat; absent for the Master.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// The transport kinds the client implements, most preferred first.
    pub transports: Vec<String>,
}

/// The reply to `voice_start`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VoiceCallStarted {
    pub request: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// `kind`, one of the client's `transports`, and that kind's fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<JsonObject>,
    /// When an unused transport stops working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The `voice` event: a call's phase, focus, or focused agent changed.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VoiceCall {
    pub session: String,
    pub phase: VoiceCallPhase,
    /// The focused agent's chat; absent for the Master.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// That agent's state, as in `topics`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<TopicState>,
    /// Set when `phase` is `ended`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<VoiceCallEnd>,
}

/// `voice_focus`: talk about another agent, or the Master when `topic` is absent.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VoiceCallFocus {
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
}

/// `voice_provider`, both ways: an event between the voice provider and the
/// client's transport module, as its transport kind defines it; at most 4 KiB.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VoiceCallProvider {
    pub session: String,
    pub event: JsonObject,
}

/// `voice_stop`: ends the call.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VoiceCallStop {
    pub session: String,
}

/// An agent harness as the apps show it. An id no
/// harness has shows as itself with the generic agent icon.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Harness {
    pub id: String,
    /// The one label every surface shows.
    pub name: String,
    /// Absent when it has none: the generic agent icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<HarnessLogo>,
    /// What it can do (docs/protocol.md, "Harnesses"); clients ignore ones
    /// they do not know.
    pub capabilities: Vec<String>,
    /// The efforts a launch takes, lowest first; empty for none.
    pub efforts: Vec<String>,
    /// New agents can run it.
    pub launchable: bool,
    /// Its harness is up.
    pub running: bool,
}

/// A harness's logo: blob IDs `fetch` returns, each named by its content, so
/// a client caches by ID. The SVG for browsers, a 96×96 PNG of it for the
/// rest; the dark variants for dark backgrounds, when the brand has them.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HarnessLogo {
    pub svg: String,
    pub png: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_dark: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub png_dark: Option<String>,
}

/// The `harnesses` event: the whole list, replacing the last.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Harnesses {
    pub harnesses: Vec<Harness>,
}
