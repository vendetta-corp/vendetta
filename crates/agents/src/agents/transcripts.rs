//! A conversation's transcript as the worker reads it: through its harness
//! (`harness_link`), which reads the records; the worker adds who sent a
//! prompt and keeps the overview's newest messages while a transcript is
//! unchanged.

use crate::agents::harness_link;
use anyhow::Result;
use serde::Serialize;
use std::path::{Path, PathBuf};
use vendetta_harness::status::{Background, BackgroundKind, MAX_BACKGROUND};
use vendetta_harness::wire::{
    self, Cursor, HistoryRead, MessagesRead, ProgressRead, SessionRef, TurnOverRead,
};
use vendetta_protocol::relayed::{AgentJob, AgentJobKind, AgentJobs};
use vendetta_protocol::{FinalReference, ProgressContent};

pub use vendetta_harness::wire::{HistoryContent, Message, ToolCall};

/// The most entries one history read gives.
pub const MAX_HISTORY_ENTRIES: usize = 60;

#[derive(Clone, Debug)]
pub struct ReadResult {
    pub cursor: String,
    pub messages: Vec<Message>,
    /// Its harness keeps transcripts.
    pub supported: bool,
    pub has_more: bool,
    pub reset: bool,
    pub path: Option<PathBuf>,
    /// Where `image_refs` are read against.
    pub local_root: Option<PathBuf>,
    /// The next reply is held back: a read from then on gives it (Unix ms).
    pub held_until_ms: Option<i64>,
}

pub struct ProgressResult {
    pub cursor: String,
    pub text: String,
    /// The open turn's tool calls not yet answered, oldest first, or with
    /// none open its newest call, done.
    pub tools: Vec<ToolCall>,
    /// The sub-agents its harness lists from its own records.
    pub subagents: Vec<vendetta_harness::native::Subagent>,
    pub edits: Vec<vendetta_protocol::relayed::LiveEdit>,
    /// Which records the text's responses are from, asked for with the edits.
    pub pieces: Vec<vendetta_protocol::Piece>,
    pub supported: bool,
    pub turn_id: Option<String>,
    pub schedule_run: Option<String>,
    pub reset: bool,
    pub path: Option<PathBuf>,
}

/// One user prompt or assistant reply from a transcript, with who sent a
/// prompt whose text says so.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistoryEntry {
    pub owner: bool,
    pub text: String,
    pub ts_ms: i64,
    /// Stable for the same record, so repeated reads identify it.
    pub(super) key: u64,
    /// The agent's text between steps, not a final reply.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub response: bool,
    /// The agent's readable thinking, a response of its own.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) thinking: bool,
    /// A final reply's reference anchor, over all its text before any
    /// truncation, as its live copy has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// Who sent a prompt its own text names: a team update or a plugin
    /// schedule's run. Others are known by the worker's `prompts` listing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) origin: Option<crate::agents::prompts::Origin>,
    /// The owner's input history shows no prompt for: no text.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Hidden input that stopped the agent's turn.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) interrupted: bool,
    /// The turn ended on an error here: no reply, whatever its text.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) error: bool,
    /// A final reply's record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) record: Option<String>,
    /// What the message log calls the row of a prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) source: Option<String>,
    /// A prompt given while the agent was not done with what it was given before.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(super) joined: bool,
}

impl HistoryEntry {
    /// As `read_agent_history` answers it.
    pub fn shown(self) -> vendetta_protocol::rpc::conversation::HistoryMessage {
        vendetta_protocol::rpc::conversation::HistoryMessage {
            owner: self.owner,
            text: self.text,
            ts_ms: self.ts_ms,
            key: self.key,
            response: self.response,
            thinking: self.thinking,
            anchor: self.anchor,
            origin: self.origin,
            hidden: self.hidden,
            interrupted: self.interrupted,
            error: self.error,
            record: self.record,
            source: self.source,
            joined: self.joined,
        }
    }
}

impl From<wire::HistoryEntry> for HistoryEntry {
    fn from(entry: wire::HistoryEntry) -> Self {
        let origin = (entry.owner && !entry.response && !entry.thinking && !entry.hidden)
            .then(|| vendetta_protocol::prompt_lines::read(&entry.text))
            .flatten();
        Self {
            owner: entry.owner,
            text: entry.text,
            ts_ms: entry.ts_ms,
            key: entry.key,
            response: entry.response,
            thinking: entry.thinking,
            anchor: entry.anchor,
            origin,
            hidden: entry.hidden,
            interrupted: entry.interrupted,
            error: entry.error,
            record: entry.record,
            source: entry.source,
            joined: entry.joined,
        }
    }
}

fn keeps_transcripts(provider: &str) -> bool {
    crate::agents::harness::capabilities(provider).transcripts
}

fn session(session_id: &str, hint: Option<&Path>) -> SessionRef {
    SessionRef {
        session_id: session_id.to_owned(),
        hint: hint.map(Path::to_path_buf),
    }
}

/// The newest user prompts and exact final replies, oldest first; `None`
/// for a harness without transcripts. Tool text never appears.
pub fn history(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    responses: bool,
) -> Result<Option<Vec<HistoryEntry>>> {
    history_of(
        provider,
        session_id,
        hint,
        limit,
        HistoryContent {
            responses,
            reasoning: false,
            hidden: false,
        },
        None,
        None,
    )
}

/// [`history`] with the chosen content, of an agent whose process started at `started_ms`,
/// up to `before_ms`.
pub fn history_of(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    content: HistoryContent,
    started_ms: Option<i64>,
    before_ms: Option<i64>,
) -> Result<Option<Vec<HistoryEntry>>> {
    if !keeps_transcripts(provider) {
        return Ok(None);
    }
    let entries = harness_link::link(provider)?.get().history(&HistoryRead {
        session: session(session_id, hint),
        limit,
        content,
        started_ms,
        before_ms,
    })?;
    Ok(entries.map(|entries| entries.into_iter().map(HistoryEntry::from).collect()))
}

/// When an exact transcript was last written, if its newest turn is over by it:
/// a call still running, a question, an approval, and what the agent was given
/// to go on with since all keep it open, and so does background work whose end
/// it does not show before: `work`, and what it shows the process started at
/// `started_ms` has started. `None` when that is not certain.
pub fn turn_over(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    work: Vec<String>,
    started_ms: Option<i64>,
) -> Result<Option<i64>> {
    if !keeps_transcripts(provider) {
        return Ok(None);
    }
    harness_link::link(provider)?
        .get()
        .turn_over(&TurnOverRead {
            session: session(session_id, hint),
            work,
            started_ms,
        })
}

/// A conversation's newest prompts, replies, and in-between text, as of its
/// transcript's size and modification time.
#[derive(Clone, Debug)]
pub struct Peek {
    path: PathBuf,
    len: u64,
    modified_ms: Option<i64>,
    pub messages: Vec<HistoryEntry>,
}

fn modified_ms(metadata: &std::fs::Metadata) -> Option<i64> {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_millis() as i64)
}

/// The newest few messages of an exact transcript, reusing `cached` while the
/// file is unchanged. `None` for a harness without transcripts.
pub fn peek(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    cached: Option<&Peek>,
) -> Result<Option<Peek>> {
    if !keeps_transcripts(provider) || session_id.is_empty() {
        return Ok(None);
    }
    if let Some(peek) = cached
        && let Ok(metadata) = std::fs::metadata(&peek.path)
        && metadata.len() == peek.len
        && modified_ms(&metadata) == peek.modified_ms
    {
        return Ok(Some(peek.clone()));
    }
    // A found transcript is the hint from then on, so it is never searched for again.
    let hint = cached.map(|peek| peek.path.as_path()).or(hint);
    let peeked = harness_link::link(provider)?
        .get()
        .peek(&session(session_id, hint))?;
    Ok(peeked.map(|peek| Peek {
        path: peek.path,
        len: peek.len,
        modified_ms: peek.modified_ms,
        messages: peek.messages.into_iter().map(HistoryEntry::from).collect(),
    }))
}

/// A cursor at the transcript's end, taken before a prompt is sent.
pub fn prepare_input(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
) -> Result<String> {
    if !keeps_transcripts(provider) {
        return Ok(String::new());
    }
    Ok(harness_link::link(provider)?
        .get()
        .prepare_input(&MessagesRead {
            session: session(session_id, hint),
            conversation: conversation.to_owned(),
            cursor: None,
            since_ms: None,
            ended: false,
        })?
        .0)
}

/// The completed replies past `supplied_cursor`; with none, a baseline at the
/// end, or for a provider that defers its baseline and `since_ms`, one reading
/// on from the first owner input at or after then. Those of an agent whose
/// process has `ended` are never held back.
pub fn read(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    supplied_cursor: Option<&str>,
    since_ms: Option<i64>,
    ended: bool,
) -> Result<ReadResult> {
    if !keeps_transcripts(provider) {
        return Ok(ReadResult {
            cursor: String::new(),
            messages: Vec::new(),
            supported: false,
            has_more: false,
            reset: false,
            path: None,
            local_root: None,
            held_until_ms: None,
        });
    }
    let read = harness_link::link(provider)?
        .get()
        .messages(&MessagesRead {
            session: session(session_id, hint),
            conversation: conversation.to_owned(),
            cursor: supplied_cursor.map(|cursor| Cursor(cursor.to_owned())),
            since_ms,
            ended,
        })?;
    Ok(ReadResult {
        cursor: read.cursor.0,
        messages: read.messages,
        supported: true,
        has_more: read.has_more,
        reset: read.reset,
        path: read.path,
        local_root: read.local_root,
        held_until_ms: read.held_until_ms,
    })
}

/// The most tool calls a turn has open at once that progress keeps.
const MAX_OPEN_CALLS: usize = 4;

/// An agent's calls in flight with its subagents', the newest few, oldest
/// first; with none open, its own last call, else its subagents'.
pub fn with_subagent_tools(own: Vec<ToolCall>, subagents: Vec<ToolCall>) -> Vec<ToolCall> {
    let open: Vec<ToolCall> = own
        .iter()
        .chain(&subagents)
        .filter(|call| !call.done)
        .cloned()
        .collect();
    if !open.is_empty() {
        return open[open.len().saturating_sub(MAX_OPEN_CALLS)..].to_vec();
    }
    own.into_iter().chain(subagents).take(1).collect()
}

/// The open turn's text and tool calls past `supplied_cursor`.
pub fn read_progress(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    supplied_cursor: Option<&str>,
    from_turn_start: bool,
    content: ProgressContent,
) -> Result<ProgressResult> {
    if !keeps_transcripts(provider) {
        return Ok(ProgressResult {
            cursor: String::new(),
            text: String::new(),
            tools: Vec::new(),
            subagents: Vec::new(),
            edits: Vec::new(),
            pieces: Vec::new(),
            supported: false,
            turn_id: None,
            schedule_run: None,
            reset: false,
            path: None,
        });
    }
    let progress = harness_link::link(provider)?
        .get()
        .progress(&ProgressRead {
            read: MessagesRead {
                session: session(session_id, hint),
                conversation: conversation.to_owned(),
                cursor: supplied_cursor.map(|cursor| Cursor(cursor.to_owned())),
                since_ms: None,
                ended: false,
            },
            from_turn_start,
            content,
        })?;
    Ok(ProgressResult {
        cursor: progress.cursor.0,
        text: progress.text,
        tools: progress.tools,
        subagents: progress.subagents,
        edits: progress.edits,
        pieces: progress.pieces,
        supported: true,
        turn_id: progress.turn_id,
        schedule_run: progress.schedule_run,
        reset: progress.reset,
        path: progress.path,
    })
}

/// One tool call in full, by its line's key; none for a harness with no
/// transcript, or a call the harness no longer finds.
pub fn read_tool_detail(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    key: &str,
) -> Result<Option<vendetta_protocol::relayed::ToolDetail>> {
    if !keeps_transcripts(provider) {
        return Ok(None);
    }
    harness_link::link(provider)?
        .get()
        .tool_detail(&vendetta_harness::wire::ToolRead {
            session: session(session_id, hint),
            conversation: conversation.to_owned(),
            key: key.to_owned(),
        })
}

/// The jobs of `background` that still run, in the words of the harness's own
/// records, and `open` in full, also when it is none of them. `pid`: the live
/// agent's process. Of a harness that has no words for them, their kinds.
pub fn read_jobs(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    background: &[Background],
    pid: Option<u32>,
    open: Option<&str>,
) -> Result<AgentJobs> {
    let kind = |work: &Background| match work.kind {
        BackgroundKind::Shell if work.serving => AgentJobKind::Server,
        BackgroundKind::Shell => AgentJobKind::Command,
        BackgroundKind::Monitor => AgentJobKind::Watcher,
        BackgroundKind::Subagent => AgentJobKind::Subagent,
        BackgroundKind::Task | BackgroundKind::Other => AgentJobKind::Task,
    };
    let now: Vec<&Background> = (background.iter().take(MAX_BACKGROUND))
        .filter(|work| work.valid())
        .collect();
    // Sub-agents are told of by their own list, with what they do now.
    let worded = |work: &&&Background| work.kind != BackgroundKind::Subagent;
    let mut ids: Vec<String> = (now.iter().filter(worded))
        .map(|work| work.id.clone())
        .collect();
    let any = !ids.is_empty();
    if let Some(open) = open.filter(|open| ids.iter().all(|id| id != open)) {
        ids.push(open.to_owned());
    }
    let told = match keeps_transcripts(provider) && !ids.is_empty() {
        true => harness_link::link(provider)?
            .get()
            .jobs(&vendetta_harness::wire::JobsRead {
                session: session(session_id, hint),
                conversation: conversation.to_owned(),
                open: open.map(str::to_owned),
                ids,
                pid,
            })
            .map(Some)
            .or_else(
                |error| match format!("{error:#}").contains("unsupported:") {
                    true => Ok(None),
                    false => Err(error),
                },
            )?,
        false => None,
    };
    let untold = told.is_none() && any;
    let told = told.unwrap_or_default();
    let jobs = now
        .into_iter()
        .filter_map(|work| {
            let words = told.jobs.iter().find(|job| job.id == work.id);
            words.is_none_or(|job| !job.ended).then(|| AgentJob {
                id: work.id.clone(),
                kind: kind(work),
                title: words.and_then(|job| job.title.clone()),
                started_ms: words.and_then(|job| job.started_ms),
            })
        })
        .collect::<Vec<_>>();
    Ok(AgentJobs {
        jobs,
        untold,
        open: told.open,
    })
}

/// The full text of one unchanged final reply.
pub fn read_final(reference: &FinalReference) -> Result<String> {
    anyhow::ensure!(
        keeps_transcripts(&reference.provider),
        "Unsupported final provider"
    );
    // Another worker's reply: only the coordinator's route reads it, there.
    anyhow::ensure!(
        reference.worker.is_none(),
        "worker_unreachable: this reply is another worker's, read through the coordinator"
    );
    harness_link::link(&reference.provider)?
        .get()
        .final_text(reference)
}

#[cfg(test)]
mod tests;
