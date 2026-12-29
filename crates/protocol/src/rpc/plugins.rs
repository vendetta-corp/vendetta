//! Plugin supervision, services, alerts, notifications, and Live Activities: the methods the control server answers for supervised plugins and the owner (`src/control/server.rs`).
//! Alerts and Live Activities themselves are in [`super::alerts`].

use super::{alerts, off, request};
use crate::schema::{Typed, typed};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, time::Duration};

/// This group's typed methods, as `crate::schema::typed::<T>()`.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![
        typed::<ListActions>(),
        typed::<SetActions>(),
        typed::<HoldAlerts>(),
        typed::<ReportHealth>(),
        typed::<ReportDictation>(),
        typed::<ReadDictation>(),
        typed::<ReportShown>(),
        typed::<SetHarness>(),
        typed::<SetProviders>(),
        typed::<ProviderInherits>(),
        typed::<ProviderTargets>(),
        typed::<SetServices>(),
        typed::<ListServices>(),
        typed::<PluginOffers>(),
        typed::<CallService>(),
        typed::<TakeServiceCall>(),
        typed::<ReplyServiceCall>(),
        typed::<RaiseEvent>(),
        typed::<UpsertSchedule>(),
        typed::<RemoveSchedule>(),
        typed::<PluginCall>(),
        typed::<PluginPrompt>(),
        typed::<ListNotifications>(),
        typed::<DeliverNotifications>(),
        typed::<NotificationDelivered>(),
        typed::<TestNotification>(),
        typed::<ConfigReload>(),
        typed::<alerts::SetAlert>(),
        typed::<alerts::ListAlerts>(),
        typed::<alerts::CancelAlert>(),
        typed::<alerts::ListLive>(),
        typed::<alerts::LiveSet>(),
        typed::<alerts::LiveEnd>(),
        typed::<ListPrompts>(),
        typed::<CommandModeDevices>(),
        typed::<SendImage>(),
    ]
}

/// The answer of a method that answers nothing but that it was done: `{}`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Done {}

/// Every action offered for desktop-wide keys, the worker's own first.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListActions {}

request!(ListActions = "actions" => Actions);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Actions {
    #[serde(default)]
    pub actions: Vec<OfferedAction>,
}

/// An action and who offers it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OfferedAction {
    /// The plugin that offers it; `vendetta` for the worker's own.
    pub plugin: String,
    pub name: String,
    pub run: Vec<String>,
    pub description: String,
}

/// What this plugin can do for desktop-wide keys, replacing what it offered
/// before; they end with its connection. `[]` offers none.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetActions {
    /// Up to 32.
    pub actions: Vec<crate::Action>,
}

request!(SetActions = "set_actions" => Done);

/// This plugin shows agents' replies: while its connection lasts, each
/// agent's alert waits until it reports that agent's chat shown.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HoldAlerts {}

request!(HoldAlerts = "hold_alerts" => Done);

/// This plugin's health, shown by `vendetta notify status`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportHealth {
    /// `starting`, `running`, or `unavailable`.
    pub state: String,
}

request!(ReportHealth = "report_health" => Done);

/// What the running dictation shows, kept until this plugin reports another
/// or its connection ends.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportDictation {
    /// `null` for none.
    pub state: Option<crate::Dictation>,
}

request!(ReportDictation = "report_dictation" => Done);

/// The latest reported dictation.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadDictation {}

request!(ReadDictation = "dictation_state" => DictationState);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DictationState {
    /// `null` for none.
    #[serde(default)]
    pub state: Option<crate::Dictation>,
    /// How long ago it came; 0 with none.
    #[serde(default)]
    pub age_ms: u64,
}

/// This conversation's chat shows the agent as `list_agents` listed it at
/// `updated_ms`, or later: alerts from that listing or an earlier one go out.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportShown {
    pub conversation_key: String,
    pub updated_ms: i64,
}

request!(ReportShown = "report_shown" => Done);

/// The harness this supervised plugin serves; answered once the worker has
/// reached it on its socket.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetHarness {
    /// At most 64 KiB of JSON.
    pub declaration: crate::Declaration,
}

request!(SetHarness = "set_harness" => Done);

/// This plugin's providers, replacing what it declared before; they end
/// with its connection.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetProviders {
    /// At most 8, ids unique across plugins.
    pub providers: Vec<ProviderDeclaration>,
}

request!(SetProviders = "set_providers" => Done);

/// A provider as its plugin declares it. Fields besides these are read and
/// dropped, never kept, so the worker never holds what a plugin adds, such
/// as a token: hence no `deny_unknown_fields`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProviderDeclaration {
    /// A lowercase name of up to 32: letters, digits, `-`.
    pub id: String,
    /// What it offers the worker: at most 8, each `git_host`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<ProviderOffer>,
    /// Settings each person's copy of this plugin takes from this one: at
    /// most 8, by lowercase name, each text of up to 256 characters, a
    /// number, or a boolean.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherit: Option<Map<String, Value>>,
}

/// What a provider offers the worker.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderOffer {
    /// `git_host`.
    pub kind: String,
    /// 1 to 8 lowercase host names.
    #[serde(default)]
    pub hosts: Vec<String>,
}

/// What running plugins' providers declare in `inherit`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderInherits {}

request!(ProviderInherits = "provider_inherits" => Inherits);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Inherits {
    /// By plugin, its settings by name.
    #[serde(default)]
    pub plugins: BTreeMap<String, Map<String, Value>>,
}

/// Where a provider with a `git_host` offer writes its git config: this
/// person's host and each sandbox. Its plugin's only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderTargets {
    pub provider: String,
}

request!(ProviderTargets = "provider_targets" => Targets);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Targets {
    #[serde(default)]
    pub targets: Vec<ProviderTarget>,
}

/// One place a provider's git config goes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProviderTarget {
    /// `host`, or `sandbox:NAME`.
    pub id: String,
    /// The folder to write, as this worker sees it.
    pub dir: std::path::PathBuf,
    /// The same folder as git there sees it.
    pub inside: std::path::PathBuf,
    /// The owner the files take.
    pub uid: u32,
}

/// This plugin's services, replacing what it declared before; they end with
/// its connection.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetServices {
    /// At most 8.
    pub services: Vec<crate::ServiceDeclaration>,
}

request!(SetServices = "set_services" => Done);

/// Every service, by name.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListServices {}

request!(ListServices = "services" => ServiceList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ServiceList {
    #[serde(default)]
    pub services: Vec<ServiceEntry>,
    /// Services or methods whose computer is currently off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub away: Vec<AwayService>,
}

/// A service (or subset of its methods) whose computer is offline.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AwayService {
    pub service: String,
    pub plugin: String,
    #[serde(default)]
    pub methods: Vec<String>,
    /// Human-readable message, e.g. `"Voice runs on NAME, which is off"`.
    pub message: String,
}

/// A service as `services` lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ServiceEntry {
    pub name: String,
    /// The plugin that serves it.
    pub plugin: String,
    /// The change events it raises.
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub methods: Vec<ServiceMethod>,
}

/// A method of a service, its bounds resolved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ServiceMethod {
    pub name: String,
    /// Who may call it besides the worker.
    #[serde(default)]
    pub callers: Vec<crate::CallerKind>,
    pub deadline_ms: u64,
    /// The largest `args`, as JSON bytes.
    pub max_args: usize,
    /// The largest result, as JSON bytes.
    pub max_result: usize,
    /// Calls in flight at once.
    pub max_calls: usize,
    /// How people use the admin's copy; `null` when they do not.
    #[serde(default)]
    pub people: Option<crate::PeopleDeclaration>,
    #[serde(default)]
    pub limits: BTreeMap<String, u64>,
    #[serde(default)]
    pub remote: Vec<crate::Remote>,
    #[serde(default, skip_serializing_if = "off")]
    pub fill: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_key: Option<String>,
    #[serde(default, skip_serializing_if = "off")]
    pub session_end: bool,
}

/// What this worker's running plugins offer to the fleet: services, methods,
/// contributions, and page names (never page content).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginOffers {}

request!(PluginOffers = "plugin_offers" => PluginOffersReply);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginOffersReply {
    #[serde(default)]
    pub plugins: Vec<PluginOffer>,
}

/// One running plugin's offer on a worker.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginOffer {
    pub plugin: String,
    /// Where it runs: `"once"`, `"every"`, or `"local"`.
    pub runs: String,
    /// Human-readable label for status/away messages (e.g. `"Voice"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<ServiceEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contributions: Vec<super::ui::Contribution>,
    /// Published page ids (names only, never content).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<String>,
    /// On-demand page id prefixes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_demand: Vec<String>,
}

/// Call a service's method, as whoever the method's `callers` name; with
/// `at`, another worker's copy, for supervised plugins and the owner.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CallService {
    pub service: String,
    pub method: String,
    /// An object; `{}` when absent.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub args: Value,
    /// Shortens the method's own deadline, never lengthens it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<crate::At>,
}

request!(CallService = "service_call" => ServiceResult);

/// What the serving plugin answered: its own, as its service defines it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct ServiceResult(pub Value);

/// The serving plugin reads a call announced to it, once.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TakeServiceCall {
    pub call: u64,
}

request!(TakeServiceCall = "service_take" => crate::ServiceCall);

/// The serving plugin answers a call it took: `error`, cut to 400
/// characters, else `result`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplyServiceCall {
    pub call: u64,
    /// The plugin's answer, as its service defines it.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

request!(ReplyServiceCall = "service_reply" => Done);

/// Publish a change event one of this plugin's services declares.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RaiseEvent {
    /// Only `tasks`.
    pub kind: String,
}

request!(RaiseEvent = "raise_event" => Done);

/// Add or replace one of this plugin's own schedules; its id begins with the
/// plugin's name and `-`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpsertSchedule {
    /// The schedule as `schedule_snapshot` records it (`vendetta-schedule`'s
    /// `Schedule`); the worker sets `plugin`.
    pub schedule: Value,
}

request!(UpsertSchedule = "schedule_upsert" => PluginSchedule);

/// A plugin's schedule as the scheduler keeps it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginSchedule {
    pub id: String,
    /// As `schedule_snapshot` records it (`vendetta-schedule`'s `Schedule`).
    pub schedule: Value,
    /// The `at` of the one-off run last claimed.
    #[serde(default)]
    pub last_claimed_at: Option<String>,
    #[serde(default)]
    pub recovery_needed: bool,
    #[serde(default)]
    pub last_outcome: Option<ScheduleOutcome>,
}

/// A schedule's last run.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScheduleOutcome {
    pub at_ms: i64,
    pub occurrence: String,
    pub status: String,
    /// Whether the run ended.
    #[serde(default)]
    pub finished: bool,
}

/// Remove one of this plugin's own schedules.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveSchedule {
    pub id: String,
}

request!(RemoveSchedule = "schedule_remove" => Removed);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Removed {
    /// Whether it was there.
    #[serde(default)]
    pub removed: bool,
}

/// A plugin's own command, such as `vendetta diff`, asking the plugin that
/// publishes UI; it reads the call with `ui_take`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginCall {
    pub plugin: String,
    /// A lowercase word.
    pub action: String,
    /// An object of at most 64 KiB; `{}` when absent.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub args: Value,
}

request!(PluginCall = "plugin_call" => PluginAnswer);

/// How long the worker waits for a plugin's answer to its command. `vendetta diff open` copies a
/// repo it sees first, for up to 60 s: a large one takes half of that on a busy machine.
pub const COMMAND_TIME: Duration = Duration::from_secs(90);
/// How long a sandbox's worker waits for its host, which waits [`COMMAND_TIME`] itself.
pub const HOST_COMMAND_TIME: Duration = Duration::from_secs(100);
/// How long whoever asks waits for the worker, in a sandbox or not.
pub const COMMAND_ANSWER_TIME: Duration = Duration::from_secs(110);
const _: () = assert!(COMMAND_TIME.as_secs() < HOST_COMMAND_TIME.as_secs());
const _: () = assert!(HOST_COMMAND_TIME.as_secs() < COMMAND_ANSWER_TIME.as_secs());

/// What the plugin answered with `ui_reply`: its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct PluginAnswer(pub Value);

/// Send `text` to the listed agent `id` through `send_message`'s guards, as
/// this supervised plugin's, never the owner's.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginPrompt {
    pub id: String,
    pub text: String,
    /// The name the chat shows: 1 to 40 characters, one line; the plugin's
    /// name when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "off")]
    pub require_idle: bool,
}

request!(PluginPrompt = "plugin_prompt" => Receipt);

/// What became of a prompt or photos sent to an agent, as `send_message`
/// answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Receipt {
    pub id: String,
    pub submitted: bool,
    /// Present once submitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed: Option<bool>,
    #[serde(default, skip_serializing_if = "off")]
    pub rejected: bool,
    /// Why it was rejected: an input block's name, or words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Its `prompts` id, for a prompt whose delivery is followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
}

/// What became of a sent prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Waiting,
    Read,
    Dropped,
    /// The owner withdrew it while it was still held: it never reached the agent.
    Cancelled,
}

/// The worker's newest 100 notifications, newest first, kept while any
/// connection subscribes to `notifications`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListNotifications {}

request!(ListNotifications = "notifications" => Notifications);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Notifications {
    #[serde(default)]
    pub notifications: Vec<Notification>,
}

/// Something an agent did that the owner hears of.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Notification {
    pub id: u64,
    /// The agent's title.
    pub agent: String,
    pub project: String,
    /// Its tmux pane; empty outside tmux.
    pub pane: String,
    pub provider: String,
    /// What happened: `finished`, `needs input`, `needs approval`,
    /// `reported an error`, `hit its usage limit`; `error` for the worker's
    /// own, `test` for `test_notification`'s.
    pub event: String,
    /// All it said or asks, in lines, up to 4,000 characters.
    pub text: String,
    pub at_ms: i64,
    /// What a plugin that delivers alerts sends, once the alert is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<Push>,
    /// The linked worker it came from, for the coordinator's relayed plugins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
}

/// A notification's push, as private as `[notifications]` makes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Push {
    pub title: String,
    pub body: String,
    /// The hash `vendetta://conversation/HASH` opens that very agent's chat by,
    /// or `null`.
    #[serde(default)]
    pub chat: Option<String>,
    /// When it stops being worth sending.
    pub expires_ms: i64,
    #[serde(default, skip_serializing_if = "off")]
    pub test: bool,
}

/// This plugin delivers alerts: `test_notification` waits for its report
/// while its connection lasts.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliverNotifications {}

request!(DeliverNotifications = "deliver_notifications" => Done);

/// Whether notification `id` reached this plugin's service.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotificationDelivered {
    pub id: u64,
    pub delivered: bool,
}

request!(NotificationDelivered = "notification_delivered" => Done);

/// A `test` notification, due at once, waiting up to 30 s for each plugin
/// that delivers alerts to report it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TestNotification {}

request!(TestNotification = "test_notification" => Deliveries);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Deliveries {
    #[serde(default)]
    pub deliveries: Vec<TestDelivery>,
}

/// Whether one plugin delivered the test; one that never said did not.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TestDelivery {
    pub plugin: String,
    pub delivered: bool,
}

/// Read and apply the config file now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigReload {}

request!(ConfigReload = "config_reload" => ConfigReloaded);

/// What a reload did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ConfigReloaded {
    /// The top-level sections that changed.
    #[serde(default)]
    pub changed: Vec<String>,
    /// Plugins started, stopped, and restarted.
    #[serde(default)]
    pub started: Vec<String>,
    #[serde(default)]
    pub stopped: Vec<String>,
    #[serde(default)]
    pub restarted: Vec<String>,
    /// Plugins that could not be started or restarted.
    #[serde(default)]
    pub errors: Vec<String>,
    /// Why the worker restarts to apply it, or `null`.
    #[serde(default)]
    pub restart: Option<String>,
    /// All of it in one line.
    #[serde(default)]
    pub summary: String,
}

/// What became of the prompts `send_message` accepted: every one still
/// waiting, the newest 64 that ended; for one conversation alone with
/// `conversation_key`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListPrompts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// These alone, by the ids `send_message` gave, each asked of the worker or
    /// sandbox it was sent to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompts: Option<Vec<String>>,
}

request!(ListPrompts = "prompts" => Prompts);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Prompts {
    #[serde(default)]
    pub prompts: Vec<PromptState>,
    /// Those asked for by id whose worker or sandbox did not answer: ask again. The conversation
    /// asked for, while a full disk hides what its worker saved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unanswered: Vec<String>,
    /// A full disk is why.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disk_full: bool,
}

/// A prompt and what became of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PromptState {
    /// Its id, as `cancel_prompt` takes it.
    pub prompt: String,
    pub conversation_key: String,
    /// None when its delivery is not followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
    /// Whether `cancel_prompt` may still withdraw it.
    #[serde(default, skip_serializing_if = "off")]
    pub cancellable: bool,
    /// Why a saved message is not given to its agent yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<crate::InputBlockReason>,
    pub changed_ms: i64,
    pub origin: super::conversation::Origin,
    /// Its text's hash, never the text.
    pub text_hash: String,
    /// While it waits for their words: the recordings its sender keeps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recordings: Vec<String>,
}

/// How many devices are in command mode now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommandModeDevices {}

request!(CommandModeDevices = "command_mode" => DeviceCount);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeviceCount {
    #[serde(default)]
    pub devices: usize,
}

/// One to ten base64 images for an agent, validated before any reaches it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendImage {
    pub id: String,
    #[serde(default)]
    pub text: String,
    pub images: Vec<EncodedImage>,
    /// The message's own id, as `send_message` takes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

request!(SendImage = "send_image" => Receipt);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EncodedImage {
    pub mime_type: String,
    /// Base64.
    pub data: String,
}
