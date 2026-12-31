//! Project choices, launch options, model picks, uploads, and start phase.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// `agents projects`' reply: every project, Chats among it, with the places
/// a new agent of each can start on.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectChoices {
    pub projects: Vec<ProjectChoice>,
    /// The kinds of run its places offer, by which clients word and draw them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<RunKind>,
}

/// A kind of run: a machine a plugin starts at a service for the agents on
/// it, gone with the last of them. Its words and mark are the plugin's.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RunKind {
    /// What its places are named after: `KIND`, and `KIND-NAME` for one run.
    pub kind: String,
    /// "Acme run": a new one is a "New Acme run".
    pub name: String,
    /// Its mark in a terminal: one Nerd Font glyph.
    pub glyph: String,
    /// Its mark elsewhere, in one colour, drawn in the text's: an SVG.
    pub svg: String,
    /// The same as a 96×96 PNG, base64.
    pub png: String,
}

impl RunKind {
    /// Whether it is short enough to go with every list, and its kind can
    /// begin a host's name.
    pub fn valid(&self) -> bool {
        let words = |text: &str, most: usize| {
            !text.trim().is_empty() && text.len() <= most && !text.chars().any(char::is_control)
        };
        (1..=24).contains(&self.kind.len())
            && self.kind.starts_with(|c: char| c.is_ascii_lowercase())
            && self
                .kind
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && words(&self.name, 40)
            && words(&self.glyph, 16)
            && self.svg.len() <= 8 * 1024
            && self.png.len() <= 24 * 1024
    }
}

/// The place that is no computer's name: a launch on it runs on the next of
/// the owner's computers, as the coordinator picks them in turn.
pub const AUTO: &str = "auto";

/// A project a new agent can start in: a record, one repository wherever
/// its checkouts are. `create` takes its `id` as `project_id`, one of its
/// `places` as `place`, and `project_set` its `name`, `color`, and
/// `default_place`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectChoice {
    pub id: String,
    /// Unique among the projects.
    pub name: String,
    /// 0 to 11: hue `45 + 30 × color` degrees.
    pub color: u32,
    /// Where a launch with no `place` runs: `host` unless the owner set it.
    pub default_place: String,
    /// The owner set `default_place`: a picker starts on it, not on `auto`.
    /// `project_set` with the place `auto` ends that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// The place `auto`, where a launch may name it: pickers list it first,
    /// and start on it unless `pinned`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<ProjectPlace>,
    /// The built-in Chats project: agents outside any repository.
    pub chats: bool,
    /// Its live agents.
    pub agents: u32,
    /// Every place it could start on, `default_place` first.
    pub places: Vec<ProjectPlace>,
    /// Its checkouts and worktrees, by which a project's chats are grouped.
    pub checkouts: Vec<ProjectCheckout>,
}

/// A place a new agent could start on: `host`, this host, or a project
/// sandbox's name. It starts in its `checkout`, or with none, in a clone
/// when `clonable`; else it is refused, as `refused` and `reason` say.
/// A `run` place makes a new run named after the project, and with `-NAME`
/// added to it, the run of that name.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectPlace {
    pub place: String,
    /// A host (`host`: this one or another worker; also when absent) or
    /// a project's sandbox; pickers list hosts first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PlaceKind>,
    /// A sandbox's host, or the worker that makes a run, by its worker's
    /// name; none for this host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// `linux` or `macos`; empty when the place did not say.
    pub os: String,
    pub tags: Vec<String>,
    /// The project's checkout there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<String>,
    /// With no checkout, whether a start there clones one first.
    pub clonable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<ProjectRefusal>,
    /// Why it cannot start there, for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ProjectPlace {
    /// The place [`AUTO`], as pickers list it; `here` while it is this
    /// computer alone, which its `reason` then says.
    pub fn auto(here: bool) -> Self {
        Self {
            place: AUTO.into(),
            kind: Some(PlaceKind::Host),
            on: None,
            os: String::new(),
            tags: Vec::new(),
            checkout: None,
            clonable: true,
            refused: None,
            reason: here.then(|| "This computer, while the coordinator picks no other".into()),
        }
    }
}

/// What a place is (docs/protocol.md, "Projects").
#[typeshare]
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
    /// This host, or another worker of the coordinator's.
    #[default]
    Host,
    /// A project sandbox: a container that runs only its own project.
    Sandbox,
    /// A new run, made first: its kind, in `ProjectChoices::runs`, is the
    /// place's last part.
    Run,
}

/// Why a project's agent cannot start on a place (docs/protocol.md, "Projects").
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRefusal {
    /// No project has that id.
    ProjectUnknown,
    /// No place has that name.
    PlaceUnknown,
    /// No checkout there and none can be cloned: the repository has no
    /// remote, or the person's sandbox gets no git.
    ProjectNoCheckout,
    /// Its remote does not answer from there.
    ProjectUnreachable,
    /// The place is another worker that does not answer now: not linked to
    /// the coordinator, or its answer failed.
    WorkerUnreachable,
}

/// One checkout or worktree of a project's repository on one place.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectCheckout {
    pub place: String,
    /// Its root, as the place sees it.
    pub path: String,
    /// Its folder's name, as lists show it.
    pub name: String,
    /// Its folder is gone; kept while history points at it.
    pub gone: bool,
}

/// The build of its harness a chat's agent runs, and the one a restart moves
/// it to, each where its file names a version.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StaleBuild {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<String>,
}

/// The checkout a chat's agent works in: its project's chats are grouped
/// by it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TopicCheckout {
    /// `host` or a project sandbox's name.
    pub place: String,
    pub path: String,
    /// Its folder's name, as lists show it.
    pub name: String,
    /// The branch it has out, a detached one's short commit; absent when
    /// unread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The agent's own folder in it, the home folder written `~`, as rows
    /// show it beside the branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// A model and effort; `None` leaves the provider's own default.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LaunchChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// What a new agent of one provider can run with: suggested models (any
/// other may be typed), and what the agents a manager creates run with
/// unless it names its own. Its efforts, and whether a running agent of it
/// takes another model and effort (`changes_model_live`), are its [`Harness`]'s.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LaunchProvider {
    pub provider: String,
    pub models: Vec<LaunchModel>,
    pub team: LaunchChoice,
    /// Every login a new agent of it can start on here: coordinator ones
    /// only while joined and served; a sandbox's, what its Sharing grants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logins: Vec<LaunchLogin>,
    /// The login a start naming none takes, placement aside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_login: Option<AgentLogin>,
}

/// A model a provider's picker offers: `id`, what a launch or a change takes,
/// and `name`, how the provider shows it ("Opus 5.5"; Codex its id).
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LaunchModel {
    pub id: String,
    pub name: String,
    /// The login it runs on; the Login row's pick shows only its models.
    /// Absent: offered on every login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<LoginProvider>,
    /// Set when only that source of its login has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<LoginSource>,
    /// The efforts it takes, lowest first, where they are not all its
    /// harness's; empty for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
}

/// What an agent runs with when nobody picks a model or an effort. What its
/// harness doesn't say is absent.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StartDefault {
    /// The project folder whose own settings make it differ; absent: anywhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The login it starts on; absent: its harness's `default_login`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<AgentLogin>,
    /// The model, by its id in the harness's list when that has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// That model's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The effort of a model `efforts` doesn't have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The effort each model starts at, by its id.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub efforts: std::collections::HashMap<String, String>,
}

/// `agents set_choice`: the model and effort a chat's running agent was
/// moved to, the part not changed absent. `queued` when it waits for the
/// running turn to end; `saved` when its restores run with them too;
/// `switching` when the agent has not finished, and may yet refuse or ask.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentChoiceChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    pub queued: bool,
    pub saved: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub switching: bool,
}

/// `agents team_choices` and `set_team_choice`: what the agents a manager
/// creates run with, by provider, unless its create names its own; a part
/// left out is that provider's `team` in `options`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamChoices {
    pub choices: std::collections::HashMap<String, LaunchChoice>,
}

/// `agents team_updates` and `set_team_updates`: whether a manager's replies to
/// team updates alert the owner as any reply does; the global setting for
/// `team_updates`, and the one `set_team_updates` set (a chat's effective one).
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamUpdates {
    pub on: bool,
}

/// What an owner's attachment is.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UploadKind {
    Photo,
    Voice,
    Document,
    /// A video, uploaded in pieces first and named by `upload`.
    Video,
}

/// A photo, voice note, document, or video a request carries, as `agents
/// create` takes them; `send`'s are these with `marks`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Upload {
    pub kind: UploadKind,
    pub mime: String,
    /// The file, base64; absent for an uploaded one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    /// A video's or large document's complete upload (`upload_start`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// A voice note's length in seconds, as the device measured it; the
    /// server measures it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u32>,
}

/// Starts or resumes the upload of an owner's video or document.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UploadStart {
    /// The client's ID for it, unique on the device.
    pub upload: String,
    /// `video` or `document`.
    pub kind: UploadKind,
    pub mime: String,
    pub size: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
}

/// One piece of an upload, at the bytes the server holds so far.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UploadChunk {
    pub upload: String,
    pub offset: u32,
    /// Base64, at most 4 MiB decoded.
    pub data: String,
}

/// Removes an upload.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UploadCancel {
    pub upload: String,
}

/// Where an upload stands, the reply to `upload_start` and `upload_chunk`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UploadStatus {
    pub upload: String,
    /// The bytes the server holds: the next chunk's offset.
    pub received: u32,
    pub size: u32,
    /// The piece size to send.
    pub chunk: u32,
    /// Every byte arrived and the video was checked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub complete: bool,
    /// Why the server no longer holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `agents create`'s reply, sent at once: the new agent's chat, which shows
/// its start (`Topic::start`) until the agent is ready.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CreatedAgent {
    pub topic: String,
}

/// `agents retry`'s reply: the chat whose start runs again.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RetriedStart {
    pub topic: String,
}

/// Where a new agent's start is.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartPhase {
    /// The worker is starting its process.
    Launching,
    /// Its process runs and does not take input yet.
    Waiting,
    /// A provider dialog in its terminal waits for the owner, such as
    /// trusting the folder; `reason` says which.
    NeedsYou,
    /// It did not start; `reason` says why, and `retry` whether Retry is offered.
    Failed,
}

/// A new agent's start, on its chat until the agent is ready.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Start {
    pub phase: StartPhase,
    /// The sentence to show: what waits on the owner, or why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When this phase began.
    pub since_ms: Millis,
    /// While `launching`, what its place is made with first: the step it is
    /// on, one of `steps` (docs/protocol.md, "Jobs").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    /// Where the agent will run, as its chat will name it: a worker, a
    /// sandbox (`WORKER/SANDBOX`, `SANDBOX` off a coordinator), or a run once
    /// it has a name; none for this computer's own. It stays once failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// The kind of the run made for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunKind>,
    /// `agents retry {topic}` runs the start again; only while failed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retry: bool,
    /// A manager's start, which reports no `waiting` or `needs_you`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manager: bool,
}

/// `agents options`: the provider preselected for a new agent, and each
/// launchable provider's choices.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LaunchOptions {
    pub default_provider: String,
    /// How long an ephemeral conversation stays idle before it goes.
    pub ephemeral_after_ms: Millis,
    pub providers: Vec<LaunchProvider>,
    /// Per project, the providers whose team model and effort there differ
    /// from their `team`, as that project's workflows set them.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub project_teams:
        std::collections::HashMap<String, std::collections::HashMap<String, LaunchChoice>>,
    /// Per place (`host`, a sandbox, `WORKER`, `WORKER/SANDBOX`), per
    /// harness, what placement rules deny there: only places and harnesses
    /// with something denied.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub placement:
        std::collections::HashMap<String, std::collections::HashMap<String, PlacementVerdict>>,
    /// Per place (`host`, or another worker `WORKER`), per harness that can run
    /// headless there, whether headless is that computer's default (`true`) or
    /// regular is (`false`). Absent for a place or harness: headless is not
    /// offered there.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub headless: std::collections::HashMap<String, std::collections::HashMap<String, bool>>,
    /// Per place, as `headless`, per harness, what an agent there runs with
    /// when nobody picks: for each login and project folder that makes it
    /// differ. Absent for a place or harness: not known (yet); an entry
    /// without a model: its harness doesn't say.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub defaults:
        std::collections::HashMap<String, std::collections::HashMap<String, Vec<StartDefault>>>,
}
