//! Chat groups, sharing metadata, settings sources, and logins.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// A project another person shares: their display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_by: Option<String>,
    /// A project another person shares: whether their worker answers, from
    /// its chats or, with none yet, from the share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_state: Option<PeerState>,
    /// The project's sandbox, when it is a sandbox project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<AgentSandbox>,
    /// The project record this group is (`agents projects`' `id`), by which
    /// groups are keyed; absent for another person's shared project, whose
    /// ids are theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

impl Group {
    /// What lists and pins call it.
    pub fn title(&self) -> String {
        project_title(&self.name, self.shared_by.as_deref())
    }
}

/// What stands between a shared project's name and its sharer's.
pub const SHARED_BY: &str = " · ";

/// What lists and pins call a project: its name, and for one another person
/// shares also whose it is, as this person may have one of that name.
pub fn project_title(name: &str, shared_by: Option<&str>) -> String {
    match shared_by {
        Some(by) => format!("{name}{SHARED_BY}{by}"),
        None => name.to_owned(),
    }
}

/// Whether another person's worker answers.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PeerState {
    Linked,
    /// What it shows is the last it reported, and it takes no input.
    Unreachable,
}

/// A project another person shares with this one, in full.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SharedFrom {
    /// The sharer's display name.
    pub by: String,
    pub state: PeerState,
}

/// Someone this person shares the project with.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ShareTo {
    pub id: String,
    /// Their display name.
    pub name: String,
}

/// Where a settings row's value comes from: a settings page's `toggle_row`
/// bound to a config key carries it as `source` (docs/dev/plugin-ui-settings.md,
/// "Where a value comes from"). `default`: neither layer sets it; `coordinator`:
/// the coordinator's shared layer ("From coordinator"); `here`: this worker's
/// config.toml ("Set here"). On the coordinator's own Settings, `coordinator`
/// is the shared layer every worker takes.
#[typeshare]
#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SettingSource {
    #[default]
    Default,
    Coordinator,
    Here,
}

/// A settings row's action on a shared value: `override_here` copies it into
/// this worker's config.toml; `reset_to_shared` removes this worker's own, so
/// the shared value applies. Each is `{action, args: {key}}`, `key` the row's
/// dotted config key.
pub const OVERRIDE_HERE: &str = "override_here";
pub const RESET_TO_SHARED: &str = "reset_to_shared";

/// Where a Claude login comes from: this worker's own, or the coordinator's.
#[typeshare]
#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LoginSource {
    #[default]
    Own,
    Coordinator,
}

/// A provider whose login an agent runs on: its harness's own, or the
/// coordinator's through its proxy (#370).
#[typeshare]
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LoginProvider {
    /// Anthropic's Claude login.
    Claude,
    /// The ChatGPT login Codex uses.
    Codex,
    /// The Google login Antigravity uses.
    Google,
    /// The harness's own login or provider config (its `/login`): its
    /// source is always `own`.
    Native,
}

impl LoginProvider {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Google, Self::Native];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Google => "google",
            Self::Native => "native",
        }
    }

    /// How the apps name it: "Claude", "Codex", "Google"; the harness's
    /// own is named with its harness.
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Google => "Google",
            Self::Native => "Its own login",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|provider| provider.name() == text)
    }
}

/// A login: a provider and where it comes from. `agents create`'s
/// `login` (the one a new agent starts on), a running agent's `login` and
/// `logins` in `agents info`.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentLogin {
    pub provider: LoginProvider,
    pub source: LoginSource,
}

/// A login a new agent of a harness can start on here.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LaunchLogin {
    pub provider: LoginProvider,
    pub source: LoginSource,
    /// What the Login row calls a harness's own login ("omp's own login");
    /// it words the others by the place's computer ("Claude on desk").
    pub label: String,
    /// There is no such login: a `coordinator` one the coordinator does not
    /// have, an `own` one neither it nor this worker has. An agent started on
    /// it would wait at its sign-in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
    /// The coordinator serves this worker no such login, which the config or
    /// Sharing names: it runs no proxy for it, or the worker joined none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unserved: bool,
}

/// What placement rules deny one harness on one place (`options.placement`).
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PlacementVerdict {
    /// Set: the harness may not start there, saying why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The logins it may not start on there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logins: Vec<DeniedLogin>,
    /// What a start there takes when it differs from the harness's
    /// `default_login`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_login: Option<AgentLogin>,
}

/// A login a placement rule denies, and why.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeniedLogin {
    pub provider: LoginProvider,
    pub source: LoginSource,
    pub reason: String,
}

/// Whether a project sandbox can be reached (docs/sandboxes.md).
#[typeshare]
#[derive(
    Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SandboxState {
    #[default]
    Running,
    /// Its container is stopped: its conversations are exited until resumed.
    Stopped,
    /// Its container runs but Vendetta cannot reach it: the state shown is the
    /// last one reported, and the agent takes no input until it is back.
    Unreachable,
    /// The container runtime cannot be used.
    Unavailable,
    /// Its container is being made again on a new image, its volumes kept.
    Updating,
}
