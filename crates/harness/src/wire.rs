//! What the worker sends a harness and what it answers: plain data, the same
//! in-process and on the socket. Unknown fields are refused both ways; a
//! change to any of them is a change to [`crate::CONTRACT`].

use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
pub use vendetta_protocol::relayed::{
    Command, ContextUse, Credits, HistoryEntry, Info, Limit, Message, Model, OfferedModel, Session,
    StartDefault, ToolCall,
};
use vendetta_protocol::{MessageImage, ProgressContent, ProviderId};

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

/// A read of the reply being written, as [`crate::live`] answers one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveRead {
    pub session_id: String,
    /// The last answer's cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// At most [`crate::live::MAX_LIVE_WAIT_MS`].
    pub wait_ms: u64,
}

/// One exact conversation, and a live process that ran it, whose environment
/// may name its own session folders.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionProcess {
    pub session_id: String,
    pub pid: u32,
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
    /// The agent's process has ended, so nothing follows what it wrote: no
    /// reply is held back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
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
    /// The next reply is held back, as the agent may yet go on past it: a read
    /// from then on (Unix ms) gives it, though nothing more is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_until_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressRead {
    pub read: MessagesRead,
    pub from_turn_start: bool,
    pub content: ProgressContent,
}

/// One tool call to read in full: the line's key in `conversation`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolRead {
    pub session: SessionRef,
    pub conversation: String,
    /// `edits::key_of` of the call's ID: letters and digits.
    pub key: String,
}

/// The background jobs to put in words, as the session's status names them.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobsRead {
    pub session: SessionRef,
    pub conversation: String,
    pub ids: Vec<String>,
    /// The one of `ids` to read in full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<String>,
    /// The process of the session's live agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

/// What a harness's own records say of background jobs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobsTold {
    pub jobs: Vec<JobTold>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<vendetta_protocol::relayed::JobDetail>,
}

/// One job, as its records tell of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobTold {
    pub id: String,
    /// On one line: its description, else its command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    /// The records say it ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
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
    /// Code changes the poll's records made, or whose status they settled
    /// (no `files`), when asked for (`ProgressContent::edits`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<vendetta_protocol::relayed::LiveEdit>,
    /// Which records the responses of `text` are from, asked for with them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pieces: Vec<vendetta_protocol::Piece>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_run: Option<String>,
    pub reset: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryRead {
    pub session: SessionRef,
    pub limit: usize,
    pub content: HistoryContent,
    /// When the agent's process started: what one before it was at is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    /// Only entries up to this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_ms: Option<i64>,
}

/// Whether the newest turn is over, and all of the background `work` named by
/// its ids, and what the transcript shows was started, ended before that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnOverRead {
    pub session: SessionRef,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work: Vec<String>,
    /// When the agent's process started: what one before it ran is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
}

/// What history includes besides prompts and final replies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryContent {
    /// The agent's text between steps.
    pub responses: bool,
    /// Readable thinking and reasoning summaries.
    pub reasoning: bool,
    /// What starts a turn without a prompt, and where one was stopped or failed, as entries with
    /// no text; and which prompts joined a turn.
    #[serde(default)]
    pub hidden: bool,
}

/// A conversation's transcript as the message log keeps it, from `offset` on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogRead {
    pub session: SessionRef,
    pub offset: u64,
    /// The `mark` of the part that ended there.
    pub mark: u64,
}

/// The files a conversation needs to go on elsewhere.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionFiles {
    pub files: Vec<SessionFile>,
    /// How many are not among them, as they cannot be read or are too many; a folder that cannot be
    /// read is one.
    pub left_out: u64,
    /// What the conversation goes on from, where that is not its transcript. The file is among
    /// `files` once it stands still, and else in `left_out`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<vendetta_protocol::rpc::homes::ChatState>,
    /// Where the harness has that file; the one among `files` may be a copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_path: Option<PathBuf>,
}

/// A file of a conversation's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionFile {
    /// Its path within the harness's folder.
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    /// When it was written last, in nanoseconds.
    pub modified: i64,
}

/// Where a conversation is, to find what it shares with its project's others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRef {
    pub transcript: PathBuf,
    /// The project's folder, no link on the way: of a repository's worktree, its main checkout.
    pub project: PathBuf,
}

/// What the conversations of a project share, as its memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectFiles {
    /// Where they are, which tells one project's from another's.
    pub folder: PathBuf,
    /// Named within that folder.
    pub files: SessionFiles,
}

/// A conversation fetched from another computer, whose files are to go where its harness looks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPlaced {
    pub session_id: String,
    /// The folder of its own files, named as [`SessionFiles`] names them.
    pub own: PathBuf,
    /// The folder of what its project shares, named as [`ProjectFiles`] names them.
    pub shared: Option<PathBuf>,
    /// The project's folder here, as [`ProjectRef`] has it.
    pub project: PathBuf,
    /// [`SessionFiles::state`], as it was copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<vendetta_protocol::rpc::homes::ChatState>,
}

/// The transcript at exactly `path`, and a time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaidSince {
    pub session_id: String,
    pub path: PathBuf,
    pub at_ms: i64,
}

/// What one part of a transcript says.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogPart {
    pub path: PathBuf,
    /// Where this part begins: 0 when the transcript is not the one read before.
    pub from: u64,
    /// Where the next one does.
    pub to: u64,
    /// Tells whether what was read before `to` is still what is there.
    pub mark: u64,
    pub more: bool,
    pub records: Vec<LogRecord>,
}

/// One thing a record says. `source` and `part` name it, the same at every reading.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogRecord {
    pub source: String,
    pub part: u32,
    pub ts_ms: i64,
    pub said: LogSaid,
}

/// The name of what a record says in one of its parts, as a live message and its row share it.
pub fn row_source(source: &str, part: impl std::fmt::Display) -> String {
    format!("{source}/{part}")
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum LogSaid {
    Prompt {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<MessageImage>,
        /// A slash command, as the harness logs it.
        command: bool,
        /// History leaves it out: a command, or words that may be the harness's own.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unshown: bool,
        /// Vendetta's Mod gave it, by the record's mark.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        given: bool,
        /// The id its sender gave it under, where the harness's record keeps that.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Reply {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<MessageImage>,
        /// Between two steps, with the turn going on.
        interim: bool,
        /// The harness's own words for why the turn ended.
        error: bool,
    },
    Thinking {
        text: String,
    },
    /// A tool call, whose `source` is its id where it has one.
    Call {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asks: Option<Asks>,
        /// A string holds the beginning of one too long to keep.
        input: serde_json::Value,
        /// The whole line of it a running turn shows, without its key.
        line: String,
        /// What it asks the owner, in Markdown, when it asks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked: Option<String>,
    },
    /// The call named `call` ended.
    Result {
        call: String,
        failed: bool,
        /// What was answered, when the call asked the owner.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
        /// How its permission was decided, where the record says so.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decided: Option<Decided>,
    },
    Notice {
        what: Noted,
        /// Its words, where it has any.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
    },
}

/// What a tool call asks the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asks {
    Question,
    Approval,
}

/// How a call's permission was decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decided {
    pub allowed: bool,
    pub by: DecidedBy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecidedBy {
    Owner,
    /// One the owner or the harness set, with nobody asked.
    Rule,
    /// Either of them: which is not known.
    Unknown,
}

impl LogSaid {
    /// Whether somebody said it to the agent, whoever: a prompt, any command, an answer. Not what
    /// comes by itself, as a finished task's notice or a compaction's summary does.
    pub fn told(&self) -> bool {
        matches!(
            self,
            Self::Prompt { .. }
                | Self::Result {
                    answer: Some(_),
                    ..
                }
                | Self::Notice {
                    what: Noted::Told,
                    ..
                }
        )
    }
}

/// What the log notes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Noted {
    Interrupted,
    /// A background job of its own ended.
    FollowUp,
    /// Input nobody gave, as a compaction's summary.
    Woken,
    /// Something said to the agent that the chat does not show, as another session's message.
    Told,
    /// Vendetta had the harness load its plugins again.
    Reloaded,
    /// The reply before was sent back to the agent, and is not shown.
    SentBack,
    /// The error before was passed over, and is not shown.
    Continued,
    /// A record longer than any reader takes.
    TooLong,
    Unreadable,
    /// Something seems to be said in it, in a form not known here.
    UnknownForm,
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

/// Whether a transcript past `offset` shows a prompt of so many `lines` whose
/// text hashes to `digest`, or that a turn was stopped before it did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputWatch {
    pub path: PathBuf,
    pub offset: u64,
    pub digest: u64,
    pub lines: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSeen {
    pub found: bool,
    /// Not found, and what waited to be read in a turn since is not any more.
    #[serde(default)]
    pub stopped: bool,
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

/// A conversation whose title the worker asks for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleQuery {
    pub session_id: String,
    /// Its transcript, or a file its agent holds open that may be or stand
    /// for it. With none, or one that is another's, the harness finds the
    /// conversation by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Titles {
    /// Session id to its clean title; a conversation without one is absent.
    pub titles: BTreeMap<String, String>,
    /// The files whose change should ask again: the transcripts the titles
    /// were read from, or the title index that holds them. Empty when the
    /// harness has nothing of these conversations yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watch: Vec<PathBuf>,
}

/// A live agent and the transcript it holds open, whose status the harness
/// derives from that transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watched {
    /// The process is the background server that holds the transcript open
    /// for the agents that show it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    pub pid: u32,
    pub start: String,
    pub path: PathBuf,
}

/// A process by its pid and start time, so a pid used again is never it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Process {
    pub pid: u32,
    pub start: String,
}

impl Process {
    /// Whether it still runs.
    pub fn alive(&self) -> bool {
        !self.start.is_empty()
            && vendetta_protocol_rt::process::process_start(self.pid) == self.start
    }
}

/// A terminal that may be a client of a shared server.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewer {
    pub process: Process,
    /// The title it set on its terminal, where that can be read: without what
    /// `pane_title`'s steps take off, and each spinner frame as U+2800.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The conversation it was last certain to show, under this same title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known: Option<String>,
    /// Its screen, once an answer asked for it ([`Client::look`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<crate::native::Drawn>,
}

/// Which conversation each terminal shows, asked of one shared server
/// (`shared_server`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientsQuery {
    pub server: Process,
    /// The harness's agents, whether that server's clients or not.
    pub clients: Vec<Viewer>,
}

/// What a shared server's clients show.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clients {
    /// The server's clients alone: an agent that runs its own conversation,
    /// or is another server's client, is left out.
    pub clients: Vec<Client>,
    /// Agents that, just started, may yet turn out to be its clients.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub starting: Vec<Process>,
    /// The server did not answer, so no client's conversation is known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub silent: bool,
    /// A folder that changes whenever the server takes up a conversation or
    /// lets one go: asked again then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<PathBuf>,
}

/// A client of a shared server and what it shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    pub process: Process,
    /// The conversation it certainly shows; none when that is not certain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shows: Option<Shown>,
    /// Its screen may make it certain: it is asked about again with that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub look: bool,
}

/// A conversation a shared server runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    pub session_id: String,
    /// Its transcript, once it has one: a new conversation has none before
    /// its first prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
}

/// A turn that a shared server runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedTurn {
    pub server: Process,
    pub session_id: String,
    /// Everything the conversation runs ends too, its sub-agents and its
    /// background commands, as when its terminal closes.
    pub all: bool,
}

/// A prompt for a conversation that a shared server runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedPrompt {
    pub server: Process,
    pub session_id: String,
    pub text: String,
    /// The id a message goes under, for a harness whose records keep it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// What became of a [`SharedPrompt`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Took {
    /// The conversation has it.
    Taken,
    /// The server refused it, for this reason, or was never reached.
    Refused(String),
    /// Only a terminal runs it, such as a command: it is still to be typed.
    Typed {
        /// It may leave the terminal on another conversation.
        switches: bool,
    },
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
    /// Start without approval prompts, as a sandbox's agents do.
    pub unattended: bool,
    /// The conversation's display name, for a harness that takes it at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The new conversation's id, for a harness that takes it at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The owner's workflows for the agent, for a harness that takes them at
    /// launch (`launch_instructions`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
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

/// What a harness is asked for its picker's models with: how an agent the
/// worker starts now runs, so the list is of the login it takes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelsRequest {
    /// `NAME=value` assignments, a later one of a name winning.
    #[serde(default)]
    pub environment: Vec<String>,
    /// What the login adds to its arguments (Codex's base URLs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<String>,
    /// The program it runs, resolved, then its leading arguments; empty, the
    /// harness's own name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub program: Vec<String>,
    /// The list is renewed first when it is stale. Without it, it is given at
    /// once as it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub renewed: bool,
}

/// What a harness is asked for its agents' [`StartDefault`]s with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultsRequest {
    /// How the agent runs; `renewed` is never set.
    pub agent: ModelsRequest,
    /// The owner's own arguments for its launches, which may name a model or
    /// an effort.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub configured: Vec<String>,
    /// The project folders asked about, absolute.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    /// A start asks: only what surely starts now is said, and what the owner
    /// was shown is named for the rest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub starting: bool,
}

impl DefaultsRequest {
    /// What `of` says outside any project, then of each folder where it differs.
    pub fn answered(&self, of: impl Fn(Option<&Path>) -> StartDefault) -> Vec<StartDefault> {
        let anywhere = of(None);
        let mut answers = vec![anywhere.clone()];
        for folder in &self.folders {
            let there = of(Some(Path::new(folder)));
            if there != anywhere {
                answers.push(StartDefault {
                    folder: Some(folder.clone()),
                    ..there
                });
            }
        }
        answers
    }

    /// The value the last of the configured arguments gives flag `names`, as
    /// `--name value`, `--name=value`, `-n value` or `-nvalue`.
    pub fn flag<'a>(&'a self, names: &'a [&'a str]) -> Option<&'a str> {
        self.flags(names).last()
    }

    /// Every value they give it, in order.
    pub fn flags<'a>(&'a self, names: &'a [&'a str]) -> impl Iterator<Item = &'a str> {
        let next = self.configured.iter().skip(1).map(Some).chain([None]);
        self.configured
            .iter()
            .zip(next)
            .filter_map(move |(argument, next)| {
                names.iter().find_map(|name| {
                    let rest = argument.strip_prefix(name)?;
                    if rest.is_empty() {
                        return next.map(String::as_str);
                    }
                    match rest.strip_prefix('=') {
                        Some(value) => Some(value),
                        None => (!name.starts_with("--")).then_some(rest),
                    }
                })
            })
            .filter(|value| !value.is_empty())
    }
}

/// Whether a harness has a login.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignIn {
    /// Absent when the harness can't tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_in: Option<bool>,
    /// The files it read this from: while none changes, the answer stands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PathBuf>,
}

impl ModelsRequest {
    /// What `name` is set to.
    pub fn variable(&self, name: &str) -> Option<&str> {
        self.environment
            .iter()
            .rev()
            .find_map(|assignment| assignment.strip_prefix(name)?.strip_prefix('='))
            .filter(|value| !value.is_empty())
    }

    /// The harness run as an agent's would be, `name` its own name, then
    /// `arguments`, for a moment in no project and shown as no agent. This
    /// process's own variables starting with one of `unset` are left out:
    /// a worker started by an agent holds that agent's.
    pub fn command(&self, name: &str, arguments: &[&str], unset: &[&str]) -> std::process::Command {
        let own = [name.to_owned()];
        let program = if self.program.is_empty() {
            &own[..]
        } else {
            &self.program[..]
        };
        #[allow(clippy::disallowed_methods)]
        let mut command = std::process::Command::new(&program[0]);
        command
            .args(&program[1..])
            .args(arguments)
            .args(&self.arguments);
        for (name, _) in std::env::vars_os() {
            if name
                .to_str()
                .is_some_and(|name| unset.iter().any(|prefix| name.starts_with(prefix)))
            {
                command.env_remove(name);
            }
        }
        command
            .envs(
                self.environment
                    .iter()
                    .filter_map(|assignment| assignment.split_once('=')),
            )
            .env(vendetta_protocol::INTERNAL_ENV, "1")
            .current_dir(std::env::temp_dir());
        command
    }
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

/// A voice call's model process: one process for the call's length, which
/// `system` instructs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TalkRequest {
    pub system: String,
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

/// The command that holds a [`TalkRequest`]'s conversation: its argv and
/// `NAME=value` environment assignments. It reads one JSON line per turn on
/// standard input, `{"type":"turn","id":N,"text":"…"}`, and answers each with
/// `{"type":"text","id":N,"text":"…"}` lines as it writes, then
/// `{"type":"end","id":N}`. A turn that comes while another is answered ends
/// that one: its remaining text may be dropped, and its `end` still comes.
/// History lives in the process alone; it ends when standard input closes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TalkCommand {
    pub argv: Vec<String>,
    #[serde(default)]
    pub env: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandList {
    /// The list came from the running agent.
    pub from_agent: bool,
    pub commands: Vec<Command>,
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
    /// The email its login names; for the owner's eyes alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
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

/// A target's folder to register in the harness (`tools_register`), or to
/// unregister once the folder is gone. The folder is the central tools
/// layout: `.claude-plugin/plugin.json`, `skills/NAME`, `.mcp.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterRequest {
    /// The target's id as the tools plugin names it.
    pub target: String,
    /// The target's folder, absolute.
    pub dir: PathBuf,
    /// The folder no longer exists: remove this target's registration.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

/// What a `tools_register` did: `registered` or `removed`, and how the
/// harness loads the folder, which `vendetta tools status` shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registered {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub registered: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    pub how: String,
    /// Names the harness could not take, each with the reason (a skill
    /// whose name is already the owner's own in a folder it reads).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clashes: Vec<Skipped>,
    /// The harness's files this registration edits or links in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<PathBuf>,
}

/// A target's folder changed (`tools_reload`): sessions that loaded it
/// earlier take it up. `revision` is the report's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReloadRequest {
    pub target: String,
    /// The target's folder, as in `tools_register`.
    pub dir: PathBuf,
    pub revision: u64,
    /// A digest over the folder's skill names and content hashes, sorted
    /// (`sha256:<hex>`).
    pub skills: String,
    /// Whether `.mcp.json` names the gateway.
    pub gateway: bool,
}

/// What a `tools_reload` did. `needed` is false for a harness whose next
/// start reads the folder and has no running session to tell.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reloaded {
    pub needed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<ReloadSession>,
}

/// One session a reload names: `reloading` now, `pending` until it is idle,
/// or `restart` (it cannot reload and must be restarted; said once per
/// session, never once per revision).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReloadSession {
    pub conversation_key: String,
    pub state: String,
}

/// A name left alone, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Skipped {
    pub name: String,
    pub why: String,
}

/// `tools_import`: what the harness holds of the owner's, then the removal
/// of what the owner confirmed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ImportRequest {
    List,
    Remove {
        #[serde(default)]
        skills: Vec<String>,
        #[serde(default)]
        servers: Vec<String>,
        /// The exact entries to take out, as `list` gave them (`path`): a
        /// skill is removed only when its entry in the harness's folder is
        /// one of these, never by name alone.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<PathBuf>,
    },
}

/// A skill in the harness's own folders.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportSkill {
    pub name: String,
    /// From the `SKILL.md` frontmatter.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The skill's folder in the harness's own folders, which may be a link.
    pub path: PathBuf,
    /// Where `path` resolves: the library copies from it, and a skill that
    /// several harnesses link to one folder has one `real_path`.
    pub real_path: PathBuf,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportState {
    Importable,
    /// A literal secret or `${VAR}` sits in a header.
    Blocked,
    /// Not an HTTP server, or a wrapper that names no URL.
    NotImportable,
}

/// An MCP server in the harness's own config.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportServer {
    pub name: String,
    pub state: ImportState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Only for an importable server; never for a blocked one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
}

/// What `tools_import` `list` answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportList {
    pub harness: String,
    pub skills: Vec<ImportSkill>,
    pub servers: Vec<ImportServer>,
}

/// What was taken out of the harness's config, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRemoved {
    pub skills: Vec<String>,
    pub servers: Vec<String>,
}

/// What `tools_import` `remove` answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportDone {
    pub removed: ImportRemoved,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<Skipped>,
}

/// The answer of `tools_import`, by its `op`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Imported {
    Done(ImportDone),
    List(ImportList),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configured_flag_is_read_in_every_form_the_last_one_winning() {
        let request = |arguments: &[&str]| DefaultsRequest {
            configured: crate::owned(arguments),
            ..DefaultsRequest::default()
        };
        let model = |arguments: &[&str]| {
            let request = request(arguments);
            request.flag(&["--model", "-m"]).map(str::to_owned)
        };
        for form in [
            &["--model", "big"][..],
            &["--model=big"],
            &["-m", "big"],
            &["-mbig"],
            &["-m=big"],
            &["--model=small", "--yes", "--model", "big"],
        ] {
            assert_eq!(model(form).as_deref(), Some("big"), "{form:?}");
        }
        for form in [&["--models=big"][..], &["--model"], &["--yes"], &[]] {
            assert_eq!(model(form), None, "{form:?}");
        }
    }

    #[test]
    fn a_folder_is_answered_only_where_it_differs() {
        let request = DefaultsRequest {
            folders: crate::owned(&["/same", "/other"]),
            ..DefaultsRequest::default()
        };
        let starts_on = |model: &str| StartDefault {
            model: Some(model.into()),
            ..StartDefault::default()
        };
        let answers = request.answered(|folder| {
            let other = folder == Some(Path::new("/other"));
            starts_on(if other { "small" } else { "big" })
        });
        let other = StartDefault {
            folder: Some("/other".into()),
            ..starts_on("small")
        };
        assert_eq!(answers, [starts_on("big"), other]);
    }
}
