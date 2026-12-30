//! Project file (vendetta.toml) declarations, sandboxes, and refusals.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// The `vendetta.toml` that declares an agent: always running, paused by a
/// stop, failed after a crash loop until the owner starts it; one whose file
/// lets it stop while idle is idle-stopped until something prompts it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Declared {
    /// The project folder.
    pub folder: String,
    /// The worker that runs the file: `start_declared` takes it as `at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Its id in the file.
    pub id: String,
    pub paused: bool,
    /// Stopped while idle: a prompt, schedule, or team update starts it.
    pub idle_stopped: bool,
    /// Why it failed: `crash_loop`, `start_uncertain` or `conversation_gone`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

/// A project's `vendetta.toml`, as `project_files` lists it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectFile {
    pub folder: String,
    /// The worker that runs it, whose folder that is: `trust_project`,
    /// `approve_project_item`, and `start_declared` take it back as `at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    pub project: String,
    /// The file's content hash, which `trust_project` and
    /// `approve_project_item` take back as what the owner was shown.
    #[serde(default)]
    pub hash: String,
    pub state: ProjectFileState,
    /// Whether its folder is trusted. A file that does not check is
    /// `untrusted` with an `error` in an untrusted folder, which nobody can
    /// trust until it checks, and `invalid` in a trusted one, which the owner
    /// can untrust; `missing` is always trusted. Offer Trust only when it is
    /// false and there is no `error`, and Untrust only when it is true.
    #[serde(default)]
    pub trusted: bool,
    /// Why it is invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Its agents; the overview leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<DeclaredAgent>,
    /// Its schedules: the file's as `hash` names it when it checks, else
    /// those in effect.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<FileSchedule>,
    /// The owner's installed workflows it applies to its agents, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflows: Vec<String>,
    /// Agents, schedules, and workflows added to the trusted file since it was
    /// trusted: none runs until the owner approves it (`approve_project_item`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<PendingItem>,
}

/// An agent, schedule, or workflow a trusted project file added, waiting for approval.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PendingItem {
    /// `agent`, `schedule`, or `workflow`.
    pub kind: String,
    pub id: String,
    /// What approving it starts: the agent, or the schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<DeclaredAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<FileSchedule>,
}

/// A schedule a project file declares: when it runs and what it starts,
/// never its prompt.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileSchedule {
    /// Its id in the file.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// The declared agent it prompts; absent when it starts `provider` in
    /// `cwd`, new each run or, with `reuse`, its first run's conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub provider: String,
    #[serde(default)]
    pub reuse: bool,
    /// The folder it starts in, absolute: the file's `cwd` resolved inside
    /// the project folder. Absent when it prompts a declared agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectFileState {
    /// Waiting for the owner to trust its folder: nothing in it runs.
    Untrusted,
    /// It does not check: nothing changed from it.
    Invalid,
    /// Trusted, but gone or empty, as a branch switch leaves it: what it
    /// declared runs on as it was.
    Missing,
    Trusted,
}

/// One agent a project file declares.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeclaredAgent {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub state: DeclaredState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// The id of its declared manager in the same file; absent at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// It leads a team.
    #[serde(default)]
    pub manages: bool,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeclaredState {
    Running,
    Starting,
    /// Waiting to start, or to start again after an exit.
    Waiting,
    /// The owner stopped it; `start_declared` starts it.
    Paused,
    /// Stopped while idle, as its file allows: a prompt, schedule, or team
    /// update starts it, as does `start_declared`.
    IdleStopped,
    /// It kept exiting, or its start is uncertain; `start_declared` starts it.
    Failed,
    /// An old conversation left running unmanaged after its file changed.
    Superseded,
    /// Added to a trusted file since it was trusted: waits for the owner.
    AwaitingApproval,
    /// Its folder is not trusted.
    Untrusted,
}

/// The worker of the coordinator an agent runs on, when it is another's.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicWorker {
    pub id: String,
    pub name: String,
}

/// The project sandbox an agent runs in; absent for the host's own.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentSandbox {
    pub name: String,
    pub state: SandboxState,
}

/// Why the worker refused a request about a project sandbox, before
/// anything reached it: `send_failed` and `*_result` carry it as `reason`
/// beside a `message` for people.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum Refusal {
    #[serde(rename = "sandbox_stopped")]
    Stopped,
    #[serde(rename = "sandbox_unreachable")]
    Unreachable,
    #[serde(rename = "sandbox_unavailable")]
    Unavailable,
    #[serde(rename = "sandbox_unsupported")]
    Unsupported,
    /// Too many calls into the sandbox at once: nothing reached it.
    #[serde(rename = "sandbox_busy")]
    Busy,
    /// The sandbox is being made again on a new image: try once it runs.
    #[serde(rename = "sandbox_updating")]
    Updating,
    /// The project is not shared with this person.
    #[serde(rename = "share_none")]
    ShareNone,
    /// Only the sharer does this: stop, delete, and the sandbox's own.
    #[serde(rename = "sharer_only")]
    SharerOnly,
    #[serde(rename = "share_revoked")]
    ShareRevoked,
    /// The sharer's worker cannot be reached.
    #[serde(rename = "peer_unreachable")]
    PeerUnreachable,
    /// What shares do not do: teams or schedules across people, and the like.
    #[serde(rename = "peer_unsupported")]
    PeerUnsupported,
    /// Only sandbox projects and their chats can be shared.
    #[serde(rename = "not_sandbox")]
    NotSandbox,
    /// The folder is not a git repository; `make_git` makes it one.
    #[serde(rename = "not_git")]
    NotGit,
    /// Only the admin's devices manage people.
    #[serde(rename = "admin_only")]
    AdminOnly,
    /// The chat's agent is still starting: clients keep the message until it is ready.
    #[serde(rename = "starting")]
    Starting,
    /// Only the owner changes this, never an agent.
    #[serde(rename = "owner_only")]
    OwnerOnly,
    /// What this target never takes: Claude or Git on the admin's project,
    /// Voice on any project.
    #[serde(rename = "sharing_not_here")]
    SharingNotHere,
    /// A person's Chats takes what the person has.
    #[serde(rename = "sharing_chats")]
    SharingChats,
    /// No such person, project, skill, server, vault, or item.
    #[serde(rename = "sharing_unknown")]
    SharingUnknown,
    /// Sharing is being changed elsewhere; nothing was changed.
    #[serde(rename = "sharing_busy")]
    SharingBusy,
    /// A made host is being changed, or its agents run (the sentence names
    /// them); one host is made at a time.
    #[serde(rename = "host_busy")]
    HostBusy,
    /// Making a host on a worker joined to no coordinator.
    #[serde(rename = "host_needs_coordinator")]
    HostNeedsCoordinator,
    /// Another worker's chat or agent, while that worker, or the one serving
    /// the app, has no link to the coordinator.
    #[serde(rename = "worker_unreachable")]
    WorkerUnreachable,
    /// What only the coordinator does, while this worker's link is down.
    #[serde(rename = "coordinator_unreachable")]
    CoordinatorUnreachable,
    /// The chat's agent is still running on its computer.
    #[serde(rename = "chat_runs")]
    ChatRuns,
    /// The coordinator's copy of the chat lacks files or messages.
    #[serde(rename = "copy_lacks")]
    CopyLacks,
    /// Whether the coordinator's copy of the chat is whole can't be told.
    #[serde(rename = "copy_unclear")]
    CopyUnclear,
    /// Which project a moving chat belongs to can't be told.
    #[serde(rename = "project_unknown")]
    ProjectUnknown,
    /// The project has no checkout there and cannot be cloned.
    #[serde(rename = "project_no_checkout")]
    ProjectNoCheckout,
    /// The chat already lives on, or is moving to, another computer.
    #[serde(rename = "chat_moved")]
    ChatMoved,
    /// The chat's project file declares where it runs.
    #[serde(rename = "declared")]
    Declared,
    /// The chat's agent may not show this page.
    #[serde(rename = "page_not_shown")]
    PageNotShown,
    /// This chat or harness does not support the action.
    #[serde(rename = "unsupported")]
    ActionUnsupported,
}

impl Refusal {
    /// The reason and sentence of a worker error whose text starts with a
    /// refusal code and `: ` (docs/protocol.md, "Project sandboxes").
    pub fn parse(text: &str) -> Option<(Self, &str)> {
        let (code, sentence) = text.split_once(": ")?;
        let reason = match code {
            "sandbox_stopped" => Self::Stopped,
            "sandbox_unreachable" => Self::Unreachable,
            "sandbox_unavailable" => Self::Unavailable,
            "sandbox_unsupported" => Self::Unsupported,
            "sandbox_busy" => Self::Busy,
            "sandbox_updating" => Self::Updating,
            "share_none" => Self::ShareNone,
            "sharer_only" => Self::SharerOnly,
            "share_revoked" => Self::ShareRevoked,
            "peer_unreachable" => Self::PeerUnreachable,
            "peer_unsupported" => Self::PeerUnsupported,
            "not_sandbox" => Self::NotSandbox,
            "not_git" => Self::NotGit,
            "admin_only" => Self::AdminOnly,
            "starting" => Self::Starting,
            "owner_only" => Self::OwnerOnly,
            "sharing_not_here" => Self::SharingNotHere,
            "sharing_chats" => Self::SharingChats,
            "sharing_unknown" => Self::SharingUnknown,
            "sharing_busy" => Self::SharingBusy,
            "host_busy" => Self::HostBusy,
            "host_needs_coordinator" => Self::HostNeedsCoordinator,
            "worker_unreachable" => Self::WorkerUnreachable,
            "coordinator_unreachable" => Self::CoordinatorUnreachable,
            "chat_runs" => Self::ChatRuns,
            "copy_lacks" => Self::CopyLacks,
            "copy_unclear" => Self::CopyUnclear,
            "project_unknown" => Self::ProjectUnknown,
            "project_no_checkout" => Self::ProjectNoCheckout,
            "chat_moved" => Self::ChatMoved,
            "declared" => Self::Declared,
            "page_not_shown" => Self::PageNotShown,
            "unsupported" => Self::ActionUnsupported,
            _ => return None,
        };
        let sentence = sentence.trim();
        Some((
            reason,
            if sentence.is_empty() {
                reason.sentence()
            } else {
                sentence
            },
        ))
    }

    /// What to tell people when the worker gave no sentence.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Stopped => "This agent's sandbox is stopped.",
            Self::Unreachable => "This agent's sandbox cannot be reached right now.",
            Self::Unavailable => "The container runtime on this host cannot be used.",
            Self::Unsupported => "Project sandboxes do not support this.",
            Self::Busy => "This sandbox is busy; nothing was sent. Try again shortly.",
            Self::Updating => {
                "This sandbox is being updated; nothing was sent. Try again once it runs."
            }
            Self::ShareNone => "This is not shared with you.",
            Self::SharerOnly => "Only the person who shares it can do this.",
            Self::ShareRevoked => "This is no longer shared with you.",
            Self::PeerUnreachable => "Their Vendetta cannot be reached right now.",
            Self::PeerUnsupported => "Shares do not support this.",
            Self::NotSandbox => "Only sandbox projects and their chats can be shared.",
            Self::NotGit => "This folder is not a git repository.",
            Self::AdminOnly => "Only the admin's devices can do this.",
            Self::Starting => "This agent is still starting. Send your message once it is ready.",
            Self::OwnerOnly => "Only you can change this, not an agent.",
            Self::SharingNotHere => "This can't be shared there.",
            Self::SharingChats => "Their Chats gets what they have.",
            Self::SharingUnknown => "That isn't there any more.",
            Self::SharingBusy => "Sharing is being changed right now. Try again.",
            Self::HostBusy => "This host is busy. Try again once it is done.",
            Self::HostNeedsCoordinator => "Only a worker joined to a coordinator makes hosts.",
            Self::WorkerUnreachable => "This chat's worker can't be reached from here.",
            Self::CoordinatorUnreachable => {
                "The coordinator can't be reached right now. Try again once it's back."
            }
            Self::ChatRuns => "Its agent is still running. Stop it first.",
            Self::CopyLacks => "The coordinator's copy of this chat is incomplete.",
            Self::CopyUnclear => {
                "Whether the coordinator's copy of this chat is whole can't be told."
            }
            Self::ProjectUnknown => "Which project this chat is of can't be told.",
            Self::ProjectNoCheckout => "This project has no checkout there and cannot be cloned.",
            Self::ChatMoved => "This chat has moved to another computer.",
            Self::Declared => "Its project's vendetta.toml says where it runs.",
            Self::PageNotShown => "This chat's agent has no page of that name.",
            Self::ActionUnsupported => "This chat can't do that.",
        }
    }
}
