use super::{
    Destination, Format, HistoryCursor, Incoming, InputOutcome, RenameOutcome, Transport,
    photo_cache::Cache,
    questions::{Action, Draft},
};
use crate::backend::Backend;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use vendetta_media::Image;
use vendetta_protocol::{Capability, Deletion, DeletionState, ProviderId};

const MAX_STATE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TOPICS: usize = 4096;
const MAX_PROJECTS: usize = 4096;
pub(crate) const TOPICS_PER_TICK: usize = 8;
/// Exited chats whose history a tick reads from their transcripts.
const EXITED_HISTORY_PER_TICK: usize = 2;
/// A chat whose history could not be read asks again after this, doubling
/// with each failure up to `HISTORY_RETRY_MAX`.
const HISTORY_RETRY: Duration = Duration::from_secs(30);
const HISTORY_RETRY_MAX: Duration = Duration::from_secs(3600);
const UPDATES_PER_TICK: usize = 16;
const PAGES_PER_TICK: usize = 4;
/// Prompts and final replies read for a new turn's prompts: its own and the
/// turns just before.
const PROMPT_HISTORY: usize = 6;
const CHUNKS_PER_DRAIN: usize = 16;
const MAX_QUESTION_MENUS: usize = 128;
/// How long `services` saying whether tasks are served is trusted.
const TASKS_RECHECK: Duration = Duration::from_secs(10);
const RENAME_RECHECK: Duration = Duration::from_secs(30);
// Helper handoffs and tool starts report Unknown for under a second.
pub(crate) const UNKNOWN_GRACE: Duration = Duration::from_secs(10);
/// How long a /delete waits for the stopped conversation to read exited in
/// the worker's history before deleting its topic alone.
#[cfg(not(any(test, feature = "testing")))]
const DELETE_HISTORY_WAIT: Duration = Duration::from_secs(5);
#[cfg(any(test, feature = "testing"))]
const DELETE_HISTORY_WAIT: Duration = Duration::ZERO;
// Matching the notification worker's no-follow state handling.
const NOFOLLOW: i32 = libc::O_NOFOLLOW;
const NONBLOCK: i32 = libc::O_NONBLOCK;
#[path = "album.rs"]
mod album;
#[path = "alerts.rs"]
mod alerts;
#[path = "chats.rs"]
mod chats;
#[path = "cursors.rs"]
mod cursors;
#[path = "live.rs"]
mod live;
#[path = "writes.rs"]
mod writes;
pub use alerts::{Origin, OriginKind, origin_name, shown_origin};
pub use live::{Listed as LiveListed, ProjectCount, StatusAgent, StatusSource};
#[path = "commands.rs"]
pub mod commands;
#[path = "delivery_diagnostics.rs"]
mod delivery_diagnostics;

/// A control failure's safe category and caller, when the error holds one.
pub(crate) fn control_described(error: &anyhow::Error) -> Option<String> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<delivery_diagnostics::ControlFailure>())
        .map(delivery_diagnostics::ControlFailure::described)
}
#[path = "notes.rs"]
mod notes;
#[path = "person_notes.rs"]
mod person_notes;
#[cfg(feature = "testing")]
#[path = "receipts.rs"]
pub mod receipts;
#[cfg(not(feature = "testing"))]
#[path = "receipts.rs"]
pub(crate) mod receipts;
use delivery_diagnostics::{Event as DeliveryEvent, Refusal, emit as delivery_event};
#[path = "asking.rs"]
mod asking;
#[path = "delivery_timeout.rs"]
mod delivery_timeout;
#[path = "events.rs"]
mod events;
#[path = "fence_expiry.rs"]
mod fence_expiry;
#[path = "idle_timeout.rs"]
mod idle_timeout;
#[path = "input.rs"]
mod input;
pub use input::{document_entry, with_documents};
#[path = "progress.rs"]
pub mod progress;
#[path = "recovery.rs"]
pub mod recovery;
#[path = "regroup.rs"]
mod regroup;
#[path = "reset.rs"]
mod reset;
#[path = "running.rs"]
mod running;
#[path = "sandboxes.rs"]
mod sandboxes;
#[path = "secrets.rs"]
mod secrets;
#[path = "session_wizard.rs"]
mod session_wizard;
#[path = "shared.rs"]
mod shared;
#[path = "staging.rs"]
mod staging;
#[path = "status.rs"]
pub mod status;
#[path = "targets.rs"]
mod targets;
#[path = "topics.rs"]
mod topics;
#[path = "usage.rs"]
mod usage;
#[path = "voice.rs"]
mod voice;

/// What a live agent is doing.
type AgentState = vendetta_protocol::State;

/// A marked send being transcribed, kept so a restart says it was not sent.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SpokenReceipt {
    destination: Destination,
    sequence: i64,
    message_id: Option<String>,
}

/// An agent's exact identity: ID, process, conversation.
fn identity(agent: &Agent) -> (String, String, String) {
    (
        agent.id.clone(),
        agent.process_key.clone(),
        agent.conversation_key.clone(),
    )
}

/// A Retry whose agent is no longer the chat's live one.
const RETRY_AGENT_GONE: &str = "The agent this voice note was for has been replaced or has ended, so the Retry sent nothing. Send the voice note again.";

/// How long a voice failure's Retry button works.
const VOICE_RETRY_LIFETIME: Duration = Duration::from_secs(60 * 60);
/// Retry buttons kept at once; the oldest goes first.
const MAX_VOICE_RETRIES: usize = 32;

/// A Retry button on a voice failure: the owner's press fetches and
/// transcribes that input's voice again, through every guard. Memory only,
/// so a restart forgets it, and used at most once.
struct VoiceRetry {
    token: String,
    destination: Destination,
    /// The notice carrying the button.
    message_id: String,
    /// The input as it came, its voice not yet heard, bound to its agent.
    update: Incoming,
    expires: Instant,
}

/// What one recording of a send is to the input it came with.
#[derive(Clone, Copy)]
enum ClipKind {
    /// A marked send's spoken note of a mark, or its spoken text.
    Mark(Option<u32>),
    /// The input's own voice note.
    Voice,
    /// A voice note an album member replies to (0 is the input itself).
    Reply(usize),
}

/// A marked send whose recordings are being transcribed, and the chat's input
/// that waits behind it.
struct SpokenSend {
    /// None once settled, while the input behind it still goes.
    job: Option<crate::spoken::Job>,
    /// What each recording is, in the job's order.
    kinds: Vec<ClipKind>,
    update: Incoming,
    /// The conversation it goes to, and whether through the root chat.
    key: String,
    root: bool,
    /// The exact agent (ID, process, conversation) when the clips went out.
    agent: (String, String, String),
    /// The agent of the held prompt it came from: its second pass is the same.
    initial: Option<Agent>,
    held: std::collections::VecDeque<Incoming>,
}

/// A `list_agents` entry, as every client reads it.
pub type Agent = vendetta_protocol::AgentInfo;

/// Where a resume receipt says the conversation came back.
enum Resumed {
    /// A host terminal and its tmux server.
    Host { target: String, server: String },
    /// A sandbox, and its process once the sandbox listed it.
    Sandbox {
        name: String,
        process: Option<String>,
    },
}

impl Resumed {
    fn matches(&self, agent: &Agent) -> bool {
        match self {
            Self::Host { target, server } => {
                agent.sandbox.is_none()
                    && agent.server_key.as_deref() == Some(server.as_str())
                    && format!("{}:{}.{}", agent.tmux_session_id, agent.window, agent.pane)
                        == *target
            }
            Self::Sandbox { name, process } => {
                agent
                    .sandbox
                    .as_ref()
                    .is_some_and(|sandbox| sandbox.name == *name)
                    && process.as_ref().is_none_or(|key| *key == agent.process_key)
            }
        }
    }
}

/// A listing's `sandbox`; one this plugin cannot read is a sandbox all the
/// same, shown unreachable, so the agent is never taken for a host one.
#[derive(Deserialize)]
pub struct Message {
    id: String,
    text: String,
    #[serde(default)]
    images: Vec<vendetta_protocol::MessageImage>,
    #[serde(default)]
    image_refs: Vec<String>,
    /// Why a sandbox could not load the images its agent's reply names.
    #[serde(default)]
    images_error: Option<String>,
    #[serde(default)]
    final_reference: Option<vendetta_protocol::FinalReference>,
    #[serde(default)]
    schedule_run: Option<String>,
}

#[derive(Deserialize)]
struct QuestionState {
    id: String,
    question: Option<vendetta_protocol::Question>,
    images_supported: bool,
}

#[derive(Deserialize)]
struct Batch {
    id: String,
    cursor: String,
    supported: bool,
    has_more: bool,
    reset: bool,
    untrusted: bool,
    messages: Vec<Message>,
    #[serde(default)]
    local_root: Option<PathBuf>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Pending {
    Create,
    Reply {
        message_id: String,
        chunk: usize,
        #[serde(default)]
        started_ms: Option<i64>,
    },
    Input {
        sequence: i64,
    },
    // No prompt is stored. An interrupted launch is never attempted again.
    Resume {
        sequence: i64,
        previous_process: String,
    },
    // Only an exact owner /new may authorize changing a known conversation.
    // Never replay submission, even if the process still shows the old session.
    ConversationReset {
        sequence: i64,
        project: String,
        /// The Master's reset: its new conversation is the Master's.
        #[serde(default)]
        master: bool,
        session: String,
        window: String,
        pane: String,
        candidate: Option<String>,
    },
    Interrupt {
        sequence: i64,
    },
    Terminate {
        sequence: i64,
    },
    DeleteTopic {
        sequence: i64,
    },
    // Historical receipts stay blocked until explicitly inspected; private-chat
    // archive/resume no longer issues these unsupported remote operations.
    Close,
    Reopen,
    // An imported uncertain notice or incompatible partial delivery remains blocked.
    Notice,
    Blocked,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RenameIntent {
    // None means the attempted target is unknown, not permission to try a new name.
    #[cfg(feature = "testing")]
    pub name: Option<String>,
    #[cfg(not(feature = "testing"))]
    pub(crate) name: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Progress {
    message_id: String,
    chunks: usize,
    total_chunks: usize,
    fingerprint: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RunningMessage {
    process_key: String,
    turn_id: Option<String>,
    message_id: Option<String>,
    #[serde(default)]
    additional_message_ids: Vec<String>,
    uncertain: bool,
}

#[derive(Default)]
struct LiveText {
    process_key: String,
    cursor: Option<String>,
    turn_id: Option<String>,
    text: String,
    sent: Option<String>,
    next_edit: Option<Instant>,
    /// A failed progress send or edit waits until then before trying again.
    retry_at: Option<Instant>,
    /// Progress deliveries failed in a row, for the backoff and one journal line.
    failures: u32,
    fresh_start: bool,
    schedule_run: Option<String>,
    /// How much of `text` the running message shows, as last sent.
    shown: usize,
}

#[derive(Deserialize)]
struct Commentary {
    id: String,
    supported: bool,
    cursor: String,
    text: String,
    turn_id: Option<String>,
    reset: bool,
    #[serde(default)]
    schedule_run: Option<String>,
    #[serde(default)]
    tools: Vec<crate::app_wire::ToolCall>,
    #[serde(default)]
    subagents: Vec<crate::app_wire::Subagent>,
}

#[derive(Deserialize)]
struct Todos {
    id: String,
    supported: bool,
    todos: Option<vendetta_protocol::plan::TodoSnapshot>,
}

/// The Allow/Deny buttons shown for one permission dialog of one process.
/// Forgotten before the answer is sent, so an answer is never replayed.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ApprovalMenu {
    /// The dialog, as the agent's bridge names it.
    id: String,
    process_key: String,
    /// The message holding the buttons.
    message: String,
    /// Binds the buttons to this menu.
    token: String,
}

/// A dialog the agent waits on in its terminal that the chat was told of.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DialogNotice {
    id: String,
    process_key: String,
}

/// A permission dialog as `read_agent_approval` describes it.
#[derive(Deserialize)]
struct OpenApproval {
    id: String,
    tool: String,
    #[serde(default)]
    input: BTreeMap<String, String>,
    #[serde(default)]
    full: BTreeMap<String, String>,
    #[serde(default)]
    reason: Option<String>,
}

impl OpenApproval {
    /// The argument the call's line names: its command, file, or other input.
    fn shown(&self) -> Option<&String> {
        ["command", "file_path", "url", "path", "pattern", "query"]
            .iter()
            .find_map(|key| self.input.get(*key))
            .or_else(|| self.input.values().next())
    }

    /// The call, as the owner reads it before deciding.
    fn text(&self) -> String {
        let shown = self.shown();
        let mut text = format!("Approval needed\n\n{}", self.tool);
        if let Some(shown) = shown {
            text.push_str(&format!(": {shown}"));
        }
        if let Some(description) = self
            .input
            .get("description")
            .filter(|description| Some(*description) != shown)
        {
            text.push_str(&format!("\n{description}"));
        }
        if let Some(reason) = self.reason.as_deref().filter(|reason| !reason.is_empty()) {
            text.push_str(&format!("\n\n{reason}"));
        }
        text
    }

    /// The call as the app's card shows it: what it is for, the command or
    /// other argument whole, the file, and an edit's text and replacement.
    fn card(&self) -> crate::app_wire::Approval {
        let text = |key: &str| {
            self.full
                .get(key)
                .or_else(|| self.input.get(key))
                .filter(|text| !text.trim().is_empty())
                .cloned()
        };
        let path = ["file_path", "notebook_path", "path"]
            .iter()
            .find_map(|key| text(key));
        let code = text("command").or_else(|| {
            ["url", "pattern", "query", "prompt"]
                .iter()
                .find_map(|key| text(key))
                .or_else(|| {
                    // Another tool's one argument, unless the file says it all.
                    let shown = self.shown()?;
                    (Some(shown) != path.as_ref() && Some(shown) != self.input.get("description"))
                        .then(|| shown.clone())
                })
        });
        let title = self
            .input
            .get("description")
            .filter(|description| Some(*description) != code.as_ref())
            .cloned();
        crate::app_wire::Approval {
            tool: self.tool.clone(),
            title,
            code,
            path,
            old: text("old_string"),
            new: text("new_string").or_else(|| text("content")),
            reason: self.reason.clone().filter(|reason| !reason.is_empty()),
            decision: None,
            answerable: Some(crate::app_wire::Answerable::NOW),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Topic {
    provider: String,
    #[cfg(feature = "testing")]
    pub conversation_key: String,
    #[cfg(not(feature = "testing"))]
    pub(crate) conversation_key: String,
    #[cfg(feature = "testing")]
    pub process_key: String,
    #[cfg(not(feature = "testing"))]
    pub(crate) process_key: String,
    session_known: bool,
    #[cfg(feature = "testing")]
    pub destination: Option<Destination>,
    #[cfg(not(feature = "testing"))]
    pub(crate) destination: Option<Destination>,
    #[cfg(feature = "testing")]
    pub name: String,
    #[cfg(not(feature = "testing"))]
    pub(crate) name: String,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub rename: Option<RenameIntent>,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) rename: Option<RenameIntent>,
    #[serde(default)]
    rename_after_ms: Option<i64>,
    #[cfg(feature = "testing")]
    pub closed: bool,
    #[cfg(not(feature = "testing"))]
    pub(crate) closed: bool,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub deleted: bool,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) deleted: bool,
    #[serde(default)]
    superseded: bool,
    /// The fleet worker that held the conversation when it was bound here,
    /// while its key names none: the coordinator's app sees the worker it is
    /// relayed through unwrapped and every other wrapped, so one
    /// conversation comes under either form as the relay moves, and is
    /// still this topic's (`topics.rs`, `fleet_form`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    worker: Option<String>,
    #[serde(default)]
    closing: bool,
    state: Option<AgentState>,
    #[serde(default)]
    observed_ms: Option<i64>,
    #[cfg(feature = "testing")]
    pub cursor: Option<String>,
    #[cfg(not(feature = "testing"))]
    pub(crate) cursor: Option<String>,
    supported: Option<bool>,
    #[serde(default)]
    progress: Vec<Progress>,
    #[cfg(feature = "testing")]
    pub pending: Option<Pending>,
    #[cfg(not(feature = "testing"))]
    pub(crate) pending: Option<Pending>,
    #[serde(default)]
    retired_input: Option<RetiredInput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retired_operations: Vec<recovery::RetiredOperation>,
    #[serde(default)]
    question_id: Option<String>,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub question_pending: bool,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) question_pending: bool,
    #[serde(default)]
    question_menus: Vec<String>,
    /// The Allow/Deny message for the agent's open permission dialog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    approval: Option<ApprovalMenu>,
    /// The terminal dialog the chat was told of, so it is told once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dialog: Option<DialogNotice>,
    #[serde(default)]
    running: Option<RunningMessage>,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub card: Option<StatusReceipt>,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) card: Option<StatusReceipt>,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub control: Option<StatusControl>,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) control: Option<StatusControl>,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub latest_reply: Option<String>,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) latest_reply: Option<String>,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub final_reference: Option<vendetta_protocol::FinalReference>,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) final_reference: Option<vendetta_protocol::FinalReference>,
    /// Read from checkpoints written before read-aloud uploads were removed.
    /// It goes once every checkpoint, people's included, has been saved again.
    #[serde(default, rename = "speech_intent", skip_serializing)]
    _speech_intent: serde::de::IgnoredAny,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub project: String,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) project: String,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub title: String,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) title: String,
    /// Where its newest final replies went, for references to them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    replies: Vec<chats::ReplyReceipt>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RetiredInput {
    process_key: String,
    sequence: i64,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StatusReceipt {
    #[cfg(feature = "testing")]
    pub message_id: Option<String>,
    #[cfg(not(feature = "testing"))]
    pub(crate) message_id: Option<String>,
    #[cfg(feature = "testing")]
    pub creating: bool,
    #[cfg(not(feature = "testing"))]
    pub(crate) creating: bool,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub retry_after_ms: Option<i64>,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) retry_after_ms: Option<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StatusControl {
    process_key: String,
    #[cfg(feature = "testing")]
    pub token: String,
    #[cfg(not(feature = "testing"))]
    pub(crate) token: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DashboardPage {
    #[cfg(feature = "testing")]
    pub destination: Destination,
    #[cfg(not(feature = "testing"))]
    pub(crate) destination: Destination,
    #[cfg(feature = "testing")]
    pub receipt: StatusReceipt,
    #[cfg(not(feature = "testing"))]
    pub(crate) receipt: StatusReceipt,
}

pub struct StatusCache {
    fingerprint: String,
    next_read: Instant,
    retry_after: Instant,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateClaim {
    sequence: i64,
    destination: Destination,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NoticeIntent {
    #[cfg(feature = "testing")]
    pub destination: Destination,
    #[cfg(not(feature = "testing"))]
    pub(crate) destination: Destination,
    #[cfg(feature = "testing")]
    pub chunk: usize,
    #[cfg(not(feature = "testing"))]
    pub(crate) chunk: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProjectGroup {
    /// Its key: the project's record id, or a project name (a
    /// [`crate::shared_project`] for another person's).
    project: String,
    /// The project's name as its agents last reported it; empty while the
    /// key is the name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
    id: Option<String>,
    /// Its group was checked to carry the project's name: created so, or
    /// renamed once, as after the record's project was renamed.
    #[serde(default)]
    named: bool,
}

impl ProjectGroup {
    /// The project as status cards and the dashboard name it: its record's
    /// name, or its key when that is a name.
    fn shown(&self) -> &str {
        if self.name.is_empty() || crate::split_shared_project(&self.project).is_some() {
            &self.project
        } else {
            &self.name
        }
    }
}

/// Versioned metadata, including immutable launch profiles; never prompts or opaque Control handles.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    version: u8,
    platform: String,
    account: String,
    owner: String,
    #[cfg(feature = "testing")]
    pub offset: Option<i64>,
    #[cfg(not(feature = "testing"))]
    pub(crate) offset: Option<i64>,
    #[serde(default)]
    projects: Vec<ProjectGroup>,
    #[serde(default)]
    history: Vec<HistoryCursor>,
    update: Option<UpdateClaim>,
    #[cfg(feature = "testing")]
    pub notices: Vec<NoticeIntent>,
    #[cfg(not(feature = "testing"))]
    pub(crate) notices: Vec<NoticeIntent>,
    #[cfg(feature = "testing")]
    pub topics: Vec<Topic>,
    #[cfg(not(feature = "testing"))]
    pub(crate) topics: Vec<Topic>,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub dashboard: Vec<DashboardPage>,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) dashboard: Vec<DashboardPage>,
    #[serde(default)]
    session_launches: Vec<session_wizard::Launch>,
    #[serde(default)]
    session_receipts: Vec<session_wizard::Receipt>,
    #[serde(default)]
    session_draft: Option<Destination>,
    #[serde(default)]
    albums: Vec<album::Receipt>,
    #[serde(default)]
    idle_stops: Vec<idle_timeout::Stop>,
    #[serde(default)]
    held_inputs: Vec<idle_timeout::HeldReceipt>,
    /// Marked sends being transcribed: never their audio or transcripts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    spoken: Vec<SpokenReceipt>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    idle_observations: BTreeMap<String, idle_timeout::Observation>,
    /// Secret requests' cards on screen: which message shows which request,
    /// never its reason or command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    secret_cards: Vec<secrets::SecretMenu>,
    /// Which write of this file it is: its cursors file applies only to the
    /// write it names (`cursors.rs`).
    #[serde(default)]
    generation: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
}

impl From<&fs::Metadata> for Stamp {
    fn from(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: meta.mtime(),
            mtime_ns: meta.mtime_nsec(),
            ctime: meta.ctime(),
            ctime_ns: meta.ctime_nsec(),
        }
    }
}

pub struct StateFile {
    path: PathBuf,
    /// Its writes, synced at once or soon after (`writes.rs`).
    disk: writes::Disk,
    /// What the file on disk holds, so a save that changes only a few topics
    /// writes the small cursors file alone (`cursors.rs`).
    written: cursors::Written,
    #[cfg(feature = "testing")]
    pub broken: bool,
    #[cfg(not(feature = "testing"))]
    pub(crate) broken: bool,
    /// Writes of the state file or its cursors file, for tests that count them.
    #[cfg(test)]
    pub(crate) writes: usize,
}

impl StateFile {
    fn open(path: PathBuf) -> Result<(Self, Option<State>)> {
        Self::open_with_revision(path, None)
    }

    fn open_with_revision(
        path: PathBuf,
        revision: Option<&mut String>,
    ) -> Result<(Self, Option<State>)> {
        ensure!(
            path.is_absolute() && path.file_name().is_some(),
            "Messaging state path must be an absolute file path"
        );
        let parent = path
            .parent()
            .context("Messaging state has no parent directory")?;
        for ancestor in parent.ancestors() {
            match fs::symlink_metadata(ancestor) {
                Ok(meta) => ensure!(
                    meta.is_dir() && !meta.file_type().is_symlink(),
                    "Messaging state directory must not follow symlinks"
                ),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => bail!("Cannot inspect messaging state directory"),
            }
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .context("Cannot create messaging state directory")?;
        private_directory(parent)?;
        let mut store = Self {
            disk: writes::Disk::new(path.clone(), None),
            path,
            written: cursors::Written::default(),
            broken: false,
            #[cfg(test)]
            writes: 0,
        };
        let Some(mut file) = store.existing()? else {
            return Ok((store, None));
        };
        let meta = file.metadata()?;
        let mut raw = Vec::new();
        Read::by_ref(&mut file)
            .take(MAX_STATE_BYTES + 1)
            .read_to_end(&mut raw)?;
        ensure!(
            raw.len() as u64 <= MAX_STATE_BYTES,
            "Messaging state exceeds size limit"
        );
        let mut state: State = serde_json::from_slice(&raw).map_err(|_| {
            anyhow::anyhow!("Messaging state is corrupt or incompatible; it was not overwritten")
        })?;
        store.disk = writes::Disk::new(store.path.clone(), Some(Stamp::from(&meta)));
        store.written = cursors::Written::loaded(&raw, &mut state, false)?;
        let cursors = store.apply_cursors(&mut state)?;
        if let Some(revision) = revision {
            *revision = match cursors {
                Some(cursors) => recovery::revision(&[raw.as_slice(), &cursors].concat()),
                None => recovery::revision(&raw),
            };
        }
        Ok((store, Some(state)))
    }

    fn existing(&self) -> Result<Option<File>> {
        private_file(&self.path)
    }

    /// Writes `state`: synced before it returns when `durable`, else soon after.
    pub(crate) fn save(&mut self, state: &mut State, durable: bool) -> Result<()> {
        ensure!(
            !self.broken,
            "Messaging state persistence is disabled after a write failure"
        );
        let result = self.save_inner(state, durable);
        if result.is_err() {
            self.broken = true;
        }
        result
    }

    /// Waits for the syncs so far.
    pub(crate) fn flush(&mut self) -> Result<()> {
        let result = self.disk.flush();
        if result.is_err() {
            self.broken = true;
        }
        result
    }

    fn save_inner(&mut self, state: &mut State, durable: bool) -> Result<()> {
        if let Some(cursors) = self.written.cursors_only(state)? {
            return self.save_cursors(cursors, durable);
        }
        state.generation = self.written.generation + 1;
        let raw = serde_json::to_vec(&*state)?;
        ensure!(
            raw.len() as u64 <= MAX_STATE_BYTES,
            "Messaging state exceeds size limit"
        );
        self.write(&self.path.clone(), &raw, durable)?;
        self.written = cursors::Written::loaded(&raw, state, true)?;
        Ok(())
    }

    /// Writes `raw` to `target` atomically, never over a state file that
    /// changed since this router read or wrote it: synced now, or soon.
    fn write(&mut self, target: &Path, raw: &[u8], durable: bool) -> Result<()> {
        #[cfg(test)]
        {
            self.writes += 1;
        }
        if durable {
            self.disk.write_now(target, raw)
        } else {
            self.disk.write_later(target, raw)
        }
    }
}

/// A private, owned, bounded regular file, or none.
fn private_file(path: &Path) -> Result<Option<File>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => bail!("Cannot safely open messaging state; it was not overwritten"),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == vendetta_protocol::process::uid()
            && meta.mode() & 0o077 == 0
            && meta.len() <= MAX_STATE_BYTES,
        "Messaging state must be a private, owned, bounded regular file"
    );
    Ok(Some(file))
}

fn private_directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir()
            && !meta.file_type().is_symlink()
            && meta.uid() == vendetta_protocol::process::uid()
            && meta.mode() & 0o077 == 0,
        "Messaging state directory must be private and owned by you, not a symlink"
    );
    Ok(())
}

fn bounded(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
fn valid_destination(destination: &Destination) -> bool {
    bounded(&destination.channel, 256)
        && destination
            .thread
            .as_deref()
            .is_none_or(|thread| bounded(thread, 256))
        && destination
            .group
            .as_deref()
            .is_none_or(|group| destination.thread.is_some() && bounded(group, 256))
}

impl Topic {
    /// A deleted topic is never routed again, and a conversation revived
    /// later gets a new one: where its transcript was read to, and its last
    /// delivered final, only weigh on every save of the state.
    pub(crate) fn forget_delivery(&mut self) {
        self.cursor = None;
        self.final_reference = None;
    }
}

impl State {
    /// The state as it loads: one topic out of step with its key never keeps
    /// the rest from loading. A delivered final's reference follows its
    /// topic's key, or is cleared when it names another conversation; records
    /// naming no topic of theirs go; and if the state still fails, the one
    /// topic whose removal lets the rest load goes. Each is logged. A deleted
    /// topic forgets its delivery ([`Topic::forget_delivery`]).
    pub(crate) fn repaired(mut self, transport: &dyn Transport) -> Result<Self> {
        let platform = self.platform.clone();
        for topic in &mut self.topics {
            if topic.deleted && topic.pending.is_none() {
                topic.forget_delivery();
            }
            let Some(reference) = &topic.final_reference else {
                continue;
            };
            let own = reference.validate().is_ok() && reference.provider == topic.provider;
            if own
                && sandboxes::final_conversation(reference).as_deref()
                    == Some(topic.conversation_key.as_str())
            {
                continue;
            }
            let moved = own
                .then(|| sandboxes::final_for_key(reference, &topic.conversation_key))
                .flatten();
            let hash = vendetta_protocol::reference::conversation_hash(&topic.conversation_key);
            let what = if moved.is_some() {
                "follows its key"
            } else {
                "was cleared"
            };
            eprintln!("{platform} messaging: conversation {hash}'s delivered final {what}");
            topic.final_reference = moved;
        }
        self.drop_orphan_idle_records();
        let Err(error) = self.validate(transport) else {
            return Ok(self);
        };
        // The rest of the state as it would load without one topic: the first
        // whose removal lets it load goes.
        let whole = serde_json::to_value(&self)?;
        for (index, topic) in self.topics.iter().enumerate() {
            let mut value = whole.clone();
            if let Some(topics) = value.get_mut("topics").and_then(Value::as_array_mut) {
                topics.remove(index);
            }
            let Ok(mut rest) = serde_json::from_value::<State>(value) else {
                continue;
            };
            rest.drop_orphan_idle_records();
            if rest.validate(transport).is_ok() {
                let hash = vendetta_protocol::reference::conversation_hash(&topic.conversation_key);
                eprintln!(
                    "{platform} messaging: dropped conversation {hash}'s topic, which kept the state from loading: {error:#}"
                );
                return Ok(rest);
            }
        }
        Err(error)
    }

    pub(crate) fn validate(&self, transport: &dyn Transport) -> Result<()> {
        self.validate_scope(
            transport.platform(),
            transport.account(),
            transport.owner(),
            transport.capabilities().groups_projects,
            transport.capabilities().opens_chats,
            transport.status_root().as_ref(),
        )
    }

    fn validate_scope(
        &self,
        platform: &str,
        account: &str,
        owner: &str,
        groups_projects: bool,
        opens_chats: bool,
        status_root: Option<&Destination>,
    ) -> Result<()> {
        self.validate_sessions()?;
        Router::validate_albums(self)?;
        self.validate_idle_stops()?;
        ensure!(
            self.version == 1
                && self.platform == platform
                && self.account == account
                && self.owner == owner
                && bounded(&self.platform, 64)
                && bounded(&self.account, 256)
                && bounded(&self.owner, 256),
            "Messaging state scope/version mismatch; it was not overwritten"
        );
        ensure!(
            self.offset.is_none_or(|offset| offset >= 0)
                && self.topics.len() <= MAX_TOPICS
                && self.projects.len() <= MAX_PROJECTS
                && (groups_projects || self.projects.is_empty()),
            "Invalid messaging state limits"
        );
        ensure!(
            self.dashboard.len() <= MAX_TOPICS * 4,
            "Too many dashboard receipts"
        );
        let valid_receipt = |receipt: &StatusReceipt| {
            receipt
                .message_id
                .as_deref()
                .is_none_or(|id| bounded(id, 256))
                && !(receipt.creating && receipt.message_id.is_some())
                && receipt.retry_after_ms.is_none_or(|after| after >= 0)
                && !(receipt.creating && receipt.retry_after_ms.is_some())
        };
        for page in &self.dashboard {
            ensure!(
                valid_destination(&page.destination)
                    && page.destination.thread.is_none()
                    && valid_receipt(&page.receipt),
                "Invalid dashboard receipt"
            );
            if let Some(root) = status_root {
                ensure!(&page.destination == root, "Dashboard destination changed");
            }
        }
        for topic in &self.topics {
            if let Some(reference) = &topic.final_reference {
                reference.validate()?;
                ensure!(
                    reference.provider == topic.provider
                        && sandboxes::final_conversation(reference).as_deref()
                            == Some(topic.conversation_key.as_str()),
                    "Invalid delivered final identity"
                );
            }
            ensure!(
                topic.card.as_ref().is_none_or(valid_receipt)
                    && topic
                        .latest_reply
                        .as_deref()
                        .is_none_or(|id| bounded(id, 256))
                    && topic.project.len() <= 8192
                    && topic.title.len() <= 8192
                    && chats::valid_receipts(&topic.replies)
                    && topic.control.as_ref().is_none_or(|control| {
                        bounded(&control.process_key, 8192)
                            && control.token.len() == 32
                            && control
                                .token
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    }),
                "Invalid status identity metadata"
            );
        }
        let mut projects = HashSet::new();
        let mut groups = HashSet::new();
        for group in &self.projects {
            ensure!(
                bounded(&group.project, 8192)
                    && group.name.len() <= 8192
                    && projects.insert(&group.project)
                    && group
                        .id
                        .as_deref()
                        .is_none_or(|id| { bounded(id, 256) && groups.insert(id) }),
                "Invalid or duplicate project group"
            );
        }
        let valid_destination = |destination: &Destination| {
            valid_destination(destination)
                && if groups_projects && destination.thread.is_some() {
                    // A chat the platform opened is in the platform's own group, which the
                    // project list may lack (a peer started under another project's name).
                    destination
                        .group
                        .as_deref()
                        .is_some_and(|id| groups.contains(id) || opens_chats)
                } else {
                    destination.group.is_none()
                }
        };
        let mut keys = HashSet::new();
        let mut destinations = HashMap::new();
        if let Some(update) = &self.update {
            ensure!(
                update.sequence >= 0
                    && valid_destination(&update.destination)
                    && self.offset.is_some_and(|offset| offset > update.sequence),
                "Invalid pending messaging update"
            );
        }
        ensure!(
            self.notices.len() <= MAX_TOPICS + 1,
            "Too many unresolved notices"
        );
        let mut notice_destinations = HashSet::new();
        for notice in &self.notices {
            ensure!(
                valid_destination(&notice.destination)
                    && notice.chunk <= 65536
                    && notice_destinations
                        .insert((&notice.destination.channel, &notice.destination.thread)),
                "Invalid pending messaging notice"
            );
        }
        for topic in &self.topics {
            ensure!(
                ProviderId::valid(&topic.provider)
                    && bounded(&topic.conversation_key, 8192)
                    && bounded(&topic.process_key, 8192)
                    && (topic.session_known || topic.conversation_key == topic.process_key)
                    && keys.insert(&topic.conversation_key)
                    && bounded(&topic.name, 512)
                    && topic.name.encode_utf16().count() <= 128
                    && topic
                        .cursor
                        .as_ref()
                        .is_none_or(|cursor| cursor.len() <= 8192),
                "Invalid or duplicate agent topic metadata"
            );
            ensure!(
                topic.rename_after_ms.is_none_or(|after| after >= 0)
                    && topic.rename.as_ref().is_none_or(|intent| {
                        topic.destination.is_some()
                            && intent.name.as_deref().is_none_or(|name| {
                                bounded(name, 512) && name.encode_utf16().count() <= 128
                            })
                    }),
                "Invalid cosmetic rename checkpoint"
            );
            ensure!(
                topic.question_id.as_ref().is_none_or(|id| id.len() == 32
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))),
                "Invalid question announcement identity"
            );
            ensure!(
                topic.question_menus.len() <= MAX_QUESTION_MENUS
                    && topic.question_menus.iter().all(|id| bounded(id, 256)),
                "Invalid question menu receipts"
            );
            if let Some(running) = &topic.running {
                ensure!(
                    bounded(&running.process_key, 8192)
                        && running.turn_id.as_deref().is_none_or(|id| bounded(id, 256))
                        && running
                            .message_id
                            .as_deref()
                            .is_none_or(|id| bounded(id, 256))
                        && running.additional_message_ids.len() <= 65536
                        && (running.additional_message_ids.is_empty()
                            || running.message_id.is_some())
                        && running
                            .additional_message_ids
                            .iter()
                            .all(|id| bounded(id, 256))
                        && running
                            .message_id
                            .iter()
                            .chain(&running.additional_message_ids)
                            .collect::<HashSet<_>>()
                            .len()
                            == usize::from(running.message_id.is_some())
                                + running.additional_message_ids.len()
                        && (running.uncertain || running.message_id.is_some()),
                    "Invalid running-message checkpoint"
                );
            }
            if let Some(retired) = &topic.retired_input {
                ensure!(
                    bounded(&retired.process_key, 8192)
                        && retired.sequence >= 0
                        && self.offset.is_some_and(|offset| retired.sequence < offset),
                    "Invalid retired input checkpoint"
                );
            }
            recovery::validate_receipt(self, topic)?;
            match &topic.destination {
                Some(destination) => ensure!(
                    valid_destination(destination)
                        && (destination.thread.is_some()
                            || (crate::owner_chat(&self.platform)
                                && self
                                    .root_session_binding(destination, &topic.conversation_key)))
                        && destinations
                            .insert((&destination.channel, &destination.thread), destination)
                            .is_none(),
                    "Invalid or duplicate messaging destination"
                ),
                None => ensure!(
                    matches!(topic.pending, Some(Pending::Create))
                        || recovery::quarantined_create(topic),
                    "Unbound topic lacks its creation intent"
                ),
            }
            let mut messages = HashSet::new();
            ensure!(
                topic.progress.len() <= 64 && (topic.progress.is_empty() || topic.cursor.is_some()),
                "Invalid reply progress"
            );
            for progress in &topic.progress {
                ensure!(
                    bounded(&progress.message_id, 256)
                        && messages.insert(&progress.message_id)
                        && progress.chunks <= progress.total_chunks
                        && progress.total_chunks <= 65536
                        && matches!(progress.fingerprint.len(), 16 | 64)
                        && progress
                            .fingerprint
                            .bytes()
                            .all(|byte| byte.is_ascii_hexdigit()),
                    "Invalid reply chunk progress"
                );
            }
            match &topic.pending {
                Some(
                    Pending::Input { sequence }
                    | Pending::Interrupt { sequence }
                    | Pending::Terminate { sequence }
                    | Pending::DeleteTopic { sequence },
                ) => {
                    ensure!(*sequence >= 0, "Invalid mutation update sequence")
                }
                Some(Pending::Resume {
                    sequence,
                    previous_process,
                }) => ensure!(
                    *sequence >= 0 && bounded(previous_process, 8192),
                    "Invalid resume checkpoint"
                ),
                Some(Pending::ConversationReset {
                    sequence,
                    project,
                    master: _,
                    session,
                    window,
                    pane,
                    candidate,
                }) => ensure!(
                    crate::owner_chat(&self.platform)
                        && ProviderId::valid(&topic.provider)
                        && topic.session_known
                        && !topic.closed
                        && !topic.closing
                        && !topic.deleted
                        && !topic.superseded
                        && *sequence >= 0
                        && self.offset.is_some_and(|offset| offset > *sequence)
                        && bounded(project, 8192)
                        && bounded(session, 256)
                        && bounded(window, 256)
                        && bounded(pane, 256)
                        && vendetta_protocol::key_provider(&topic.process_key)
                            .is_some_and(|provider| provider == topic.provider)
                        && candidate.as_deref().is_none_or(|key| {
                            bounded(key, 8192)
                                && key != topic.conversation_key
                                && key != topic.process_key
                        }),
                    "Invalid conversation reset checkpoint"
                ),
                Some(Pending::Reply {
                    message_id,
                    chunk,
                    started_ms,
                }) => ensure!(
                    bounded(message_id, 256)
                        && *chunk <= 65536
                        && started_ms.is_none_or(|started| started > 0),
                    "Invalid pending reply"
                ),
                _ => {}
            }
        }
        if groups_projects {
            let bound_destination = |destination: &Destination| {
                destination.thread.is_none()
                    || destinations
                        .get(&(&destination.channel, &destination.thread))
                        .is_some_and(|bound| **bound == *destination)
            };
            ensure!(
                self.update
                    .as_ref()
                    .is_none_or(|update| { bound_destination(&update.destination) })
                    && self
                        .notices
                        .iter()
                        .all(|notice| bound_destination(&notice.destination)),
                "Unbound or mismatched project conversation destination"
            );
        }
        ensure!(
            self.history.len() <= MAX_TOPICS + 1,
            "Too many history cursors"
        );
        let mut history_destinations = HashSet::new();
        for cursor in &self.history {
            let destination = (&cursor.destination.channel, &cursor.destination.thread);
            ensure!(
                cursor.message_id > 0
                    && valid_destination(&cursor.destination)
                    && history_destinations.insert(destination)
                    && (cursor.destination.thread.is_none()
                        || destinations
                            .get(&destination)
                            .is_some_and(|bound| { **bound == cursor.destination })),
                "Invalid or duplicate history cursor"
            );
        }
        ensure!(
            self.history
                .iter()
                .filter(|cursor| cursor.destination.thread.is_none())
                .count()
                <= 1,
            "Multiple root history cursors"
        );
        Ok(())
    }
}

struct DeleteConfirmation {
    conversation_key: String,
    process_key: String,
    provider: String,
    destination: Destination,
    message_id: String,
    token: String,
}

pub struct Router {
    /// Where sandbox agents' pages are copied to, the app's pages folder.
    pages: PathBuf,
    #[cfg(feature = "testing")]
    pub store: StateFile,
    #[cfg(not(feature = "testing"))]
    pub(crate) store: StateFile,
    #[cfg(feature = "testing")]
    pub state: State,
    #[cfg(not(feature = "testing"))]
    pub(crate) state: State,
    #[cfg(feature = "testing")]
    pub control: Backend,
    #[cfg(not(feature = "testing"))]
    pub(crate) control: Backend,
    #[cfg(feature = "testing")]
    pub transport: crate::Effects,
    #[cfg(not(feature = "testing"))]
    pub(crate) transport: crate::Effects,
    /// The state changed since it was last written: [`Router::commit`]
    /// writes it before the next effect, and each tick ends with it.
    unsaved: bool,
    /// A send or rename ran: the next save is its result, written at once.
    settle: bool,
    /// Shared with the threads that transcribe a marked send's recordings.
    #[cfg(feature = "testing")]
    pub transcriber: Option<Arc<dyn vendetta_transcription::Transcriber>>,
    #[cfg(not(feature = "testing"))]
    pub(crate) transcriber: Option<Arc<dyn vendetta_transcription::Transcriber>>,
    /// Marked sends whose recordings are being transcribed, one per chat.
    spoken: Vec<SpokenSend>,
    /// Two recordings transcribed at once across all of them.
    spoken_places: crate::spoken::Places,
    #[cfg(feature = "testing")]
    pub spoken_deadline: Duration,
    #[cfg(not(feature = "testing"))]
    pub(crate) spoken_deadline: Duration,
    /// How long a tick sends input that waited behind settled spoken sends.
    spoken_flush_budget: Duration,
    /// The plugin's `voice.max_seconds`: a longer voice note is cut there.
    voice_max_seconds: u32,
    /// The owner has a Master (`[master.start]` is set). Which agent it is
    /// the worker says, by its `master` flag.
    #[cfg(feature = "testing")]
    pub has_master: bool,
    #[cfg(not(feature = "testing"))]
    pub(crate) has_master: bool,
    /// The worker can start the Master (`[master.start]` is set).
    master_start: bool,
    master_start_timeout: Duration,
    #[cfg(feature = "testing")]
    pub stop: Arc<AtomicBool>,
    #[cfg(not(feature = "testing"))]
    pub(crate) stop: Arc<AtomicBool>,
    handles: HashMap<String, Agent>,
    /// The title each chat's agent had when its chat was last synced, by
    /// conversation key: one that changed since is synced first.
    synced_titles: HashMap<String, String>,
    /// The owner name each exited chat was last archived under, by
    /// conversation key: one that changed since is archived first.
    archived_names: HashMap<String, String>,
    /// Conversations whose transcript history this process already showed.
    history_shown: HashSet<String>,
    /// Conversations whose history could not be read: when to ask again, and
    /// how many reads failed in a row (`HistoryRetry`).
    history_retry: HashMap<String, (Instant, u32)>,
    /// The worker's harnesses, and whether they are current: an event says
    /// they changed.
    harnesses: vendetta_protocol::Harnesses,
    harnesses_read: bool,
    #[cfg(feature = "testing")]
    pub next_topic: usize,
    #[cfg(not(feature = "testing"))]
    pub(crate) next_topic: usize,
    next_agent: usize,
    /// The groups and the Master's conversation put in place this run, by
    /// id: each is arranged once, never retried until the next run.
    arranged: HashSet<String>,
    /// Conversations that could not reconcile, by key, with why: each is said once when
    /// its reason changes and once when it reconciles again. One conversation never marks
    /// all messaging unavailable; each keeps its own guards.
    #[cfg(feature = "testing")]
    pub troubled: HashMap<String, String>,
    #[cfg(not(feature = "testing"))]
    troubled: HashMap<String, String>,
    /// Conversations whose last read of their replies failed: troubled until one succeeds.
    unread: HashSet<String>,
    /// Conversations holding an uncertain operation, each with what it is: said once
    /// when it starts and once when it settles. Only that chat waits; messaging
    /// stays available.
    unconfirmed: HashSet<(String, &'static str)>,
    questions: HashMap<String, Draft>,
    /// The dialog each conversation's terminal shows that the owner answers
    /// here as its question, by conversation key.
    dialogs: HashMap<String, vendetta_protocol::Dialog>,
    /// Dialogs the owner chose to leave open, by conversation: no card until
    /// their next message finds the agent's terminal still held.
    left_dialogs: HashMap<String, String>,
    /// Conversations whose terminal held a message with a dialog only its
    /// screen shows (Codex): looked at each tick until it closes.
    screen_held: HashSet<String>,
    /// Dialogs no card can show yet, by conversation: their id and when
    /// first seen, looked at each tick until drawn or told.
    young_dialogs: HashMap<String, (String, std::time::Instant)>,
    /// How long a dialog in a tmux pane may take to be drawn before the chat
    /// is told of it as one only the terminal answers.
    pub(crate) dialog_drawn_wait: std::time::Duration,
    /// The owner message this step just refused, where the transport shows
    /// why on the message itself: notices to its chat become that reason.
    refused: Option<(Destination, String)>,
    /// Conversations whose native question this router answered, until the
    /// agent's own status stops saying a question is open.
    answered: HashSet<String>,
    /// Conversations whose open question a step outside the chat's sync saw
    /// first, as owner input does: their chat has yet to show its card.
    unannounced: HashSet<String>,
    live_text: HashMap<String, LiveText>,
    /// Each conversation's Progress as its chat shows it; memory only.
    progress: HashMap<String, progress::Shown>,
    /// Conversations whose list this router has read: a list first seen on
    /// one is shown on the strip without a card.
    progress_seen: HashSet<String>,
    /// The last plan id or revision given; they follow the clock.
    progress_number: u64,
    progress_content: vendetta_protocol::ProgressContent,
    media: Cache,
    next_media_cleanup: Instant,
    #[cfg(feature = "testing")]
    pub status_cache: HashMap<String, StatusCache>,
    #[cfg(not(feature = "testing"))]
    pub(crate) status_cache: HashMap<String, StatusCache>,
    next_card: usize,
    #[cfg(feature = "testing")]
    pub next_dashboard: usize,
    #[cfg(not(feature = "testing"))]
    pub(crate) next_dashboard: usize,
    last_status_observed_ms: i64,
    delete_confirmations: HashMap<String, DeleteConfirmation>,
    /// Retry buttons on voice failures, in memory only, newest last.
    voice_retries: Vec<VoiceRetry>,
    local_deletions: HashSet<String>,
    /// The service its plugin declares `bound_topics` under
    /// (`service::name`): only deletions of chats that service named are its.
    service: String,
    sessions: vendetta_protocol::SessionSettings,
    /// The harness new sessions start with, when the worker names one.
    default_provider: Option<ProviderId>,
    /// What the session wizard offers; the worker's `launch_options` says.
    launch_providers: Vec<ProviderId>,
    /// The router thread's watch, beaten before each bounded operation.
    heartbeat: Option<Arc<vendetta_protocol::Heartbeat>>,
    #[cfg(feature = "testing")]
    pub session_wizard: Option<session_wizard::Wizard>,
    #[cfg(not(feature = "testing"))]
    pub(crate) session_wizard: Option<session_wizard::Wizard>,
    initial_sessions: Vec<session_wizard::Initial>,
    #[cfg(feature = "testing")]
    pub albums: Vec<album::Collection>,
    #[cfg(not(feature = "testing"))]
    pub(crate) albums: Vec<album::Collection>,
    deferred_inputs: Vec<album::Deferred>,
    /// Whether a plugin serves tasks, and when `services` last said so.
    tasks_served: std::cell::Cell<Option<(Instant, bool)>>,
    personal_master: Option<(String, String)>,
    /// This endpoint's worker in its coordinator's fleet, as `coordinator_status`
    /// last said; on the coordinator's app, the worker it is relayed through.
    fleet_id: Option<String>,
    // Immutable per-final projection across drain budgets; never persisted as task text.
    personal_finals: HashMap<(String, String), super::StyledText>,
    /// Each final reply's text as this transport shows it, with references
    /// resolved once, so a delivery resumed later renders the same; memory only.
    outbound_finals: HashMap<(String, String), String>,
    /// Rate-limited reply sends, by conversation; nothing was delivered.
    reply_retry: HashMap<String, Instant>,
    idle_timeout: super::IdleTimeoutSettings,
    /// When each live process was first seen in the Unknown state.
    #[cfg(feature = "testing")]
    pub unknown_since: HashMap<String, Instant>,
    #[cfg(not(feature = "testing"))]
    pub(crate) unknown_since: HashMap<String, Instant>,
    /// Processes whose permission dialog the owner answered from the app: the
    /// approval is over, whatever they report next; memory only.
    answered_approvals: HashSet<String>,
    held_prompts: HashMap<String, idle_timeout::HeldPrompt>,
    observed: events::Observed,
    /// When each uncertain fence or notice intent was first seen.
    fence_seen: HashMap<String, Instant>,
    alerts: alerts::Alerts,
    secrets: secrets::Secrets,
    live: live::Live,
    notes: notes::Notes,
    person_notes: person_notes::PersonNotes,
    #[cfg(feature = "testing")]
    pub receipts: receipts::Receipts,
    #[cfg(not(feature = "testing"))]
    pub(crate) receipts: receipts::Receipts,
    /// Chats other people share with this one, and shares that ended.
    shared: shared::Shared,
    /// While the worker holds agents' alerts until this transport shows their
    /// chat, the newest listing of each conversation reported shown.
    shown: Option<HashMap<String, i64>>,
    chats: chats::Chats,
    /// The app endpoint's `public_url`, for web links to references.
    web_url: Option<String>,
}

impl Router {
    pub(crate) fn open(
        path: PathBuf,
        control: Backend,
        transport: Box<dyn Transport>,
        has_master: bool,
        stop: Arc<AtomicBool>,
        transcriber: Option<Box<dyn vendetta_transcription::Transcriber>>,
    ) -> Result<Self> {
        ensure!(!stop.load(Ordering::Acquire), "Messaging router stopped");
        let media_path = vendetta_protocol::media_folder(&path);
        let (store, loaded) = StateFile::open(path)?;
        let media = Cache::new(media_path)?;
        let state = loaded.unwrap_or_else(|| State {
            version: 1,
            platform: transport.platform().into(),
            account: transport.account().into(),
            owner: transport.owner().into(),
            offset: None,
            history: Vec::new(),
            update: None,
            notices: Vec::new(),
            topics: Vec::new(),
            projects: Vec::new(),
            dashboard: Vec::new(),
            session_launches: Vec::new(),
            session_receipts: Vec::new(),
            session_draft: None,
            albums: Vec::new(),
            idle_stops: Vec::new(),
            held_inputs: Vec::new(),
            spoken: Vec::new(),
            idle_observations: BTreeMap::new(),
            secret_cards: Vec::new(),
            generation: 0,
        });
        let state = state.repaired(transport.as_ref())?;
        let mut state = state;
        // An open question whose card the transport no longer shows, as the
        // app's after a restart, is shown again: its menus are forgotten, so the
        // next look at it finds it new. Its answer, if any came, stands.
        for topic in &mut state.topics {
            let Some(destination) = &topic.destination else {
                continue;
            };
            if topic.question_id.is_some()
                && !topic.question_menus.is_empty()
                && topic
                    .question_menus
                    .iter()
                    .all(|id| transport.shows_message(destination, id) == Some(false))
            {
                topic.question_id = None;
                topic.question_menus.clear();
            }
        }
        let mut transport = transport;
        transport.offer_transcription(transcriber.is_some());
        let service = transport.platform().to_owned();
        Ok(Self {
            store,
            state,
            control,
            transport: crate::Effects::new(transport),
            unsaved: false,
            settle: false,
            transcriber: transcriber.map(Arc::from),
            spoken: Vec::new(),
            spoken_places: crate::spoken::Places::default(),
            spoken_deadline: crate::spoken::DEADLINE,
            spoken_flush_budget: Duration::from_secs(2),
            voice_max_seconds: crate::VoiceSettings::default().max_seconds,
            has_master,
            master_start: false,
            master_start_timeout: Duration::from_secs(30),
            stop,
            handles: HashMap::new(),
            synced_titles: HashMap::new(),
            archived_names: HashMap::new(),
            history_shown: HashSet::new(),
            history_retry: HashMap::new(),
            harnesses: Default::default(),
            harnesses_read: false,
            next_topic: 0,
            arranged: HashSet::new(),
            next_agent: 0,
            troubled: HashMap::new(),
            unconfirmed: HashSet::new(),
            unread: HashSet::new(),
            questions: HashMap::new(),
            dialogs: HashMap::new(),
            left_dialogs: HashMap::new(),
            screen_held: HashSet::new(),
            young_dialogs: HashMap::new(),
            dialog_drawn_wait: std::time::Duration::from_secs(3),
            answered: HashSet::new(),
            unannounced: HashSet::new(),
            refused: None,
            live_text: HashMap::new(),
            progress: HashMap::new(),
            progress_seen: HashSet::new(),
            progress_number: 0,
            progress_content: vendetta_protocol::ProgressContent::default(),
            media,
            next_media_cleanup: Instant::now() + Duration::from_secs(60),
            status_cache: HashMap::new(),
            next_card: 0,
            next_dashboard: 0,
            last_status_observed_ms: 0,
            delete_confirmations: HashMap::new(),
            voice_retries: Vec::new(),
            local_deletions: HashSet::new(),
            service,
            sessions: vendetta_protocol::SessionSettings::default(),
            default_provider: None,
            launch_providers: Vec::new(),
            heartbeat: None,
            session_wizard: None,
            initial_sessions: Vec::new(),
            albums: Vec::new(),
            deferred_inputs: Vec::new(),
            tasks_served: std::cell::Cell::new(None),
            personal_master: None,
            fleet_id: None,
            personal_finals: HashMap::new(),
            outbound_finals: HashMap::new(),
            pages: crate::pages_directory(),
            reply_retry: HashMap::new(),
            idle_timeout: super::IdleTimeoutSettings::default(),
            unknown_since: HashMap::new(),
            answered_approvals: HashSet::new(),
            observed: events::Observed::default(),
            fence_seen: HashMap::new(),
            held_prompts: HashMap::new(),
            alerts: alerts::Alerts::default(),
            secrets: secrets::Secrets::default(),
            live: live::Live::default(),
            notes: notes::Notes::default(),
            person_notes: person_notes::PersonNotes::default(),
            receipts: receipts::Receipts::default(),
            shared: shared::Shared::new(),
            shown: None,
            chats: chats::Chats::default(),
            web_url: None,
        })
    }

    /// The app endpoint's `public_url`: references that open nowhere else
    /// link to the web client there.
    pub(crate) fn configure_web_links(&mut self, public_url: Option<String>) {
        self.web_url = public_url;
    }

    /// The worker holds agents' alerts until this transport reports their chat
    /// shown, so a push never arrives before what it announces.
    pub(crate) fn configure_alert_hold(&mut self, held: bool) {
        self.shown = held.then(HashMap::new);
    }

    /// Tell the worker this chat shows the agent as listed: its replies,
    /// question, or approval. Best effort: without the report, its alert goes
    /// out when the worker's wait ends.
    fn report_shown(&mut self, agent: &Agent) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        if shown
            .get(&agent.conversation_key)
            .is_some_and(|reported| *reported >= agent.updated_ms)
        {
            return;
        }
        if shown.len() >= 1024 {
            shown.clear();
        }
        shown.insert(agent.conversation_key.clone(), agent.updated_ms);
        let _ = self.call(
            "report_shown",
            json!({"conversation_key": agent.conversation_key, "updated_ms": agent.updated_ms}),
        );
    }

    pub(crate) fn configure_master_start(&mut self, startable: bool) {
        self.master_start = startable;
    }

    pub(crate) fn configure_default_provider(&mut self, provider: Option<ProviderId>) {
        self.default_provider = provider;
    }

    pub(crate) fn configure_progress(&mut self, content: vendetta_protocol::ProgressContent) {
        self.progress_content = content;
    }

    /// The service its plugin declares `bound_topics` under, when not its
    /// platform's: the coordinator's own plugin's (`service::name`).
    pub fn configure_service(&mut self, service: String) {
        self.service = service;
    }

    /// Whether secret requests' approval cards show here.
    pub fn configure_secret_approvals(&mut self, on: bool) {
        self.secrets.enabled = on;
    }

    /// Whether a plugin serves the `tasks` service, as `services` said at
    /// most [`TASKS_RECHECK`] ago.
    fn tasks_served(&self) -> bool {
        if let Some((at, served)) = self.tasks_served.get()
            && at.elapsed() < TASKS_RECHECK
        {
            return served;
        }
        let served = self
            .control
            .call("services", json!({}))
            .is_ok_and(|listed| {
                listed["services"].as_array().is_some_and(|services| {
                    services
                        .iter()
                        .any(|service| service["name"] == vendetta_protocol::tasks::SERVICE)
                })
            });
        self.tasks_served.set(Some((Instant::now(), served)));
        served
    }

    /// The owner's chat with the Master, while a plugin serves tasks: its
    /// messages carry them.
    fn personal_destination(&self, destination: &Destination) -> bool {
        self.master_destination(destination) && self.tasks_served()
    }

    /// The owner's chat with the configured Master, whose schedule runs a
    /// plugin may hold back or acknowledge.
    pub(crate) fn master_destination(&self, destination: &Destination) -> bool {
        if !self.transport.capabilities().owner_chat || !self.has_master {
            return false;
        }
        let Some((conversation, process)) = &self.personal_master else {
            return false;
        };
        let mut masters = self.state.topics.iter().filter(|topic| {
            &topic.conversation_key == conversation
                && &topic.process_key == process
                && !topic.deleted
                && !topic.superseded
        });
        let Some(master) = masters.next() else {
            return false;
        };
        masters.next().is_none() && master.destination.as_ref() == Some(destination)
    }

    /// Whether Master's messages carry the personal task list. The app shows
    /// tasks on their own screen, so its messages do not.
    fn lists_tasks(&self, destination: &Destination) -> bool {
        !self.transport.capabilities().shows_tasks && self.personal_destination(destination)
    }

    fn personal_footer(&self) -> super::StyledText {
        personal_projection(self.control.call(
            "service_call",
            crate::backend::tasks_call(vendetta_protocol::tasks::PROJECTION, json!({})),
        ))
    }

    /// The service that answers for a plugin schedule's runs: one of the
    /// plugin whose name prefixes the schedule's id, serving `run_status`.
    fn run_service(&self, schedule: &str) -> Result<Option<String>> {
        let listed = self.control.call("services", json!({}))?;
        Ok(listed["services"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|service| {
                service["plugin"].as_str().is_some_and(|plugin| {
                    schedule
                        .strip_prefix(plugin)
                        .is_some_and(|rest| rest.starts_with('-'))
                }) && service["methods"]
                    .as_array()
                    .is_some_and(|methods| methods.iter().any(|m| m["name"] == "run_status"))
            })
            .and_then(|service| service["name"].as_str().map(str::to_owned)))
    }

    /// A schedule run's delivery for this conversation, from its plugin:
    /// `{status, eligible}`, or none for a run no plugin tracks.
    fn run_status(&self, schedule: &str, agent: &Agent) -> Result<Option<(String, Value)>> {
        let Some(service) = self.run_service(schedule)? else {
            return Ok(None);
        };
        let reply = self.control.call(
            "service_call",
            json!({"service": service, "method": "run_status", "args":
                {"schedule": schedule, "provider": agent.provider, "session_id": agent.session_id}}),
        )?;
        Ok(reply["status"].as_str().map(|status| {
            (
                service,
                json!({"status": status, "eligible": reply["eligible"]}),
            )
        }))
    }

    /// Whether a schedule run's output may reach the owner: an untracked
    /// run's always may; a tracked one only while submitted and eligible.
    fn reminder_eligible(&self, schedule: &str, agent: &Agent) -> Result<bool> {
        let Some((_, status)) = self.run_status(schedule, agent)? else {
            return Ok(true);
        };
        let status_text = status["status"].as_str().unwrap_or_default();
        if matches!(status_text, "delivered" | "suppressed" | "uncertain") {
            return Ok(false);
        }
        ensure!(status_text == "submitted", "Schedule run is not submitted");
        status["eligible"]
            .as_bool()
            .context("Invalid schedule run eligibility")
    }

    fn reminder_receipt(&mut self, schedule: &str, status: &str, agent: &Agent) -> Result<()> {
        let Some((service, current)) = self.run_status(schedule, agent)? else {
            return Ok(());
        };
        let current = current["status"].as_str().unwrap_or_default();
        if matches!(current, "delivered" | "suppressed" | "uncertain") {
            return Ok(());
        }
        ensure!(current == "submitted", "Schedule run is not submitted");
        self.commit_durable()?;
        self.control.call(
            "service_call",
            json!({"service": service, "method": "run_receipt",
                "args": {"schedule": schedule, "status": status}}),
        )?;
        Ok(())
    }

    pub(crate) fn configure_voice(&mut self, settings: crate::VoiceSettings) {
        self.voice_max_seconds = settings.max_seconds;
    }

    fn valid_incoming_destination(&self, destination: &Destination) -> bool {
        valid_destination(destination)
            && if self.transport.capabilities().groups_projects && destination.thread.is_some() {
                destination.group.is_some()
                    && self
                        .state
                        .topics
                        .iter()
                        .any(|topic| topic.destination.as_ref() == Some(destination))
            } else {
                destination.group.is_none()
            }
    }

    fn record_history(&mut self, cursor: &HistoryCursor) -> Result<bool> {
        ensure!(
            cursor.message_id > 0
                && self.valid_incoming_destination(&cursor.destination)
                && (cursor.destination.thread.is_none()
                    || self
                        .state
                        .topics
                        .iter()
                        .any(|topic| topic.destination.as_ref() == Some(&cursor.destination))),
            "Invalid incoming history cursor"
        );
        if let Some(previous) = self
            .state
            .history
            .iter_mut()
            .find(|previous| previous.destination == cursor.destination)
        {
            if cursor.message_id <= previous.message_id {
                return Ok(false);
            }
            previous.message_id = cursor.message_id;
        } else {
            ensure!(
                self.state.history.len() < MAX_TOPICS + 1,
                "Too many history cursors"
            );
            ensure!(
                cursor.destination.thread.is_some()
                    || !self
                        .state
                        .history
                        .iter()
                        .any(|previous| previous.destination.thread.is_none()),
                "History root changed"
            );
            self.state.history.push(cursor.clone());
        }
        Ok(true)
    }

    /// The router thread is making progress; it next waits on one bounded
    /// operation.
    pub(crate) fn configure_heartbeat(&mut self, heartbeat: Arc<vendetta_protocol::Heartbeat>) {
        self.heartbeat = Some(heartbeat);
    }

    fn beat(&self) {
        if let Some(heartbeat) = &self.heartbeat {
            heartbeat.beat();
        }
    }

    fn active(&self) -> Result<()> {
        self.beat();
        ensure!(
            !self.stop.load(Ordering::Acquire),
            "Messaging router stopped"
        );
        ensure!(
            !self.store.broken,
            "Messaging state persistence failed; routing is disabled"
        );
        Ok(())
    }

    /// Records that the state changed. It is written once, by [`commit`],
    /// before the next effect (a transport change or a worker call that
    /// changes something) and at each tick's start and end: what an effect
    /// depends on is always on disk before it, and saves between two effects
    /// are one write.
    ///
    /// [`commit`]: Router::commit
    #[track_caller]
    pub(crate) fn save(&mut self) -> Result<()> {
        crate::trace::counted("save", std::panic::Location::caller());
        self.unsaved = true;
        if std::mem::take(&mut self.settle) {
            return self.commit();
        }
        Ok(())
    }

    /// A test's state, written now.
    #[cfg(test)]
    pub(crate) fn persist(&mut self) -> Result<()> {
        self.save()?;
        self.commit()
    }

    /// Writes the state if it changed since it was last written: synced soon
    /// after where what the transport shows lives in memory (`writes.rs`),
    /// else before it returns.
    #[track_caller]
    pub(crate) fn commit(&mut self) -> Result<()> {
        let durable = !self.transport.capabilities().shows_from_memory;
        self.commit_as(durable, std::panic::Location::caller())
    }

    /// [`Router::commit`] synced before it returns, after every sync before
    /// it: for an effect on the worker, which keeps what it is told.
    #[track_caller]
    pub(crate) fn commit_durable(&mut self) -> Result<()> {
        self.commit_as(true, std::panic::Location::caller())
    }

    fn commit_as(
        &mut self,
        durable: bool,
        at: &'static std::panic::Location<'static>,
    ) -> Result<()> {
        if !self.unsaved {
            return if durable { self.store.flush() } else { Ok(()) };
        }
        // Shutdown stops new work, not durable acknowledgment of a completed mutation.
        crate::trace::timed_at("commit", at, || self.store.save(&mut self.state, durable))?;
        self.unsaved = false;
        self.settle = false;
        Ok(())
    }

    /// Commits for an effect whose caller has no error to return: false,
    /// said once, when the state could not be written, and the effect must
    /// not run.
    #[track_caller]
    pub(crate) fn commit_or_skip(&mut self) -> bool {
        match self.commit() {
            Ok(()) => true,
            Err(error) => {
                eprintln!(
                    "Messaging state could not be written; a change waits: {}",
                    crate::diagnostic(&error)
                );
                false
            }
        }
    }

    /// [`Router::effect`] for a caller with no error to return: `None`, and
    /// the effect skipped, when the state could not be written.
    #[track_caller]
    pub(crate) fn effect_or_skip(&mut self) -> Option<&mut dyn Transport> {
        self.commit_or_skip().then(|| self.transport.unrecorded())
    }

    /// [`Router::effect`] for a send or a rename, whose result is written
    /// as soon as it is saved: a crash leaves no more of them uncertain than
    /// one write after each would.
    #[track_caller]
    pub(crate) fn delivery(&mut self) -> Result<&mut dyn Transport> {
        self.commit()?;
        self.settle = true;
        Ok(self.transport.unrecorded())
    }

    /// The transport to change, once what the change depends on is written.
    #[track_caller]
    pub(crate) fn effect(&mut self) -> Result<&mut dyn Transport> {
        self.commit()?;
        Ok(self.transport.unrecorded())
    }

    /// The worker's harnesses as it listed them on connect.
    pub(crate) fn configure_harnesses(&mut self, harnesses: vendetta_protocol::Harnesses) {
        self.harnesses = harnesses;
        self.harnesses_read = true;
    }

    /// Whether `provider`'s harness has `capability`; one the worker does not
    /// list has none.
    pub(crate) fn has(&mut self, provider: &str, capability: Capability) -> bool {
        self.harnesses().has(provider, capability)
    }

    /// The worker's harnesses, read again after it says they changed; the
    /// last list while a read fails. An id it does not know has no capability
    /// and shows as itself.
    pub(crate) fn harnesses(&mut self) -> &vendetta_protocol::Harnesses {
        if !self.harnesses_read
            && let Ok(reply) = self.control.call("harnesses", json!({}))
            && let Ok(harnesses) = serde_json::from_value(reply["harnesses"].clone())
        {
            self.harnesses = harnesses;
            self.harnesses_read = true;
        }
        &self.harnesses
    }

    #[track_caller]
    pub(crate) fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        self.active()?;
        // A call that may change the worker is an effect: what led to it is
        // written first. Reads skip the write, as does settling the Master's
        // start, which nothing written leads to.
        if !is_observation(name) && name != "confirm_master_start" {
            self.commit_durable()?;
        }
        match self.control.call(name, args) {
            Ok(value) => Ok(value),
            // A refusal reached nothing: the owner reads why.
            Err(error) => Err(match sandboxes::SandboxRefused::from_error(&error) {
                Some(refused) => refused.into(),
                None => delivery_diagnostics::ControlFailure::new(&error).into(),
            }),
        }
    }

    /// A read of the worker that gives up after `timeout`.
    pub(crate) fn read_within(
        &mut self,
        name: &str,
        args: Value,
        timeout: std::time::Duration,
    ) -> Result<Value> {
        debug_assert!(is_observation(name));
        self.active()?;
        self.control.call_within(name, args, timeout)
    }

    fn notice_pending(&self, destination: &Destination) -> bool {
        self.state
            .notices
            .iter()
            .any(|notice| &notice.destination == destination)
    }

    /// `send` of `agent`'s approval, which only the owner answers: a team
    /// member's sounds even in its muted chat (owner, 2026-11-18). An agent
    /// the owner muted alone stays silent.
    fn approval_send<T>(
        &mut self,
        agent: &Agent,
        send: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let alerting = !agent.managers.is_empty();
        self.transport.unrecorded().set_alerting(alerting);
        let result = send(self);
        self.transport.unrecorded().set_alerting(false);
        result
    }

    fn notice(&mut self, destination: &Destination, text: &str) -> Result<()> {
        if let Some((refused, message_id)) = &self.refused
            && refused == destination
        {
            let message_id = message_id.clone();
            self.active()?;
            // Best effort, as the outcome it explains: never a notice instead.
            let _ = self
                .effect()?
                .explain_rejection(destination, &message_id, text);
            return Ok(());
        }
        let parts = self.transport.render(text, Format::Plain)?;
        self.notice_parts(destination, &parts)
    }

    /// A notice that only reports the agent's state, left out where the
    /// client shows that state itself.
    fn status_notice(&mut self, destination: &Destination, text: &str) -> Result<()> {
        if !self.transport.capabilities().shows_status_notices {
            return Ok(());
        }
        self.notice(destination, text)
    }

    fn notice_parts(&mut self, destination: &Destination, parts: &[super::Rendered]) -> Result<()> {
        let footer = self
            .lists_tasks(destination)
            .then(|| self.personal_footer());
        let extra = footer
            .as_ref()
            .map(|footer| self.transport.render_styled(footer))
            .transpose()?
            .unwrap_or_default();
        ensure!(
            !self.notice_pending(destination) && self.state.notices.len() <= MAX_TOPICS,
            "An earlier notice for this destination has an uncertain outcome; it will not be replayed"
        );
        for (chunk, part) in parts.iter().chain(&extra).enumerate() {
            let menu_topic = if part.payload.get("reply_markup").is_some() {
                let index = self
                    .state
                    .topics
                    .iter()
                    .position(|topic| topic.destination.as_ref() == Some(destination))
                    .context("Question menu destination is unbound")?;
                ensure!(
                    self.state.topics[index].question_menus.len() < MAX_QUESTION_MENUS,
                    "Too many outstanding question menus"
                );
                Some(index)
            } else {
                None
            };
            self.active()?;
            self.state.notices.push(NoticeIntent {
                destination: destination.clone(),
                chunk,
            });
            self.save()?;
            self.active()?;
            if let Some(index) = menu_topic {
                let id = self
                    .delivery()?
                    .send_tracked(destination, part)
                    .map_err(|_| anyhow::anyhow!("Question menu send outcome is uncertain"))?;
                ensure!(bounded(&id, 256), "Invalid question menu receipt");
                self.state.topics[index].question_menus.push(id);
            } else {
                self.delivery()?.send(destination, part).map_err(|_| {
                    anyhow::anyhow!(
                        "Messaging notice outcome is uncertain; it will not be replayed"
                    )
                })?;
            }
            self.state.notices.pop();
            self.save()?;
        }
        Ok(())
    }

    pub(crate) fn tick(&mut self) -> Result<()> {
        crate::trace::begin();
        // What changed between ticks, as a configuration did, is written first.
        let ticked = self.commit().and_then(|()| self.tick_traced());
        // Every change the tick made is written, also when it failed partway.
        let committed = self.commit();
        crate::trace::end();
        ticked.and(committed)
    }

    fn tick_traced(&mut self) -> Result<()> {
        self.active()?;
        self.transport.unrecorded().new_tick();
        self.apply_events();
        crate::trace::phase("events");
        self.deliver_alerts();
        self.deliver_secrets();
        self.deliver_live();
        self.deliver_overview();
        self.deliver_notes();
        self.deliver_person_notes();
        self.deliver_receipts();
        crate::trace::phase("deliveries");
        self.expire_pending_deliveries(chrono::Utc::now().timestamp_millis())?;
        self.expire_fences()?;
        crate::trace::phase("expiry");
        // What keeps messaging blocked this tick, each source with its first error: the
        // tick's error names them, never a message's content.
        let mut blocked: Vec<String> = Vec::new();
        let say =
            |source: &str, error: &anyhow::Error| format!("{source}: {}", crate::diagnostic(error));
        match self.expire_session_menu() {
            Ok(Some(destination)) if !self.notice_pending(&destination) => {
                if let Err(error) = self.notice(&destination, "Session selection timed out and was cancelled. Nothing was launched or submitted. Send a new message to start again.") {
                    blocked.push(say("session cleanup", &error));
                }
            }
            Ok(_) => {}
            Err(error) => blocked.push(say("session cleanup", &error)),
        }
        self.consume_local_deletions()?;
        self.end_shares()?;
        if Instant::now() >= self.next_media_cleanup {
            self.next_media_cleanup = Instant::now() + Duration::from_secs(60);
            if let Err(error) = self.media.cleanup() {
                blocked.push(say("media cleanup", &error));
            }
        }
        let discovery = self.discover_observed();
        crate::trace::phase("discovery");
        if let Ok(agents) = &discovery {
            self.settle_interrupts(agents)?;
        }
        if let Err(error) = &discovery {
            blocked.push(say("discovery", error));
        }
        if !self.state.notices.is_empty() {
            blocked.push(format!("{} notices waiting", self.state.notices.len()));
        }
        if let Ok(agents) = &discovery {
            if let Err(error) = self.reconcile(agents) {
                blocked.push(say("reconcile", &error));
            }
            crate::trace::phase("reconcile");
            self.sync_chats(agents);
            crate::trace::phase("sync_chats");
            self.retry_history(agents);
            self.show_exited_history(agents);
            crate::trace::phase("history");
        }
        // An uncertain operation holds back only its own chat, never the others.
        self.say_unconfirmed();
        self.active()?;
        // Claim metadata has no prompt. After interruption, explain instead of replaying it.
        if let Some(claim) = &self.state.update {
            let destination = claim.destination.clone();
            if !self.notice_pending(&destination) {
                let _ = self.notice(&destination, "A previous owner update was interrupted. It will not be replayed. Inspect this conversation and the agent terminal before retrying; a marked mutation may already have happened.");
            }
            blocked.push("an interrupted owner update".into());
            self.state.update = None;
            self.save()?;
        }
        self.recover_spoken()?;
        self.recover_held_inputs()?;
        crate::trace::phase("recover");
        self.active()?;
        // A send that failed once heard was settled and told; the tick reports it.
        if let Err(error) = self.poll_spoken() {
            blocked.push(say("spoken", &error));
        }
        self.active()?;
        let destinations: Vec<_> = self
            .state
            .topics
            .iter()
            .filter(|topic| !topic.deleted)
            .filter_map(|topic| topic.destination.clone())
            .collect();
        // What the poll's offset says was consumed is written before it.
        self.commit()?;
        let mut updates = self
            .transport
            .unrecorded()
            .poll(self.state.offset, &destinations, &self.state.history)
            .map_err(|_| anyhow::anyhow!("Messaging update poll failed"))?;
        updates.sort_by_key(|update| update.sequence);
        // A bounded batch must not let a still-queued owner prompt lose to expiry.
        let input_backlog = updates.len() >= UPDATES_PER_TICK;
        for update in updates.into_iter().take(UPDATES_PER_TICK) {
            self.refused = None;
            self.active()?;
            if update.sequence < 0
                || self
                    .state
                    .offset
                    .is_some_and(|offset| update.sequence < offset)
            {
                continue;
            }
            let next = update
                .sequence
                .checked_add(1)
                .context("Messaging update sequence exhausted")?;
            if let Some(cursor) = &update.history {
                ensure!(
                    cursor.destination == update.destination,
                    "History receipt destination mismatch"
                );
                if !self.record_history(cursor)? {
                    self.state.offset = Some(next);
                    self.save()?;
                    continue;
                }
            }
            self.state.offset = Some(next);
            let owned_update = update.authorized
                && self.valid_incoming_destination(&update.destination)
                && (update.photo.is_some()
                    || update.media_group_id.is_some()
                    || update.document.is_some()
                    || update.voice.is_some()
                    || update.callback.is_some()
                    || update.marks.is_some()
                    || update
                        .text
                        .as_ref()
                        .is_some_and(|text| !text.trim().is_empty()));
            let display_only = update
                .callback
                .as_ref()
                .is_some_and(|callback| callback.data.starts_with("d:"));
            if owned_update && !display_only {
                self.touch_idle_destination(&update.destination);
                self.state.update = Some(UpdateClaim {
                    sequence: update.sequence,
                    destination: update.destination.clone(),
                });
            }
            if owned_update {
                delivery_event(DeliveryEvent::Received, &update, None);
            }
            // Album identity/deferred receipts and the consumed offset must
            // enter the same checkpoint; a crash must not expose partial siblings.
            if owned_update && self.collect_album(&update)? {
                self.state.update = None;
                self.save()?;
                continue;
            }
            self.save()?;
            if !owned_update {
                continue;
            }
            if let Err(error) = self.handle(&update) {
                delivery_event(DeliveryEvent::HandlerFailed, &update, Some(&error));
                self.active()?;
                // A sandbox refusal reached nothing: what this update claimed
                // is released, and the owner reads why.
                if sandboxes::refused(&error).is_some() {
                    self.release_refused(&update, &error)?;
                    self.state.update = None;
                    self.save()?;
                    continue;
                }
                // Refused before anything was sent: settled, and the owner reads
                // why; one agent that cannot be checked never stops the others.
                // A prompt sent whose delivery could not be confirmed: its
                // message says so, and the chat takes the next one at once.
                if self.release_unconfirmed(&update, &error)? {
                    self.state.update = None;
                    self.save()?;
                    continue;
                }
                if input::preflight_refused(&error) {
                    let cause = error.chain().nth(1).map(ToString::to_string);
                    let _ = self.notice(
                        &update.destination,
                        &match cause {
                            Some(cause) => format!("Nothing was sent: {cause}. Try again."),
                            None => "Nothing was sent. Try again.".to_owned(),
                        },
                    );
                    self.state.update = None;
                    self.save()?;
                    continue;
                }
                if !blocked.iter().any(|reason| reason.starts_with("an update")) {
                    blocked.push(say("an update", &error));
                }
                // A separate notice intent never replaces an unresolved topic mutation.
                if !self.notice_pending(&update.destination)
                    && !self.state.topics.iter().any(|topic| {
                        topic.deleted && topic.destination.as_ref() == Some(&update.destination)
                    })
                {
                    let _ = self.notice(&update.destination, "This update could not be completed and will not be replayed. If input, interrupt, shutdown, topic deletion, or delivery was attempted, its outcome may be uncertain. Inspect the agent terminal before retrying; unresolved topics remain blocked.");
                }
            } else {
                delivery_event(DeliveryEvent::Handled, &update, None);
            }
            self.active()?;
            self.state.update = None;
            self.save()?;
        }
        self.refused = None;
        self.finish_albums()?;
        self.refused = None;
        self.retry_held_prompts()?;
        self.refused = None;
        // Delivery failures are conversation-local. Only incomplete global input
        // or discovery prevents a sweep; each target retains its own safety guards.
        if !input_backlog && discovery.is_ok() {
            self.check_idle_timeouts()?;
        } else {
            self.forget_idle_observations()?;
            self.confirm_idle_exits()?;
        }
        // Display operations never preempt input or final delivery, and their
        // uncertainty is independent of agent mutation checkpoints.
        if self.transport.status_root().is_some() {
            let observed = self.discover_observed();
            let _ = self.sync_status(observed.as_deref().ok());
            self.active()?;
        }
        ensure!(
            blocked.is_empty(),
            "Messaging reconciliation or owner update failed ({}); retained intents and cursors were not replayed",
            blocked.join("; ")
        );
        Ok(())
    }

    fn interrupt(&mut self, index: usize, sequence: i64, agent: &Agent) -> Result<()> {
        self.state.topics[index].pending = Some(Pending::Interrupt { sequence });
        self.save()?;
        let receipt = self.call("interrupt_agent", json!({"id": agent.id}))?;
        ensure!(
            receipt["id"] == agent.id
                && (receipt["interrupt_sent"] == true || receipt["rejected"] == true),
            "Invalid agent interrupt receipt; outcome is uncertain"
        );
        // A refused interrupt sent nothing, so it settles too.
        self.state.topics[index].pending = None;
        self.save()?;
        ensure!(
            receipt["interrupt_sent"] == true,
            "The agent refused the interrupt; nothing was sent"
        );
        Ok(())
    }

    pub(crate) fn handle(&mut self, update: &Incoming) -> Result<()> {
        // Input to a chat whose marked send is being transcribed waits behind it.
        if self.hold_behind_spoken(update)? {
            return Ok(());
        }
        if self.session_update(update)? {
            return Ok(());
        }
        self.handle_input(update, None)
    }

    fn handle_input(&mut self, update: &Incoming, initial: Option<&Agent>) -> Result<()> {
        // Every way into a chat waits behind its marked send being transcribed.
        if self.hold_behind_spoken(update)? {
            return Ok(());
        }
        let Some(()) = self.input_callback(update)? else {
            return Ok(());
        };
        let Some(command) = self.input_command(update, initial)? else {
            return Ok(());
        };
        let Some(target) = self.input_target(update, initial, &command)? else {
            return Ok(());
        };
        let Some(current) = self.input_agent(update, initial, &command, &target)? else {
            return Ok(());
        };
        self.submit_input(update, initial, &command, &target, current)
    }

    fn reconcile(&mut self, agents: &[Agent]) -> Result<()> {
        self.complete_session_launches(agents)?;
        // Serialize new bindings against a confirmed deletion's exact topic
        // snapshot and durable authority write. A topic cannot appear in that
        // gap, nor can an exiting agent's topic be archived as an ordinary
        // exit. Routers share the lock; the deletion takes it alone.
        let _creation_lock = if self.bindings_due(agents) {
            let directory = self
                .store
                .path
                .parent()
                .context("Missing messaging directory")?;
            let lock = File::open(directory)?;
            lock.lock_shared()?;
            self.local_deletions = reset::withheld(&self.deletions()?);
            self.bindings_checked();
            Some(lock)
        } else {
            None
        };
        let master = self.master(agents).map(|agent| agent.id.clone());
        self.unknown_since
            .retain(|key, _| agents.iter().any(|agent| &agent.process_key == key));
        self.answered_approvals
            .retain(|key| agents.iter().any(|agent| &agent.process_key == key));
        let mut failed = false;
        for index in 0..self.state.topics.len() {
            if matches!(
                self.state.topics[index].pending,
                Some(Pending::ConversationReset { .. })
            ) && self.complete_conversation_reset(index, agents).is_err()
            {
                failed = true;
            }
        }
        // Creation and final draining both get bounded round-robin work.
        for step in 0..agents.len().min(TOPICS_PER_TICK) {
            let agent = &agents[(self.next_agent + step) % agents.len()];
            self.active()?;
            if !unique(agents, agent) || self.local_deletions.contains(&agent.conversation_key) {
                continue;
            }
            let key = agent.conversation_key.clone();
            match self.adopt(agent, master.as_deref() == Some(&agent.id)) {
                Ok(_) => self.trouble(&key, None),
                Err(error) => {
                    self.trouble(&key, Some(&error));
                    self.state.idle_observations.remove(&key);
                }
            }
        }
        if !agents.is_empty() {
            self.next_agent = (self.next_agent + TOPICS_PER_TICK) % agents.len();
        }
        self.regroup_chats(agents)?;
        self.arrange_places(agents)?;
        self.offer_initial_sessions(agents)?;
        let count = self.state.topics.len();
        // Chats whose agents wrote to their transcripts come first, so a reply
        // reaches the owner at the next tick, not after a round of every chat,
        // and never after the alert about it.
        self.keep_written(
            &agents
                .iter()
                .map(|agent| agent.process_key.as_str())
                .collect(),
        );
        let order: Vec<usize> = (0..count)
            .map(|step| (self.next_topic + step) % count)
            .filter(|&index| {
                let topic = &self.state.topics[index];
                !topic.deleted && !topic.superseded
            })
            .collect();
        let mut fresh: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&index| {
                agents.iter().any(|agent| {
                    agent.conversation_key == self.state.topics[index].conversation_key
                        && self.wrote(&agent.process_key)
                })
            })
            .take(TOPICS_PER_TICK)
            .collect();
        let renamed = self.renamed_topics(agents, &order, &fresh);
        fresh.extend(renamed);
        // So do chats whose agent's state changed: a question, an approval,
        // or a turn's end shows at once, not after a round of every chat.
        let changed = self.changed_topics(agents, &order, &fresh);
        fresh.extend(changed);
        let rotation: Vec<usize> = (0..count.min(TOPICS_PER_TICK))
            .map(|step| (self.next_topic + step) % count)
            .filter(|index| !fresh.contains(index))
            .collect();
        for index in fresh.into_iter().chain(rotation) {
            self.active()?;
            if self.state.topics[index].pending.is_some()
                || self.state.topics[index].superseded
                || self.state.topics[index].deleted
                || self
                    .local_deletions
                    .contains(&self.state.topics[index].conversation_key)
                || self.state.topics[index]
                    .destination
                    .as_ref()
                    .is_some_and(|destination| self.notice_pending(destination))
            {
                continue;
            }
            let key = &self.state.topics[index].conversation_key;
            let matches: Vec<_> = agents
                .iter()
                .filter(|agent| &agent.conversation_key == key)
                .collect();
            let result = if let [agent] = matches.as_slice() {
                if unique(agents, agent) {
                    let synced =
                        self.sync_topic(index, agent, master.as_deref() == Some(&agent.id));
                    if synced.is_ok() {
                        self.synced(&agent.process_key);
                    }
                    synced
                } else {
                    self.rename_topic(index, inactive_topic_name(&self.state.topics[index], "○"))
                }
            } else if !matches.is_empty()
                || agents
                    .iter()
                    .any(|agent| agent.process_key == self.state.topics[index].process_key)
            {
                self.rename_topic(index, inactive_topic_name(&self.state.topics[index], "○"))
            } else {
                self.archive(index).map(|_| ())
            };
            let key = self.state.topics[index].conversation_key.clone();
            match &result {
                // A sandbox that cannot answer now is waited for: nothing
                // reached it, and the topic is reconciled once it can.
                Err(error) if sandboxes::refused(error).is_some() => {}
                Err(error) => {
                    self.trouble(&key, Some(error));
                    self.state.idle_observations.remove(&key);
                }
                Ok(_) => self.trouble(&key, None),
            }
        }
        if count > 0 {
            self.next_topic = (self.next_topic + TOPICS_PER_TICK) % count;
        }
        // Each conversation's failure stays its own (`troubled`, said in the log); only a
        // reset that could not finish, which holds the whole chat list, fails the tick.
        ensure!(!failed, "A conversation reset could not finish");
        Ok(())
    }

    /// A conversation that could not reconcile, or reconciled again: said once per reason,
    /// by the conversation's short hash and the error, never a message's content.
    /// Topics whose uncertain operation keeps messaging from saying it is
    /// available. An unconfirmed reply holds back only its own chat, whose
    /// card says so; it settles on its own (`delivery_timeout.rs`).
    fn say_unconfirmed(&mut self) {
        let now: HashSet<(String, &'static str)> = self
            .state
            .topics
            .iter()
            .filter_map(|topic| {
                let pending = topic.pending.as_ref()?;
                Some((topic.conversation_key.clone(), fence_expiry::label(pending)))
            })
            .collect();
        let platform = self.transport.platform();
        for (key, label) in now.difference(&self.unconfirmed) {
            let hash = vendetta_protocol::reference::conversation_hash(key);
            eprintln!(
                "{platform} messaging: conversation {hash} holds an unconfirmed {label}, never repeated; only its chat waits"
            );
        }
        for (key, label) in self.unconfirmed.difference(&now) {
            let hash = vendetta_protocol::reference::conversation_hash(key);
            eprintln!("{platform} messaging: conversation {hash}'s unconfirmed {label} settled");
        }
        self.unconfirmed = now;
    }

    pub(crate) fn trouble(&mut self, key: &str, error: Option<&anyhow::Error>) {
        let hash = vendetta_protocol::reference::conversation_hash(key);
        let platform = self.transport.platform();
        match error {
            Some(error) => {
                let said = crate::diagnostic(error);
                if self.troubled.get(key) != Some(&said) {
                    eprintln!(
                        "{platform} messaging: conversation {hash} could not reconcile ({said}); the others go on"
                    );
                    self.troubled.insert(key.to_owned(), said);
                }
            }
            // A tick that did not read its replies proves nothing while a read is failing.
            None if self.unread.contains(key) => {}
            None => {
                if self.troubled.remove(key).is_some() {
                    eprintln!("{platform} messaging: conversation {hash} reconciles again");
                }
            }
        }
    }
}

// Optional presentation cleanup only: authorization comes from the real inbound
// transcript association, never from assistant text or a quoted task.
fn reminder_marker(text: &str) -> Option<(&str, &str)> {
    vendetta_protocol::schedule_run::parse(text)
}

fn strip_reminder_marker<'a>(text: &'a str, associated_key: Option<&str>) -> &'a str {
    reminder_marker(text)
        .filter(|(key, _)| Some(*key) == associated_key)
        .map_or(text, |(_, body)| body)
}

/// Validate the whole canonical snapshot before displaying any task.
pub(crate) fn personal_projection(snapshot: Result<Value>) -> super::StyledText {
    use chrono::Datelike;

    #[derive(Deserialize)]
    struct Snapshot {
        generation: String,
        complete: bool,
        errors: Vec<String>,
        timezone: String,
        as_of: String,
        tasks: Vec<Task>,
        #[serde(default)]
        project_names: HashMap<String, String>,
        #[serde(default)]
        presentation_warnings: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Temporal {
        instant: Option<String>,
        date: Option<String>,
        zone: String,
        local: Option<String>,
        sort_instant: Option<String>,
    }
    fn date_label(date: chrono::NaiveDate, year: i32) -> String {
        date.format(if date.year() == year {
            "%-d %b"
        } else {
            "%-d %b %Y"
        })
        .to_string()
    }
    fn instant_label(
        instant: chrono::DateTime<chrono::FixedOffset>,
        zone: chrono_tz::Tz,
        year: i32,
    ) -> String {
        let local = instant.with_timezone(&zone);
        local
            .format(if local.year() == year {
                "%-d %b, %H:%M"
            } else {
                "%-d %b %Y, %H:%M"
            })
            .to_string()
    }
    impl Temporal {
        fn resolve(&self, zone: chrono_tz::Tz, year: i32) -> Result<(i64, String)> {
            ensure!(!self.zone.is_empty(), "Missing temporal timezone");
            match (&self.instant, &self.date) {
                (Some(instant), None) => {
                    let instant = chrono::DateTime::parse_from_rfc3339(instant)?;
                    let timestamp = instant.timestamp_millis();
                    let local = self.local.as_deref().context("Missing local task time")?;
                    ensure!(
                        parse_instant(local)? == timestamp,
                        "Inconsistent local task time"
                    );
                    Ok((timestamp, instant_label(instant, zone, year)))
                }
                (None, Some(date)) => {
                    let date = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
                    let timestamp = parse_instant(
                        self.sort_instant
                            .as_deref()
                            .context("Missing date-only sort boundary")?,
                    )?;
                    // A date-only deadline is a calendar date, not an instant
                    // to shift when displaying it in another timezone.
                    Ok((timestamp, date_label(date, year)))
                }
                _ => bail!("Invalid task temporal value"),
            }
        }
    }
    #[derive(Deserialize)]
    struct Task {
        id: String,
        title: String,
        status: String,
        priority: Option<Value>,
        project_ids: Option<Vec<String>>,
        deadline: Option<Temporal>,
        scheduled: Option<Temporal>,
        snoozed_until: Option<String>,
        next_reminder: Option<String>,
        created_at: Option<String>,
        #[serde(skip)]
        sort_key: (bool, i64, i64, i64),
        #[serde(skip)]
        display_times: [Option<String>; 4],
    }
    fn parse_instant(value: &str) -> Result<i64> {
        Ok(chrono::DateTime::parse_from_rfc3339(value)?.timestamp_millis())
    }
    fn priority_rank(priority: Option<&Value>) -> Result<i64> {
        let Some(priority) = priority else {
            return Ok(2);
        };
        if let Some(number) = priority.as_i64() {
            return Ok(number);
        }
        let text = priority.as_str().context("Invalid task priority")?;
        Ok(match text.trim() {
            "critical" | "urgent" => 0,
            "high" => 1,
            "" | "normal" | "medium" => 2,
            "low" => 3,
            _ => 4,
        })
    }
    fn single_line(value: &str) -> String {
        let mut line = String::with_capacity(value.len());
        for word in value.split_whitespace() {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        line
    }
    fn has_project_prefix(title: &str, name: &str) -> bool {
        let title = title.to_lowercase();
        let name = name.to_lowercase();
        title.starts_with(&format!("[{name}]"))
            || title.strip_prefix(&name).is_some_and(|rest| {
                rest.is_empty() || rest.trim_start().starts_with([':', '-', '–', '—', '/'])
            })
    }
    let parsed = snapshot.and_then(|value| {
        let mut snapshot: Snapshot = serde_json::from_value(value)?;
        ensure!(
            snapshot.complete && snapshot.errors.is_empty() && !snapshot.generation.is_empty(),
            "Personal task source is incomplete"
        );
        let zone: chrono_tz::Tz = snapshot.timezone.parse()?;
        let as_of = chrono::DateTime::parse_from_rfc3339(&snapshot.as_of)?;
        let now = as_of.timestamp_millis();
        let year = as_of.with_timezone(&zone).year();
        let mut ids = HashSet::new();
        for task in &mut snapshot.tasks {
            ensure!(
                !task.id.is_empty()
                    && !task.title.trim().is_empty()
                    && !task.status.is_empty()
                    && ids.insert(task.id.as_str()),
                "Personal task source is invalid"
            );
            let deadline = task
                .deadline
                .as_ref()
                .map(|t| t.resolve(zone, year))
                .transpose()?;
            let scheduled = task
                .scheduled
                .as_ref()
                .map(|t| t.resolve(zone, year))
                .transpose()?;
            for (index, value) in [&task.snoozed_until, &task.next_reminder]
                .into_iter()
                .enumerate()
            {
                if let Some(value) = value.as_deref().filter(|value| !value.trim().is_empty()) {
                    let instant = chrono::DateTime::parse_from_rfc3339(value)?;
                    task.display_times[index + 2] = Some(instant_label(instant, zone, year));
                }
            }
            let created = task
                .created_at
                .as_deref()
                .map(parse_instant)
                .transpose()?
                .unwrap_or(i64::MAX);
            task.sort_key = (
                !deadline
                    .as_ref()
                    .is_some_and(|(deadline, _)| *deadline < now),
                deadline
                    .as_ref()
                    .into_iter()
                    .chain(scheduled.as_ref())
                    .map(|(at, _)| *at)
                    .min()
                    .unwrap_or(i64::MAX),
                priority_rank(task.priority.as_ref())?,
                created,
            );
            task.display_times[0] = deadline.map(|(_, label)| label);
            task.display_times[1] = scheduled.map(|(_, label)| label);
        }
        snapshot
            .tasks
            .retain(|task| !matches!(task.status.as_str(), "done" | "canceled" | "cancelled"));
        snapshot.tasks.sort_by(|left, right| {
            left.sort_key
                .cmp(&right.sort_key)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(snapshot)
    });
    let mut text = super::StyledText::default();
    text.push_bold("To-dos");
    match parsed {
        Ok(snapshot) => {
            if snapshot.tasks.is_empty() {
                text.push("\nNo active tasks.");
            }
            let mut missing_projects = !snapshot.presentation_warnings.is_empty();
            for task in snapshot.tasks {
                let title = single_line(&task.title);
                text.push("\n- ");
                text.push(&title);
                let mut has_details = false;
                let mut detail = |label: &str, value: &str| {
                    text.push(if has_details { " · " } else { "\n  " });
                    text.push(label);
                    text.push(value);
                    has_details = true;
                };
                for (label, value) in ["Due ", "Starts ", "Snoozed until ", "Remind "]
                    .into_iter()
                    .zip(&task.display_times)
                {
                    if let Some(value) = value {
                        detail(label, value);
                    }
                }
                if !task.sort_key.0 {
                    detail("", "overdue");
                }
                if !matches!(task.status.as_str(), "open" | "pending" | "todo" | "active") {
                    detail("", &task.status.replace('_', " "));
                }
                match task.priority.as_ref() {
                    Some(Value::String(priority))
                        if !matches!(priority.trim(), "" | "normal" | "medium") =>
                    {
                        detail("Priority: ", priority.trim());
                    }
                    Some(Value::Number(priority)) if priority.as_i64() != Some(2) => {
                        detail("Priority: ", &priority.to_string());
                    }
                    _ => {}
                }
                let mut shown = HashSet::new();
                for id in task
                    .project_ids
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter(|id| !id.trim().is_empty())
                {
                    match snapshot
                        .project_names
                        .get(id)
                        .filter(|name| !name.trim().is_empty() && *name != id)
                    {
                        Some(name) if shown.insert(name) => {
                            let name = single_line(name);
                            if !has_project_prefix(&title, &name) {
                                detail("", &name);
                            }
                        }
                        Some(_) => {}
                        None => missing_projects = true,
                    }
                }
            }
            if missing_projects {
                text.push("\nSome project names are unavailable.");
            }
        }
        Err(_) => text.push("\nTasks unavailable: the source is incomplete or unreadable."),
    }
    text
}

fn unique(agents: &[Agent], agent: &Agent) -> bool {
    agents
        .iter()
        .filter(|other| other.conversation_key == agent.conversation_key)
        .count()
        == 1
        && agents
            .iter()
            .filter(|other| other.process_key == agent.process_key)
            .count()
            == 1
        && agents.iter().filter(|other| other.id == agent.id).count() == 1
}

/// The project part of a chat's title: its record's name (a terminal
/// session's differs between two sessions of one project), a shared one's
/// with its sharer, else its provider.
fn topic_project(agent: &Agent) -> std::borrow::Cow<'_, str> {
    let project = if agent.shared.is_some() {
        agent.project.as_str()
    } else {
        crate::project_title(agent)
    };
    if project.is_empty() {
        agent.provider.as_str().into()
    } else {
        crate::project_label(project)
    }
}

pub(crate) fn stable_topic_name(agent: &Agent, master: bool) -> String {
    if master {
        return "Master".into();
    }
    bounded_topic_name(&format!(
        "{} / {}",
        topic_project(agent),
        if agent.title.is_empty() {
            agent.provider.as_str()
        } else {
            &agent.title
        }
    ))
}

fn status_symbol(agent: &Agent) -> &'static str {
    match agent.state {
        AgentState::Approval => "⚠",
        _ if agent.question_pending => "?",
        AgentState::Running => "▶",
        AgentState::Limited => "◑",
        AgentState::Idle | AgentState::Input if agent.team_working => "▷",
        AgentState::Idle | AgentState::Input => "✓",
        AgentState::Unknown if agent.starting => "◌",
        AgentState::Unknown => "○",
    }
}

/// The status symbol a chat's name takes for `agent` as listed, while its
/// state is known; an unknown one keeps the router's grace, as its topic does.
pub fn live_symbol(agent: &Agent) -> Option<&'static str> {
    (agent.state != AgentState::Unknown).then(|| status_symbol(agent))
}

pub(crate) fn topic_name(agent: &Agent, master: bool) -> String {
    let symbol = status_symbol(agent);
    if master {
        return format!("{symbol} Master");
    }
    let name = format!(
        "{symbol} {} / {}",
        topic_project(agent),
        if agent.title.is_empty() {
            agent.provider.as_str()
        } else {
            &agent.title
        }
    );
    bounded_topic_name(&name)
}

/// A topic name's leading status symbol, when it has one.
fn topic_symbol(name: &str) -> Option<&str> {
    name.split_once(' ')
        .map(|(prefix, _)| prefix)
        .filter(|prefix| is_status_symbol(prefix))
}

/// An ended chat's name with `project` as its project part, or `None` when it
/// already has it or names none (the Master's).
pub(crate) fn retitled_topic_name(name: &str, project: &str) -> Option<String> {
    let (current, title) = topic_body(name).split_once(" / ")?;
    (current != project).then(|| {
        let symbol = topic_symbol(name).map_or(String::new(), |symbol| format!("{symbol} "));
        bounded_topic_name(&format!("{symbol}{project} / {title}"))
    })
}

/// A topic name without its leading status symbol.
fn topic_body(name: &str) -> &str {
    name.split_once(' ')
        .filter(|(prefix, _)| is_status_symbol(prefix))
        .map_or(name, |(_, body)| body)
}

/// An exited topic's name under the name its owner gave the conversation, or
/// `None` when it already has it. Master's topic, without a project, keeps its own.
fn named_topic_name(topic: &Topic, title: &str) -> Option<String> {
    let (project, current) = topic_body(&topic.name).split_once(" / ")?;
    (current != title).then(|| bounded_topic_name(&format!("■ {project} / {title}")))
}

fn inactive_topic_name(topic: &Topic, symbol: &str) -> String {
    bounded_topic_name(&format!("{symbol} {}", topic_body(&topic.name)))
}

fn bounded_topic_name(name: &str) -> String {
    let mut units = 0;
    name.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= 128
        })
        .collect()
}

/// Whether a topic name's first word is a status symbol it leads with.
pub(crate) fn is_status_symbol(word: &str) -> bool {
    matches!(word, "▶" | "▷" | "✓" | "?" | "⚠" | "◌" | "○" | "■")
}

/// An agent's state as `/agents` lists it: a manager whose team still works
/// says so, though its own state stays idle.
fn agent_state_label(agent: &Agent) -> &'static str {
    if agent.team_working && matches!(agent.state, AgentState::Idle | AgentState::Input) {
        "team working"
    } else {
        state_label(agent.state)
    }
}

/// An agent's status text: a manager whose team still works says so, though
/// it takes messages as an idle one does.
pub fn agent_status(agent: &Agent) -> &'static str {
    if agent.team_working && matches!(agent.state, AgentState::Idle | AgentState::Input) {
        "Team working: its team is still at work. Reply in its topic to send a message."
    } else {
        status(agent.state)
    }
}

fn state_label(state: AgentState) -> &'static str {
    match state {
        AgentState::Running => "running",
        AgentState::Input => "waiting for input",
        AgentState::Approval => "approval required",
        AgentState::Limited => "at its usage limit",
        AgentState::Idle => "idle",
        AgentState::Unknown => "unknown",
    }
}

pub fn status(state: AgentState) -> &'static str {
    match state {
        AgentState::Approval => {
            "Agent needs approval. Review and approve only in its provider terminal; messaging cannot approve or bypass it."
        }
        AgentState::Unknown => {
            "Agent state is unknown. Inspect its provider terminal; messaging input and interrupts are blocked."
        }
        AgentState::Running => "Agent is running.",
        AgentState::Input => "Agent is waiting for input. Reply in its topic to send a message.",
        AgentState::Limited => {
            "Agent hit its provider's usage limit and waits for it to reset. A message sent now reaches it, but its provider may refuse it until then."
        }
        AgentState::Idle => "Agent is idle. Reply in its topic to send a message.",
    }
}

/// At most this many characters of a replied-to message are quoted.
const MAX_QUOTE_CHARS: usize = 2000;

/// A replied-to message's text as quoted context, without its control
/// characters other than newlines and tabs. A longer text keeps its start, cut
/// at a nearby line, else word, boundary before an ellipsis.
fn quote_excerpt(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect();
    let text = text.trim();
    if text.chars().nth(MAX_QUOTE_CHARS).is_none() {
        return text.to_owned();
    }
    // Leave room for the ellipsis within the bound.
    let (end, _) = text.char_indices().nth(MAX_QUOTE_CHARS - 1).unwrap();
    let head = &text[..end];
    let line = head.ceil_char_boundary(head.len().saturating_sub(1024));
    let word = head.ceil_char_boundary(head.len().saturating_sub(128));
    let cut = head[line..]
        .rfind('\n')
        .map(|at| line + at)
        .or_else(|| head[word..].rfind(char::is_whitespace).map(|at| word + at))
        .unwrap_or(head.len());
    format!("{}…", head[..cut].trim_end())
}

impl Router {
    /// The videos, audio files, and documents a final reply links, kept by
    /// the transport, in link order; each one that stays a link adds a line
    /// saying why to the reply's parts. Only the reply's first audio sounds.
    fn reply_media(
        &mut self,
        destination: &Destination,
        agent: &Agent,
        text: &str,
        anchor: &str,
        parts: &mut Vec<super::Rendered>,
    ) -> Result<Vec<super::Attached>> {
        use vendetta_media::video::{Linked, MAX_AUDIO, MAX_VIDEOS, Refusal};
        let capabilities = self.transport.capabilities();
        if !capabilities.takes_media && !capabilities.takes_files {
            return Ok(Vec::new());
        }
        let mut attached = Vec::new();
        let mut notes = Vec::new();
        let mut references: Vec<_> = vendetta_media::video::media_references(text)
            .into_iter()
            .filter_map(|reference| {
                let (kind, path) = vendetta_media::video::media_reference_path(&reference.target)?;
                Some((kind, path, reference.label))
            })
            // A chat service takes a reply's documents, never its videos.
            .filter(|(kind, ..)| {
                if *kind == Linked::File {
                    capabilities.takes_files
                } else {
                    capabilities.takes_media
                }
            })
            .collect();
        let count = |kind: Linked, references: &[(Linked, PathBuf, String)]| {
            references
                .iter()
                .filter(|(found, ..)| *found == kind)
                .count()
        };
        if count(Linked::Video, &references) > MAX_VIDEOS {
            notes.push("This reply links more than ten videos; none were attached.".to_owned());
            references.retain(|(kind, ..)| *kind != Linked::Video);
        }
        if count(Linked::Audio, &references) > MAX_AUDIO {
            notes.push(
                "This reply links more than twenty audio files; none were attached.".to_owned(),
            );
            references.retain(|(kind, ..)| *kind != Linked::Audio);
        }
        if count(Linked::Subtitles, &references) > vendetta_media::subtitles::MAX_LINKS {
            notes.push(
                "This reply links more than sixteen subtitle files; none were attached.".to_owned(),
            );
            references.retain(|(kind, ..)| *kind != Linked::Subtitles);
        }
        if count(Linked::File, &references) > vendetta_media::file::MAX_FILES {
            notes.push("This reply links more than ten files; none were attached.".to_owned());
            references.retain(|(kind, ..)| *kind != Linked::File);
        }
        let mut sounded = false;
        // Each linked video, resolved, with its place among `attached` once kept.
        let mut videos: Vec<(PathBuf, Option<usize>)> = Vec::new();
        let mut subtitles: Vec<(PathBuf, String)> = Vec::new();
        for (kind, path, label) in references {
            let noun = kind.noun();
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            let verb = if kind == Linked::Subtitles {
                "were"
            } else {
                "was"
            };
            if agent.sandbox.is_some() {
                notes.push(format!(
                    "{noun} {name} {verb} not attached: {} stay in the project sandbox.",
                    match kind {
                        Linked::Video => "videos",
                        Linked::Audio => "audio files",
                        Linked::Subtitles => "subtitles",
                        Linked::File => "files",
                    }
                ));
                continue;
            }
            let path = if path.is_absolute() {
                path
            } else if agent.cwd.is_absolute() {
                agent.cwd.join(path)
            } else {
                notes.push(format!(
                    "{noun} {name} {verb} not attached: {}.",
                    Refusal::Unreadable
                ));
                continue;
            };
            if kind == Linked::Subtitles {
                subtitles.push((path, label));
                continue;
            }
            let pinned = self.effect()?.pin_media(destination, anchor, kind, &path);
            if kind == Linked::Video {
                let place = pinned
                    .as_ref()
                    .ok()
                    .filter(|blob| blob.mime.starts_with("video/"))
                    .map(|_| attached.len());
                videos.push((path.clone(), place));
            }
            match pinned {
                Ok(blob) => {
                    let audio = blob.mime.starts_with("audio/");
                    let notify = !(audio && sounded);
                    sounded |= audio;
                    attached.push(super::Attached {
                        blob,
                        label,
                        notify,
                    });
                }
                Err(Refusal::Converting) => notes.push(format!(
                    "{noun} {name} is being converted to play here; it follows."
                )),
                Err(refusal) => notes.push(format!("{noun} {name} was not attached: {refusal}.")),
            }
        }
        // Tracks go with the videos kept, and are listed on their blobs.
        if !subtitles.is_empty() || videos.iter().any(|(_, place)| place.is_some()) {
            notes.extend(self.effect()?.attach_tracks(
                destination,
                anchor,
                &videos,
                &mut attached,
                &subtitles,
            ));
        }
        if !notes.is_empty() {
            parts.extend(self.transport.render(&notes.join("\n"), Format::Plain)?);
        }
        Ok(attached)
    }
}

/// A reply's images; `remote` when this router's disk is not its agent's
/// worker's, whose worker loaded them (`load_images`).
fn reply_images(
    message: &Message,
    agent: &Agent,
    remote: bool,
    local_root: Option<&Path>,
) -> Result<Vec<Image>> {
    ensure!(message.images.len() <= 10, "Too many native images");
    // A sandbox, or another machine's worker, loads its agent's images
    // itself: the image files, artifact root, and working directory of its
    // response name nothing here, and are never opened, whatever it sends.
    let elsewhere = agent.sandbox.is_some() || remote;
    ensure!(
        !elsewhere || message.image_refs.is_empty(),
        "A reply from another machine named image files"
    );
    ensure!(
        message.images_error.is_none(),
        "The agent's worker could not load the reply's images"
    );
    let cwd = &agent.cwd;
    let mut images = Vec::new();
    for image in &message.images {
        ensure!(
            image.data.len() <= vendetta_media::MAX_IMAGE_BYTES.div_ceil(3) * 4,
            "Native image exceeds bounds"
        );
        let decoded = Image::from_bytes(STANDARD.decode(&image.data)?)?;
        ensure!(
            decoded.mime() == image.mime_type,
            "Native image MIME does not match its bytes"
        );
        images.push(decoded);
    }
    if elsewhere {
        return Ok(images);
    }
    let linked = super::replies::load(&message.image_refs, cwd, local_root)?;
    ensure!(images.len() + linked.len() <= 10, "Too many reply images");
    images.extend(linked);
    Ok(images)
}

fn fingerprint(parts: &[super::Rendered], images: &[Image]) -> Result<String> {
    // A delivery checksum detects content/chunking changes without persisting text.
    let mut hash = 0xcbf29ce484222325_u64;
    for part in parts {
        for byte in serde_json::to_vec(&part.payload)? {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
        hash = (hash ^ 0xff).wrapping_mul(0x100000001b3);
    }
    if !images.is_empty() {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        digest.update(hash.to_le_bytes());
        for image in images {
            digest.update((image.bytes().len() as u64).to_le_bytes());
            digest.update(image.bytes());
        }
        return Ok(format!("{:x}", digest.finalize()));
    }
    Ok(format!("{hash:016x}"))
}
/// The router's test harness: a scripted worker and a fake transport, for
/// this crate's tests and, with the `testing` feature, the platforms' own.
#[cfg(any(test, feature = "testing"))]
pub mod harness;

#[cfg(test)]
mod tests;

/// Worker methods that change nothing the router's state records: reads, and
/// `report_shown`, redone from memory. Any other call commits saves first.
fn is_observation(method: &str) -> bool {
    method.starts_with("read_")
        || method.starts_with("list_")
        || matches!(
            method,
            "agent_info"
                | "agent_notes"
                | "alerts"
                | "coordinator_status"
                | "harnesses"
                | "idle_agent_status"
                | "live"
                | "overview"
                | "people"
                | "process_gone"
                | "project_colors"
                | "prompts"
                | "report_shown"
        )
}
