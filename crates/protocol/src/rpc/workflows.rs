//! Workflows (docs/workflows.md): instructions per role and team settings,
//! installed from a repository and applied everywhere or to chosen projects.

use super::request;
use crate::rpc::launch::Choice;
use crate::schema::{Typed, typed};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// This group's typed methods.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![
        typed::<Workflows>(),
        typed::<WorkflowReview>(),
        typed::<WorkflowInstall>(),
        typed::<WorkflowUpdate>(),
        typed::<WorkflowRemove>(),
        typed::<WorkflowSet>(),
        typed::<WorkflowEffective>(),
        typed::<AgentInstructions>(),
    ]
}

/// Who an agent is to Vendetta, which picks the instructions it gets.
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
#[serde(rename_all = "lowercase")]
pub enum Role {
    Master,
    Manager,
    Member,
    Agent,
}

impl Role {
    pub const ALL: [Role; 4] = [Role::Master, Role::Manager, Role::Member, Role::Agent];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::Master => "master",
            Role::Manager => "manager",
            Role::Member => "member",
            Role::Agent => "agent",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.as_str() == text)
    }
}

/// What a workflow's text is for: every role (`all`) or one.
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
#[serde(rename_all = "lowercase")]
pub enum Part {
    All,
    Master,
    Manager,
    Member,
    Agent,
}

impl Part {
    pub const ALL: [Part; 5] = [
        Part::All,
        Part::Master,
        Part::Manager,
        Part::Member,
        Part::Agent,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Part::All => "all",
            Part::Master => "master",
            Part::Manager => "manager",
            Part::Member => "member",
            Part::Agent => "agent",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.as_str() == text)
    }

    pub fn role(role: Role) -> Self {
        match role {
            Role::Master => Part::Master,
            Role::Manager => Part::Manager,
            Role::Member => Part::Member,
            Role::Agent => Part::Agent,
        }
    }
}

/// What a manager's new agents run on, unless its create or its team's own
/// choices name it: a default harness, whether they start headless (without a
/// terminal), and a model and effort per harness.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Team {
    /// The harness a manager's new agents run on, by id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// Whether a manager's new agents start headless (without a terminal) or
    /// regular (in a terminal) by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headless: Option<bool>,
    #[serde(flatten)]
    pub providers: BTreeMap<String, Choice>,
}

impl Team {
    pub fn is_empty(&self) -> bool {
        self.harness.is_none()
            && self.headless.is_none()
            && self.providers.values().all(Choice::is_empty)
    }
}

/// How managers run their teams: only what the worker enforces.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Manager {
    /// A member's news unanswered this long reminds its manager (`[teams]
    /// remind_after`'s form: `15m`, `2h`, `off`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remind_after: Option<String>,
    /// The most members a manager's team takes from its own creates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_members: Option<u32>,
    /// Whether a manager may start sub-managers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_managers: Option<bool>,
}

impl Manager {
    pub fn is_empty(&self) -> bool {
        self.remind_after.is_none() && self.max_members.is_none() && self.sub_managers.is_none()
    }
}

/// A role a workflow names beyond the built-in four, such as `reviewer`:
/// an agent created with it reads its base role's text and its own, and runs
/// on its harness, model, and effort unless its create names them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct NamedRole {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The built-in role it also takes: `member` unless named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Role>,
    /// Its text: a file in the workflow's folder (in a manifest), or the text
    /// itself (as the worker serves it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(flatten)]
    pub team: Team,
}

/// A value a workflow's text reads as `{{NAME}}`, which the owner may set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Param {
    Bool(bool),
    Number(i64),
    Text(String),
}

impl std::fmt::Display for Param {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Param::Bool(value) => write!(f, "{value}"),
            Param::Number(value) => write!(f, "{value}"),
            Param::Text(value) => f.write_str(value),
        }
    }
}

/// Every workflow the config names, installed or not.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Workflows {}

request!(Workflows = "workflows" => WorkflowsView);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkflowsView {
    #[serde(default)]
    pub workflows: Vec<WorkflowEntry>,
}

/// Where a workflow applies: every project, or those named, less those skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Scope {
    /// `None`: every project.
    #[serde(default)]
    pub projects: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skip_projects: Vec<String>,
    /// `None`: every role it has text for.
    #[serde(default)]
    pub roles: Option<Vec<Role>>,
}

/// One workflow as the owner configured it and as it was installed.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkflowEntry {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Its repository as the owner gave it, or its local folder.
    #[serde(default)]
    pub source: String,
    /// The branch or tag it follows.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// The commit it is pinned to; none for a local folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// A local folder, read live.
    #[serde(default)]
    pub local: bool,
    /// Vendetta's own, shipped and updated with it.
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub enabled: bool,
    /// Its place among workflows of the same scope: lower first, then by name.
    #[serde(default)]
    pub order: i64,
    #[serde(default)]
    pub scope: Scope,
    /// Its text by part, the owner's additions after.
    #[serde(default)]
    pub instructions: BTreeMap<Part, String>,
    #[serde(default)]
    pub added: BTreeMap<Part, String>,
    #[serde(default)]
    pub team: Team,
    #[serde(default)]
    pub manager: Manager,
    /// Its named roles, their text read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, NamedRole>,
    /// Its params as they apply: the owner's over the workflow's.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Param>,
    /// Why it applies nowhere: not installed, or its files do not check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Fetches a workflow and reads it, applying nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowReview {
    /// `OWNER/REPO[/FOLDER]`, `HOST/OWNER/REPO[/FOLDER]`, or a git URL or
    /// path with `//FOLDER` after it.
    pub source: String,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
}

request!(WorkflowReview = "workflow_review" => Reviewed);

/// A fetched workflow, whole, at the commit the owner confirms.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Reviewed {
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub source: String,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    pub commit: String,
    #[serde(default)]
    pub instructions: BTreeMap<Part, String>,
    #[serde(default)]
    pub team: Team,
    #[serde(default)]
    pub manager: Manager,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, NamedRole>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, Param>,
    /// One line for each agent and schedule it declares (format 2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declared: Vec<String>,
    /// The commit installed now, when it is installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<String>,
    /// What changed against the installed commit, a unified diff a file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<String>,
}

/// Installs a workflow at the commit the owner saw: the owner's.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowInstall {
    pub source: String,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// The commit reviewed; refused when the source moved since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Read the folder live instead of pinning a commit: a local folder only.
    #[serde(default)]
    pub live: bool,
    /// `None`: every project; `Some([])`: installed, applying nowhere yet.
    #[serde(default)]
    pub projects: Option<Vec<String>>,
}

request!(WorkflowInstall = "workflow_install" => WorkflowEntry);

/// Moves an installed workflow to the commit the owner saw.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowUpdate {
    pub name: String,
    pub commit: String,
}

request!(WorkflowUpdate = "workflow_update" => WorkflowEntry);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowRemove {
    pub name: String,
}

request!(WorkflowRemove = "workflow_remove" => super::plugins::Done);

/// Changes the owner's settings of a workflow; a field left out stays.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowSet {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
    /// Replaces where it applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// The owner's text after the workflow's, by part; empty removes it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub add: BTreeMap<Part, String>,
    /// Replaces the owner's team settings for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<Team>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<Manager>,
    /// The owner's params, each over the workflow's; replaces those set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<BTreeMap<String, Param>>,
}

request!(WorkflowSet = "workflow_set" => WorkflowEntry);

/// What applies in a project to a role, with each setting's origin.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkflowEffective {
    pub project: String,
    pub roles: Vec<Role>,
}

request!(WorkflowEffective = "workflow_effective" => Effective);

/// One workflow's text in an agent's instructions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Section {
    pub workflow: String,
    /// Its commit, short, or `local`.
    pub commit: String,
    pub text: String,
}

/// A setting's value and the workflow that set it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Origin<T> {
    pub value: T,
    pub from: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<Origin<String>>,
    /// Whether a manager's new agents start headless (without a terminal) by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headless: Option<Origin<bool>>,
    /// By provider, each of model and effort with its origin.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub models: BTreeMap<String, Origin<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub efforts: BTreeMap<String, Origin<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remind_after: Option<Origin<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_members: Option<Origin<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_managers: Option<Origin<bool>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Effective {
    /// The workflows that apply, in order.
    #[serde(default)]
    pub sections: Vec<Section>,
    /// What the agent reads: the sections under their headings; empty when none.
    #[serde(default)]
    pub text: String,
    /// SHA-256 of `text`, hex.
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub settings: Settings,
}

/// The instructions a listed agent gets: an agent its own, a supervised
/// plugin (its harness's) any agent's, the owner any.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentInstructions {
    /// Its process or conversation key; the caller's own when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

request!(AgentInstructions = "agent_instructions" => Instructions);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Instructions {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub roles: Vec<Role>,
    /// The named role it took at its create, whose text follows its roles'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default)]
    pub sections: Vec<Section>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub digest: String,
}
