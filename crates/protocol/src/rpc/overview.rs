//! The owner's dashboard and the projects' colours.

use super::request;
use serde::{Deserialize, Serialize};

/// The owner's dashboard: agents by what they need, recent ends, the next
/// scheduled runs, and today's personal tasks.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Overview {}

request!(Overview = "overview" => Dashboard);

/// What the worker runs: whether an install has since replaced its binary.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkerStatus {}

request!(WorkerStatus = "worker_status" => WorkerState);

/// What `worker_status` answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkerState {
    /// The worker's binary, when an install has since replaced it: it runs
    /// the build before until restarted. The admin's worker only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_binary: Option<String>,
}

/// Every kept project colour; a live project without one takes one first.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectColors {}

request!(ProjectColors = "project_colors" => vendetta_app_wire::ProjectColors);

/// What `overview` answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Dashboard {
    pub as_of_ms: i64,
    /// Asking or waiting on an approval, the newest first.
    pub attention: Vec<OverviewAgent>,
    /// Working, starting, or waiting on their team, the newest reply/activity first.
    pub running: Vec<OverviewAgent>,
    /// Idle, limited, or unknown, the newest reply/finished turn first.
    pub ready: Vec<OverviewAgent>,
    /// Ended in the last day, the newest first, at most 10.
    pub ended: Vec<OverviewAgent>,
    pub schedules: ScheduleSummary,
    pub tasks: TasksToday,
    /// Untrusted and invalid project files, and those with items waiting
    /// for the owner's approval.
    pub project_files: Vec<FileSummary>,
    /// The worker's binary, when an install has since replaced it: it runs
    /// the build before, until it is restarted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_binary: Option<String>,
}

/// An agent as the overview shows it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct OverviewAgent {
    /// A live agent's handle, or an ended conversation's history handle.
    pub id: String,
    /// The Master's is `Master`.
    pub title: String,
    pub provider: String,
    pub project: String,
    /// `question`, `approval`, `running`, `starting`, `team_working`,
    /// `limited`, `idle`, `unknown`, or `exited`.
    pub state: String,
    /// What it is doing or asks, when the provider says.
    pub detail: String,
    pub updated_ms: i64,
    /// Empty for an ended one.
    pub pane: String,
    pub pid: u32,
    pub process_key: String,
    pub conversation_key: String,
    pub muted: bool,
    pub kept: bool,
    pub master: bool,
    pub ephemeral: bool,
    pub manager: bool,
    /// Its managers, oldest first.
    pub managers: Vec<String>,
    /// When auto-delete removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletes_ms: Option<i64>,
    /// The project file that declares it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<DeclaredMark>,
    /// The person who shares its project with this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<crate::Shared>,
    /// A live agent's newest messages, oldest first, when it has a transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peek: Option<Vec<PeekMessage>>,
    /// The schedule that started this live agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    /// When this agent last replied or finished a turn, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reply_ms: Option<i64>,
}

/// The project file that declares an agent, as `list_agents` marks it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeclaredMark {
    pub folder: String,
    /// The worker that runs the file, as `project_files` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Its id in the file.
    pub id: String,
    pub paused: bool,
    pub idle_stopped: bool,
    /// Why it failed: `crash_loop`, `start_uncertain` or `conversation_gone`; null when it did not.
    pub failed: Option<String>,
}

/// One message of an overview peek, as one plain paragraph.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PeekMessage {
    /// The owner's prompt, not the agent's text.
    pub owner: bool,
    /// The agent's text between steps, not a final reply.
    pub response: bool,
    pub text: String,
    pub ts_ms: i64,
}

/// The next scheduled runs and the schedules that need a look.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScheduleSummary {
    /// The schedules could be read.
    pub available: bool,
    pub worker_running: bool,
    /// Paused ones, which never show among the next runs.
    pub paused: u32,
    /// The soonest first, at most 6.
    pub next: Vec<NextRun>,
    /// Those whose last run failed or was uncertain, or that wait for recovery.
    pub problems: Vec<ScheduleProblem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NextRun {
    #[serde(flatten)]
    pub schedule: ScheduleLine,
    pub next_ms: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScheduleProblem {
    #[serde(flatten)]
    pub schedule: ScheduleLine,
    /// `failed`, `uncertain`, or `recovery`.
    pub status: String,
    /// When its last run ended; null when it never ran.
    pub at_ms: Option<i64>,
}

/// A schedule as the overview lists it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScheduleLine {
    pub id: String,
    pub provider: String,
    pub project: String,
    /// The prompt's first line, at most 120 characters.
    pub prompt: String,
    /// It prompts the Master.
    pub reminder: bool,
    /// From a project's `vendetta.toml`.
    #[serde(default, skip_serializing_if = "super::off")]
    pub file: bool,
    /// Its id in that file, which names it; `id` carries the folder's hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The plugin that keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

/// Today's personal tasks, from the plugin that serves `tasks`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TasksToday {
    /// A plugin serves them and they could all be read.
    pub available: bool,
    /// The IANA zone today is in.
    pub timezone: String,
    /// Overdue, due, or starting by the end of today, the most pressing first.
    pub items: Vec<TodayTask>,
    /// Captures still waiting for the Master to interpret.
    pub pending: u64,
    /// Why they are not available.
    pub message: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TodayTask {
    pub id: String,
    pub title: String,
    pub project: Option<String>,
    pub due_ms: Option<i64>,
    pub all_day: bool,
    pub deadline: bool,
    pub overdue: bool,
}

/// A project file the overview shows.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileSummary {
    pub folder: String,
    /// The worker that runs it, as `project_files` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    pub project: String,
    /// `untrusted`, `invalid`, `missing`, or `trusted`.
    pub state: String,
    pub trusted: bool,
    pub error: Option<String>,
    pub pending: Vec<crate::project_file::Pending>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanvasColor {
    pub project: String,
    pub color: u32,
    /// Whose shared project, for another person's project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
}

request!(CanvasColor = "canvas_color" => super::plugins::Done);
