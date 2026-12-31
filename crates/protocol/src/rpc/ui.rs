//! Plugin UI, agent notes and annotations, and the proxies' methods: Claude, git, tools, exposure, Tailscale, leases, and a sandbox's host calls.

use super::{off, request};
use crate::schema::{Typed, typed};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
pub use vendetta_app_wire::{
    AgentLogin, DeniedLogin, FixStep, LaunchLogin, LoginSource, PlacementVerdict,
};

/// This group's typed methods, as `crate::schema::typed::<T>()`.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![
        typed::<UiSetContributions>(),
        typed::<UiSetPage>(),
        typed::<UiRemovePage>(),
        typed::<UiContributions>(),
        typed::<UiPageKeys>(),
        typed::<UiPage>(),
        typed::<UiCall>(),
        typed::<UiTake>(),
        typed::<UiReply>(),
        typed::<AgentNote>(),
        typed::<AgentNotes>(),
        typed::<AnnotateAgents>(),
        typed::<ClaudeLogin>(),
        typed::<ClaudePush>(),
        typed::<ClaudeSync>(),
        typed::<ProxyReport>(),
        typed::<ProxySync>(),
        typed::<ProxyTargets>(),
        typed::<GitLogin>(),
        typed::<GitReport>(),
        typed::<GitTargets>(),
        typed::<PictureTargets>(),
        typed::<PictureReport>(),
        typed::<PictureRead>(),
        typed::<ListPictures>(),
        typed::<ToolsCaller>(),
        typed::<ToolsReport>(),
        typed::<ToolsStatus>(),
        typed::<ToolsTargets>(),
        typed::<ExposeReport>(),
        typed::<ExposeSync>(),
        typed::<ExposeTargets>(),
        typed::<Tailnet>(),
        typed::<AppAddress>(),
        typed::<ExposePublic>(),
        typed::<PublicAddress>(),
        typed::<ShareItemsReport>(),
        typed::<LeaseFence>(),
        typed::<HostCalls>(),
        typed::<HostReply>(),
        typed::<HostTake>(),
        typed::<AgentKnown>(),
        typed::<TranscriptPart>(),
        typed::<RemoteServiceCall>(),
    ]
}

/// The answer of a method that only acts.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Done {}

/// An answer another party defines, passed on as it gave it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct Passed(pub Value);

/// Whether the plugin behind a status runs.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginState {
    Running,
    #[default]
    Unavailable,
}

// Plugin UI (docs/dev/plugin-ui.md).

/// Replaces the calling plugin's contributions (at most 16, ids unique) and
/// the page id prefixes it builds on request. Supervised plugins only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiSetContributions {
    pub contributions: Vec<Contribution>,
    /// Up to 8 page id prefixes, lowercase words each ending in `-` or `_`,
    /// or a page's whole id, whose pages it builds when one is opened (`ui_wanted`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_demand: Option<Vec<String>>,
    /// Those of `on_demand` built again on each whole read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh: Option<Vec<String>>,
}

request!(UiSetContributions = "ui_set_contributions" => Done);

/// A plugin's entry in one of the apps' slots. Fields the worker does not
/// know are dropped, not refused.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Contribution {
    /// A lowercase word, unique among the plugin's.
    pub id: String,
    /// The slot it goes in, such as `nav`, `chat_menu`, `connections`, or `new_project`.
    pub slot: String,
    /// At most 64 characters, one line.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Icon>,
    /// A count, shown at most 9999.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<u64>,
    /// The conversation keys of the chats `badge` counts, at most 1000 and 128 KiB: messaging takes off
    /// those the owner snoozed or settled, and the apps get the count alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_chats: Option<Vec<String>>,
    /// A nav contribution's short status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ContributionStatus>,
    /// A nav contribution's key: one lowercase letter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// A page's letter in every client, the worker's to give (its plugin's
    /// `key` when free): one lowercase letter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letter: Option<String>,
    /// A nav contribution the apps open first.
    #[serde(default, skip_serializing_if = "off")]
    pub home: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<When>,
    /// What a click does: one of `page`, `navigate`, `action` (with `args`),
    /// `filter`, `url`, or `copy` (docs/dev/plugin-ui.md).
    pub on: Value,
    /// When the computer running this plugin is off: why it cannot be opened
    /// or called now (e.g. "Issues runs on laptop, which is off").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Icon {
    /// A lowercase word naming one of the apps' symbols.
    pub symbol: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ContributionStatus {
    /// At most 12 characters.
    pub text: String,
    /// `ask`, `alarm`, `ok`, `accent`, or `muted`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
}

/// When a contribution shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct When {
    /// Only while the apps' connection is live, or only while it is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<bool>,
}

/// Replaces one of the calling plugin's pages (at most 8, and 32 built on
/// request): at most 4,000 nodes of 16 KiB, 2 MiB in all.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiSetPage {
    /// A lowercase word.
    pub page: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The key of the node drawn first.
    pub root: String,
    /// Every node by key, each with a `kind`; its other fields are the
    /// plugin's, as docs/dev/plugin-ui.md describes the kinds.
    pub nodes: BTreeMap<String, Value>,
}

request!(UiSetPage = "ui_set_page" => PageSet);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PageSet {
    /// How long ago a client last read the page, in milliseconds. One that has
    /// it open reads each change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_ms: Option<u64>,
}

/// Removes one of the calling plugin's pages.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiRemovePage {
    pub page: String,
}

request!(UiRemovePage = "ui_remove_page" => Done);

/// Every plugin's contributions.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiContributions {}

request!(UiContributions = "ui_contributions" => ContributionList);

/// The bare letters the owner's keys bind in a client that rebinds them (the
/// web's), which pages' letters keep clear of; a plugin's call.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiPageKeys {
    pub taken: Vec<String>,
}

request!(UiPageKeys = "ui_page_keys" => Done);

/// What [`UiContributions`] answers: by slot, order, plugin, and id.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ContributionList {
    /// The plugin UI layer's version.
    pub version: u32,
    pub contributions: Vec<PluginContribution>,
}

/// A contribution with the plugin that made it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginContribution {
    #[serde(flatten)]
    pub contribution: Contribution,
    pub plugin: String,
}

/// A plugin's page: the patches since `since` while its last 64 reach it,
/// else the whole page. A page its plugin builds on request is asked for and
/// waited on, up to 8 s.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiPage {
    pub plugin: String,
    pub page: String,
    /// The revision the caller holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
}

request!(UiPage = "ui_page" => PageRead);

/// What [`UiPage`] answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum PageRead {
    /// The patches since the caller's revision, oldest first.
    Patches(PagePatches),
    /// The whole page.
    Whole(vendetta_app_wire::ui::Page),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PagePatches {
    pub rev: u64,
    pub patches: Vec<vendetta_app_wire::ui::Patch>,
}

/// The action of a node: its plugin's answer to the action and arguments it
/// published there, with the caller's `context`. 10 s; 30 s for a
/// `new_project` contribution's list.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiCall {
    pub plugin: String,
    /// None for a contribution's own action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// A node's key, or a contribution's id.
    pub node: String,
    /// Which of the node's `actions`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<u64>,
    /// Which of its, or that action's, `ask.choices`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<u64>,
    /// The caller's own fields, such as a search's `query`; at most 4 KiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Map<String, Value>>,
}

// The plugin's `result`, as it answered with `ui_reply`: `{notice?, on?}`
// for the apps, or what its node's kind asks for.
request!(UiCall = "ui_call" => Passed);

/// Reads an action announced to the calling plugin (`ui_call`), once.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiTake {
    pub call: u64,
}

request!(UiTake = "ui_take" => Taken);

/// What [`UiTake`] answers: a node's action, or a plugin command's (no
/// `page` or `node`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Taken {
    pub call: u64,
    pub page: Option<String>,
    pub node: Option<String>,
    pub action: String,
    /// The arguments the plugin published, or the command's caller gave.
    pub args: Value,
    /// The caller's own fields.
    pub context: Value,
    /// Who asks, as `plugin_call` gives it: `{conversation_key?, cwd?, owner}`.
    pub caller: Value,
}

/// Answers an action the calling plugin took.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UiReply {
    pub call: u64,
    /// What the caller gets: `{notice?, on?}` for the apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// A refusal instead, at most 400 characters kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

request!(UiReply = "ui_reply" => Done);

// Annotations and notes.

/// A one-line note for a conversation's chat, from a supervised plugin.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentNote {
    pub conversation_key: String,
    /// One line of at most 200 characters.
    pub text: String,
}

request!(AgentNote = "agent_note" => Done);

/// The newest notes, oldest first.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentNotes {}

request!(AgentNotes = "agent_notes" => NoteList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NoteList {
    pub notes: Vec<Note>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Note {
    /// Rises by one per note.
    pub id: u64,
    pub conversation_key: String,
    pub text: String,
    /// The plugin that wrote it; none for the worker's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

/// Annotations on conversations, held while the calling plugin's connection
/// lasts: applied whole or not at all.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnnotateAgents {
    /// At most 512 changes.
    pub set: Vec<Annotation>,
}

request!(AnnotateAgents = "annotate_agents" => Done);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Annotation {
    pub conversation_key: String,
    /// 1 to 32 of a-z, 0-9, `_`, and `-`; a plugin uses at most 4.
    pub key: String,
    /// Null removes it. Read as given, so a refusal names what is wrong.
    #[serde(default)]
    #[schemars(with = "Option<AnnotationValue>")]
    pub value: Value,
}

/// An annotation's value.
#[derive(schemars::JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum AnnotationValue {
    Bool(bool),
    /// A whole number, such as a time in ms.
    Integer(i64),
    /// One line of at most 120 characters.
    Text(String),
}

// The Claude proxy (docs/protocol.md, "Claude proxy").

/// The Claude logins the proxies serve and every target that takes one.
/// Never a token.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaudeLogin {}

request!(ClaudeLogin = "claude_login" => ClaudeStatus);

/// What [`ClaudeLogin`] answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ClaudeStatus {
    /// Running while either side's proxy serves.
    pub plugin: PluginState,
    pub default: ClaudeDefault,
    pub coordinator: CoordinatorProxy,
    /// This worker's own proxy's login, else the coordinator's.
    pub source: Option<ClaudeSource>,
    pub sources: ClaudeSources,
    /// This worker's own login as the coordinator's stand-in; none unless
    /// joined to a coordinator that runs the proxy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserve: Option<ClaudeReserve>,
    pub targets: Vec<ClaudeTargetLogin>,
}

/// The login that takes over while the coordinator does not answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ClaudeReserve {
    pub state: ReserveState,
    /// The state in a word or two, as an app shows it.
    pub label: String,
    /// What it means, and what to do when it is `missing` or `expired`.
    pub text: String,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ReserveState {
    /// The proxy is turned off here.
    #[default]
    Off,
    /// The proxy is starting, or renewing the login.
    Starting,
    /// This computer has no Claude login of its own.
    Missing,
    /// It has one that expired and could not be renewed.
    Expired,
    Ready,
    /// The coordinator does not answer: agents run on it now.
    InUse,
}

/// `[claude] login`, and the source it gives now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ClaudeDefault {
    pub setting: LoginSetting,
    pub login: LoginSource,
}

/// `[claude] login` as written.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LoginSetting {
    /// The coordinator's proxy while joined to one that runs it, else this worker's.
    #[default]
    Auto,
    Own,
    Coordinator,
}

/// The coordinator's side.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CoordinatorProxy {
    Serving,
    /// Joined, its link down.
    Unreachable,
    /// It runs no Claude proxy.
    NoProxy,
    /// Not joined.
    #[default]
    Off,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ClaudeSources {
    pub own: Option<ClaudeSource>,
    pub coordinator: Option<ClaudeSource>,
}

/// What a proxy says as a login's `refresh` where it looked and there is none.
/// Without it, a login not `present` may only not have been readable.
pub const SIGNED_OUT: &str = "signed_out";

/// A proxy's Claude login, as it reports it. Never a token.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaudeSource {
    /// Whether it has a login.
    #[serde(default)]
    pub present: bool,
    #[serde(default)]
    pub expires_ms: Option<u64>,
    #[serde(default)]
    pub refreshed_ms: Option<u64>,
    /// How its last refresh went: `running`, `ok` or `failed`. `signed_out`:
    /// it looked, and there is no login.
    #[serde(default)]
    pub refresh: Option<String>,
    /// The login synced through the coordinator: `off`, `holder`, or `follower`.
    #[serde(default)]
    pub synced: Option<String>,
    /// The plan's limits as the API's answers last stated them; of the
    /// coordinator's login, only on the owner's own workers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<crate::relayed::Limit>,
    /// The account and organization the limits are of, as [`crate::relayed::account_mark`]
    /// says them: two logins with the same are one subscription. Told where the limits are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
    /// The account's email, told where they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// The Codex login the same proxy serves to the same targets (#298).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex: Option<ProxyLogin>,
    /// The Antigravity (Google) login the same proxy serves to the same targets (#299).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agy: Option<ProxyLogin>,
}

/// A proxy's Codex (ChatGPT) or Antigravity (Google) login, as it reports
/// it. Never a token.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxyLogin {
    #[serde(default)]
    pub present: bool,
    #[serde(default)]
    pub expires_ms: Option<u64>,
    #[serde(default)]
    pub refreshed_ms: Option<u64>,
    /// As [`ClaudeSource::refresh`].
    #[serde(default)]
    pub refresh: Option<String>,
    /// The plan, where the login names it (ChatGPT's).
    #[serde(default)]
    pub plan: Option<String>,
}

/// A target's state and use, as its proxy reports it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaudeTargetState {
    pub id: String,
    /// `sandbox`, or `worker` for a joined worker's own agents.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub instance: Option<String>,
    #[serde(default)]
    pub sandbox: Option<String>,
    /// Such as `ready`, `error`, or `unavailable`.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub last_used_ms: Option<u64>,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub error: Option<String>,
}

/// A target that takes Claude, with where its login comes from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ClaudeTargetLogin {
    #[serde(flatten)]
    pub state: ClaudeTargetState,
    pub login: LoginSource,
    /// A sentence for a row that is no proxy's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Whether the owner synced the `claude` credential here, and then whether
/// this worker holds `refresh:claude`. The Claude proxy's only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaudeSync {
    /// The proxy has Claude's own login, so may refresh it.
    #[serde(default)]
    pub has_login: bool,
}

request!(ClaudeSync = "claude_sync" => ClaudeSynced);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ClaudeSynced {
    pub synced: bool,
    /// Whether this worker refreshes the login and pushes it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<bool>,
    /// The synced login, for a worker that is not the holder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<SyncedToken>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SyncedToken {
    pub access: Option<String>,
    pub expires_ms: Option<u64>,
}

/// The holder's refreshed login, pushed back sealed under its lease's epoch.
/// The Claude proxy's only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClaudePush {
    pub access: String,
    #[serde(default)]
    pub expires_ms: Option<u64>,
}

request!(ClaudePush = "claude_push" => Pushed);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Pushed {
    /// The credential's version now.
    pub version: Option<u64>,
}

/// The targets whose login is this worker's own; the coordinator's proxy
/// gets the rest. The plugin that proxies only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxyTargets {}

request!(ProxyTargets = "proxy_targets" => ProxyTargetList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProxyTargetList {
    pub targets: Vec<ProxyTarget>,
}

/// A target of the Claude proxy and the tools plugin.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProxyTarget {
    /// `sandbox:NAME`, `instance:PERSON/sandbox:NAME`, or `host` for a
    /// joined worker's own agents.
    pub id: String,
    /// `sandbox`, `worker`, or `host`.
    pub kind: String,
    pub instance: Option<String>,
    pub sandbox: Option<String>,
    /// Its socket folder.
    pub dir: PathBuf,
    /// Where its processes reach that folder's sockets.
    pub inside: PathBuf,
    /// Whether it gets the admin's Claude login.
    pub claude: bool,
    /// Whether it gets the admin's Codex login beside it (#298, #341).
    #[serde(default)]
    pub codex: bool,
    /// Whether it gets the admin's Antigravity login beside it (#299, #341).
    #[serde(default)]
    pub agy: bool,
    /// Its login is the coordinator's, and this folder that of the worker's own
    /// proxy, which serves it while the coordinator does not answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reserve: bool,
    pub login: LoginSource,
    /// The skills, MCP servers, and tools shared with it.
    pub shared: SharedNames,
    /// The `vendetta` its processes run, for the MCP bridge; none for a
    /// target that takes no tools.
    pub bridge: Option<PathBuf>,
}

/// Skills, MCP servers, and tools, by name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharedNames {
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub mcp: Vec<String>,
    /// Tools picked one by one: `SERVER/TOOL`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
}

/// The Claude proxy's status, whole; kept until the next or until its
/// connection ends. The plugin that proxies only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxyReport {
    pub source: ClaudeSource,
    /// At most 4096.
    pub targets: Vec<ClaudeTargetState>,
}

request!(ProxyReport = "proxy_report" => Done);

/// Publishes `proxy`, so the proxies reread their targets now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxySync {}

request!(ProxySync = "proxy_sync" => Done);

// The git proxy (docs/protocol.md, "Git proxy").

/// The git proxy's latest report. Never a token.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GitLogin {}

request!(GitLogin = "git_login" => GitStatus);

/// What [`GitLogin`] answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GitStatus {
    pub source: Option<GitSource>,
    pub targets: Vec<GitTargetState>,
    pub plugin: PluginState,
}

/// The hosts the git proxy serves: what people may take.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GitSource {
    /// At most 64.
    pub hosts: Vec<String>,
}

/// A target's state and use, as the git proxy reports it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GitTargetState {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub instance: Option<String>,
    #[serde(default)]
    pub sandbox: Option<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub last_used_ms: Option<u64>,
    #[serde(default)]
    pub requests: u64,
    /// Requests it refused.
    #[serde(default)]
    pub refused: u64,
    #[serde(default)]
    pub error: Option<String>,
}

/// The git proxy's status, whole; kept until the next or until its
/// connection ends. The plugin that proxies git only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GitReport {
    pub source: GitSource,
    /// At most 4096.
    pub targets: Vec<GitTargetState>,
}

request!(GitReport = "git_report" => Done);

/// The conversations with no picture at `style`. The plugin that draws
/// pictures only (docs/protocol.md, "Pictures").
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PictureTargets {
    /// 1 to 64 of `a-z`, `0-9`, `-`, `.`.
    pub style: String,
    /// The `generation` of the plugin's last answer: while no new
    /// conversation was listed since, the answer is `unchanged`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
}

request!(PictureTargets = "picture_targets" => PictureTargetList);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PictureTargetList {
    pub targets: Vec<PictureTarget>,
    /// Moves when listings show a conversation not seen before.
    pub generation: u64,
    /// No new conversation since `since`: `targets` is empty, and the last
    /// answer's stand.
    #[serde(default, skip_serializing_if = "off")]
    pub unchanged: bool,
}

/// A conversation to draw a picture for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PictureTarget {
    pub conversation_key: String,
    /// Its project's id, else its name; empty for none.
    pub project: String,
    /// Its place among its project's conversations: those drawn at this
    /// style first, then the targets in key order.
    pub index: u32,
}

/// Conversations' pictures at `style`, at most 64 at once. The plugin that
/// draws pictures only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PictureReport {
    pub style: String,
    pub pictures: Vec<PictureDrawn>,
}

/// One conversation's picture.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PictureDrawn {
    pub conversation_key: String,
    /// Base64: a square PNG of at most 64 KiB.
    pub png: String,
}

request!(PictureReport = "picture_report" => PicturesKept);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PicturesKept {
    /// One per reported picture, in order.
    pub pictures: Vec<PictureKept>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PictureKept {
    pub conversation_key: String,
    /// `gen-` and the SHA-256 of its bytes in hex, once kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Why it was refused, as a conversation no longer listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A drawn picture's bytes. Supervised plugins.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PictureRead {
    pub id: String,
}

request!(PictureRead = "picture_read" => PicturePng);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PicturePng {
    /// Base64.
    pub png: String,
}

/// Which conversations have a drawn picture, for the coordinator to list them
/// with; none unless a plugin draws here.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListPictures {}

request!(ListPictures = "pictures" => Pictures);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Pictures {
    #[serde(default)]
    pub pictures: Vec<PictureOf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PictureOf {
    pub conversation_key: String,
    /// Its `id`, as `picture_read` takes it.
    pub picture: String,
}

/// The targets the git proxy serves. The plugin that proxies git only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GitTargets {}

request!(GitTargets = "git_targets" => GitTargetList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GitTargetList {
    pub targets: Vec<GitTarget>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GitTarget {
    pub id: String,
    /// `sandbox`, or `worker` for a joined worker's own agents.
    pub kind: String,
    pub instance: Option<String>,
    pub sandbox: Option<String>,
    /// Its socket folder.
    pub dir: PathBuf,
    /// Where its processes reach `git.sock`.
    pub inside: PathBuf,
}

// Shared tools (docs/protocol.md, "Tools").

/// Each target's state and the sessions using each server; kept until the
/// next or until its connection ends. The plugin that shares tools only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolsReport {
    /// At most 4096.
    pub targets: Vec<ToolsTargetState>,
    /// The library this worker holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<ToolsLibrary>,
}

/// The library as a worker holds it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolsLibrary {
    /// The manifest revision last heard, none before the first.
    #[serde(default)]
    pub revision: Option<u64>,
    /// Whether the coordinator (or this worker's own library) answered last time.
    #[serde(default)]
    pub connected: bool,
}

request!(ToolsReport = "tools_report" => Done);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolsTargetState {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub instance: Option<String>,
    #[serde(default)]
    pub sandbox: Option<String>,
    /// `ready` or `error`.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub error: Option<String>,
    /// The target's `shared/` folder: where the worker's harness plugins
    /// register it, and as the target's own processes see it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<String>,
    /// The manifest revision the folder reflects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    /// A digest over the folder's skill names and content hashes, sorted
    /// (`sha256:<hex>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<String>,
    /// Whether `.mcp.json` names the gateway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<bool>,
    /// The Claude sessions using each server now, at most 256 servers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_in_use: Option<BTreeMap<String, u64>>,
    /// The picks it serves now: its skills and gateway entry in place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub served: Option<SharedNames>,
}

/// The tools plugin's latest report. Names, states, and counts only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolsStatus {}

request!(ToolsStatus = "tools_status" => ToolsState);

/// What [`ToolsStatus`] answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToolsState {
    pub targets: Vec<ToolsTargetState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<ToolsLibrary>,
    pub plugin: PluginState,
    /// The targets whose picks the plugin does not serve yet, but for those
    /// in error.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
    /// Each running harness's registration of each target's folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registrations: Vec<ToolsRegistration>,
}

/// One harness's registration of one target's folder.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToolsRegistration {
    pub target: String,
    pub harness: String,
    /// `registered`, `unsupported` or `error`.
    pub state: String,
    /// How the harness loads the folder.
    #[serde(default)]
    pub how: String,
    /// The harness files the registration touches.
    #[serde(default)]
    pub paths: Vec<String>,
    /// The owner's own skills it left alone.
    #[serde(default)]
    pub clashes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The targets that take tools, with their picks. The plugin that
/// shares tools only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolsTargets {}

request!(ToolsTargets = "tools_targets" => ToolsTargetList);

/// Whether `token`, a caller token a session on target `target`'s gateway
/// handed it, names a live agent of that target. The plugin that shares
/// tools only; refused `secrets_denied`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolsCaller {
    pub target: String,
    pub token: String,
}

request!(ToolsCaller = "tools_caller" => Done);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToolsTargetList {
    pub targets: Vec<ProxyTarget>,
}

/// The admin's skills and MCP servers, names and states, whole. The plugin
/// that shares tools only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShareItemsReport {
    /// At most 2000.
    pub skills: Vec<SkillItem>,
    /// At most 2000.
    pub mcp: Vec<ServerItem>,
}

request!(ShareItemsReport = "share_items_report" => Done);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SkillItem {
    /// The same as `name`.
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub source: String,
    /// `ok` or `refused`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServerItem {
    /// The same as `name`.
    pub id: String,
    pub name: String,
    /// `stdio`, `http`, or `sse`.
    pub transport: String,
    /// The names its last listing gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    pub source: String,
    /// `ok`, `refused`, or `failed`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

// Exposure and the tailnet (docs/protocol.md, "Tailscale").

/// The ports to expose. The plugin that exposes only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExposeTargets {}

request!(ExposeTargets = "expose_targets" => ExposeTargetList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ExposeTargetList {
    pub targets: Vec<ExposeTarget>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ExposeTarget {
    /// `admin`, `instance:NAME`, `coordinator`, `coordinator-app`, `web`, or
    /// `public:PLUGIN:NAME`.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    pub port: u16,
    /// A public target's path, `/NAME…`, served at the same path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Served on the internet, not only the tailnet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public: bool,
}

/// The exposing plugin's status, whole; kept until the next or until its
/// connection ends. The plugin that exposes only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExposeReport {
    pub node: TailnetNode,
    /// At most 1024.
    pub targets: Vec<ExposeTargetState>,
}

request!(ExposeReport = "expose_report" => Done);

/// This host on the tailnet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TailnetNode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    /// The ports it serves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<Vec<u16>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A target as the exposing plugin serves it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExposeTargetState {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// `served`, `taken`, `failed`, or `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_error: Option<String>,
    /// Its Tailscale Service, `svc:NAME`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// The Service's name on the tailnet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Such as `off`, `waiting`, or `answering`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The plugin's sentence for the owner, at most 500 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// What the owner does to approve a waiting name; at most 4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_steps: Option<Vec<FixStep>>,
}

/// Publishes `expose`, so the plugin passes now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExposeSync {}

request!(ExposeSync = "expose_sync" => Done);

/// The exposing plugin's latest report, each target with its addresses.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tailnet {}

request!(Tailnet = "tailnet" => TailnetStatus);

/// What [`Tailnet`] answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TailnetStatus {
    pub node: Option<TailnetNode>,
    pub targets: Vec<TailnetTarget>,
    pub plugin: PluginState,
}

/// A reported target with its addresses.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TailnetTarget {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_steps: Option<Vec<FixStep>>,
    /// `wss://NODE:PORT/v1`.
    pub port_url: Option<String>,
    /// `wss://NAME.TAILNET/v1`.
    pub service_url: Option<String>,
    /// The one in use: the name once it answers, else the port.
    pub url: Option<String>,
    /// The plugin's sentence, else the state's.
    pub note: String,
}

/// This worker's app endpoint's address in use, and its listen port.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppAddress {}

request!(AppAddress = "app_address" => Address);

/// Asks the plugin that exposes to serve this plugin's loopback `port` on the
/// internet at `path`, while this connection lives. Supervised plugins only,
/// at most 2 names each.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExposePublic {
    /// A lowercase label, such as `voice`.
    pub name: String,
    pub port: u16,
    /// `/NAME`, or `/NAME/…`.
    pub path: String,
}

request!(ExposePublic = "expose_public" => Done);

/// Where the calling plugin's public `name` is served.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublicAddress {
    pub name: String,
}

request!(PublicAddress = "public_address" => PublicUrl);

/// What [`PublicAddress`] answers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PublicUrl {
    /// `wss://HOST:8443/PATH` once served, else null.
    pub url: Option<String>,
    /// As a reported target's: `off`, `waiting`, `answering`, or `unavailable`.
    pub state: String,
}

/// What [`AppAddress`] answers: `url` and `port` null without an endpoint.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Address {
    pub url: Option<String>,
    pub port: Option<u16>,
    /// The web app's address, where links to this endpoint open; absent when it has none of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_address: Option<String>,
}

// Leases and a sandbox's host calls.

/// Before a write its lease guards: refused while the calling plugin's
/// lease is not this worker's. Supervised plugins only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LeaseFence {}

request!(LeaseFence = "lease_fence" => Done);

/// In a sandbox: the calls it holds for its host. Its host's link only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostCalls {}

request!(HostCalls = "host_calls" => HostCallList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HostCallList {
    /// The ones no host took.
    pub calls: Vec<u64>,
    /// The ones taken and not answered: the host ends its work for any other.
    #[serde(default)]
    pub taken: Vec<u64>,
    /// The last ones answered: a host whose link ended as it answered finds its call here.
    #[serde(default)]
    pub answered: Vec<u64>,
}

/// In a sandbox: reads a call held for the host, once. Its host's link only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostTake {
    pub call: u64,
}

request!(HostTake = "host_take" => HostCall);

/// In a sandbox: the agent `key` names (its conversation or process key),
/// looked for again in a fresh scan when the last one does not list it, so
/// one that just started is found. Its host's link only: the host asks once
/// when its own copy of the sandbox's agents does not name a caller.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentKnown {
    pub key: String,
}

request!(AgentKnown = "agent_known" => KnownAgent);

/// In a sandbox: the next part of a conversation's transcript, for the message log its host keeps.
/// Its host's link only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptPart {
    /// The sandbox's own key.
    pub conversation_key: String,
    /// How much of it the host has.
    #[serde(default)]
    pub from: u64,
}

request!(TranscriptPart = "transcript_part" => TranscriptBytes);

/// A part of a transcript, its bytes in base64; empty when the conversation has none yet.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct TranscriptBytes {
    /// How long it is.
    pub size: u64,
    /// When it was made, where that is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_ms: Option<i64>,
    /// Its first bytes, 1 KiB at most, and as many before `from`: the host sees by them whether it
    /// was written anew.
    pub head: String,
    pub before: String,
    /// From `from` on, 256 KiB at most.
    pub data: String,
}

/// The `list_agents` entry of the agent asked about; none when no running
/// agent of this worker has that key.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct KnownAgent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Value>,
}

/// A call a sandbox holds for its host: a plugin command (`plugin`,
/// `action`), an agent's secret call (`secret`), or its worker's ask for
/// the workflows that apply (`workflows`: `instructions` with `args.key`,
/// or `team`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HostCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// The `secret_*` method.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflows: Option<String>,
    /// The command's or the method's arguments, as the caller gave them.
    #[serde(default)]
    pub args: Value,
    /// Who asks, as the sandbox's worker found it.
    #[serde(default)]
    pub caller: Value,
}

/// In a sandbox: answers a call the host took. Its host's link only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostReply {
    pub call: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// A refusal instead, at most 400 characters kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

request!(HostReply = "host_reply" => Done);

/// In a sandbox, or a person's worker: a service call from its host or the
/// admin, which this worker makes as itself to its own plugin, if the method
/// declares that `remote`. Its host's or the admin's link only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoteServiceCall {
    pub service: String,
    pub method: String,
    /// The method's arguments, the service's to define.
    #[serde(default)]
    pub args: Value,
    pub deadline_ms: u64,
}

// The plugin's result, the service's to define.
request!(RemoteServiceCall = "remote_service_call" => Passed);
