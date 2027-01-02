//! The coordinator's contract (docs/protocol.md, "Coordinator"): enrolled
//! workers and their registry, a worker's link status, leases for jobs that
//! run once per user, and releases with the rollout that installs one on
//! every worker together. A worker with no `[coordinator]` table answers
//! `coordinator_status` with `off` and refuses the rest.

use super::{conversation::Origin, request};
use crate::BuildInfo;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The worker ↔ coordinator link's protocol, by what each number added.
/// 2: the coordinator's proxies, as pipes (`connect`) and the welcome's
/// `proxies`. 3: one proxy target per sandbox and host, each pipe naming
/// its `target`, and `proxy_folders`. 5: a worker's `sandboxes`, and
/// targets named `sandbox:`. 6: a worker's `plugins_state` and the
/// coordinator's `installs`. 7: resumable pipes across worker and
/// coordinator restarts (`connect.id`, `resume_pipe`, `resumed_pipe`). 8: a
/// call about another worker's agent is one [`FleetCall`]. 9: a worker's
/// live agents, only those that changed (`agents`). 10: a deletion that waited
/// for a worker, which it refuses of a chat started again since. 11: a
/// worker's other lists, only the rows that changed (`list`), and the agents of
/// people who share with it. 12: a whole call with the rights of the
/// coordinator's own app, and which pictures it drew (`pictures`). 13: which
/// harnesses a worker can start (`harnesses`). 14: where the chats live that were
/// moved (`homes`). 15: chats that move (`home_move`). 16: what goes along with one
/// (`home_about`'s `marks` and `launch`), and the messages that waited for it (`take_waiting`).
/// 17: a worker's `plugin_offers` list (services, UI contributions, page names).
/// 18: running agents move (`waiting` state, `home_ready`, `home_waiting`). 19: what
/// a worker's Master starts on now, when that changes (`master_start`). 20: the coordinator keeps
/// group chats, and tells a worker what is new in them (`group_*`, `groups`, `chat_log`).
/// 21: a worker brings it the groups it kept itself (`group_bring`, `group_hand_over`).
/// 22: people in groups (`group_people`, `group_for_person`, `group_add_person`, `group_person`).
/// 23: it looks at the file of a group before that is handed over (`group_bring`). 24: one call
/// for every job that runs once (`leases_sync`), placement rules for plugins, and a computer that
/// serves the proxies: its folders (`holder_folders`), and what is offered told again as it
/// changes (`proxies`).
pub const LINK_PROTOCOL_MIN: u32 = 6;
pub const LINK_PROTOCOL: u32 = 24;
/// The first link protocol over which a worker asks for jobs ([`LeasesSync`]): over an older one
/// it is granted none, and so runs no plugin that runs once.
pub const LEASES_PROTOCOL: u32 = 24;
/// The oldest link protocol that hears of the proxies' holder.
pub const HOLDERS_PROTOCOL: u32 = 24;
/// The first link protocol over which a worker's app reaches the groups the coordinator keeps.
pub const GROUPS_PROTOCOL: u32 = 20;
/// The first link protocol over which a worker brings its own groups (`group_joining`).
pub const JOINING_PROTOCOL: u32 = 23;
/// The first link protocol over which a worker's people reach the groups they are in
/// (`group_people`).
pub const PEOPLE_PROTOCOL: u32 = 22;
/// A worker's call for what its owner's app reads of the coordinator's own message log:
/// `{method, params}`, a `chat_log*` method and its own.
pub const GROUP_LOG: &str = "group_log";
/// The first link protocol that tells a worker's [`MasterStart`] after its hello.
pub const MASTER_START_PROTOCOL: u32 = 19;
/// The first link protocol that tells a worker's `plugin_offers` list.
pub const OFFERS_PROTOCOL: u32 = 17;
/// The oldest link protocol a worker sends its coordinator calls to other
/// workers over.
pub const CALLS_PROTOCOL: u32 = 8;
/// The oldest link protocol the coordinator works with a worker over: one that
/// speaks an older one hears of the coordinator alone, its update first.
pub const WORKERS_PROTOCOL: u32 = 12;

/// A change that needs the coordinator while the link is down.
pub const COORDINATOR_UNREACHABLE: &str = "coordinator_unreachable";
/// A call that reached another worker, whose answer did not come: it may have run.
pub const WORKER_UNCERTAIN: &str = "worker_uncertain";
/// Said of a call asked again under its request id while its first ask runs.
pub const STILL_RUNS: &str = "is still running; ask again under the same ID for its result";
/// Said of a call for a worker that was removed: it never comes back under its id.
pub const WORKER_REMOVED: &str = "worker_unreachable: its worker is not one of the coordinator's";
/// A coordinator's method called on a worker.
pub const NOT_COORDINATOR: &str = "not_coordinator";
/// A write under a lease whose epoch is no longer the job's.
pub const LEASE_STALE: &str = "lease_stale";
/// A release whose signature or digest does not check, or whose publisher
/// the worker does not trust.
pub const RELEASE_REFUSED: &str = "release_refused";

/// One whole call between workers, `fleet_call`: on this one, for this agent,
/// do this. The asking worker sends it to the coordinator, which sends it to
/// the one it names with that worker's own keys. It names an agent or
/// conversation by `key`, a worker by `worker`, or the Master's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetCall {
    pub method: String,
    #[serde(default)]
    pub params: Value,
    /// The agent's process key, or with `history` its conversation's. A
    /// handle (`id`) among `params` is found again by it where it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub history: bool,
    /// The worker's id, or its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// The worker that runs the Master, which the coordinator knows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub master: bool,
    /// Who speaks, for a call with words for an agent, as the asking worker
    /// decided it; without one the words are nobody's known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// Who asks, for a plugin or service call, as the asking worker decided it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<Value>,
    /// The worker that runs the call remembers its answer by this: asked
    /// again, it gives that and runs nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// A worker id: 16 lowercase hex digits, given by the coordinator at join.
pub fn valid_worker_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// The registry.

/// Whether the coordinator hears from an enrolled worker now.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum WorkerState {
    Linked,
    /// Linked, by a Vendetta older than [`WORKERS_PROTOCOL`]: it hears of its
    /// update, and no other worker reaches it.
    NeedsUpdate,
    #[default]
    Unreachable,
}

/// A sandbox one worker hosts, as `list_workers` shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkerSandbox {
    pub name: String,
    #[serde(default)]
    pub state: String,
    /// What the sandbox's link said it runs; absent until it linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// It runs another build than its worker: recreate it to update.
    #[serde(default)]
    pub outdated: bool,
}

/// One enrolled worker.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Worker {
    pub id: String,
    pub name: String,
    /// `linux` or `macos`.
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub state: WorkerState,
    /// Linked as the coordinator last stopped, and not back since: `unreachable`
    /// may only mean that the coordinator just started.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaited: bool,
    #[serde(default)]
    pub last_seen_ms: i64,
    /// What it ran when it last linked.
    #[serde(default, flatten)]
    pub build: BuildInfo,
    /// It runs another commit than the coordinator; when either has no
    /// revision (a build from a changed checkout), another build.
    #[serde(default)]
    pub outdated: bool,
    /// Its app endpoint, where apps go when the coordinator is down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_url: Option<String>,
    /// The owner's pick ([`worker_icon_valid`]); absent, the default for `os`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Set for a run's worker (`coordinator_invite_for`): its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<vendetta_app_wire::RunKind>,
    #[serde(default)]
    pub sandboxes: Vec<WorkerSandbox>,
    #[serde(default)]
    pub leases: Vec<Lease>,
}

/// Every enrolled worker. Any client: a worker answers what its coordinator
/// last said.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListWorkers {}

request!(ListWorkers = "list_workers" => ListWorkersReply);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ListWorkersReply {
    #[serde(default)]
    pub workers: Vec<Worker>,
}

/// Where each plugin that runs once runs, as the coordinator decides it. The owner and
/// supervised plugins, on any computer.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginRuns {}

request!(PluginRuns = "plugin_runs" => PluginRunsReply);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginRunsReply {
    /// The coordinator can't be reached: only what this computer holds is listed.
    #[serde(default)]
    pub away: bool,
    #[serde(default)]
    pub jobs: Vec<PluginRun>,
}

/// One job of a plugin that runs once, its computers by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PluginRun {
    pub plugin: String,
    pub job: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_on: Option<String>,
    /// Who gets it after that one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// The other computers that can't run it now.
    #[serde(default)]
    pub cannot: Vec<CannotRun>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CannotRun {
    pub computer: String,
    pub why: String,
}

/// A single-use code a worker joins with, for 10 minutes. Owner only,
/// on the coordinator.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorInvite {
    /// The joining worker's name; else the name it gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

request!(CoordinatorInvite = "coordinator_invite" => Invitation);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Invitation {
    pub code: String,
    pub expires_ms: i64,
}

/// Unenrolls a worker: its token is refused, its leases dropped, and later
/// credential syncs leave it out. Owner only, on the coordinator.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorRemove {
    pub id: String,
}

request!(CoordinatorRemove = "coordinator_remove" => super::control::Done);

/// Makes the library of an enrolled computer the fleet's, whatever its id and revision:
/// after it was moved, restored or lost. Owner only, on the coordinator.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorLibrary {
    pub id: String,
}

request!(CoordinatorLibrary = "coordinator_library" => super::control::Done);

/// Sets a worker's icon, or with none its default. The owner only; a worker
/// passes it to its coordinator over the link.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkerSetIcon {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

request!(WorkerSetIcon = "worker_set_icon" => super::control::Done);

pub use vendetta_app_wire::workers::{WORKER_ICONS, worker_icon, worker_icon_valid};

// A worker's side.

/// A worker's link to its coordinator.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    /// No `[coordinator]` table: the worker works alone, as without one.
    #[default]
    Off,
    Linking,
    Linked,
    Unreachable,
}

/// This worker's coordinator and its link. Any client, on a worker.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorStatus {}

request!(CoordinatorStatus = "coordinator_status" => CoordinatorStatusReply);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CoordinatorStatusReply {
    #[serde(default)]
    pub state: LinkState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<String>,
    /// This worker's name in the fleet, as the coordinator last said; absent
    /// while `off` or before it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_name: Option<String>,
    /// When `state` last changed; absent while `off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
    /// The leases this worker holds.
    #[serde(default)]
    pub leases: Vec<Lease>,
    /// The worker that runs the Master, as the coordinator last said; absent
    /// while `off` or before it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master: Option<MasterWorker>,
    /// The coordinator's proxies this worker uses, as it last said; absent
    /// while `off` or while it serves none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxies: Option<Proxies>,
    /// The coordinator's own app, `wss://…/v1`, as it last said; absent while
    /// `off` or while it runs none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_url: Option<String>,
    /// The web app's address, where links to that app open; absent when it has none of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_address: Option<String>,
    /// How long this worker, just started or linked, still waits to hear which of its chats live
    /// at another by now: until then it goes on with none by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaits_homes_ms: Option<u64>,
}

/// The proxies a coordinator runs for its workers (docs/dev/coordinator-proxies.md):
/// the owner's Claude login, and git for these hosts. Told at each welcome.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Proxies {
    #[serde(default)]
    pub claude: bool,
    #[serde(default)]
    pub git: Vec<String>,
    /// The plugins offered whose computer is not linked now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub away: Vec<String>,
}

impl Proxies {
    pub fn any(&self) -> bool {
        self.claude || !self.git.is_empty()
    }
}

/// The worker that runs the Master: `[coordinator] master_worker`, else the
/// first worker enrolled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MasterWorker {
    pub id: String,
    pub name: String,
}

// Enrollment and the link, worker to coordinator.

/// What `vendetta coordinator join URL CODE` sends.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Join {
    pub code: String,
    pub name: String,
    pub os: String,
    pub arch: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub build: String,
    /// The worker's Ed25519 identity key, base64: it signs the releases this
    /// worker publishes.
    pub identity_pub: String,
    /// The worker's X25519 key, base64: synced credentials are sealed to it.
    pub seal_pub: String,
}

/// The coordinator's answer to a [`Join`]; it keeps only the token's
/// SHA-256.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Joined {
    pub worker_id: String,
    pub token: String,
}

/// What a worker's Master starts on there, as its hello says it
/// (`master_harness`, `master_logins`), told again when it changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterStart {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logins: Option<MasterLogins>,
}

/// A link's first frame, worker to coordinator, over TLS.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkHello {
    pub worker_id: String,
    pub token: String,
    /// [`LINK_PROTOCOL`]; another is refused.
    pub protocol: u32,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub build: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_url: Option<String>,
    /// The harness its Master starts on, when it starts one by a harness:
    /// the coordinator's pick of the Master's worker skips one whose
    /// placement rules deny it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_harness: Option<String>,
    /// What that harness starts with there, for placement rules naming
    /// logins: a Master start names none, so it takes these defaults, or
    /// where rules deny them the first allowed of `offered`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_logins: Option<MasterLogins>,
    /// Its plugins, as `plugins_state` says them again on each change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins_state: Option<PluginsState>,
}

// The computer a launch on `auto` runs on.

/// The first link protocol that tells a worker's harnesses.
pub const HARNESSES_PROTOCOL: u32 = 13;
/// The first by which a worker leaves alone what lives elsewhere, and goes on with what moves to it
/// ([`super::homes`]).
pub const HOMES_PROTOCOL: u32 = 15;
/// The first by which a chat moves: both computers and the coordinator speak it, or it stays.
pub const MOVES_PROTOCOL: u32 = 18;

/// A harness of a worker's, and why no agent of it starts on its host now: the
/// program is missing, a placement rule denies it, or it is signed out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HarnessHere {
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// Asks the coordinator for the computer whose turn it is, `fleet_pick_place`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PickPlace {
    pub harness: String,
    /// The project's record; none for a chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// The workers that refused this launch, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<String>,
}

/// The computer picked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickedPlace {
    /// Its worker's name.
    pub worker: String,
    /// The place there as every worker names it: `WORKER` or `WORKER/SANDBOX`.
    pub place: String,
    /// It takes `create_agent`'s `picked`.
    #[serde(default)]
    pub checks: bool,
}

/// The coordinator's plugin that picks for Auto, its service too, and its method.
pub const PLACES: &str = "places";
pub const PICK_PLACE: &str = "pick_place";

/// Asks that plugin for the computer of a launch: one of the `candidates`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickOf {
    pub harness: String,
    /// None for a chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<PickProject>,
    /// The next in turn first.
    pub candidates: Vec<PickCandidate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickProject {
    pub id: String,
    pub name: String,
}

/// A computer the launch may run on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickCandidate {
    /// Its worker's name.
    pub computer: String,
    /// `linux` or `macos`.
    pub os: String,
    pub tags: Vec<String>,
    /// How many agents it lists.
    pub agents: usize,
    /// It has the project; else it clones it first.
    pub has_project: bool,
}

/// What the plugin answers: a candidate's `computer`, or none for the next in turn.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickNamed {
    #[serde(default)]
    pub computer: Option<String>,
}

// Plugins installed where they are enabled (docs/coordinator.md, "Fleet installs").

/// A plugin a worker has: its name, where from (`shipped`, `index`, or a
/// repository), and its commit.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstalledPlugin {
    pub name: String,
    pub source: String,
    pub commit: String,
}

/// Where a worker stands with a plugin its config turns on and it lacks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum InstallState {
    /// Fetched and read; it installs once the owner confirms.
    NeedsConfirm,
    Installing,
    Installed,
    /// It can't install there, and why ("no macOS build").
    Failed {
        reason: String,
    },
    /// It has the plugin from another source, which it keeps.
    Keeps {
        source: String,
    },
}

impl InstallState {
    /// Whether the worker is done with it: installed, or keeping its own copy.
    pub fn settled(&self) -> bool {
        matches!(self, InstallState::Installed | InstallState::Keeps { .. })
    }
}

/// A plugin a worker's config turns on and it lacks: what it would install
/// (`commit` empty when it could not read one) and where it stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WantedPlugin {
    pub name: String,
    pub source: String,
    pub commit: String,
    /// What it asks for, as the owner would confirm it.
    pub asks: Vec<String>,
    pub state: InstallState,
}

/// A worker's plugins, at link and whenever they change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginsState {
    pub installed: Vec<InstalledPlugin>,
    pub wanted: Vec<WantedPlugin>,
}

/// One worker of a fleet install: its id and name, and where it stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetInstallWorker {
    pub id: String,
    pub name: String,
    pub state: InstallState,
}

/// One `(plugin, source, commit)` some worker's config turns on and lacks:
/// what it asks for, whether the owner confirmed it for every worker, and
/// each target worker. `id` names it for `plugin_install_confirm`; new asks
/// get a new one. `retry` is the store's version at its last
/// `plugin_install_retry`: a worker that failed it reads it again when it
/// sees one higher than at its last read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetInstall {
    pub id: u64,
    pub plugin: String,
    pub source: String,
    pub commit: String,
    pub asks: Vec<String>,
    pub confirmed: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub retry: u64,
    pub workers: Vec<FleetInstallWorker>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// The coordinator's `installs.json`, which every link hears whole on each change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FleetInstalls {
    pub version: u64,
    pub entries: Vec<FleetInstall>,
}

/// The coordinator's fleet installs, asked through this worker's link. The
/// owner only (their terminal: no agent or plugin); refused
/// `coordinator_unreachable:` while the link is down.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginInstalls {}

request!(PluginInstalls = "plugin_installs" => FleetInstalls);

/// Confirms fleet install `id` for every worker, now and later: the
/// coordinator pins its source and commit in the untargeted `[[shared]]`.
/// The owner only, as `plugin_installs`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginInstallConfirm {
    pub id: u64,
}

request!(PluginInstallConfirm = "plugin_install_confirm" => FleetInstall);

/// Has each worker that failed fleet install `id` read it again. The owner
/// only, as `plugin_installs`; refused when no worker failed it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PluginInstallRetry {
    pub id: u64,
}

request!(PluginInstallRetry = "plugin_install_retry" => FleetInstall);

/// The logins a worker's Master harness takes and may take, by source.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MasterLogins {
    pub defaults: Vec<crate::rpc::ui::AgentLogin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<crate::LoginProvider>,
    pub offered: Vec<crate::rpc::ui::AgentLogin>,
}

// Leases.

/// The job of plugin `name`, which runs once for the whole fleet: its own id, or
/// `chat:NAME:OWNER` for one whose table names an `owner_id`, so two owners' chats run side by
/// side.
pub fn plugin_job(name: &str, owner: Option<&str>) -> String {
    match owner {
        Some(owner) => format!("chat:{name}:{owner}"),
        None => name.to_owned(),
    }
}

/// The plugin whose job `job` is, if it is a plugin's.
pub fn job_plugin(job: &str) -> Option<&str> {
    match job.split(':').collect::<Vec<_>>().as_slice() {
        [name] | ["chat", name, _] => Some(name),
        _ => None,
    }
}

/// Whether `job` is one a single computer runs for the whole fleet: a plugin's id,
/// `chat:NAME:OWNER`, or `refresh:CREDENTIAL`.
pub fn valid_job(job: &str) -> bool {
    let part = |value: &str| {
        !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
    };
    let plugin = |name: &str| {
        part(name)
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    match job.split(':').collect::<Vec<_>>().as_slice() {
        [name] => plugin(name),
        ["chat", name, owner] => plugin(name) && part(owner),
        ["refresh", credential] => part(credential),
        _ => false,
    }
}

/// A grant: `holder` runs `job` until `expires_ms` unless renewed. `epoch`
/// rises with each grant of the job; every write the lease guards carries
/// it, and a stale one is refused ([`LEASE_STALE`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Lease {
    pub job: String,
    pub holder: String,
    pub epoch: u64,
    pub expires_ms: i64,
}

/// Which library of skills and MCP servers a computer has: `library.json`'s
/// `id` and `revision`, empty and 0 with none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LibraryClaim {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub revision: u64,
}

/// A job its worker holds, at the epoch it was granted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HeldJob {
    pub job: String,
    pub epoch: u64,
    /// For the library's job: the library this computer has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryClaim>,
}

/// A job a worker would run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WantedJob {
    pub job: String,
    /// Why it can't run there now; it is granted none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lacks: Option<Lacks>,
    /// As [`HeldJob::library`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LibraryClaim>,
}

/// Why a computer can't run a job, with a sentence that says it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case", tag = "why", content = "says")]
pub enum Lacks {
    MissingProgram(String),
    MissingKey(String),
    NotSetUp(String),
    /// Its operating system can't run it.
    System(String),
}

impl Lacks {
    pub fn says(&self) -> &str {
        match self {
            Self::MissingProgram(says)
            | Self::MissingKey(says)
            | Self::NotSetUp(says)
            | Self::System(says) => says,
        }
    }
}

/// Renews every job this worker holds and asks for every other it wants, all
/// in one call. On the link only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LeasesSync {
    pub held: Vec<HeldJob>,
    pub wants: Vec<WantedJob>,
}

/// Who runs each job asked about.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LeasesSynced {
    pub jobs: Vec<JobAnswer>,
}

/// One job's grant, this worker's or another's; an empty `holder` while no
/// worker has it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct JobAnswer {
    pub lease: Lease,
    /// It is to run elsewhere: this worker stops it and releases the lease
    /// once its process has exited.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hand_over: bool,
}

request!(LeasesSync = "leases_sync" => LeasesSynced);

/// Gives a grant up before it expires.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LeaseRelease {
    pub job: String,
    pub epoch: u64,
}

request!(LeaseRelease = "lease_release");

// Projects held by the coordinator.

/// A place a worker can run agents on, as it reports it: `host` or one of
/// its sandboxes; in a reply, another worker's as `WORKER` or
/// `WORKER/SANDBOX` by that worker's name, with its id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkerPlace {
    pub place: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub worker: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// A worker's projects, filed with the coordinator's: each record with this
/// worker's own checkouts (the coordinator replaces what it held of them),
/// its places, and its project-file trust by project id, which counts only
/// at a worker's first sync. On the link only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectsSync {
    #[serde(default)]
    pub records: Vec<super::projects::ProjectRecord>,
    #[serde(default)]
    pub places: Vec<WorkerPlace>,
    #[serde(default)]
    pub trust: serde_json::Map<String, serde_json::Value>,
}

request!(ProjectsSync = "projects_sync" => ProjectsSyncReply);

/// Every record as the caller sees it: its own checkouts with no `worker`,
/// the others' named theirs; the other workers' places; and the trust.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectsSyncReply {
    /// The caller's name.
    #[serde(default)]
    pub me: String,
    #[serde(default)]
    pub records: Vec<super::projects::ProjectRecord>,
    #[serde(default)]
    pub places: Vec<WorkerPlace>,
    #[serde(default)]
    pub trust: serde_json::Map<String, serde_json::Value>,
    /// Each project's declared agents' bindings, by project id, as the
    /// worker that runs its file last sent them ([`ProjectsBindings`]).
    #[serde(default)]
    pub bindings: serde_json::Map<String, serde_json::Value>,
    /// The workflows each project's file applies, by project id, as the
    /// worker that runs its file last sent them ([`ProjectsWorkflows`]).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub workflows: std::collections::BTreeMap<String, Vec<String>>,
    /// The workers on hosts another worker made, runs among them, by name:
    /// none runs a project's file. Such a caller is told itself alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<String>,
    /// The workers that are runs, by name, the caller too when it is one:
    /// none has a declared agent placed on it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<String>,
}

/// The bindings of a project's declared agents, from the worker that runs
/// its file: keys wrapped as their worker's, places by worker name, no
/// folder. Another worker that comes to run the file takes them up.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectsBindings {
    pub id: String,
    pub agents: Vec<serde_json::Value>,
}

request!(ProjectsBindings = "projects_bindings");

/// The workflows a project's file applies (approved, in its order), from
/// the worker that runs its file; none drops them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectsWorkflows {
    pub id: String,
    pub workflows: Vec<String>,
}

request!(ProjectsWorkflows = "projects_workflows");

/// `project_set` as the coordinator serves it: `default_place` as the
/// caller names places. Answers the record as the caller sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectsSet {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_place: Option<String>,
}

request!(ProjectsSet = "projects_set" => super::projects::ProjectRecord);

/// Sets a project's trust (`trusted` as the worker keeps it), or removes it
/// with none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectsTrust {
    pub id: String,
    #[serde(default)]
    pub trusted: Option<serde_json::Value>,
}

request!(ProjectsTrust = "projects_trust");

// Releases and rollouts.

/// One file of a release, installed at `path` under the install prefix
/// (`bin/vendetta`, `share/vendetta/marketplace/vendetta/gym/app.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseFile {
    pub path: String,
    /// Lowercase hex.
    pub sha256: String,
    /// Unix permission bits.
    pub mode: u32,
    pub size: u64,
}

/// What a release is, as its publisher signed it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManifest {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub build: String,
    /// The target it runs on, as `x86_64-unknown-linux-gnu`.
    pub triple: String,
    pub files: Vec<ReleaseFile>,
    /// The SHA-256 of the archive that carries `files`.
    pub archive_sha256: String,
    pub published_ms: i64,
    /// The publishing worker's identity key, base64.
    pub publisher: String,
}

impl ReleaseManifest {
    /// The bytes a signature covers: the manifest's JSON in field order.
    pub fn signed_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a manifest serializes")
    }
}

/// A manifest and its publisher's Ed25519 signature over
/// [`ReleaseManifest::signed_bytes`], base64. A worker installs it only when
/// `publisher` is among its `release_keys` and every digest matches.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub manifest: ReleaseManifest,
    pub signature: String,
}

/// The releases the coordinator keeps: the newest two per triple. Owner
/// only, on the coordinator.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListReleases {}

request!(ListReleases = "list_releases" => ListReleasesReply);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ListReleasesReply {
    #[serde(default)]
    pub releases: Vec<ReleaseManifest>,
}

/// Installs `revision` on the coordinator, then on every enrolled worker at
/// once, each with its triple's release. If any fails its health check,
/// every one rolls back. Owner only, on the coordinator; refused while a
/// rollout runs, or while a worker of the owner's is not linked or its triple
/// has no release. The hosts workers made have no part in it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RolloutStart {
    pub revision: String,
}

request!(RolloutStart = "rollout_start" => Rollout);

/// The current or last rollout. Any client, on the coordinator.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RolloutStatus {}

request!(RolloutStatus = "rollout_status" => RolloutStatusReply);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RolloutStatusReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollout: Option<Rollout>,
}

/// Where a rollout is. The coordinator goes first; then all workers apply
/// together, and are healthy together or all roll back.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RolloutPhase {
    #[default]
    Coordinator,
    Workers,
    RollingBack,
    Done,
    RolledBack,
}

/// One participant's part in a rollout.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    #[default]
    Waiting,
    Applying,
    /// Relinked with the new build, answering, its plugins up.
    Healthy,
    Failed,
    RolledBack,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RolloutWorker {
    pub id: String,
    pub state: UpdateState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What its sandboxes' update did once the worker was healthy: `started`,
    /// `running`, `done`, `failed`, or `unreachable`. Its own outcome: it
    /// never rolls anything back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandboxes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandboxes_error: Option<String>,
}

/// A host a worker made, which a rollout leaves out: it runs its image's
/// Vendetta, so `vendetta host update` moves it on, and a run ends instead.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RolloutLeftOut {
    pub id: String,
    pub name: String,
    /// The name of the worker that made it; none once that one is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by: Option<String>,
    /// Whether it is a run, which is never updated: it ends with its agents.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run: bool,
    /// The link protocol it last linked with; for one that has not linked, the
    /// coordinator's as it was left out.
    pub link_protocol: u32,
    /// Calls no longer go over `link_protocol`: it is reached again once
    /// updated. Known once the coordinator runs the release.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Rollout {
    pub revision: String,
    /// The revision every participant returns to on a rollback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    pub phase: RolloutPhase,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    pub coordinator: UpdateState,
    #[serde(default)]
    pub workers: Vec<RolloutWorker>,
    /// The hosts workers made, as they come and go until it ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<RolloutLeftOut>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::Request;
    use serde::de::DeserializeOwned;
    use serde_json::json;

    fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: T) {
        let text = serde_json::to_string(&value).unwrap();
        assert_eq!(serde_json::from_str::<T>(&text).unwrap(), value, "{text}");
    }

    fn build() -> BuildInfo {
        BuildInfo {
            version: "0.9.0".into(),
            revision: Some("4e932e4d".into()),
            build: "0123456789abcdef".into(),
        }
    }

    fn lease() -> Lease {
        Lease {
            job: "chat:telegram:me".into(),
            holder: "00112233aabbccdd".into(),
            epoch: 3,
            expires_ms: 60_000,
        }
    }

    #[test]
    fn registry_and_status_round_trip() {
        round_trip(ListWorkersReply {
            workers: vec![Worker {
                id: "00112233aabbccdd".into(),
                name: "arch".into(),
                os: "linux".into(),
                arch: "x86_64".into(),
                tags: vec!["gpu".into()],
                state: WorkerState::Linked,
                awaited: false,
                last_seen_ms: 5,
                build: build(),
                outdated: false,
                app_url: Some("wss://arch.example.ts.net/v1".into()),
                icon: Some("🦀".into()),
                sandboxes: vec![WorkerSandbox {
                    name: "groceries".into(),
                    state: "running".into(),
                    version: Some("0.8.0".into()),
                    outdated: true,
                }],
                leases: vec![lease()],
                run: None,
            }],
        });
        round_trip(Invitation {
            code: "abc".into(),
            expires_ms: 1,
        });
        round_trip(CoordinatorStatusReply {
            state: LinkState::Linked,
            url: Some("wss://coordinator/v1/worker".into()),
            worker_id: Some("00112233aabbccdd".into()),
            worker_name: Some("desk".into()),
            since_ms: Some(2),
            leases: vec![lease()],
            master: Some(MasterWorker {
                id: "00112233aabbccdd".into(),
                name: "desk".into(),
            }),
            proxies: Some(Proxies {
                claude: true,
                git: vec!["git.example.dev".into()],
                away: Vec::new(),
            }),
            app_url: Some("wss://coordinator-app/v1".into()),
            web_address: Some("https://web.example".into()),
            awaits_homes_ms: Some(3),
        });
    }

    #[test]
    fn a_worker_alone_reads_off_and_its_build_is_flat() {
        let off: CoordinatorStatusReply = serde_json::from_value(json!({})).unwrap();
        assert_eq!(off.state, LinkState::Off);
        assert_eq!(
            serde_json::to_value(&off).unwrap(),
            json!({"state": "off", "leases": []})
        );
        let hello = LinkHello {
            worker_id: "00112233aabbccdd".into(),
            token: "t".into(),
            protocol: LINK_PROTOCOL,
            version: "0.9.0".into(),
            revision: None,
            build: "0123456789abcdef".into(),
            app_url: None,
            master_harness: None,
            master_logins: None,
            plugins_state: None,
        };
        let value = serde_json::to_value(&hello).unwrap();
        assert_eq!(value["version"], "0.9.0");
        assert_eq!(value["build"], "0123456789abcdef");
        round_trip(hello);
    }

    #[test]
    fn enrollment_round_trips_and_refuses_unknown_fields() {
        let join = Join {
            code: "abc".into(),
            name: "arch".into(),
            os: "linux".into(),
            arch: "x86_64".into(),
            tags: vec![],
            version: "0.9.0".into(),
            revision: Some("4e932e4d".into()),
            build: "0123456789abcdef".into(),
            identity_pub: "aWQ=".into(),
            seal_pub: "c2VhbA==".into(),
        };
        let mut value = serde_json::to_value(&join).unwrap();
        round_trip(join);
        round_trip(Joined {
            worker_id: "00112233aabbccdd".into(),
            token: "t".into(),
        });
        value["extra"] = json!(1);
        assert!(serde_json::from_value::<Join>(value).is_err());
        assert!(serde_json::from_value::<CoordinatorRemove>(json!({"id": "x", "y": 1})).is_err());
        assert_eq!(ListWorkers {}.params().unwrap(), json!({}));
        assert_eq!(
            CoordinatorInvite { name: None }.params().unwrap(),
            json!({})
        );
    }

    #[test]
    fn a_job_is_a_plugins_or_a_credentials() {
        assert_eq!(plugin_job("telegram", Some("42")), "chat:telegram:42");
        assert_eq!(plugin_job("forges", None), "forges");
        assert_eq!(job_plugin("chat:telegram:42"), Some("telegram"));
        assert_eq!(job_plugin("forges"), Some("forges"));
        assert_eq!(job_plugin("refresh:claude"), None);
        for job in [
            "forges",
            "claude-proxy",
            "chat:telegram:42",
            "refresh:claude",
        ] {
            assert!(valid_job(job), "{job:?}");
        }
        for job in [
            "",
            "Forges",
            "chat:telegram",
            "chat::me",
            "x:y:z:w",
            "refresh:",
            "refresh:a:b",
        ] {
            assert!(!valid_job(job), "{job:?}");
        }
        round_trip(lease());
        round_trip(LeasesSync {
            held: vec![HeldJob {
                job: "forges".into(),
                epoch: 4,
                library: None,
            }],
            wants: vec![WantedJob {
                job: "ntfy".into(),
                lacks: Some(Lacks::NotSetUp("its url is not set".into())),
                library: None,
            }],
        });
    }

    #[test]
    fn releases_and_rollouts_round_trip() {
        let manifest = ReleaseManifest {
            version: "0.9.0".into(),
            revision: Some("4e932e4d".into()),
            build: "0123456789abcdef".into(),
            triple: "x86_64-unknown-linux-gnu".into(),
            files: vec![ReleaseFile {
                path: "bin/vendetta".into(),
                sha256: "ab".repeat(32),
                mode: 0o755,
                size: 10,
            }],
            archive_sha256: "cd".repeat(32),
            published_ms: 7,
            publisher: "aWQ=".into(),
        };
        let signed = manifest.signed_bytes();
        assert_eq!(signed, manifest.signed_bytes());
        assert!(
            String::from_utf8(signed)
                .unwrap()
                .contains("\"revision\":\"4e932e4d\"")
        );
        round_trip(Release {
            manifest: manifest.clone(),
            signature: "c2ln".into(),
        });
        round_trip(ListReleasesReply {
            releases: vec![manifest],
        });
        round_trip(RolloutStatusReply {
            rollout: Some(Rollout {
                revision: "4e932e4d".into(),
                previous: Some("cd19291f".into()),
                phase: RolloutPhase::RollingBack,
                started_ms: 1,
                ended_ms: None,
                coordinator: UpdateState::Healthy,
                workers: vec![
                    RolloutWorker {
                        id: "00112233aabbccdd".into(),
                        state: UpdateState::Healthy,
                        error: None,
                        sandboxes: Some("done".into()),
                        sandboxes_error: None,
                    },
                    RolloutWorker {
                        id: "ffeeddccbbaa9988".into(),
                        state: UpdateState::Failed,
                        error: Some("no relink in 60 s".into()),
                        sandboxes: None,
                        sandboxes_error: None,
                    },
                ],
                left_out: vec![RolloutLeftOut {
                    id: "0123456789abcdef".into(),
                    name: "lab".into(),
                    made_by: Some("desk".into()),
                    run: false,
                    link_protocol: LINK_PROTOCOL_MIN,
                    cut_off: true,
                }],
            }),
        });
        assert_eq!(
            serde_json::to_value(RolloutPhase::RolledBack).unwrap(),
            json!("rolled_back")
        );
    }

    #[test]
    fn worker_ids_are_sixteen_hex_digits() {
        assert!(valid_worker_id("00112233aabbccdd"));
        for id in [
            "",
            "00112233AABBCCDD",
            "00112233aabbccd",
            "00112233aabbccdg",
        ] {
            assert!(!valid_worker_id(id), "{id:?}");
        }
    }
}
