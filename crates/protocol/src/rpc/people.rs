//! People, sharing, sandboxes, sandbox projects, jobs, and synced credentials.

use super::request;
use crate::schema::{Typed, typed};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// This group's typed methods, as `crate::schema::typed::<T>()`.
pub(crate) fn schemas() -> Vec<Typed> {
    vec![
        typed::<Jobs>(),
        typed::<PeopleAdd>(),
        typed::<PeopleConnect>(),
        typed::<PeopleRename>(),
        typed::<PeopleMaster>(),
        typed::<PeopleUpdate>(),
        typed::<PeopleRemovePlan>(),
        typed::<PeopleRemove>(),
        typed::<SandboxProjects>(),
        typed::<SandboxProjectCreate>(),
        typed::<SandboxProjectFinish>(),
        typed::<SandboxProjectRemovePlan>(),
        typed::<SandboxProjectRemove>(),
        typed::<SandboxStart>(),
        typed::<SandboxStop>(),
        typed::<SandboxRecreate>(),
        typed::<SandboxFetch>(),
        typed::<SandboxUpdate>(),
        typed::<SandboxesUpdateAll>(),
        typed::<PeopleOverviewRequest>(),
        typed::<SharingSet>(),
        typed::<SharingSources>(),
        typed::<SharingSearch>(),
        typed::<People>(),
        typed::<Shares>(),
        typed::<Share>(),
        typed::<Unshare>(),
        typed::<LeaveShare>(),
        typed::<ProxyTarget>(),
        typed::<ChatPeople>(),
        typed::<AddPersonNote>(),
        typed::<PersonNotes>(),
        typed::<ListSandboxes>(),
        typed::<FocusSandboxAgent>(),
        typed::<StartMaster>(),
        typed::<super::deletions::DeleteHistory>(),
        typed::<ReadAgentFileImage>(),
        typed::<ReadAgentPage>(),
        typed::<CredentialApprove>(),
        typed::<CredentialForget>(),
        typed::<CredentialList>(),
        typed::<CredentialSync>(),
        typed::<SandboxStats>(),
    ]
}

// Jobs

/// The worker's jobs, newest first: the newest 32, kept in memory and ended
/// with the worker.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Jobs {
    /// Another worker of the fleet, by name: its jobs, the owner's only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

request!(Jobs = "jobs" => JobList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct JobList {
    pub jobs: Vec<Job>,
}

/// A slow step the apps start: a person added, updated, or removed, a
/// sandbox project made, cloned, or removed, a sandbox recreated, or every
/// sandbox updated. It runs the CLI command that does the same in a terminal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Job {
    pub id: String,
    pub kind: JobKind,
    /// The person whose Vendetta it acts in; none for this one's own.
    pub person: Option<String>,
    /// The person or project it makes, changes, or removes; `all` for every one.
    pub target: String,
    /// The step it is on, or ended on; one of `steps`.
    pub step: Option<String>,
    pub steps: Vec<String>,
    pub state: JobState,
    /// Why it failed: the step's command and output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// What it does in words, when its kind's are not enough: "Turning Ana's
    /// Master off".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What a finished job made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<JobResult>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    PeopleAdd,
    PeopleUpdate,
    PeopleRemove,
    ProjectCreate,
    /// A project's origin cloned on this worker, for a launch there.
    ProjectClone,
    ProjectRemove,
    SandboxRecreate,
    SandboxesUpdate,
    /// A host made, started, stopped, updated, or destroyed (`host_*`).
    HostCreate,
    HostStart,
    HostStop,
    HostUpdate,
    HostDestroy,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    #[default]
    Running,
    Done,
    Failed,
}

/// What a finished job made, by its kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum JobResult {
    /// A `project_create`'s project.
    Made(Made),
    /// A `people_add`'s person, and how they connect a device: none when
    /// their Vendetta did not link in time.
    Added {
        name: String,
        connect: Option<Connect>,
    },
    /// A `project_clone`'s folder.
    Cloned { checkout: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Made {
    pub name: String,
}

/// A job started, or the one already doing it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct JobStarted {
    pub job: Job,
}

// People

/// Adds a person (`vendetta people add`) as a job (`people_add`), done once
/// their Vendetta links, at most a minute after its steps. Admin only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeopleAdd {
    /// A lowercase Linux user name.
    pub name: String,
    /// 1 to 40 characters with no quote, newline, or control character.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Their Vendetta's port, from 1024; one free is picked when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
}

request!(PeopleAdd = "people_add" => JobStarted);

/// A new pairing code made by the person's Vendetta over the link, and the
/// one address it works at. Admin only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeopleConnect {
    pub name: String,
}

request!(PeopleConnect = "people_connect" => Connect);

/// How a person connects a device.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Connect {
    pub url: String,
    pub code: String,
    /// What the QR code holds.
    pub qr: String,
    pub expires_ms: i64,
    /// What Copy invite copies.
    pub invite: String,
    /// The port address, only while their address needs fixing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_url: Option<String>,
}

/// Renames a person. Admin only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeopleRename {
    pub name: String,
    pub display_name: String,
}

request!(PeopleRename = "people_rename" => Renamed);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Renamed {
    pub name: String,
    pub display_name: String,
}

/// Turns a person's own Master on or off, as a job (`people_update`). Admin only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeopleMaster {
    pub name: String,
    pub on: bool,
}

request!(PeopleMaster = "people_master" => JobStarted);

/// Updates a person's configuration and workers on the admin's install, or
/// everyone's, as a job. Admin only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeopleUpdate {
    /// Everyone when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

request!(PeopleUpdate = "people_update" => JobStarted);

/// What removing a person removes, as `people remove` lists it. Admin only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeopleRemovePlan {
    pub name: String,
}

request!(PeopleRemovePlan = "people_remove_plan" => RemovalPlan);

/// A removal to confirm: `plan` goes back to carry it out, `lines` are shown.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct RemovalPlan {
    pub plan: String,
    pub lines: Vec<String>,
}

/// Removes a person, as a job, only while the plan is unchanged. Admin only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeopleRemove {
    /// The plan `people_remove_plan` gave.
    pub plan: String,
}

request!(PeopleRemove = "people_remove" => JobStarted);

// Sandbox projects and sandboxes: the person's own, or with `person`
// (admin only) another person's, carried out by that person's worker.

/// The sandbox projects, and the hosts a new one can run on.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxProjects {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
}

request!(SandboxProjects = "sandbox_projects" => SandboxProjectList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxProjectList {
    pub projects: Vec<SandboxProject>,
    /// The configured hosts a new project can run on.
    pub hosts: Vec<SandboxHost>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxProject {
    pub name: String,
    pub state: SandboxProjectState,
    /// The checkout it was cloned from.
    pub repo: String,
    pub origin: SandboxOrigin,
    /// It runs the image this install builds now.
    pub image_current: bool,
    /// Its memory limit.
    pub memory: Option<String>,
    /// Its live agents.
    pub agents: u64,
    /// Why it is `unavailable` or `unreachable`.
    pub error: Option<String>,
    /// The host it runs on; none for this host.
    #[serde(rename = "host")]
    pub on_host: Option<String>,
    /// Its provisioner: `docker`, `podman`, `vm`, or `microvm`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub runtime: String,
    /// Its branches not yet fetched into `repo`.
    pub unfetched: Vec<String>,
    pub shares: Vec<ProjectShare>,
}

/// A share of a project: its id and the person it is shared with.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ProjectShare {
    pub id: String,
    pub person: String,
}

/// A host of `[hosts]` and its tags.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxHost {
    pub name: String,
    pub tags: Vec<String>,
}

/// A sandbox project's sandbox, or `absent` while none is made.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SandboxProjectState {
    Running,
    Stopped,
    Unreachable,
    Unavailable,
    /// Being made again on a new image, its volumes kept.
    Updating,
    /// The container runtime is changing it now: `vendetta sandbox project list` alone.
    Busy,
    /// Configured or listed, not made yet.
    #[default]
    Absent,
}

impl From<Option<crate::SandboxState>> for SandboxProjectState {
    fn from(state: Option<crate::SandboxState>) -> Self {
        use crate::SandboxState::*;
        match state {
            None => Self::Absent,
            Some(Running) => Self::Running,
            Some(Stopped) => Self::Stopped,
            Some(Unreachable) => Self::Unreachable,
            Some(Unavailable) => Self::Unavailable,
            Some(Updating) => Self::Updating,
        }
    }
}

/// How a sandbox project began.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum SandboxOrigin {
    /// A folder the person brought.
    #[default]
    Existing,
    New,
    Clone,
    /// A sandbox of a host's own Vendetta.
    Attached,
}

/// Creates a sandbox project, as a job (`project_create`): `config`,
/// `image`, `clone`, `claude`, `create`, `restart`, `ready`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxProjectCreate {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub from: ProjectSource,
    /// The person's confirmation that an existing folder that is no git
    /// repository gets `git init` and one commit.
    #[serde(default, skip_serializing_if = "super::off")]
    pub make_git: bool,
    /// Asked by the admin's worker over the link.
    #[serde(default, skip_serializing_if = "super::off")]
    pub remote: bool,
    /// Its memory limit; the configured default when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<String>,
    /// The host of `[hosts]` it runs on (never a person's); this
    /// host when omitted.
    #[serde(default, rename = "host", skip_serializing_if = "Option::is_none")]
    pub on_host: Option<String>,
    /// A clone's name, when `from` names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its provisioner, as `sandbox_runtimes` lists them (`podman`, `vm`,
    /// `microvm`); `[sandboxes] runtime` when omitted. Kept for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    /// A VM runtime's sizes; each left out takes `[vms]`'s. Its `memory`
    /// wins over `memory`.
    #[serde(default, skip_serializing_if = "super::hosts::VmSize::is_empty")]
    pub size: super::hosts::VmSize,
}

request!(SandboxProjectCreate = "sandbox_project_create" => JobStarted);

/// What a project comes from: one of `existing` (a git repository of the
/// person's), `new` (an empty repository named so), or `clone` (a URL,
/// cloned with the person's git, named `name` or after it).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Finishes a recorded project that has no sandbox, from its own record, as
/// a `project_create` job.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxProjectFinish {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub name: String,
}

request!(SandboxProjectFinish = "sandbox_project_finish" => JobStarted);

/// What removing a sandbox project removes: its container, volumes, clone,
/// conversations, and shares, and its folder when Vendetta made it or
/// `delete_folder` says so. Owner callers only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxProjectRemovePlan {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub name: String,
    /// A folder the person brought goes too.
    #[serde(default, skip_serializing_if = "super::off")]
    pub delete_folder: bool,
}

request!(SandboxProjectRemovePlan = "sandbox_project_remove_plan" => ProjectRemovalPlan);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ProjectRemovalPlan {
    /// Goes back to `sandbox_project_remove`.
    pub plan: String,
    pub lines: Vec<String>,
    /// What would be lost, said plainly; also among `lines`.
    pub warnings: Vec<String>,
    /// The project's own folder.
    pub folder: String,
    /// Whether the person chooses if the folder goes: only for one they brought.
    pub folder_optional: bool,
    /// Whether this plan deletes the folder.
    pub delete_folder: bool,
}

/// Removes a sandbox project, as a job (`project_remove`), only while the
/// plan, its warnings included, is unchanged. Owner callers only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxProjectRemove {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// The plan `sandbox_project_remove_plan` gave.
    pub plan: String,
}

request!(SandboxProjectRemove = "sandbox_project_remove" => JobStarted);

/// The arguments of `sandbox_start`, `sandbox_stop`, `sandbox_fetch`, and
/// `sandbox_update`, as `vendetta sandbox` takes them.
macro_rules! sandbox_actions {
    ($($(#[$doc:meta])* $name:ident = $method:literal;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            /// Another person's, for the admin.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub person: Option<String>,
            pub name: String,
            /// `sandbox_update`'s ref to update its clone to.
            #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
            pub reference: Option<String>,
        }

        request!($name = $method => SandboxSaid);
    )*};
}

sandbox_actions! {
    /// Starts a sandbox, as `vendetta sandbox start`.
    SandboxStart = "sandbox_start";
    /// Stops a sandbox, as `vendetta sandbox stop`.
    SandboxStop = "sandbox_stop";
    /// Fetches a sandbox's branches into its project, as `vendetta sandbox fetch`.
    SandboxFetch = "sandbox_fetch";
    /// Updates a sandbox's clone, as `vendetta sandbox update`.
    SandboxUpdate = "sandbox_update";
}

/// What the sandbox command said.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxSaid {
    pub name: String,
    pub said: String,
}

/// Makes a sandbox again, as a job (`sandbox_recreate`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxRecreate {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub name: String,
    /// Stops a running sandbox first, which ends its agents; refused
    /// (`sandbox_busy`) while it runs without it.
    #[serde(default, skip_serializing_if = "super::off")]
    pub stop: bool,
}

request!(SandboxRecreate = "sandbox_recreate" => JobStarted);

/// Moves every sandbox onto this install's image, as one job
/// (`sandboxes_update`), or gives the one already running.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxesUpdateAll {}

request!(SandboxesUpdateAll = "sandboxes_update_all" => JobStarted);

// The overview and sharing

/// One read for People, a person, and each project screen: the admin's view
/// on the admin's worker, a person's own on theirs.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PeopleOverviewRequest {}

request!(PeopleOverviewRequest = "people_overview" => PeopleOverview);

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum PeopleOverview {
    Admin(AdminOverview),
    Person(PersonOverview),
}

/// The admin's view: People, Everyone, and each project's list.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AdminOverview {
    pub me: OverviewMe,
    pub everyone: EveryoneSharing,
    /// This worker's own agents' list.
    pub host: SharingList,
    pub people: Vec<OverviewPerson>,
    /// Each of the admin's sandbox projects' list.
    pub projects: BTreeMap<String, Vec<SharingItem>>,
    pub available: SharingAvailable,
    pub jobs: Vec<Job>,
}

/// A person's own view: their projects, what the admin gives them, and
/// everyone else with the projects shared each way.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PersonOverview {
    pub me: OverviewMe,
    /// None while no admin is in their directory.
    pub admin: Option<AdminSharing>,
    pub people: Vec<PersonViewPerson>,
}

/// This worker's person and their projects.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct OverviewMe {
    pub name: String,
    pub display_name: String,
    pub admin: bool,
    /// "3 projects · 1 shared with Ana".
    pub line: String,
    /// Sandbox projects first, then host ones; never Chats.
    pub projects: Vec<MyProject>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MyProject {
    pub name: String,
    pub sandbox: bool,
    /// A sandbox project's sandbox.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<SandboxProjectState>,
    /// A host project's folder, `~` for the home.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub shared_with: Vec<SharedWith>,
}

/// Someone a project is shared with, and the share.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SharedWith {
    pub person: String,
    pub display_name: String,
    pub share: String,
}

/// What every person and sandbox project gets.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct EveryoneSharing {
    pub line: String,
    pub sharing: Vec<SharingItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SharingList {
    pub sharing: Vec<SharingItem>,
}

/// Which rows a Sharing list shows at all.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SharingAvailable {
    pub claude: bool,
    pub git: bool,
    pub voice: bool,
    pub skills: bool,
    pub passwords: bool,
}

/// A person on the admin's People.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct OverviewPerson {
    pub name: String,
    pub display_name: String,
    pub status: PersonStatus,
    /// While `setting_up`: their add job.
    pub setup: Option<PersonSetup>,
    /// Their Vendetta runs another build than the admin's.
    pub outdated: bool,
    /// Their own Master is on.
    pub master: bool,
    /// What to ask before turning their Master off.
    pub master_off_confirm: String,
    pub address: Address,
    /// While `address.state` is `fix`: what to do.
    pub fix: Option<AddressFix>,
    /// Their connected accounts in one line ("GitHub ana-k").
    pub account: Option<String>,
    /// What People prints under the name.
    pub line: String,
    /// Theirs, then the admin's shared with them; never their Chats.
    pub projects: Vec<PersonProject>,
    /// Each of their projects' list.
    pub project_sharing: BTreeMap<String, Vec<SharingItem>>,
    /// Their list: Everyone's and theirs.
    pub sharing: Vec<SharingItem>,
}

/// Another person on a person's own People.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct PersonViewPerson {
    pub name: String,
    pub display_name: String,
    /// `online` or `offline`.
    pub status: PersonStatus,
    pub projects: Vec<PersonProject>,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PersonStatus {
    /// Their Vendetta is linked.
    Online,
    #[default]
    Offline,
    /// An add job runs or failed: `setup` says which.
    SettingUp,
    Removing,
}

/// A person's add job, or the step it failed on before a restart.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct PersonSetup {
    /// Empty when the job ended with an earlier worker.
    pub job: String,
    pub step: Option<String>,
    pub state: JobState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A project of another person's, or one of this person's shared with them.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct PersonProject {
    pub name: String,
    /// The person's name, or `me` for one of this person's.
    pub owner: String,
    /// Theirs and shared with this person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_with_me: Option<bool>,
    /// The share: received for theirs, given for this person's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub share: Option<String>,
    pub state: SandboxProjectState,
}

/// A person's one address.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Address {
    pub state: AddressState,
    pub url: String,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AddressState {
    Live,
    /// Served, but not live yet: `fix` says what to do.
    Fix,
    #[default]
    Offline,
}

/// What makes a person's address live.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct AddressFix {
    pub title: String,
    /// `{label, detail?, url?, copy?}` each: the exposing plugin's own steps,
    /// else Vendetta's.
    pub steps: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// On a person's worker: what the admin gives them, read-only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct AdminSharing {
    pub name: String,
    pub display_name: String,
    pub sharing: Vec<SharingItem>,
    pub project_sharing: BTreeMap<String, Vec<SharingItem>>,
}

/// What the admin gives a person and each of their projects, as the
/// admin's worker answers the link's `sharing_for`: nothing `here`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SharingFor {
    pub sharing: Vec<SharingItem>,
    pub project_sharing: BTreeMap<String, Vec<SharingItem>>,
}

/// One resolved entry of a Sharing list.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SharingItem {
    /// As the store keeps it: `claude`, `skill:humanizer`, `vault:pass://ID`.
    pub what: String,
    pub kind: SharingKind,
    pub title: String,
    pub detail: String,
    /// Where it comes from, widest first.
    pub sources: Vec<SharingSource>,
    /// Set on the target this list belongs to: its switch turns it off.
    pub here: bool,
    pub state: SharingState,
    /// Running sandboxes that take it when next recreated: Claude's only.
    pub restart: Vec<String>,
    /// Your own agents' or project's Claude, which they always have: no
    /// switch, only its source.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub always: bool,
    /// Claude's: where its login comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login: Option<SharingLogin>,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SharingKind {
    #[default]
    Claude,
    Git,
    Voice,
    Skill,
    /// Every tool of an MCP server.
    Mcp,
    /// One tool of an MCP server.
    Tool,
    Vault,
    Item,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SharingSource {
    Everyone,
    Person,
    Project,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SharingState {
    #[default]
    Ok,
    /// The target has its own of that name, which wins.
    Own,
    /// The admin's side has none now.
    Unavailable,
    /// The admin no longer has it; it serves nothing.
    Gone,
}

/// Where a Claude login comes from: this worker's own, or the coordinator's.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum LoginSource {
    #[default]
    Own,
    Coordinator,
}

/// A Claude item's login source.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SharingLogin {
    /// The source it uses now.
    pub uses: LoginSource,
    /// The source named on this list's own target; none: the worker's default.
    pub here: Option<LoginSource>,
    /// The worker's default (`[claude] login`).
    pub default: LoginSource,
    /// Whether to offer the choice: joined to a coordinator, or a source named.
    pub choose: bool,
}

/// Turns one sharing entry on or off, at once; or, with `login` and `what:
/// "claude"`, names where `to`'s Claude login comes from. Admin only;
/// agents set skills only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SharingSet {
    /// `everyone`, `host`, `person:NAME`, `project:NAME`, or `project:PERSON/NAME`.
    pub to: String,
    /// `claude` (`claude@own`, `claude@coordinator`), `git`, `voice`,
    /// `skill:NAME`, `mcp:NAME`, `tool:SERVER/TOOL`, `vault:SCHEME://VAULT`,
    /// or `item:SCHEME://VAULT/ITEM`.
    pub what: String,
    /// Required without `login`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// `own`, `coordinator`, or `default`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
}

request!(SharingSet = "sharing_set" => SharingSetAnswer);

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum SharingSetAnswer {
    Switched {
        entry: SharingEntry,
        on: bool,
    },
    /// `own`, `coordinator`, or `default`.
    Login {
        entry: SharingEntry,
        login: String,
    },
}

/// One store entry: `to` gets `what`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SharingEntry {
    pub to: String,
    pub what: String,
}

/// Every skill, MCP server, or vault the admin has, each with whether `to`
/// gets it and from where. Admin only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SharingSources {
    pub kind: SourcesKind,
    /// As [`SharingSet::to`].
    pub to: String,
}

request!(SharingSources = "sharing_sources" => SourcesAnswer);

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SourcesKind {
    #[default]
    Skill,
    Mcp,
    Vault,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SourcesAnswer {
    /// Whether what reports them runs.
    pub plugin: SourcesPlugin,
    pub items: Vec<SourceItem>,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SourcesPlugin {
    Running,
    #[default]
    Unavailable,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SourceItem {
    pub what: String,
    pub title: String,
    pub detail: String,
    pub state: SourceState,
    /// Why it is `refused`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Resolved for the target asked about.
    pub on: bool,
    pub sources: Vec<SharingSource>,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SourceState {
    #[default]
    Ok,
    /// Cannot be shared: `reason` says why.
    Refused,
    Failed,
    /// The target has its own of that name.
    Own,
    /// A vault of a locked provider.
    Locked,
}

/// The admin's password items by title, never a value. The owner's only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SharingSearch {
    /// 1 to 256 bytes; empty finds nothing.
    #[serde(default)]
    pub query: String,
    /// As [`SharingSet::to`].
    pub to: String,
    /// At most 50; 20 when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

request!(SharingSearch = "sharing_search" => SearchAnswer);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SearchAnswer {
    pub items: Vec<SearchItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SearchItem {
    /// `item:SCHEME://VAULT_ID/ITEM_ID`.
    pub what: String,
    pub title: String,
    /// Its vault's name.
    pub detail: String,
    pub on: bool,
}

// People and shares

/// This worker's person and the people it knows: names only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct People {}

request!(People = "people" => PeopleList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct PeopleList {
    pub me: Me,
    pub people: Vec<KnownPerson>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Me {
    pub name: String,
    pub display_name: String,
    pub admin: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct KnownPerson {
    pub name: String,
    pub display_name: String,
    pub admin: bool,
    pub state: crate::SharedState,
}

/// The shares this person gave and was given.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Shares {}

request!(Shares = "shares" => ShareList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ShareList {
    pub given: Vec<GivenShare>,
    pub received: Vec<ReceivedShare>,
}

/// A sandbox project this person shares with another, in full.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct GivenShare {
    pub id: String,
    pub project: String,
    /// The person's name.
    pub person: String,
    /// Their display name.
    pub name: String,
    pub created_ms: i64,
}

/// A sandbox project another person shares with this one.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ReceivedShare {
    pub id: String,
    pub project: String,
    /// The sharer's display name.
    pub by: String,
    /// The sharer's person name.
    pub person: String,
    pub state: crate::SharedState,
}

/// Shares a sandbox project in full with `person`; sharing the same again
/// gives the same share back.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Share {
    pub project: String,
    pub person: String,
}

request!(Share = "share" => Shared);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Shared {
    pub share: GivenShare,
}

/// Ends a share this person gave.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Unshare {
    pub id: String,
}

request!(Unshare = "unshare" => Unshared);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Unshared {
    pub unshared: String,
}

/// Ends a share another person gave this one, at the sharer's.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LeaveShare {
    pub id: String,
}

request!(LeaveShare = "leave_share" => Left);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Left {
    pub left: String,
}

/// A person's sandbox asks the admin's proxies, through its worker's link,
/// for its folders, made now if missing.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxyTarget {
    pub sandbox: String,
}

request!(ProxyTarget = "proxy_target" => ProxyFolders);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ProxyFolders {
    /// The Claude proxy target's folder.
    pub claude: String,
    /// The git proxy target's folder.
    pub git: String,
    /// Whether the admin's git proxy serves; without it no git socket comes.
    pub git_served: bool,
    /// Whether the sandbox takes the admin's Claude login, as the resolver says now.
    pub claude_login: bool,
}

// Notes between people: supervised plugins only.

/// Who sees a shared chat: the sharer, then each person its project is
/// shared with. `not_shared` for a chat no one else sees.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChatPeople {
    pub conversation_key: String,
}

request!(ChatPeople = "chat_people" => ChatPeopleList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ChatPeopleList {
    pub people: Vec<NotePerson>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct NotePerson {
    pub name: String,
    pub display_name: String,
}

/// A shared chat's notes between people, oldest first.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonNotes {
    pub conversation_key: String,
}

request!(PersonNotes = "person_notes" => NoteList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct NoteList {
    pub notes: Vec<PersonNote>,
}

/// A note in a shared chat, for its people, never its agent.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct PersonNote {
    /// Increasing in a chat.
    pub id: u64,
    pub at_ms: i64,
    pub from: NotePerson,
    pub text: String,
    pub mentions: Vec<NotePerson>,
}

/// A note by this worker's person, mentioning people of the chat. Refused,
/// keeping nothing, without a mention, with one not of the chat
/// (`not_in_chat`), or with empty or too long text.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddPersonNote {
    pub conversation_key: String,
    /// At most 4,000 characters.
    pub text: String,
    /// The people's names.
    pub mentions: Vec<String>,
}

request!(AddPersonNote = "add_person_note" => NoteAdded);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct NoteAdded {
    pub note: PersonNote,
}

// Sandboxes

/// Every configured project sandbox, and this worker's own place, `host`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListSandboxes {}

request!(ListSandboxes = "list_sandboxes" => SandboxList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxList {
    /// This worker's, then each other linked worker's.
    pub sandboxes: Vec<SandboxEntry>,
    /// This worker itself, the place `host`.
    pub host: HostPlace,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxEntry {
    pub name: String,
    pub state: SandboxProjectState,
    /// Its project, by name: the sandbox's own.
    pub project: String,
    pub repo: String,
    /// The image it runs.
    pub image: String,
    /// Whether it runs the image this install built or pulled last.
    pub image_current: bool,
    /// Its memory limit.
    pub memory: String,
    /// Its live agents.
    pub agents: u64,
    /// Why it is `unavailable` or `unreachable`.
    pub error: Option<String>,
    /// Made from another image than this install's: update-all moves it.
    pub outdated: bool,
    /// The host it runs on; none for this host.
    #[serde(rename = "host")]
    pub on_host: Option<String>,
    /// A sandbox of a host's own Vendetta, whose image reads current.
    pub attached: bool,
    /// Its provisioner on its host: `docker`, `podman`, `vm`, or `microvm`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub runtime: String,
    /// `linux` for every sandbox.
    pub os: String,
    /// The owner's tags, which project files select places by.
    pub tags: Vec<String>,
    /// Another linked worker's sandbox: that worker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<SandboxWorker>,
}

/// The linked worker a sandbox is on.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxWorker {
    /// Its id at the coordinator.
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct HostPlace {
    pub os: String,
    pub tags: Vec<String>,
}

/// Opens a sandbox agent's host attach pane, if needed, and selects and
/// zooms the agent's pane inside the sandbox; the caller then navigates to
/// the host pane. Names the agent by a `list_agents` handle or its wrapped
/// `process_key`. Refused for an agent.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusSandboxAgent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_key: Option<String>,
}

request!(FocusSandboxAgent = "focus_sandbox_agent" => SandboxAgentFocused);

/// The host tmux pane, session, and window to navigate to.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxAgentFocused {
    pub id: String,
    pub process_key: String,
    pub host_pane: String,
    pub tmux_session_id: String,
    pub window: String,
    pub window_index: u32,
    /// Whether the attach pane was opened now.
    pub created: bool,
}

/// Starts the Master from `[master.start]`, in Chats, or finds it running.
/// On another worker it starts there, through the coordinator.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StartMaster {}

request!(StartMaster = "start_master" => MasterStarted);

/// Where the Master runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MasterStarted {
    /// `SESSION:WINDOW.PANE`; empty for a person's Master without a host pane.
    pub target: String,
    pub tmux_session_id: String,
    pub window: String,
    pub pane: String,
    pub server_key: String,
    /// The Master's project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// Whether it was started now.
    pub created: bool,
    /// A person's Master, in their Chats sandbox: the rest of
    /// `create_agent`'s receipt there.
    #[serde(flatten)]
    pub receipt: Map<String, Value>,
}

/// A sandbox agent's image at `path`, an absolute path inside the sandbox,
/// at most 8 MiB. Refused for a host agent. Never retried.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentFileImage {
    pub id: String,
    pub path: String,
}

request!(ReadAgentFileImage = "read_agent_file_image" => AgentFileImage);

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentFileImage {
    pub id: String,
    /// Validated as an image; its data base64.
    pub image: crate::MessageImage,
}

/// A sandbox agent's page from the sandbox's own pages folder: its file name
/// without `.html`. Refused for a host agent.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentPage {
    pub id: String,
    pub page: String,
}

request!(ReadAgentPage = "read_agent_page" => AgentPage);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct AgentPage {
    pub id: String,
    pub page: String,
    /// The page's HTML, base64.
    pub data: String,
}

/// Each linked sandbox's state and, while it runs, its figures. Supervised
/// plugins and callers no agent runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxStats {
    /// Each one's writable layer too, which the runtime is slow to size.
    #[serde(default, skip_serializing_if = "super::off")]
    pub disk: bool,
}

request!(SandboxStats = "sandbox_stats" => SandboxStatsList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxStatsList {
    /// By name.
    pub sandboxes: Vec<SandboxFigures>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SandboxFigures {
    pub name: String,
    pub state: SandboxProjectState,
    /// A share of its CPU limit, else of this host's cores, 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
    /// Bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
    /// Its runtime's memory limit, in bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_limit: Option<u64>,
    /// Its writable layer, in bytes, with `disk`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk: Option<u64>,
}

// Synced credentials: the owner's only.

/// Syncs a credential, new or changed: a new one is sealed to every enrolled
/// worker, a changed one to its holders now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CredentialSync {
    pub name: String,
    /// The value, base64.
    pub value: String,
    /// The `refresh:NAME` lease's epoch to push under, when not the one held here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<u64>,
}

request!(CredentialSync = "credential_sync" => CredentialPushed);

/// Gives `worker`, by name or id, joined later, the key of `name`, which this
/// worker holds.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CredentialApprove {
    pub name: String,
    pub worker: String,
}

request!(CredentialApprove = "credential_approve" => CredentialPushed);

/// The version the coordinator keeps now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct CredentialPushed {
    pub name: String,
    pub version: u64,
    pub at_ms: i64,
}

/// Each synced credential, who holds it, and who waits for approval.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CredentialList {}

request!(CredentialList = "credential_list" => Credentials);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Credentials {
    pub credentials: Vec<SyncedCredential>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SyncedCredential {
    pub name: String,
    pub version: u64,
    /// The workers it is sealed to, by id.
    pub holders: Vec<String>,
    /// Enrolled workers it is not sealed to, by id.
    pub pending: Vec<String>,
    pub pending_workers: Vec<PendingWorker>,
    /// Whether this worker keeps its current version, sealed to its id now.
    pub here: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct PendingWorker {
    pub id: String,
    pub name: String,
}

/// `name` is synced no more; each worker keeps what it had.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CredentialForget {
    pub name: String,
}

request!(CredentialForget = "credential_forget" => CredentialForgotten);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct CredentialForgotten {
    /// Whether it was synced.
    pub forgotten: bool,
}
