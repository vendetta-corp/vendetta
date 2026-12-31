//! Core router state, topic, progress, approval, and voice-retry data types.

use super::{Destination, Incoming, chats, recovery};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// What a live agent is doing.
pub(super) type AgentState = vendetta_protocol::State;

/// A marked send being transcribed, kept so a restart says it was not sent.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SpokenReceipt {
    pub(super) destination: Destination,
    pub(super) sequence: i64,
    pub(super) message_id: Option<String>,
}

/// An agent's exact identity: ID, process, conversation.
pub(super) fn identity(agent: &Agent) -> (String, String, String) {
    (
        agent.id.clone(),
        agent.process_key.clone(),
        agent.conversation_key.clone(),
    )
}

/// A Retry whose agent is no longer the chat's live one.
pub(super) const RETRY_AGENT_GONE: &str = "The agent this voice note was for has been replaced or has ended, so the Retry sent nothing. Send the voice note again.";

/// How long a voice failure's Retry button works.
pub(super) const VOICE_RETRY_LIFETIME: Duration = Duration::from_secs(60 * 60);
/// Retry buttons kept at once; the oldest goes first.
pub(super) const MAX_VOICE_RETRIES: usize = 32;

/// A Retry button on a voice failure: the owner's press fetches and
/// transcribes that input's voice again, through every guard. Memory only,
/// so a restart forgets it, and used at most once.
pub(super) struct VoiceRetry {
    pub(super) token: String,
    pub(super) destination: Destination,
    /// The notice carrying the button.
    pub(super) message_id: String,
    /// The input as it came, its voice not yet heard, bound to its agent.
    pub(super) update: Incoming,
    pub(super) expires: Instant,
}

/// What one recording of a send is to the input it came with.
#[derive(Clone, Copy)]
pub(super) enum ClipKind {
    /// A marked send's spoken note of a mark, or its spoken text.
    Mark(Option<u32>),
    /// The input's own voice note.
    Voice,
    /// A voice note an album member replies to (0 is the input itself).
    Reply(usize),
}

/// A marked send whose recordings are being transcribed, and the chat's input
/// that waits behind it.
pub(super) struct SpokenSend {
    /// None once settled, while the input behind it still goes.
    pub(super) job: Option<crate::spoken::Job>,
    /// What each recording is, in the job's order.
    pub(super) kinds: Vec<ClipKind>,
    pub(super) update: Incoming,
    /// The conversation it goes to, and whether through the root chat.
    pub(super) key: String,
    pub(super) root: bool,
    /// The exact agent (ID, process, conversation) when the clips went out.
    pub(super) agent: (String, String, String),
    /// The agent of the held prompt it came from: its second pass is the same.
    pub(super) initial: Option<Agent>,
    pub(super) held: std::collections::VecDeque<Incoming>,
}

/// A `list_agents` entry, as every client reads it.
pub type Agent = vendetta_protocol::AgentInfo;

/// Where a resume receipt says the conversation came back.
pub(super) enum Resumed {
    /// A host terminal and its tmux server.
    Host { target: String, server: String },
    /// A sandbox, and its process once the sandbox listed it.
    Sandbox {
        name: String,
        process: Option<String>,
    },
}

impl Resumed {
    pub(super) fn matches(&self, agent: &Agent) -> bool {
        match self {
            Self::Host { target, server } => {
                agent.sandbox.is_none()
                    && agent.server_key.as_deref() == Some(server.as_str())
                    && agent.target() == *target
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
    pub(super) id: String,
    pub(super) text: String,
    #[serde(default)]
    pub(super) images: Vec<vendetta_protocol::MessageImage>,
    #[serde(default)]
    pub(super) image_refs: Vec<String>,
    /// Why a sandbox could not load the images its agent's reply names.
    #[serde(default)]
    pub(super) images_error: Option<String>,
    #[serde(default)]
    pub(super) final_reference: Option<vendetta_protocol::FinalReference>,
    #[serde(default)]
    pub(super) schedule_run: Option<String>,
    /// Whether it is quiet, where its agent's `quiet` does not say.
    #[serde(default)]
    pub(super) quiet: Option<bool>,
    #[serde(default)]
    pub(super) record: Option<vendetta_protocol::relayed::Record>,
}

#[derive(Deserialize)]
pub(super) struct QuestionState {
    pub(super) id: String,
    pub(super) question: Option<vendetta_protocol::Question>,
    /// The key of the tool call that asks it.
    #[serde(default)]
    pub(super) call: Option<String>,
    pub(super) images_supported: bool,
    /// The agent's terminal could not be read: `question` is what it last
    /// showed, and none is not known to be none.
    #[serde(skip)]
    pub(super) unread: bool,
}

#[derive(Deserialize)]
pub(super) struct Batch {
    pub(super) id: String,
    pub(super) cursor: String,
    pub(super) supported: bool,
    pub(super) has_more: bool,
    pub(super) reset: bool,
    pub(super) untrusted: bool,
    pub(super) messages: Vec<Message>,
    #[serde(default)]
    pub(super) local_root: Option<PathBuf>,
    /// The next reply is held back: a read from then on gives it (Unix ms).
    #[serde(default)]
    pub(super) held_until_ms: Option<i64>,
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
        /// Its topic is deleted once the agent has exited.
        #[serde(default)]
        delete: bool,
        /// The owner kept it already when they asked: a mark set since stops
        /// the deletion.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        kept: bool,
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

fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Progress {
    pub(super) message_id: String,
    pub(super) chunks: usize,
    pub(super) total_chunks: usize,
    /// Of the chunks sent, without those of the task list the Master's chat adds.
    pub(super) fingerprint: String,
    /// How many of the chunks sent are of that task list.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) listed: usize,
    /// Of that whole task list, which may change before a reply cut part-way goes on.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) footer: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RunningMessage {
    pub(super) process_key: String,
    pub(super) turn_id: Option<String>,
    pub(super) message_id: Option<String>,
    #[serde(default)]
    pub(super) additional_message_ids: Vec<String>,
    pub(super) uncertain: bool,
}

#[derive(Default)]
pub(super) struct LiveText {
    pub(super) process_key: String,
    pub(super) cursor: Option<String>,
    pub(super) turn_id: Option<String>,
    pub(super) text: String,
    /// The marks of what was cut off whole: a tool line after it says no time of its own.
    pub(super) below: String,
    pub(super) sent: Option<String>,
    pub(super) next_edit: Option<Instant>,
    /// A failed progress send or edit waits until then before trying again.
    pub(super) retry_at: Option<Instant>,
    /// Progress deliveries failed in a row, for the backoff and one journal line.
    pub(super) failures: u32,
    pub(super) fresh_start: bool,
    pub(super) schedule_run: Option<String>,
    /// How much of `text` the running message shows, as last sent.
    pub(super) shown: usize,
    /// The turn's code changes by key, in memory only, for the transports that draw them.
    pub(super) edits: Vec<crate::app_wire::LiveEdit>,
}

impl LiveText {
    /// The running message is done: the next starts with what it never showed, under the marks of
    /// the response that was cut there.
    pub(super) fn go_on_below(&mut self) {
        if !self.text.is_empty() {
            let rest = self.text.get(self.shown..).unwrap_or_default();
            let rest = rest.trim_start_matches('\n').to_owned();
            self.below = vendetta_protocol::marks_at(&self.text, self.text.len() - rest.len());
            self.text.clear();
            self.push(&rest);
        }
        self.shown = 0;
        self.sent = None;
        self.next_edit = None;
    }

    pub(super) fn push(&mut self, text: &str) {
        if text.is_empty() || !self.text.is_empty() {
            self.text.push_str(text);
            return;
        }
        let text = text.trim_start_matches('\n');
        let marks = std::mem::take(&mut self.below);
        if !text.starts_with('\u{2029}') {
            self.text.push_str(&marks);
        }
        self.text.push_str(text);
    }

    pub(super) fn clear(&mut self) {
        self.text.clear();
        self.below.clear();
        self.edits.clear();
        self.shown = 0;
        self.sent = None;
        self.next_edit = None;
        self.schedule_run = None;
    }
}

#[derive(Deserialize)]
pub(super) struct Commentary {
    pub(super) id: String,
    pub(super) supported: bool,
    pub(super) cursor: String,
    pub(super) text: String,
    pub(super) turn_id: Option<String>,
    pub(super) reset: bool,
    #[serde(default)]
    pub(super) schedule_run: Option<String>,
    #[serde(default)]
    pub(super) tools: Vec<crate::app_wire::ToolCall>,
    #[serde(default)]
    pub(super) subagents: Vec<crate::app_wire::Subagent>,
    #[serde(default)]
    pub(super) edits: Vec<crate::app_wire::LiveEdit>,
    #[serde(default)]
    pub(super) pieces: Vec<vendetta_protocol::Piece>,
}

#[derive(Deserialize)]
pub(super) struct Todos {
    pub(super) id: String,
    pub(super) supported: bool,
    pub(super) todos: Option<vendetta_protocol::plan::TodoSnapshot>,
}

/// The Allow/Deny buttons shown for one permission dialog of one process.
/// Forgotten before the answer is sent, so an answer is never replayed.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ApprovalMenu {
    /// The dialog, as the agent's bridge names it.
    pub(super) id: String,
    pub(super) process_key: String,
    /// The message holding the buttons.
    pub(super) message: String,
    /// Binds the buttons to this menu.
    pub(super) token: String,
    /// Shown without buttons: only the agent's terminal answers it.
    #[serde(default)]
    pub(super) terminal: bool,
    /// Always allow was offered on this card.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) always: bool,
}

/// A dialog the agent waits on in its terminal that the chat was told of.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DialogNotice {
    pub(super) id: String,
    pub(super) process_key: String,
    /// The message that told it, edited once the dialog closes; none while
    /// its send is unconfirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) message: Option<String>,
}

/// An open permission dialog in words, over its card: its tool, the argument its line names (the
/// command, file, or other input; what its agent says the call is for only when there is no
/// other), and why the provider asks.
pub(super) fn approval_text(open: &vendetta_protocol::relayed::Approval) -> String {
    if open.plan.is_some() {
        // Its words are on the card alone.
        return "Approval needed\n\nIts plan is ready.".into();
    }
    let named = ["command", "file_path", "url", "path", "pattern", "query"];
    let said = open.input.get("description");
    let shown = named
        .iter()
        .find_map(|key| open.input.get(*key))
        .or_else(|| {
            let mut others = open.input.iter().filter(|(key, _)| *key != "description");
            others.next().map(|(_, value)| value)
        })
        .or(said);
    let mut text = "Approval needed\n\n".to_owned();
    if let Some(agent) = &open.agent {
        text.push_str(&format!("Subagent: {agent}\n"));
    }
    text.push_str(&open.tool);
    if let Some(shown) = shown {
        text.push_str(&format!(": {shown}"));
    }
    if let Some(said) = said.filter(|said| Some(*said) != shown) {
        text.push_str(&format!("\n{said}"));
    }
    if let Some(reason) = open.reason.as_deref().filter(|reason| !reason.is_empty()) {
        text.push_str(&format!("\n\n{reason}"));
    }
    if open.terminal {
        text.push_str("\n\nAnswer it in the agent's terminal.");
    }
    text
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Topic {
    pub(super) provider: String,
    #[cfg(feature = "testing")]
    pub conversation_key: String,
    #[cfg(not(feature = "testing"))]
    pub(crate) conversation_key: String,
    #[cfg(feature = "testing")]
    pub process_key: String,
    #[cfg(not(feature = "testing"))]
    pub(crate) process_key: String,
    pub(super) session_known: bool,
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
    pub(super) rename_after_ms: Option<i64>,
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
    pub(super) superseded: bool,
    /// The worker that held the conversation when it was bound, of a topic
    /// saved before every key named its computer: read by the repair alone (`names.rs`).
    #[serde(default, skip_serializing)]
    pub(super) worker: Option<String>,
    /// The process keys its conversation was listed by before it had a
    /// session, as the worker last gave them: links made then open this chat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) early_keys: Vec<String>,
    /// Its process key named another conversation first: links by it don't
    /// open this chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) process_key_spent: bool,
    #[serde(default)]
    pub(super) closing: bool,
    pub(super) state: Option<AgentState>,
    #[serde(default)]
    pub(super) observed_ms: Option<i64>,
    #[cfg(feature = "testing")]
    pub cursor: Option<String>,
    #[cfg(not(feature = "testing"))]
    pub(crate) cursor: Option<String>,
    pub(super) supported: Option<bool>,
    /// The chat was told that its terminal runs without the plugin that writes its transcript.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) unplugged_told: bool,
    #[serde(default)]
    pub(super) progress: Vec<Progress>,
    #[cfg(feature = "testing")]
    pub pending: Option<Pending>,
    #[cfg(not(feature = "testing"))]
    pub(crate) pending: Option<Pending>,
    #[serde(default)]
    pub(super) retired_input: Option<RetiredInput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) retired_operations: Vec<recovery::RetiredOperation>,
    #[serde(default)]
    pub(super) question_id: Option<String>,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub question_pending: bool,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) question_pending: bool,
    #[serde(default)]
    pub(super) question_menus: Vec<String>,
    /// The Allow/Deny message of each permission dialog the agent has open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) approvals: Vec<ApprovalMenu>,
    /// Retired, one menu: a checkpoint that still names it loads.
    #[serde(default, rename = "approval", skip_serializing)]
    pub(super) _approval: serde::de::IgnoredAny,
    /// The terminal dialog the chat was told of, so it is told once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) dialog: Option<DialogNotice>,
    #[serde(default)]
    pub(super) running: Option<RunningMessage>,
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
    pub(super) _speech_intent: serde::de::IgnoredAny,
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
    pub(super) replies: Vec<chats::ReplyReceipt>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RetiredInput {
    pub(super) process_key: String,
    pub(super) sequence: i64,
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
    pub(super) process_key: String,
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
    pub(super) fingerprint: String,
    pub(super) next_read: Instant,
    pub(super) retry_after: Instant,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateClaim {
    pub(super) sequence: i64,
    pub(super) destination: Destination,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProjectGroup {
    /// Its key: the project's record id, or a project name (a
    /// [`crate::shared_project`] for another person's).
    pub(super) project: String,
    /// The project's name as its agents last reported it; empty while the
    /// key is the name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) name: String,
    pub(super) id: Option<String>,
    /// Its group was checked to carry the project's name: created so, or
    /// renamed once, as after the record's project was renamed.
    #[serde(default)]
    pub(super) named: bool,
}

impl ProjectGroup {
    /// The project as status cards and the dashboard name it: its record's
    /// name, or its key when that is a name.
    pub(super) fn shown(&self) -> &str {
        if self.name.is_empty() || crate::split_shared_project(&self.project).is_some() {
            &self.project
        } else {
            &self.name
        }
    }
}

pub(super) struct DeleteConfirmation {
    pub(super) conversation_key: String,
    pub(super) process_key: String,
    pub(super) provider: String,
    pub(super) destination: Destination,
    pub(super) message_id: String,
    pub(super) token: String,
}
