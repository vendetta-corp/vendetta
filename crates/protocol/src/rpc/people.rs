//! People, sharing, machines, container projects, jobs, and synced credentials.

use super::request;
use crate::schema::{Typed, typed};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// This group's methods whose arguments and answer no wire type carries yet.
pub const UNTYPED: &[&str] = &[];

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
        typed::<ContainerProjects>(),
        typed::<ContainerProjectCreate>(),
        typed::<ContainerProjectFinish>(),
        typed::<ContainerProjectRemovePlan>(),
        typed::<ContainerProjectRemove>(),
        typed::<MachineStart>(),
        typed::<MachineStop>(),
        typed::<MachineRecreate>(),
        typed::<MachineFetch>(),
        typed::<MachineUpdate>(),
        typed::<MachinesUpdateAll>(),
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
        typed::<ListMachines>(),
        typed::<FocusMachineAgent>(),
        typed::<StartMaster>(),
        typed::<super::deletions::DeleteHistory>(),
        typed::<ReadAgentFileImage>(),
        typed::<ReadAgentPage>(),
        typed::<CredentialApprove>(),
        typed::<CredentialForget>(),
        typed::<CredentialList>(),
        typed::<CredentialSync>(),
        typed::<MachineStats>(),
    ]
}

// Jobs

/// The worker's jobs, newest first: the newest 32, kept in memory and ended
/// with the worker.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Jobs {}

request!(Jobs = "jobs" => JobList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct JobList {
    pub jobs: Vec<Job>,
}

/// A slow step the apps start: a person added, updated, or removed, a
/// container project made, cloned, or removed, a machine recreated, or every
/// machine updated. It runs the CLI command that does the same in a terminal.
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
    MachineRecreate,
    MachinesUpdate,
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

// Container projects and machines: the person's own, or with `person`
// (admin only) another person's, carried out by that person's worker.

/// The container projects, and the boxes a new one can run on.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerProjects {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
}

request!(ContainerProjects = "container_projects" => ContainerProjectList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ContainerProjectList {
    pub projects: Vec<ContainerProject>,
    /// The configured boxes a new project can run on.
    pub boxes: Vec<ContainerBox>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ContainerProject {
    pub name: String,
    pub state: ContainerState,
    /// The checkout it was cloned from.
    pub repo: String,
    pub origin: ContainerOrigin,
    /// It runs the image this install builds now.
    pub image_current: bool,
    /// Its memory limit.
    pub memory: Option<String>,
    /// Its live agents.
    pub agents: u64,
    /// Why it is `unavailable` or `unreachable`.
    pub error: Option<String>,
    /// The box it runs on; none for this computer.
    #[serde(rename = "box")]
    pub on_box: Option<String>,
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

/// A box of `[machines.boxes]` and its tags.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ContainerBox {
    pub name: String,
    pub tags: Vec<String>,
}

/// A container project's machine, or `absent` while none is made.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ContainerState {
    Running,
    Stopped,
    Unreachable,
    Unavailable,
    /// Being made again on a new image, its volumes kept.
    Updating,
    /// The container runtime is changing it now: `vendetta machine project list` alone.
    Busy,
    /// Configured or listed, not made yet.
    #[default]
    Absent,
}

impl From<Option<crate::MachineState>> for ContainerState {
    fn from(state: Option<crate::MachineState>) -> Self {
        use crate::MachineState::*;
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

/// How a container project began.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ContainerOrigin {
    /// A folder the person brought.
    #[default]
    Existing,
    New,
    Clone,
    /// A machine of a box's own Vendetta.
    Attached,
}

/// Creates a container project, as a job (`project_create`): `config`,
/// `image`, `clone`, `claude`, `create`, `restart`, `ready`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerProjectCreate {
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
    /// The box of `[machines.boxes]` it runs on (never a person's); this
    /// computer when omitted.
    #[serde(default, rename = "box", skip_serializing_if = "Option::is_none")]
    pub on_box: Option<String>,
    /// A clone's name, when `from` names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

request!(ContainerProjectCreate = "container_project_create" => JobStarted);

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

/// Finishes a recorded project that has no machine, from its own record, as
/// a `project_create` job.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerProjectFinish {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub name: String,
}

request!(ContainerProjectFinish = "container_project_finish" => JobStarted);

/// What removing a container project removes: its container, volumes, clone,
/// conversations, and shares, and its folder when Vendetta made it or
/// `delete_folder` says so. Owner callers only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerProjectRemovePlan {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub name: String,
    /// A folder the person brought goes too.
    #[serde(default, skip_serializing_if = "super::off")]
    pub delete_folder: bool,
}

request!(ContainerProjectRemovePlan = "container_project_remove_plan" => ProjectRemovalPlan);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ProjectRemovalPlan {
    /// Goes back to `container_project_remove`.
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

/// Removes a container project, as a job (`project_remove`), only while the
/// plan, its warnings included, is unchanged. Owner callers only.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContainerProjectRemove {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// The plan `container_project_remove_plan` gave.
    pub plan: String,
}

request!(ContainerProjectRemove = "container_project_remove" => JobStarted);

/// The arguments of `machine_start`, `machine_stop`, `machine_fetch`, and
/// `machine_update`, as `vendetta machine` takes them.
macro_rules! machine_actions {
    ($($(#[$doc:meta])* $name:ident = $method:literal;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            /// Another person's, for the admin.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            pub person: Option<String>,
            pub name: String,
            /// `machine_update`'s ref to update its clone to.
            #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
            pub reference: Option<String>,
        }

        request!($name = $method => MachineSaid);
    )*};
}

machine_actions! {
    /// Starts a machine, as `vendetta machine start`.
    MachineStart = "machine_start";
    /// Stops a machine, as `vendetta machine stop`.
    MachineStop = "machine_stop";
    /// Fetches a machine's branches into its project, as `vendetta machine fetch`.
    MachineFetch = "machine_fetch";
    /// Updates a machine's clone, as `vendetta machine update`.
    MachineUpdate = "machine_update";
}

/// What the machine command said.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MachineSaid {
    pub name: String,
    pub said: String,
}

/// Makes a machine again, as a job (`machine_recreate`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachineRecreate {
    /// Another person's, for the admin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub name: String,
    /// Stops a running machine first, which ends its agents; refused
    /// (`machine_busy`) while it runs without it.
    #[serde(default, skip_serializing_if = "super::off")]
    pub stop: bool,
}

request!(MachineRecreate = "machine_recreate" => JobStarted);

/// Moves every machine onto this install's image, as one job
/// (`machines_update`), or gives the one already running.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachinesUpdateAll {}

request!(MachinesUpdateAll = "machines_update_all" => JobStarted);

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
    /// Each of the admin's container projects' list.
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
    /// Container projects first, then host ones; never Chats.
    pub projects: Vec<MyProject>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MyProject {
    pub name: String,
    pub container: bool,
    /// A container project's machine.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<ContainerState>,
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

/// What every person and container project gets.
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
    pub state: ContainerState,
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
    /// Running machines that take it when next recreated: Claude's only.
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

/// A container project this person shares with another, in full.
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

/// A container project another person shares with this one.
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

/// Shares a container project in full with `person`; sharing the same again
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

/// A person's machine asks the admin's proxies, through its worker's link,
/// for its folders, made now if missing.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxyTarget {
    pub machine: String,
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
    /// Whether the machine takes the admin's Claude login, as the resolver says now.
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

// Machines

/// Every configured project machine, and this worker's own place, `host`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListMachines {}

request!(ListMachines = "list_machines" => MachineList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MachineList {
    /// This worker's, then each other linked worker's.
    pub machines: Vec<MachineEntry>,
    /// This worker itself, the place `host`.
    pub host: HostPlace,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MachineEntry {
    pub name: String,
    pub state: ContainerState,
    /// Its project, by name: the machine's own.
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
    /// The box it runs on; none for this computer.
    #[serde(rename = "box")]
    pub on_box: Option<String>,
    /// A machine of a box's own Vendetta, whose image reads current.
    pub attached: bool,
    /// `linux` for every machine.
    pub os: String,
    /// The owner's tags, which project files select places by.
    pub tags: Vec<String>,
    /// Another linked worker's machine: that worker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worker: Option<MachineWorker>,
}

/// The linked worker a machine is on.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MachineWorker {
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

/// Opens a machine agent's host attach pane, if needed, and selects and
/// zooms the agent's pane inside the machine; the caller then navigates to
/// the host pane. Names the agent by a `list_agents` handle or its wrapped
/// `process_key`. Refused for an agent.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FocusMachineAgent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_key: Option<String>,
}

request!(FocusMachineAgent = "focus_machine_agent" => MachineAgentFocused);

/// The host tmux pane, session, and window to navigate to.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MachineAgentFocused {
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
    /// A person's Master, in their Chats machine: the rest of
    /// `create_agent`'s receipt there.
    #[serde(flatten)]
    pub receipt: Map<String, Value>,
}

/// A machine agent's image at `path`, an absolute path inside the machine,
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

/// A machine agent's page from the machine's own pages folder: its file name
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

/// Each linked machine's state and, while it runs, its figures. Supervised
/// plugins and callers no agent runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachineStats {
    /// Each one's writable layer too, which the runtime is slow to size.
    #[serde(default, skip_serializing_if = "super::off")]
    pub disk: bool,
}

request!(MachineStats = "machine_stats" => MachineStatsList);

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MachineStatsList {
    /// By name.
    pub machines: Vec<MachineFigures>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct MachineFigures {
    pub name: String,
    pub state: ContainerState,
    /// A share of its CPU limit, else of this computer's cores, 0 to 1.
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
