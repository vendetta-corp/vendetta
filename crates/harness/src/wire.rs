//! What the worker sends a harness and what it answers: plain data, the same
//! in-process and on the socket. Unknown fields are refused both ways; a
//! change to any of them is a change to [`crate::CONTRACT`].

use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use vendetta_protocol::{FinalReference, MessageImage, ProgressContent, ProviderId};

/// Who answers on a harness socket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub id: ProviderId,
    pub contract: u32,
    pub pid: u32,
}

/// One exact conversation, and the transcript the worker last knew it by.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRef {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<PathBuf>,
}

/// A conversation's transcript, whose header names it, and its working directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Located {
    pub path: PathBuf,
    pub cwd: String,
}

/// Where a reader is in a transcript. Opaque to the worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Cursor(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessagesRead {
    pub session: SessionRef,
    /// The worker's conversation key the cursor belongs to.
    pub conversation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
    /// With no cursor, for a harness whose transcripts defer their baseline:
    /// a cursor past the turns before this time (Unix ms), reading on from the
    /// first owner input at or after it, read from nothing yet. Others ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
}

/// The completed replies past a cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Messages {
    pub cursor: Cursor,
    pub messages: Vec<Message>,
    pub has_more: bool,
    /// The cursor no longer fit the transcript; reading started again at its end.
    pub reset: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// Where the agent's own files live beside the transcript, when the
    /// harness keeps some there: what `image_refs` are read against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_root: Option<PathBuf>,
}

/// One completed reply read from a transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<MessageImage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_reference: Option<FinalReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_run: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressRead {
    pub read: MessagesRead,
    pub from_turn_start: bool,
    pub content: ProgressContent,
}

/// The open turn's text and tool calls past a cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    pub cursor: Cursor,
    pub text: String,
    /// The open turn's tool calls not yet answered, oldest first, or with
    /// none open its newest call, done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolCall>,
    /// The sub-agents the session runs now, whatever its state, as its
    /// harness lists them from its own records.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<crate::native::Subagent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_run: Option<String>,
    pub reset: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

/// A tool call as shown: `⏺ Bash(cargo test)` is `Bash` and `cargo test`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Its result arrived.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryRead {
    pub session: SessionRef,
    pub limit: usize,
    pub content: HistoryContent,
}

/// What history includes besides prompts and final replies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryContent {
    /// The agent's text between steps.
    pub responses: bool,
    /// Readable thinking and reasoning summaries.
    pub reasoning: bool,
}

/// One user prompt or assistant reply from a transcript. Who sent a prompt
/// is the worker's to say, from its text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryEntry {
    pub owner: bool,
    pub text: String,
    pub ts_ms: i64,
    /// Stable for the same record, so repeated reads identify it.
    pub key: u64,
    /// The agent's text between steps, not a final reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub response: bool,
    /// The agent's readable thinking, a response of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thinking: bool,
    /// A final reply's reference anchor, over all its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

/// A conversation's newest few messages, as of its transcript's size and time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Peek {
    pub path: PathBuf,
    pub len: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_ms: Option<i64>,
    pub messages: Vec<HistoryEntry>,
}

/// Whether a transcript past `offset` shows a prompt whose text hashes to `digest`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputWatch {
    pub path: PathBuf,
    pub offset: u64,
    pub digest: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSeen {
    pub found: bool,
    /// Past the last whole line read.
    pub offset: u64,
}

/// What a conversation's records say of its model, context, and usage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub info: Info,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

/// One conversation's model, context, usage, and plan limits. Each part is
/// absent when the harness does not record it. Only numbers and model names;
/// message text never.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Info {
    pub provider: String,
    pub supported: bool,
    /// When the newest record read was written.
    pub as_of_ms: Option<i64>,
    pub model: Option<Model>,
    pub context: Option<ContextUse>,
    pub session: Option<Session>,
    pub limits: Vec<Limit>,
    pub plan: Option<String>,
    pub credits: Option<Credits>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// Who serves the model, when the harness serves several.
    pub provider: Option<String>,
    /// That vendor as people write it, which apps show for the model.
    pub provider_name: Option<String>,
    pub effort: Option<String>,
    pub detail: Option<String>,
}

/// Tokens the conversation occupies now, and the model's window when known.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextUse {
    pub used: u64,
    pub window: Option<u64>,
}

/// Tokens of every response the transcript records, summed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// Input read uncached.
    pub input: u64,
    /// Output, reasoning included.
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `output` spent reasoning, when recorded.
    pub reasoning: Option<u64>,
    pub cost_usd: Option<f64>,
    pub responses: u64,
}

/// One rate-limit window of the account's plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub name: String,
    /// The model or feature it applies to, when not to all use.
    pub scope: Option<String>,
    pub used_percent: f64,
    pub window_minutes: Option<u64>,
    pub resets_at_ms: Option<i64>,
    /// When the harness last learned it.
    pub as_of_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credits {
    pub balance: Option<String>,
    pub unlimited: bool,
}

/// A conversation whose title the worker asks for, by its transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleQuery {
    pub session_id: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Titles {
    /// Session id to its clean title; a conversation without one is absent.
    pub titles: BTreeMap<String, String>,
    /// Files besides the transcripts whose change should ask again, such as
    /// a title index.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watch: Vec<PathBuf>,
}

/// A live agent and the transcript it holds open, whose status the harness
/// derives from that transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watched {
    pub pid: u32,
    pub start: String,
    pub path: PathBuf,
}

/// A model the harness's own picker offers: what `--model` takes, and its
/// name as the harness shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferedModel {
    pub id: String,
    pub name: String,
}

impl OfferedModel {
    /// A model shown by its id.
    pub fn named_by_id(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            name: id.clone(),
            id,
        }
    }
}

/// A model and an effort, each already checked against the declaration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchRequest {
    pub choice: Choice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<vendetta_protocol::Profile>,
    /// Start without approval prompts, as a machine's agents do.
    pub unattended: bool,
    /// The conversation's display name, for a harness that takes it at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// What a launch adds to the harness's command and environment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arguments {
    pub arguments: Vec<String>,
    /// `NAME=value` assignments.
    pub environment: Vec<String>,
}

/// A recorded conversation to resume. The worker has checked it exited and
/// its working directory exists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeTarget {
    pub session_id: String,
    /// The saved transcript, or empty.
    pub session_file: String,
    /// The saved absolute working directory.
    pub cwd: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandsRequest {
    /// The commands the running agent reported over its bridge, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported: Option<Vec<Reported>>,
    /// Offered in a terminal rather than a chat.
    pub terminal: bool,
    pub cwd: String,
}

/// The Master's start, in its folder `cwd`: the harness's own launcher,
/// given `arguments` from `[master.start]`, resuming `resume` when set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterRequest {
    pub cwd: PathBuf,
    #[serde(default)]
    pub arguments: Vec<String>,
    /// The transcript file a Master schedule resumes exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<PathBuf>,
    /// The program the worker's config runs the harness through, resolved,
    /// then its leading arguments; empty, the harness's own name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub program: Vec<String>,
}

/// The command a host launches for a [`MasterRequest`]: its argv and
/// `NAME=value` environment assignments.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MasterCommand {
    pub argv: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
}

impl MasterCommand {
    /// A command a host can launch: a program that is no flag, then its
    /// arguments, with `NAME=value` assignments, and no NUL anywhere.
    pub fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.argv
                .first()
                .is_some_and(|program| !program.is_empty() && !program.starts_with('-')),
            "its program is empty or a flag"
        );
        anyhow::ensure!(
            self.argv
                .iter()
                .chain(&self.env)
                .all(|part| !part.contains('\0')),
            "it holds a NUL byte"
        );
        anyhow::ensure!(
            self.env.iter().all(|assignment| assignment
                .split_once('=')
                .is_some_and(|(name, _)| !name.is_empty())),
            "an environment entry is not NAME=value"
        );
        Ok(())
    }
}

/// One prompt answered headless, such as narration's listening rewrite.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompleteRequest {
    pub prompt: String,
    /// One of minimal, low, medium, or high; the harness's own default without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The program the worker's config runs the harness through, resolved,
    /// then its leading arguments; empty, the harness's own name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub program: Vec<String>,
}

/// `program`, the worker's configured one, else the harness's own `name`.
pub fn program_or(program: &[String], name: &str) -> Vec<String> {
    if program.is_empty() {
        vec![name.to_owned()]
    } else {
        program.to_vec()
    }
}

/// The command that answers a [`CompleteRequest`]: its argv, `NAME=value`
/// environment assignments, and what it reads on standard input. It prints
/// the answer as plain text, streamed as it is written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompleteCommand {
    pub argv: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandList {
    /// The list came from the running agent.
    pub from_agent: bool,
    pub commands: Vec<Command>,
}

/// One slash command as a client offers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Exactly what follows the `/`.
    pub name: String,
    pub description: String,
    /// The argument hint, when the harness has one.
    #[serde(default)]
    pub hint: Option<String>,
    /// `builtin`, `user`, `project`, `plugin`, `skill`, `mcp`, `extension`, or `prompt`.
    pub source: String,
}

/// One slash command as the running agent reports it, over its private bridge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reported {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub source: String,
}

/// The most commands one list carries.
pub const MAX_COMMANDS: usize = 512;
pub const MAX_NAME_BYTES: usize = 128;
pub const MAX_DESCRIPTION_CHARS: usize = 240;

impl Reported {
    /// A bounded name the bridge can run.
    pub fn validate(list: &[Self]) -> anyhow::Result<()> {
        anyhow::ensure!(list.len() <= MAX_COMMANDS, "Too many native commands");
        for command in list {
            anyhow::ensure!(
                valid_name(&command.name)
                    && command.description.chars().count() <= MAX_DESCRIPTION_CHARS + 1
                    && command.source.len() <= 32,
                "Invalid native command"
            );
        }
        Ok(())
    }
}

/// A command name typed after `/` as one word.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.starts_with('/')
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// An account's plan and limits, as far as they are known.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountLimits {
    pub plan: Option<String>,
    pub limits: Vec<Limit>,
}

/// What a live session's bridge reads of its account: the account's
/// configuration folder (`account`, or what the helper names), and the
/// newest reading of each of the account's live sessions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveLimits {
    pub current: AccountLimits,
    pub config: Option<PathBuf>,
    pub readings: Vec<crate::native::Usage>,
}
