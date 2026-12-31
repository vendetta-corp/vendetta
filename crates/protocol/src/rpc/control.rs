//! The worker's other agent, project, schedule, and resource methods (`src/control/methods/`).

use super::{off, request};
use crate::rpc;
use crate::schema::{Typed, typed};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// This group's typed methods, as `crate::schema::typed::<T>()`.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![
        typed::<rpc::schedules::ListSchedules>(),
        typed::<rpc::schedules::PreviewSchedule>(),
        typed::<rpc::schedules::ScheduleSync>(),
        typed::<rpc::deletions::DeleteSelection<crate::deletion::Deletion>>(),
        typed::<AdoptDeclared>(),
        typed::<AgentPlace>(),
        typed::<CallerIdentity>(),
        typed::<CheckLinks>(),
        typed::<CheckProjectFile>(),
        typed::<ConfirmMasterStart>(),
        typed::<FleetResources>(),
        typed::<HarnessCall>(),
        typed::<ToolsHarnessImport>(),
        typed::<MasterFeed>(),
        typed::<NotifyReply>(),
        typed::<ProjectFiles>(),
        typed::<ResourcesSnapshot>(),
        typed::<HarnessLimits>(),
        typed::<WorkerMemory>(),
        typed::<SetDeclared>(),
        typed::<TeamUpdate>(),
    ]
}

/// An answer that says nothing but that the call was done.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Done {}

// Project files.

/// The project files Vendetta found, each declared agent's state, and what
/// waits for the owner's approval.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectFiles {}

request!(ProjectFiles = "project_files" => crate::project_file::Listing);

/// A `vendetta.toml` as an agent just wrote it, checked before it is
/// committed; trust is not looked at.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckProjectFile {
    pub path: String,
}

request!(CheckProjectFile = "check_project_file" => CheckedProjectFile);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CheckedProjectFile {
    pub path: String,
    /// Why it does not check; null when it does.
    pub error: Option<String>,
}

/// The owner binds a declared agent to one already running, so trusting
/// the project starts none beside it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdoptDeclared {
    /// The project's root as `project_files` names it.
    pub folder: String,
    /// The file's `worker`; without it, the one that lists a file of this folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The agent's id in the file.
    pub id: String,
    /// The running agent: its handle, conversation key, or process key.
    pub agent: String,
    /// The file's hash as `project_files` showed it.
    pub hash: String,
}

request!(AdoptDeclared = "adopt_declared" => Adopted);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Adopted {
    pub folder: String,
    pub id: String,
    /// The conversation it is bound to.
    pub conversation_key: String,
}

/// Inside a sandbox, which of its agents its host's project file declares,
/// by this worker's own keys. Only the sandbox's host, over its link.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetDeclared {
    pub keys: Vec<String>,
}

request!(SetDeclared = "set_declared" => Done);

// Agents.

/// Where a listed agent works: its work tree's top and branch. Supervised
/// plugins only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentPlace {
    pub id: String,
}

request!(AgentPlace = "agent_place" => WorkTree);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkTree {
    /// The work tree's top; null outside a git repository.
    pub top: Option<String>,
    pub branch: Option<String>,
}

/// Who is calling: the nearest agent among the caller's ancestors, its
/// working directory, and whether it is the owner.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CallerIdentity {}

/// The calling agent's quiet turn, a manager's, needs the owner after all.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotifyReply {}

/// This worker's host as its resources plugin reads it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResourcesSnapshot {}

/// What holds the worker's heap: glibc's counts and its sampled sites.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkerMemory {
    /// The most sites listed, largest first: 30 when absent.
    #[serde(default)]
    pub top: Option<usize>,
}

/// What [`report`] says.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Report {
    /// glibc's own count: bytes in use, free inside the heap, and in mappings
    /// of their own.
    pub in_use: u64,
    pub free: u64,
    pub mapped: u64,
    /// Whether sampling runs in this process.
    pub sampling: bool,
    /// Live samples by stack, the largest first: estimated bytes and samples.
    pub sites: Vec<Site>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Site {
    pub bytes: u64,
    pub samples: u64,
    /// Each frame as `PATH+0xADDRESS`, the address `addr2line -e PATH` reads.
    pub frames: Vec<String>,
}

/// Every other linked worker's `resources_snapshot`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetResources {}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Caller {
    /// The calling agent's conversation; null for the owner or no agent.
    pub conversation_key: Option<String>,
    /// The caller's working directory, when it can be read.
    pub cwd: Option<String>,
    pub owner: bool,
}

/// Whether the reply was flagged for the owner.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Flagged {
    pub conversation_key: String,
    pub flagged: bool,
    /// No quiet turn of the caller's runs; `reason` says so.
    #[serde(default, skip_serializing_if = "off")]
    pub rejected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Which `vendetta://` links in an agent's final reply surely open nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckLinks {
    /// The reply; only its first 256 KiB is read.
    pub text: String,
}

request!(CheckLinks = "check_links" => Links);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Links {
    #[serde(default)]
    pub unresolved: Vec<Unresolved>,
}

/// A link that opens nothing, and why.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Unresolved {
    pub link: String,
    pub reason: String,
}

// The Master and teams across workers.

/// The Master's start the chat router saw through: carried on only while the
/// Master is still the one it started; with no start waiting, confirmed at once.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfirmMasterStart {
    pub project: String,
    /// Its pane, `SESSION:WINDOW.PANE`.
    pub target: String,
    pub server_key: String,
    /// Its handle.
    pub id: String,
}

request!(ConfirmMasterStart = "confirm_master_start" => Confirmed);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Confirmed {
    pub confirmed: bool,
}

/// The command feed's prompt from another worker, for this worker's Master:
/// only through the coordinator's link.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MasterFeed {
    pub text: String,
    /// The command feed's name.
    pub name: String,
}

request!(MasterFeed = "master_feed" => Told);

/// Whether a prompt Vendetta sent an agent was taken.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Told {
    /// Why it was not taken; null when it was.
    pub refused: Option<String>,
}

/// What another worker tells a manager of this one's, as a team update or a
/// manager's notice: only through the coordinator's link.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TeamUpdate {
    /// The manager's conversation.
    pub manager: String,
    /// 1 to 64 KiB.
    pub text: String,
    /// A team update, whose turn is quiet, rather than a notice.
    pub update: bool,
    /// Whom it is from, as the manager sees it.
    pub name: String,
    /// The owner's request in a new manager's brief, which names its conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// The made host it is from, set by the coordinator: the manager gets the
    /// text quoted, as that host's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

request!(TeamUpdate = "team_update" => Told);

// Harnesses.

/// One call of a harness a plugin serves, for a process of the owner's that
/// is not the worker, such as the scheduler.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessCall {
    pub harness: String,
    /// The harness protocol's request, `{method, params}`
    /// (`vendetta_harness::rpc::Request`).
    pub request: Value,
}

request!(HarnessCall = "harness_call" => HarnessAnswer);

/// What a harness's login has used of its limits, here and on each other
/// linked worker of the owner's.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessLimits {
    pub harness: String,
}

request!(HarnessLimits = "harness_limits" => LimitsHere);

/// Numbers and reset times, and of the login its email.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LimitsHere {
    /// This worker's name; empty without a coordinator.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Empty until the harness has read them; absent when it does not run
    /// here or knows none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<Vec<crate::relayed::Limit>>,
    /// The email of the login they are of, where the harness knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// The other workers that answered and run the harness.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workers: Vec<WorkerLimits>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkerLimits {
    pub id: String,
    pub name: String,
    pub limits: Vec<crate::relayed::Limit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

/// The harness's answer to the request, as the harness protocol defines it
/// for its method (`crates/harness/src/rpc.rs`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct HarnessAnswer(pub Value);

/// What each harness on this host holds of the owner's skills and MCP servers
/// (`op: list`), or the removal of those the owner confirmed (`op: remove`):
/// the harness plugins' `tools_import`. The owner's, at their terminal, list
/// included: no agent or plugin calls it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolsHarnessImport {
    /// `list` or `remove`.
    pub op: String,
    /// One harness; without, every harness that is running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// For `remove`: the skills to take out of the harness's folders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    /// For `remove`: the exact entries of those skills, as `list` gave their
    /// `path`: a skill goes only from an entry named here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// For `remove`: the servers to take out of the harness's config.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<String>,
}

request!(ToolsHarnessImport = "tools_harness_import" => ToolsHarnessImported);

/// Each harness's `tools_import` answer, or `{"error": "…"}`, by harness id.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToolsHarnessImported {
    pub results: Map<String, Value>,
}

// Resources.

/// A worker's host as its resources plugin reads it, or `off`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HostResources {
    /// The worker runs no resources plugin, which a gone worker is not.
    #[serde(default, skip_serializing_if = "off")]
    pub off: bool,
    /// The resources plugin's `snapshot`, its fields as it gives them.
    #[serde(flatten)]
    pub snapshot: Map<String, Value>,
}

request!(ResourcesSnapshot = "resources_snapshot" => HostResources);
request!(WorkerMemory = "worker_memory" => Report);
request!(FleetResources = "fleet_resources" => FleetHosts);
request!(CallerIdentity = "caller_identity" => Caller);
request!(NotifyReply = "notify_reply" => Flagged);

/// Every other enrolled worker's host; none without a coordinator.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FleetHosts {
    #[serde(default)]
    pub workers: Vec<WorkerResources>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkerResources {
    pub id: String,
    pub name: String,
    /// Its `resources_snapshot`; absent when it did not answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<HostResources>,
    /// It is enrolled but did not answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unreachable: bool,
}
