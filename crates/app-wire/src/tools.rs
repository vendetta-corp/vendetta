//! Live edits, tool details, subagents, avatars, and message queues.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

/// Brackets the key of a tool call after its tool line in a running turn's
/// text: `⏺ Bash(ls)` U+FDD1 `k3a9f0c1d` U+FDD1. The key names the call for a
/// [`LiveEdit`] and a [`ToolDetailRequest`]. A Unicode noncharacter, removed
/// from agent text, so it never collides; the kit strips it from what clients show.
pub const EDIT_MARK: char = '\u{FDD1}';

/// Whether a tool call's edit went through.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EditStatus {
    /// The call was made; its result has not arrived (agy, which never says, shows `Applied`).
    Pending,
    Applied,
    /// The tool refused or failed: nothing changed.
    Failed,
}

/// One file's part of an edit, as a bounded unified diff.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditFile {
    pub path: String,
    /// Lines added and removed in all, also those `lines` leaves out.
    pub added: u32,
    pub removed: u32,
    /// The file did not exist: `lines` shows only its start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub new_file: bool,
    /// `lines` stops short of the whole change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// At most 40 lines, each starting with its kind: `+` added, `-` removed,
    /// a space for context, `@` for where a hunk begins (then its heading, possibly empty).
    pub lines: Vec<String>,
}

/// The code change one tool call makes, live while the agent works.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveEdit {
    /// Ties it to its tool line ([`EDIT_MARK`]): letters and digits.
    pub key: String,
    pub status: EditStatus,
    /// The files it changes, up to 6; empty in an update that only moves `status`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<EditFile>,
}

/// The most lines of a call's output [`ToolDetail`] keeps: its last ones.
pub const DETAIL_OUTPUT_LINES: usize = 40;
/// The most bytes of a call's output [`ToolDetail`] keeps, from its end.
pub const DETAIL_OUTPUT_BYTES: usize = 4096;
/// The most bytes of a call's input [`ToolDetail`] keeps, labels and values from the first field on.
pub const DETAIL_INPUT_BYTES: usize = 16 * 1024;
/// The most fields of a call's input [`ToolDetail`] keeps.
pub const DETAIL_INPUT_FIELDS: usize = 200;

/// Where a tool call stands.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    /// Made, its result not yet written.
    Running,
    Ok,
    /// Its result says it failed.
    Failed,
}

/// What a client asks for when the owner expands a tool line: the call whose
/// [`EDIT_MARK`] key it carries, read from the agent's transcript at that
/// moment. Answered by `tool_detail_result`; the worker keeps nothing of it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToolDetailRequest {
    pub request: String,
    /// The chat the line is in; absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// The line's key: letters and digits, at most 32.
    pub key: String,
}

/// How a [`ToolField`]'s value reads.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FieldStyle {
    /// Words, in the text font; a long value is Markdown.
    Prose,
    /// Code, a command or a path: monospaced, as written.
    Code,
}

/// One argument of a tool call, or one part of an object or array argument.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolField {
    /// The argument's name, or an array item's number from 1; empty for an input that is one string.
    pub label: String,
    /// Its value, with real line breaks and quotes. Empty for an object or array, whose
    /// parts follow it one level deeper.
    pub text: String,
    pub style: FieldStyle,
    /// It fits beside its label.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub short: bool,
    /// How many objects and arrays it is inside.
    #[serde(default)]
    pub depth: u32,
}

/// One tool call in full, bounded.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolDetail {
    pub key: String,
    /// The tool's own name, as its line shows it.
    pub name: String,
    pub status: ToolStatus,
    /// What it was given, as fields, short ones before long ones at each depth. At most
    /// [`DETAIL_INPUT_FIELDS`] and [`DETAIL_INPUT_BYTES`], from the first field on.
    pub input: Vec<ToolField>,
    /// `input` stops short of the whole.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub input_truncated: bool,
    /// What it returned, as text: the last [`DETAIL_OUTPUT_LINES`] lines and
    /// [`DETAIL_OUTPUT_BYTES`] bytes. Absent while it runs, and when its
    /// harness does not record results.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// `output` starts after the output's start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output_truncated: bool,
}

/// The reply to `tool_detail`, to that connection alone and without `seq`.
/// `detail` is absent when the call can no longer be read: its transcript is
/// gone, its harness has none, or it is older than the worker reads.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ToolDetailResult {
    pub request: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<ToolDetail>,
}

/// What a background job is.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentJobKind {
    /// A shell command.
    Command,
    /// A command that listens, such as a dev server: the agent does not wait for it.
    Server,
    /// A command whose every line wakes the agent.
    Watcher,
    /// Another agent it started: `subagents` tells more of it.
    Subagent,
    /// Any other, such as a workflow.
    Task,
}

/// One job an agent runs in the background now.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentJob {
    /// Its harness's id, stable while it runs.
    pub id: String,
    pub kind: AgentJobKind,
    /// What it is, on one line: its description, else its command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<Millis>,
}

/// The most lines of a job's output [`JobDetail`] keeps: its last ones.
pub const JOB_OUTPUT_LINES: usize = 200;
/// The most bytes of a job's output, and of its command, [`JobDetail`] keeps.
pub const JOB_TEXT_BYTES: usize = 16 * 1024;

/// One background job in full, bounded. Its text is the job's own, with no
/// terminal escapes: plain text, never markdown.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobDetail {
    pub id: String,
    /// Its command: the first [`JOB_TEXT_BYTES`]. Absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// `command` stops short of the whole.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub command_truncated: bool,
    /// What it printed so far: the last [`JOB_OUTPUT_LINES`] lines and
    /// [`JOB_TEXT_BYTES`], empty before it prints. Absent when it can't be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// `output` starts after the output's start.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output_truncated: bool,
    /// It was seen to end: its harness's records say so, or its process is gone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
}

/// The background jobs an agent has now, servers among them.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentJobs {
    pub jobs: Vec<AgentJob>,
    /// Its harness, or its computer's worker, doesn't say what they are:
    /// `jobs` has at most their kinds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untold: bool,
    /// The job asked for, also when it is not one of `jobs`: it ended if it says
    /// so, else whether it still runs can't be told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<JobDetail>,
}

/// What a client asks for while it shows an agent's background jobs: all of
/// them, and `job` in full. Read at that moment; the worker keeps nothing of it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentJobsRequest {
    pub request: String,
    /// The agent's chat; absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// The `id` of one of the jobs, at most 128 bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
}

/// The reply to `agent_jobs`, to that connection alone and without `seq`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentJobsResult {
    pub request: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub jobs: AgentJobs,
}

/// What a [`Part`] is.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PartKind {
    /// Markdown text.
    Text,
    /// A tool call: its line and, when its harness keys its calls, its key.
    Tool,
    /// A code change drawn as a card.
    Edit,
    /// Consecutive tool calls folded into one line: `run`.
    Run,
    /// What the agent thought, in a run's `parts`: its markdown.
    Thinking,
}

/// One piece of a shown response, in the order the agent made them. The kit
/// builds them (`Message::parts`); a client draws them one after another.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub kind: PartKind,
    /// `Text`: the markdown. `Tool`: its line, `⏺ Bash(cargo test)`. Empty for `Edit`.
    pub text: String,
    /// `Tool` and `Edit`: the call's key; a `Tool` with none cannot be expanded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// `Edit`: the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<LiveEdit>,
    /// `Run`: the calls it folds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<ToolRun>,
}

/// What a run's work was, as its line counts it.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkKind {
    /// Files read and searches.
    Read,
    Edit,
    /// Commands.
    Run,
    Web,
    /// Other agents it started.
    Agent,
    Other,
    /// Thoughts.
    Think,
}

/// How much of one kind of work a run holds.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorkCount {
    pub kind: WorkKind,
    pub count: u32,
}

/// Tool calls and thoughts between two pieces of agent text, folded into one line.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ToolRun {
    /// How the line starts: `Worked 9m`, `Working` while its calls go on, `Thought` without any.
    pub label: String,
    /// The whole line read aloud: `Worked 9m, 6 reads, 3 edits, 5 commands, 14 lines added, 2 removed`.
    pub spoken: String,
    /// What it did, in the order a line shows it: only the kinds it has.
    pub work: Vec<WorkCount>,
    /// How long it took, in seconds, when the chat's times tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u32>,
    /// Lines the run's live edits added and removed; zero without any.
    pub added: u32,
    pub removed: u32,
    /// The run is the running turn's newest and its calls go on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub working: bool,
    /// The `Tool` and `Thinking` parts it folds, in order; its edit cards follow it as parts of their own.
    pub parts: Vec<Part>,
}

/// A subagent working for a chat's agent, as its harness lists it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Subagent {
    /// Its harness's id, stable while it runs.
    pub id: String,
    /// Its task, as the call that started it described it.
    pub description: String,
    pub status: SubagentStatus,
    /// Its agent type, such as `Explore`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// When it started, for its running time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<Millis>,
    /// What its harness says it is doing, when that differs from its task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    /// Its calls in flight, oldest first, or with none open its newest, done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolCall>,
}

impl Subagent {
    /// Within the bounds a harness may send.
    pub fn valid(&self) -> bool {
        let short = |text: &Option<String>| {
            text.as_ref()
                .is_none_or(|text| !text.is_empty() && text.len() <= 256)
        };
        !self.id.is_empty()
            && self.id.len() <= 128
            && !self.description.is_empty()
            && self.description.len() <= 1024
            && short(&self.kind)
            && short(&self.name)
            && short(&self.model)
            && self
                .activity
                .as_ref()
                .is_none_or(|text| !text.is_empty() && text.len() <= 1024)
            && self.started_ms.is_none_or(|at| at > 0)
            && self.tools.len() <= 4
            && self.tools.iter().all(|tool| {
                !tool.name.is_empty()
                    && tool.name.len() <= 256
                    && tool
                        .detail
                        .as_ref()
                        .is_none_or(|detail| detail.len() <= 1024)
            })
    }
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    Pending,
    Running,
    /// Waiting on a permission dialog or its parent.
    Waiting,
}

/// A chat's picture: exactly one of an emoji or an image.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Avatar {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    /// A blob ID `fetch` returns: a square JPEG, PNG, or WebP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The image is one Vendetta drew for the conversation (a `gen-` ID,
    /// whose bytes never change), not one the owner set: the chat offers no
    /// Remove for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated: Option<bool>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct QueueItem {
    pub id: String,
    pub text: String,
    /// It was on its way when its computer stopped, and may have arrived: `again` sends it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unconfirmed: Option<bool>,
}

/// An agent chat's messages waiting for the end of the agent's turn.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Queue {
    pub topic: String,
    pub items: Vec<QueueItem>,
    /// The item being handed to the agent now; not one of `items`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sending: Option<String>,
    /// A Stop, a refused message or one that may have arrived stopped it until the owner resumes it.
    pub paused: bool,
}
