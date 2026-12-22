//! What the worker's people, sharing, and sandbox methods answer
//! (docs/protocol.md, "People"): the CLI and the chooser read them through
//! `vendetta_protocol::rpc::people`. No app frame carries them.
use crate::{LoginSource, Millis, SandboxState};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    PeopleAdd,
    PeopleUpdate,
    PeopleRemove,
    ProjectCreate,
    /// A project's origin cloned on a worker, for a launch there.
    ProjectClone,
    ProjectRemove,
    SandboxRecreate,
    SandboxesUpdate,
    HostCreate,
    HostStart,
    HostStop,
    HostUpdate,
    HostDestroy,
}

#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    #[default]
    Running,
    Done,
    Failed,
}

/// This device's person and their projects.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OverviewMe {
    pub name: String,
    pub display_name: String,
    pub admin: bool,
    /// "3 projects · 1 shared with Ana".
    pub line: String,
    /// Sandbox projects first; never the Master's.
    pub projects: Vec<MyProject>,
}

/// One of this person's projects.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MyProject {
    pub name: String,
    pub sandbox: bool,
    /// A sandbox project's sandbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<SandboxProjectState>,
    /// A host project's folder, which "Move into a sandbox" passes to
    /// `projects` `create {from: {existing}}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub shared_with: Vec<SharedWith>,
}

/// Someone a project is shared with, and the share's id.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharedWith {
    pub person: String,
    pub display_name: String,
    pub share: String,
}

/// The Everyone row: what every person and sandbox project gets.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EveryoneSharing {
    pub sharing: Vec<SharingItem>,
    pub line: String,
}

/// Which rows a Sharing list shows at all.
#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct SharingAvailable {
    pub claude: bool,
    pub git: bool,
    pub voice: bool,
    pub skills: bool,
    pub passwords: bool,
}

/// On a person's devices: what the admin gives them, never a switch.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AdminSharing {
    pub name: String,
    pub display_name: String,
    pub sharing: Vec<SharingItem>,
    #[serde(default)]
    pub project_sharing: std::collections::HashMap<String, Vec<SharingItem>>,
}

#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PersonStatus {
    /// Their Vendetta is linked.
    Online,
    /// Their workers are stopped or cannot be reached.
    #[default]
    Offline,
    /// An add job runs or failed: `setup` says which.
    SettingUp,
    Removing,
}

/// A person on People. On a person's own devices only `name`,
/// `display_name`, `status`, and `projects` are set; on the admin's, all.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OverviewPerson {
    pub name: String,
    pub display_name: String,
    pub status: PersonStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<PersonSetup>,
    /// Their Vendetta runs another build than the admin's: offer Update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outdated: Option<bool>,
    /// "Their own Master".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master: Option<bool>,
    /// What to ask before turning their Master off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_off_confirm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<Address>,
    /// While `address.state` is `fix`: the steps, drawn as a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<AddressFix>,
    /// Their connected accounts in one line ("GitHub ana-k"); none when
    /// none is connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// What People prints under the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// Theirs, then the admin's shared with them. Never their Master's.
    pub projects: Vec<PersonProject>,
    /// Each of their projects' resolved list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_sharing: Option<std::collections::HashMap<String, Vec<SharingItem>>>,
    /// Their resolved list: Everyone's and theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharing: Option<Vec<SharingItem>>,
}

/// The add job of a person being set up.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PersonSetup {
    pub job: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    pub state: JobState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A project of a person's, or one of this person's shared with them.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PersonProject {
    pub name: String,
    /// Their name, or `me` for one of this person's shared with them.
    pub owner: String,
    /// Theirs and shared with this person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_with_me: Option<bool>,
    /// The share's id: received for theirs, given for this person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<String>,
    pub state: SandboxProjectState,
}

#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AddressState {
    Live,
    /// Served, but not live yet: `fix` says what to do.
    Fix,
    #[default]
    Offline,
}

/// A person's one address.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Address {
    pub state: AddressState,
    pub url: String,
}

/// What makes a person's address live, as a list (never numbered).
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AddressFix {
    pub title: String,
    pub steps: Vec<FixStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One thing to do: open `url`, or copy `copy`.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FixStep {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
}

#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SharingKind {
    #[default]
    Claude,
    /// The admin's Codex (ChatGPT) login, from the target's Claude source.
    Codex,
    /// The admin's Antigravity (Google) login, likewise.
    Agy,
    Git,
    Voice,
    Skill,
    /// Every tool of an MCP server.
    Mcp,
    /// One tool of an MCP server (`tool:SERVER/TOOL`).
    Tool,
    Vault,
    Item,
}

/// Where a shared item comes from, widest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SharingSource {
    Everyone,
    Person,
    Project,
}

#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SharingState {
    #[default]
    Ok,
    /// The admin's side has none now.
    Unavailable,
    /// The admin no longer has it; it serves nothing.
    Gone,
}

/// One resolved entry of a Sharing list.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharingItem {
    /// As the store keeps it: `claude`, `skill:humanizer`, `vault:pass://ID`.
    pub what: String,
    pub kind: SharingKind,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    pub sources: Vec<SharingSource>,
    /// Set on the target this list belongs to: its switch turns it off.
    /// One that is not is dimmed ("From Everyone").
    pub here: bool,
    pub state: SharingState,
    /// Running sandboxes that take it when next restarted.
    #[serde(default)]
    pub restart: Vec<String>,
    /// Your own agents' or project's Claude, which they always have: no
    /// switch, only its source.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always: bool,
    /// Claude's: where its login comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<SharingLogin>,
}

/// A Claude item's source: `sharing` `login` changes it on the list's own target.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharingLogin {
    /// The source it uses now.
    pub uses: LoginSource,
    /// The source named on this list's own target; none: the worker's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub here: Option<LoginSource>,
    /// The worker's default (`[claude] login`) now.
    pub default: LoginSource,
    /// Whether to offer the choice: joined to a coordinator, or a source named.
    pub choose: bool,
}

/// `people` `connect`: how a person connects a device.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Connect {
    pub url: String,
    pub code: String,
    /// What the QR code holds.
    pub qr: String,
    pub expires_ms: Millis,
    /// What Copy invite copies.
    pub invite: String,
    /// The port address, only while their address needs fixing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_url: Option<String>,
}

/// One store entry: `to` gets `what`.
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharingEntry {
    pub to: String,
    pub what: String,
}

#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SourcesPlugin {
    Running,
    #[default]
    Unavailable,
}

#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SourceState {
    #[default]
    Ok,
    /// Cannot be shared: `reason` says why.
    Refused,
    Failed,
    /// A vault of a locked provider.
    Locked,
}

/// `sharing` `sources`: what a picker lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharingSources {
    pub plugin: SourcesPlugin,
    pub items: Vec<SourceItem>,
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SourceItem {
    pub what: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    pub state: SourceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Resolved for the target asked about.
    pub on: bool,
    #[serde(default)]
    pub sources: Vec<SharingSource>,
}

/// `sharing` `search`: single password items by title, never a value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharingSearch {
    pub items: Vec<SearchItem>,
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SearchItem {
    pub what: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    pub on: bool,
}

/// A host a new sandbox project can run on (`projects` `list`'s `hosts`).
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SandboxHost {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SandboxProjectState {
    Running,
    Stopped,
    Unreachable,
    Unavailable,
    /// Listed, not made yet (a job may be making it).
    #[default]
    Absent,
    /// Being made again on a new image, its volumes kept.
    Updating,
    /// Not read yet: the worker just started, and says within seconds.
    Starting,
}

impl From<Option<SandboxState>> for SandboxProjectState {
    fn from(state: Option<SandboxState>) -> Self {
        match state {
            None => Self::Absent,
            Some(SandboxState::Running) => Self::Running,
            Some(SandboxState::Stopped) => Self::Stopped,
            Some(SandboxState::Unreachable) => Self::Unreachable,
            Some(SandboxState::Unavailable) => Self::Unavailable,
            Some(SandboxState::Updating) => Self::Updating,
            Some(SandboxState::Starting) => Self::Starting,
        }
    }
}

/// How a sandbox project began.
#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SandboxOrigin {
    /// A folder the person brought.
    #[default]
    Existing,
    New,
    Clone,
    /// A sandbox of a host's own Vendetta.
    Attached,
}
