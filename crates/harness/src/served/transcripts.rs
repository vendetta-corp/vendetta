//! Reading a harness's transcripts: completed replies and the images they
//! carry, the open turn's progress, recent history, and prompts that landed.
//! Every call resumes from an opaque cursor and survives rewrites.

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use super::Kit;
use crate::wire::{HistoryContent, HistoryEntry, ToolCall};
use crate::{
    MAX_IMAGE_BASE64_BYTES, MAX_IMAGES, MAX_SCAN_BYTES, ParseContext, ProgressBlocks, TurnEvent,
    hash_bytes, same_blob_metadata,
};
use vendetta_protocol::{
    FinalReference, MAX_CURSOR_BYTES, MAX_MESSAGE_ID_BYTES, MAX_PROGRESS_TEXT_BYTES,
    ProgressContent, THINKING, trim_progress,
};
pub const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MESSAGES: usize = 64;
pub const MAX_TEXT_BYTES: usize = 256 * 1024;
// A full ten-image record must fit, but 64 records must not accumulate 5 GiB.
pub const MAX_BATCH_IMAGE_BYTES: usize = MAX_IMAGE_BASE64_BYTES * MAX_IMAGES;
const NOFOLLOW: i32 = libc::O_NOFOLLOW;
const NONBLOCK: i32 = libc::O_NONBLOCK;

use crate::Message;

#[derive(Clone, Debug)]
pub(crate) struct ReadResult {
    pub(crate) cursor: String,
    pub(crate) messages: Vec<Message>,
    pub(crate) has_more: bool,
    pub(crate) reset: bool,
    pub(crate) path: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    v: u8,
    conversation: String,
    provider: String,
    session_id: String,
    path_hash: u64,
    device: u64,
    inode: u64,
    offset: u64,
    anchor: u64,
    text_offset: usize,
    line_hash: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    awaiting_user_since_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    schedule_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude_final: Option<(String, u64)>,
}

pub const MAX_FINAL_TEXT_BYTES: usize = 1024 * 1024;

pub fn record_digest(reference: &FinalReference, line: &[u8]) -> String {
    let mut digest = Sha256::new();
    for part in [
        reference.provider.as_bytes(),
        reference.session_id.as_bytes(),
        reference.conversation.as_bytes(),
        reference.path.as_os_str().as_bytes(),
        reference.record_id.as_bytes(),
    ] {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part);
    }
    digest.update(line);
    format!("{:x}", digest.finalize())
}

/// Reopen only this transcript and require one unchanged final record.
/// OMP may relocate the record during an atomic rewrite, but never replace it.
pub(crate) fn read_final(provider: &Kit, reference: &FinalReference) -> Result<String> {
    reference.validate()?;
    ensure!(
        provider.capabilities.transcripts && reference.provider == provider.id,
        "Unsupported final provider"
    );
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(&reference.path)
        .context("Exact final transcript is unavailable")?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.dev() == reference.device
            && (provider.rewrites_transcripts() || metadata.ino() == reference.inode),
        "Final transcript identity changed"
    );
    ensure!(
        provider
            .session_metadata_file(&mut file, &reference.session_id)
            .is_some(),
        "Final transcript header does not match"
    );
    let anchored = metadata.ino() == reference.inode;
    let start = if anchored {
        reference.offset
    } else {
        metadata.len().saturating_sub(MAX_SCAN_BYTES)
    };
    ensure!(start < metadata.len(), "Exact final record is unavailable");
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::new((&mut file).take(metadata.len() - start));
    let mut line = Vec::new();
    let mut offset = start;
    if !anchored && start != 0 {
        // The bounded recovery window can begin inside a record. Never treat
        // that suffix as an independently identified transcript record.
        offset += reader.read_until(b'\n', &mut line)? as u64;
    }
    let mut found = None;
    while offset < metadata.len() {
        line.clear();
        let count = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)?;
        ensure!(
            count <= MAX_LINE_BYTES,
            "Final transcript record exceeds safety limit"
        );
        if !line.ends_with(b"\n") {
            // Newer incomplete appends do not invalidate an earlier final.
            break;
        }
        let value: Value =
            serde_json::from_slice(&line).context("Invalid final transcript record")?;
        provider.validate_record(Some(&value), &reference.session_id)?;
        let id = provider
            .record_id(&value)
            .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
            .map(str::to_owned)
            .unwrap_or_else(|| provider.fallback_id(offset, hash_bytes(&line)));
        if id == reference.record_id {
            ensure!(found.is_none(), "Final record is ambiguous");
            ensure!(
                (provider.rewrites_transcripts() || offset == reference.offset)
                    && record_digest(reference, &line) == reference.digest,
                "Final record changed"
            );
            let (content, text_type) = provider.final_text_blocks(&value);
            // A harness whose final is plain text says so by its blocks' field.
            let text_bytes: usize = match content {
                Value::String(text) => text.len(),
                content => content
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == text_type)
                    .filter_map(|block| block["text"].as_str())
                    .map(str::len)
                    .sum(),
            };
            ensure!(
                text_bytes > 0 && text_bytes <= MAX_FINAL_TEXT_BYTES,
                "Full final text exceeds the speech reference limit or is empty"
            );
            // A zero text end suppresses image/blob resolution. Only the
            // existing final-only parsers can supply speech text.
            let message = provider
                .parse_final(
                    &value,
                    &ParseContext {
                        line_start: offset,
                        line_hash: hash_bytes(&line),
                        blob_root: None,
                        text_end: 0,
                    },
                )?
                .context("Referenced record is not a final answer")?;
            ensure!(
                !message.text.trim().is_empty() && message.text.len() <= MAX_FINAL_TEXT_BYTES,
                "Full final text exceeds the speech reference limit or is empty"
            );
            found = Some(message.text);
        }
        if anchored {
            break;
        }
        offset += count as u64;
    }
    drop(reader);
    let after = file.metadata()?;
    ensure!(
        same_blob_metadata(&metadata, &after)
            && provider
                .session_metadata_file(&mut file, &reference.session_id)
                .is_some(),
        "Final transcript changed while reading"
    );
    found.context("Exact final record is unavailable")
}

/// Reserve a reply baseline before input when OMP/Claude has no transcript yet.
/// A later file must contain a new real user record before any replies are exported.
/// How far back recent history looks, from the transcript's last complete line:
/// the first window usually suffices; long tool-heavy turns need the second.
const HISTORY_SCAN_BYTES: [u64; 2] = [4 * 1024 * 1024, 32 * 1024 * 1024];
pub(crate) const MAX_HISTORY_ENTRIES: usize = 60;
const MAX_HISTORY_TEXT_BYTES: usize = 32 * 1024;
const MAX_HISTORY_TOTAL_BYTES: usize = 512 * 1024;

/// The newest user prompts and exact final replies, oldest first. Records that do
/// not validate as this conversation's are skipped; tool text never appears.
pub(crate) fn history_of(
    provider: &Kit,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    content: HistoryContent,
) -> Result<Option<Vec<HistoryEntry>>> {
    history_within(
        provider,
        session_id,
        hint,
        limit,
        content,
        &HISTORY_SCAN_BYTES,
    )
}

fn history_within(
    provider: &Kit,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    content: HistoryContent,
    windows: &[u64],
) -> Result<Option<Vec<HistoryEntry>>> {
    if !provider.capabilities.transcripts {
        return Ok(None);
    }
    ensure!(
        !session_id.is_empty(),
        "Transcript requires an exact session ID"
    );
    let limit = limit.clamp(1, MAX_HISTORY_ENTRIES);
    let Some(path) = provider.resolve(session_id, hint)? else {
        return Ok(Some(Vec::new()));
    };
    let mut file = File::open(&path).context("Exact transcript is temporarily unavailable")?;
    let header = provider
        .session_metadata_file(&mut file, session_id)
        .context("Transcript header does not match this conversation")?;
    ensure!(
        header.0 == session_id,
        "Transcript header does not match this conversation"
    );
    let len = file.metadata()?.len();
    let end = complete_end(&mut file, len)?;
    let mut entries = Vec::new();
    for &window in windows {
        let start = end.saturating_sub(window);
        entries = scan_history(&mut file, provider, session_id, start, end, limit, content)?;
        if entries.len() >= limit || start == 0 {
            break;
        }
    }
    // Keep the newest entries within the total bound.
    let mut total = 0;
    let keep = entries
        .iter()
        .rev()
        .take_while(|entry| {
            total += entry.text.len();
            total <= MAX_HISTORY_TOTAL_BYTES
        })
        .count();
    Ok(Some(entries.split_off(entries.len() - keep)))
}

/// How many of a conversation's newest messages the overview shows, and how
/// far back it looks for them: it is reread whenever an agent changes.
const PEEK_MESSAGES: usize = 3;
const PEEK_SCAN_BYTES: [u64; 2] = [256 * 1024, 4 * 1024 * 1024];

/// A conversation's newest prompts, replies, and in-between text, and the
/// size and time of the transcript they were read from. `None` for a
/// harness without transcripts.
pub(crate) fn peek(
    provider: &Kit,
    session_id: &str,
    hint: Option<&Path>,
) -> Result<Option<crate::wire::Peek>> {
    if !provider.capabilities.transcripts || session_id.is_empty() {
        return Ok(None);
    }
    let Some(path) = provider.resolve(session_id, hint)? else {
        return Ok(None);
    };
    let metadata = fs::metadata(&path)?;
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_millis() as i64);
    let messages = history_within(
        provider,
        session_id,
        Some(&path),
        PEEK_MESSAGES,
        HistoryContent {
            responses: true,
            reasoning: false,
        },
        &PEEK_SCAN_BYTES,
    )?
    .unwrap_or_default();
    Ok(Some(crate::wire::Peek {
        path,
        len: metadata.len(),
        modified_ms,
        messages,
    }))
}

fn scan_history(
    file: &mut File,
    provider: &Kit,
    session_id: &str,
    mut start: u64,
    end: u64,
    limit: usize,
    content: HistoryContent,
) -> Result<Vec<HistoryEntry>> {
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::new(file.take(end - start));
    if start > 0 {
        // Resume at the first whole line inside the window.
        let mut partial = Vec::new();
        start += reader.read_until(b'\n', &mut partial)? as u64;
    }
    let mut entries = Vec::new();
    // Entries before this are already bounded.
    let mut kept = 0;
    let mut line = Vec::new();
    let mut offset = start;
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        let line_start = offset;
        offset += read as u64;
        let Ok(value) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if provider.validate_record(Some(&value), session_id).is_err() {
            continue;
        }
        let ts_ms = value["timestamp"]
            .as_str()
            .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
            .map_or(0, |stamp| stamp.timestamp_millis());
        let key = hash_bytes(&line);
        if content.reasoning {
            // A record's thinking precedes its text, and its keys sort before it.
            let thinking = history_thinking(provider, &value);
            let count = thinking.len() as u64;
            for (index, text) in thinking.into_iter().enumerate() {
                entries.push(HistoryEntry {
                    owner: false,
                    text,
                    ts_ms,
                    key: key.wrapping_sub(count - index as u64),
                    response: true,
                    thinking: true,
                    anchor: None,
                });
            }
        }
        // Prompts delivered mid-turn, inside a tool result, as typed ones are.
        for (index, text) in provider.steered_prompts(&value).into_iter().enumerate() {
            entries.push(HistoryEntry {
                owner: true,
                text,
                ts_ms,
                key: key.wrapping_add(index as u64 + 1),
                response: false,
                thinking: false,
                anchor: None,
            });
        }
        let entry = if let Some(text) = history_prompt(provider, &value) {
            Some(HistoryEntry {
                owner: true,
                text,
                ts_ms,
                key,
                response: false,
                thinking: false,
                anchor: None,
            })
        } else if provider.is_final_record(&value)
            && !(provider.is_transient_error(&value)
                && continued(reader.get_ref().get_ref(), provider, offset, end)? == Some(true))
            && !(sent_back_maybe(provider, &value)
                && links_continued(reader.get_ref().get_ref(), provider, offset, end)?
                    == Some(true))
        {
            let context = ParseContext {
                line_start,
                line_hash: key,
                blob_root: None,
                text_end: usize::MAX,
            };
            provider
                .parse_final(&value, &context)?
                .map(|message| message.text)
                .filter(|text| !text.trim().is_empty())
                .map(|text| HistoryEntry {
                    owner: false,
                    anchor: Some(vendetta_protocol::reference::reply_anchor(&text)),
                    text,
                    ts_ms,
                    key,
                    response: false,
                    thinking: false,
                })
        } else if content.responses {
            history_response(provider, &value).map(|text| HistoryEntry {
                owner: false,
                text,
                ts_ms,
                key,
                response: true,
                thinking: false,
                anchor: None,
            })
        } else {
            None
        };
        entries.extend(entry);
        for entry in &mut entries[kept..] {
            truncate_history(&mut entry.text);
        }
        let excess = entries.len().saturating_sub(limit);
        entries.drain(..excess);
        kept = entries.len();
    }
    Ok(entries)
}

/// A record's readable thinking blocks, in order: OMP/Claude thinking text and
/// Codex reasoning summaries, never encrypted or redacted reasoning or signatures.
fn history_thinking(provider: &Kit, value: &Value) -> Vec<String> {
    let Some(blocks) = provider.progress_blocks(value) else {
        return Vec::new();
    };
    if blocks.thinking_type.is_empty() {
        return Vec::new();
    }
    blocks
        .blocks
        .iter()
        .filter(|block| block["type"] == blocks.thinking_type)
        .filter_map(|block| block[blocks.thinking_field].as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .collect()
}

/// What the agent wrote between steps: commentary text only, never reasoning or tools.
fn history_response(provider: &Kit, value: &Value) -> Option<String> {
    let blocks = provider.progress_blocks(value)?;
    if !blocks.commentary || blocks.text_type.is_empty() {
        return None;
    }
    let text = blocks
        .blocks
        .iter()
        .filter(|block| block["type"] == blocks.text_type)
        .filter_map(|block| block["text"].as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!text.is_empty()).then_some(text)
}

/// The text of a real user prompt; command wrappers, reminders, and empty input are not prompts.
fn history_prompt(provider: &Kit, value: &Value) -> Option<String> {
    if !provider.is_logged_prompt(value) {
        return None;
    }
    if let Some(text) = provider.history_text(value) {
        let text = text.trim();
        return (!text.is_empty()).then(|| text.to_owned());
    }
    let content = provider.reminder_content(value)?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|block| block["type"] == "text" || block["type"] == "input_text")
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty() && !text.starts_with('<')).then(|| text.to_owned())
}

fn truncate_history(text: &mut String) {
    if text.len() > MAX_HISTORY_TEXT_BYTES {
        let mut end = MAX_HISTORY_TEXT_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
}

pub(crate) fn prepare_input(
    provider: &Kit,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
) -> Result<String> {
    let since = chrono::Utc::now().timestamp_millis();
    match read(provider, session_id, conversation, hint, None) {
        Ok(result) => Ok(result.cursor),
        Err(error) if missing_file(&error) && provider.capabilities.defers_baseline => {
            deferred_cursor(provider, session_id, conversation, since)
        }
        Err(error) => Err(error),
    }
}

/// A cursor reading on from the first owner input at or after `since` (Unix
/// ms), for a provider that reads so; `None` for any other.
pub(crate) fn since(
    provider: &Kit,
    session_id: &str,
    conversation: &str,
    since: i64,
) -> Result<Option<String>> {
    if !provider.capabilities.reads_since_start || session_id.is_empty() || conversation.is_empty()
    {
        return Ok(None);
    }
    deferred_cursor(provider, session_id, conversation, since).map(Some)
}

fn deferred_cursor(
    provider: &Kit,
    session_id: &str,
    conversation: &str,
    since: i64,
) -> Result<String> {
    encode_cursor(&Cursor {
        v: 2,
        conversation: conversation.into(),
        provider: provider.to_string(),
        session_id: session_id.into(),
        path_hash: 0,
        device: 0,
        inode: 0,
        offset: 0,
        anchor: 0,
        text_offset: 0,
        line_hash: None,
        awaiting_user_since_ms: Some(since),
        schedule_run: None,
        claude_final: None,
    })
}

fn missing_file(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    })
}

pub(crate) fn read(
    provider: &Kit,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    supplied_cursor: Option<&str>,
) -> Result<ReadResult> {
    ensure!(
        provider.capabilities.transcripts,
        "unsupported: {provider} keeps no transcripts"
    );
    ensure!(
        !session_id.is_empty(),
        "Transcript requires an exact session ID"
    );
    ensure!(
        !conversation.is_empty(),
        "Transcript requires a conversation key"
    );
    let supplied = supplied_cursor
        .map(|cursor| decode_cursor(provider, cursor))
        .transpose()?;
    if let Some(cursor) = &supplied {
        ensure!(
            cursor.conversation == conversation
                && cursor.provider == provider.id
                && cursor.session_id == session_id,
            "Cursor belongs to another conversation"
        );
    }
    // OMP and Claude announce a session before writing its transcript.
    let initial_deferred_baseline = (provider.defers_baseline() && supplied.is_none())
        .then(|| chrono::Utc::now().timestamp_millis());
    let source = (|| -> Result<_> {
        let path = provider.resolve(session_id, hint)?.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Exact transcript is temporarily unavailable",
            )
        })?;
        let file = File::open(&path).context("Exact transcript is temporarily unavailable")?;
        Ok((path, file))
    })();
    let (path, mut file) = match source {
        Ok(source) => source,
        Err(error)
            if supplied
                .as_ref()
                .is_some_and(|cursor| cursor.awaiting_user_since_ms.is_some())
                && missing_file(&error) =>
        {
            return Ok(ReadResult {
                cursor: encode_cursor(supplied.as_ref().unwrap())?,
                messages: Vec::new(),
                has_more: false,
                reset: false,
                path: None,
            });
        }
        Err(error) if initial_deferred_baseline.is_some() && missing_file(&error) => {
            return Ok(ReadResult {
                cursor: deferred_cursor(
                    provider,
                    session_id,
                    conversation,
                    initial_deferred_baseline.unwrap(),
                )?,
                messages: Vec::new(),
                has_more: false,
                reset: false,
                path: None,
            });
        }
        Err(error) => return Err(error),
    };
    let header = provider
        .session_metadata_file(&mut file, session_id)
        .context("Transcript header does not match this conversation")?;
    ensure!(
        header.0 == session_id,
        "Transcript header does not match this conversation"
    );
    let metadata = file.metadata()?;
    let identity = FileIdentity {
        path_hash: hash_bytes(path.as_os_str().as_bytes()),
        device: metadata.dev(),
        inode: metadata.ino(),
    };
    let current_len = metadata.len();
    let blob_root = provider.blob_root(&path, &header.1);
    let mut reset = false;
    let scan = if let Some(mut previous) = supplied {
        if previous.awaiting_user_since_ms.is_some()
            && previous.path_hash == 0
            && previous.device == 0
            && previous.inode == 0
            && previous.offset == 0
        {
            previous.path_hash = identity.path_hash;
            previous.device = identity.device;
            previous.inode = identity.inode;
            previous.anchor = anchor(&mut file, 0)?.context("Transcript changed while reading")?;
        }
        let mut positioned = previous.path_hash == identity.path_hash
            && previous.device == identity.device
            && previous.inode == identity.inode
            && previous.offset <= current_len
            && !(previous.line_hash.is_some() && previous.offset == current_len)
            && anchor(&mut file, previous.offset)? == Some(previous.anchor);
        if !positioned
            && previous.path_hash == identity.path_hash
            && previous.device == identity.device
            && previous.line_hash.is_none()
            && previous.text_offset == 0
            && let Some(offset) =
                provider.recover_offset(&mut file, current_len, previous.anchor)?
        {
            previous.offset = offset;
            positioned = true;
        }
        if !positioned {
            reset = true;
            baseline(&mut file, current_len, provider)?
        } else if let Some(scan) = scan(
            &mut file,
            &previous,
            provider,
            current_len,
            blob_root.as_deref(),
            &path,
        )? {
            scan
        } else {
            // A partially delivered record was rewritten. Never join its old
            // prefix to a different reply or replay a replacement transcript.
            reset = true;
            baseline(&mut file, current_len, provider)?
        }
    } else {
        baseline(&mut file, current_len, provider)?
    };
    ensure!(
        provider
            .session_metadata_file(&mut file, session_id)
            .is_some(),
        "Transcript header changed while reading"
    );
    let cursor = encode_cursor(&Cursor {
        v: 2,
        conversation: conversation.into(),
        provider: provider.to_string(),
        session_id: session_id.into(),
        path_hash: identity.path_hash,
        device: identity.device,
        inode: identity.inode,
        offset: scan.offset,
        anchor: anchor(&mut file, scan.offset)?.context("Transcript changed while reading")?,
        text_offset: scan.text_offset,
        line_hash: scan.line_hash,
        awaiting_user_since_ms: scan.awaiting_user_since_ms,
        schedule_run: scan.schedule_run,
        claude_final: scan.claude_final,
    })?;
    Ok(ReadResult {
        cursor,
        messages: scan.messages,
        has_more: scan.has_more,
        reset,
        path: Some(path),
    })
}

pub(crate) struct ProgressResult {
    pub(crate) cursor: String,
    pub(crate) text: String,
    /// The open turn's tool calls not yet answered, oldest first, or with
    /// none open its newest call, done.
    pub(crate) tools: Vec<ToolCall>,
    pub(crate) turn_id: Option<String>,
    pub(crate) schedule_run: Option<String>,
    pub(crate) reset: bool,
    pub(crate) path: Option<PathBuf>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProgressCursor {
    v: u8,
    conversation: String,
    provider: String,
    session_id: String,
    path_hash: u64,
    device: u64,
    inode: u64,
    offset: u64,
    anchor: u64,
    // A partially written record present at baseline must not replay its text.
    baseline_end: u64,
    turn_id: Option<String>,
    closed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    schedule_run: Option<String>,
    /// The open turn's tool calls not yet answered, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    calls: Vec<PendingCall>,
    /// The open turn's newest tool call, shown once none is open, as a
    /// terminal keeps showing it until the next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last: Option<ToolCall>,
}

/// A tool call of the open turn awaiting its result.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PendingCall {
    id: String,
    #[serde(flatten)]
    call: ToolCall,
}

/// The most tool calls a turn has open at once that progress keeps, the
/// newest, so the cursor stays within its bound.
const MAX_OPEN_CALLS: usize = 4;

pub(crate) fn read_progress(
    provider: &Kit,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    supplied_cursor: Option<&str>,
    from_turn_start: bool,
    content: ProgressContent,
) -> Result<ProgressResult> {
    ensure!(
        provider.capabilities.transcripts,
        "unsupported: {provider} keeps no transcripts"
    );
    ensure!(
        !session_id.is_empty() && !conversation.is_empty(),
        "Exact progress identity required"
    );
    let previous = supplied_cursor.map(decode_progress_cursor).transpose()?;
    let path = provider
        .resolve(session_id, hint)?
        .context("Exact transcript is temporarily unavailable")?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(&path)
        .context("Exact transcript is temporarily unavailable")?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Transcript is not a regular file");
    ensure!(
        provider
            .session_metadata_file(&mut file, session_id)
            .is_some(),
        "Transcript header does not match this conversation"
    );
    let len = metadata.len();
    let path_hash = hash_bytes(path.as_os_str().as_bytes());
    let mut reset = false;
    let previous = match previous {
        Some(mut cursor)
            if cursor.conversation == conversation
                && cursor.provider == provider.id
                && cursor.session_id == session_id
                && cursor.path_hash == path_hash
                && cursor.device == metadata.dev() =>
        {
            if cursor.inode == metadata.ino()
                && cursor.offset <= len
                && cursor.baseline_end <= len
                && len - cursor.offset <= MAX_SCAN_BYTES
                && anchor(&mut file, cursor.offset)? == Some(cursor.anchor)
            {
                Some(cursor)
            } else if cursor.offset >= cursor.baseline_end
                && let Some(offset) = provider.recover_offset(&mut file, len, cursor.anchor)?
            {
                cursor.inode = metadata.ino();
                cursor.offset = offset;
                cursor.baseline_end = offset;
                Some(cursor)
            } else {
                None
            }
        }
        _ => None,
    };
    let mut cursor = match previous {
        Some(cursor) => cursor,
        None => {
            reset = supplied_cursor.is_some();
            let mut cursor = ProgressCursor {
                v: 1,
                conversation: conversation.into(),
                provider: provider.to_string(),
                session_id: session_id.into(),
                path_hash,
                device: metadata.dev(),
                inode: metadata.ino(),
                offset: 0,
                anchor: 0,
                baseline_end: len,
                turn_id: None,
                closed: true,
                schedule_run: None,
                calls: Vec::new(),
                last: None,
            };
            let turn_start = baseline_progress(&mut file, len, provider, &mut cursor)?;
            if from_turn_start
                && !reset
                && let Some(start) = turn_start
            {
                cursor.offset = start;
                cursor.baseline_end = start;
                cursor.turn_id = None;
                cursor.schedule_run = None;
                cursor.closed = true;
            }
            cursor
        }
    };
    let mut text = String::new();
    // A baseline is already at the last committed record. An incomplete last
    // record remains unconsumed until its newline arrives.
    scan_progress(
        &mut file,
        len,
        provider,
        &mut cursor,
        &mut text,
        &mut reset,
        content,
    )?;
    ensure!(
        provider
            .session_metadata_file(&mut file, session_id)
            .is_some(),
        "Transcript header changed while reading"
    );
    cursor.anchor =
        anchor(&mut file, cursor.offset)?.context("Transcript changed while reading progress")?;
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor)?);
    ensure!(
        encoded.len() <= MAX_CURSOR_BYTES,
        "Progress cursor exceeds bounded size"
    );
    let tools = if cursor.calls.is_empty() {
        cursor
            .last
            .iter()
            .map(|last| ToolCall {
                done: true,
                ..last.clone()
            })
            .collect()
    } else {
        cursor.calls.iter().map(|open| open.call.clone()).collect()
    };
    Ok(ProgressResult {
        cursor: encoded,
        text,
        tools,
        turn_id: cursor.turn_id,
        schedule_run: cursor.schedule_run,
        reset,
        path: Some(path),
    })
}

fn decode_progress_cursor(value: &str) -> Result<ProgressCursor> {
    ensure!(
        !value.is_empty() && value.len() <= MAX_CURSOR_BYTES,
        "Invalid progress cursor size"
    );
    let bytes = URL_SAFE_NO_PAD
        .decode(value)
        .context("Invalid progress cursor encoding")?;
    let cursor: ProgressCursor =
        serde_json::from_slice(&bytes).context("Invalid progress cursor")?;
    ensure!(cursor.v == 1, "Unsupported progress cursor version");
    ensure!(
        cursor
            .turn_id
            .as_ref()
            .is_none_or(|id| id.len() <= MAX_MESSAGE_ID_BYTES),
        "Invalid progress turn identity"
    );
    Ok(cursor)
}

fn baseline_progress(
    file: &mut File,
    len: u64,
    provider: &Kit,
    cursor: &mut ProgressCursor,
) -> Result<Option<u64>> {
    // Only baseline/recovery scans the tail. Polls read solely new bytes. If the
    // current turn's boundary is outside this budget, fail closed until a real
    // boundary arrives rather than inventing a turn from assistant activity.
    let start = len.saturating_sub(MAX_SCAN_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(len - start).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == len - start,
        "Transcript changed while baselining progress"
    );
    let Some(last) = bytes.iter().rposition(|byte| *byte == b'\n') else {
        ensure!(start == 0, "Progress baseline record exceeds scan budget");
        return Ok(None);
    };
    let first = if start == 0 {
        0
    } else {
        bytes.iter().position(|byte| *byte == b'\n').unwrap() + 1
    };
    let mut offset = start + first as u64;
    let mut turn_start = None;
    for line in bytes[first..=last].split_inclusive(|byte| *byte == b'\n') {
        if let Ok(value) = serde_json::from_slice::<Value>(line) {
            provider.validate_record(Some(&value), &cursor.session_id)?;
            if progress_turn(provider, &value, offset, cursor) {
                turn_start = Some(offset);
            }
        } else {
            cursor.turn_id = None;
            cursor.schedule_run = None;
            cursor.closed = true;
            turn_start = None;
        }
        offset += line.len() as u64;
    }
    cursor.offset = start + last as u64 + 1;
    Ok(turn_start)
}

fn scan_progress(
    file: &mut File,
    len: u64,
    provider: &Kit,
    cursor: &mut ProgressCursor,
    text: &mut String,
    reset: &mut bool,
    content: ProgressContent,
) -> Result<()> {
    file.seek(SeekFrom::Start(cursor.offset))?;
    let mut reader = BufReader::new(file.take(len.saturating_sub(cursor.offset)));
    let mut line = Vec::new();
    while cursor.offset < len {
        line.clear();
        let count = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)?;
        ensure!(
            count <= MAX_LINE_BYTES,
            "Progress record exceeds safety limit"
        );
        if !line.ends_with(b"\n") {
            break;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&line) {
            provider.validate_record(Some(&value), &cursor.session_id)?;
            // Append before applying a closing boundary: a completed OMP
            // assistant record may contain reasoning as well as its final.
            // Previously closed turns must never admit stray later records.
            if cursor.offset >= cursor.baseline_end && cursor.turn_id.is_some() && !cursor.closed {
                append_progress(provider, &value, text, content);
                if content.tool_calls {
                    append_tool_calls(provider, &value, text);
                }
                track_calls(provider, &value, &mut cursor.calls, &mut cursor.last);
            }
            if progress_turn(provider, &value, cursor.offset, cursor) {
                text.clear();
                cursor.calls.clear();
                cursor.last = None;
            }
            if cursor.closed {
                cursor.calls.clear();
                cursor.last = None;
            }
        } else {
            // A malformed record might hide a boundary: never associate later
            // commentary with the preceding prompt.
            cursor.turn_id = None;
            cursor.schedule_run = None;
            cursor.closed = true;
            cursor.calls.clear();
            cursor.last = None;
            text.clear();
            *reset = true;
        }
        cursor.offset += count as u64;
    }
    Ok(())
}

// Association comes from the persisted input record, never an assistant echo.
// The run's plugin still verifies the run before its output is held back.
fn run_boundary(provider: &Kit, value: &Value) -> Option<Option<String>> {
    let content = provider.reminder_content(value)?;
    let text = content.as_str().or_else(|| {
        content.as_array()?.iter().find_map(|block| {
            matches!(block["type"].as_str(), Some("text" | "input_text"))
                .then(|| block["text"].as_str())
                .flatten()
        })
    });
    Some(
        text.and_then(|text| {
            vendetta_protocol::schedule_run::parse(text).map(|(id, _)| id.to_owned())
        }),
    )
}

fn baseline_run(file: &mut File, len: u64, provider: &Kit) -> Result<Option<String>> {
    let start = len.saturating_sub(MAX_SCAN_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::new(file.take(len - start));
    let mut line = Vec::new();
    if start != 0 {
        reader.read_until(b'\n', &mut line)?;
    }
    let mut key = None;
    loop {
        line.clear();
        let count = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)?;
        ensure!(
            count <= MAX_LINE_BYTES,
            "Reminder input record exceeds safety bound"
        );
        if count == 0 || !line.ends_with(b"\n") {
            break;
        }
        match serde_json::from_slice::<Value>(&line) {
            Ok(value) => {
                if let Some(next) = run_boundary(provider, &value) {
                    key = next;
                }
                let final_record = provider.is_final_record(&value);
                if final_record {
                    key = None;
                }
            }
            Err(_) => key = None,
        }
    }
    Ok(key)
}

fn progress_turn(provider: &Kit, value: &Value, offset: u64, cursor: &mut ProgressCursor) -> bool {
    if let Some(key) = run_boundary(provider, value) {
        cursor.schedule_run = key;
    }
    match provider.turn_event(value, offset) {
        TurnEvent::Closed => cursor.closed = true,
        TurnEvent::Opened(next) if cursor.turn_id.as_ref() != Some(&next) => {
            cursor.turn_id = Some(next);
            cursor.closed = false;
            return true;
        }
        _ => {}
    }
    false
}

fn append_progress(provider: &Kit, value: &Value, text: &mut String, selected: ProgressContent) {
    let Some(ProgressBlocks {
        blocks,
        text_type,
        thinking_type,
        thinking_field,
        commentary,
    }) = provider.progress_blocks(value)
    else {
        return;
    };
    let mut commentary_started = false;
    for block in blocks {
        if selected.reasoning && !thinking_type.is_empty() && block["type"] == thinking_type {
            if let Some(part) = block[thinking_field]
                .as_str()
                .filter(|part| !part.is_empty())
            {
                let part = agent_text(part);
                if selected.separate_responses {
                    append_progress_thinking(text, &part);
                } else {
                    append_progress_reasoning(text, &part);
                }
                commentary_started = false;
            }
        } else if selected.commentary
            && commentary
            && block["type"] == text_type
            && let Some(part) = block["text"].as_str().filter(|part| !part.is_empty())
        {
            if !commentary_started {
                // Include separators in deltas across successive polls too.
                append_progress_suffix(
                    text,
                    if selected.separate_responses {
                        "\n\n\u{2029}"
                    } else {
                        "\n\n"
                    },
                );
                commentary_started = true;
            }
            append_progress_suffix(text, &agent_text(part));
        }
    }
}

/// Agent text without the thinking marker, so only Vendetta places it.
fn agent_text(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains(THINKING) {
        text.replace(THINKING, "").into()
    } else {
        text.into()
    }
}

/// Opens a record's tool calls and closes those it answers; `last` is the
/// newest opened.
fn track_calls(
    provider: &Kit,
    value: &Value,
    open: &mut Vec<PendingCall>,
    last: &mut Option<ToolCall>,
) {
    let answered = provider.answered(value);
    open.retain(|call| !answered.contains(&call.id.as_str()));
    for (id, name, input) in provider.calls(value) {
        let Some(id) = id.filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES) else {
            continue;
        };
        let (name, detail) = crate::tool_call(name, &tool_input(provider, input));
        let call = ToolCall {
            name,
            detail,
            done: false,
        };
        *last = Some(call.clone());
        open.retain(|call| call.id != id);
        open.push(PendingCall {
            id: id.into(),
            call,
        });
    }
    if open.len() > MAX_OPEN_CALLS {
        open.drain(..open.len() - MAX_OPEN_CALLS);
    }
}

/// A tool call's input as an object, where a provider sends it as JSON text.
fn tool_input<'v>(provider: &Kit, input: &'v Value) -> std::borrow::Cow<'v, Value> {
    provider.call_input(input)
}

fn append_tool_calls(provider: &Kit, value: &Value, text: &mut String) {
    for (name, input) in provider.tool_calls(value) {
        let line = crate::tool_line(name, &tool_input(provider, input));
        append_progress_suffix(text, "\n\n");
        append_progress_suffix(text, &agent_text(&line));
    }
}

fn append_progress_reasoning(text: &mut String, part: &str) {
    // Account for a quote prefix on every line before retaining a bounded tail.
    let mut size = 4; // Separator and first "> ".
    let mut start = part.len();
    for (index, character) in part.char_indices().rev() {
        let added = character.len_utf8() + if character == '\n' { 2 } else { 0 };
        if size + added > MAX_PROGRESS_TEXT_BYTES {
            break;
        }
        size += added;
        start = index;
    }
    if start > 0 {
        text.clear();
    }
    text.push_str("\n\n> ");
    for line in part[start..].split_inclusive('\n') {
        text.push_str(line);
        if line.ends_with('\n') {
            text.push_str("> ");
        }
    }
    trim_progress(text);
}

/// Reasoning as a separate response: U+2029 and the thinking marker begin it,
/// and U+2029 ends it so what follows is not thinking.
fn append_progress_thinking(text: &mut String, part: &str) {
    const START: &str = "\n\n\u{2029}";
    const END: &str = "\u{2029}";
    let room = MAX_PROGRESS_TEXT_BYTES - START.len() - THINKING.len_utf8() - END.len();
    let mut start = part.len().saturating_sub(room);
    while !part.is_char_boundary(start) {
        start += 1;
    }
    if start > 0 {
        text.clear();
    }
    text.push_str(START);
    text.push(THINKING);
    text.push_str(&part[start..]);
    text.push_str(END);
    trim_progress(text);
}

fn append_progress_suffix(text: &mut String, part: &str) {
    let mut start = part.len().saturating_sub(MAX_PROGRESS_TEXT_BYTES);
    while !part.is_char_boundary(start) {
        start += 1;
    }
    if start > 0 {
        text.clear();
    }
    let part = &part[start..];
    text.push_str(part);
    trim_progress(text);
}

#[derive(Clone, Copy)]
struct FileIdentity {
    path_hash: u64,
    device: u64,
    inode: u64,
}

struct Scan {
    messages: Vec<Message>,
    offset: u64,
    text_offset: usize,
    line_hash: Option<u64>,
    has_more: bool,
    awaiting_user_since_ms: Option<i64>,
    schedule_run: Option<String>,
    claude_final: Option<(String, u64)>,
}

/// How long a transient error waits for its continuation before it is shown;
/// the Claude mod's longest pause is 2 minutes.
const CONTINUATION_WAIT_MS: i64 = 150_000;

fn waited_out(error: &Value) -> bool {
    error["timestamp"]
        .as_str()
        .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
        .is_none_or(|stamp| {
            chrono::Utc::now().timestamp_millis() - stamp.timestamp_millis() >= CONTINUATION_WAIT_MS
        })
}

/// Reads a file from an offset without moving the reader that owns it.
struct ReadAt<'a> {
    file: &'a File,
    offset: u64,
}

impl Read for ReadAt<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let read = self.file.read_at(buf, self.offset)?;
        self.offset += read as u64;
        Ok(read)
    }
}

/// Whether the conversation went on past a transient error with Vendetta's
/// continuation (true) or anything else (false); None while nothing followed.
fn continued(file: &File, provider: &Kit, offset: u64, end: u64) -> Result<Option<bool>> {
    let limit = end.min(offset.saturating_add(MAX_SCAN_BYTES));
    let mut reader = BufReader::new(ReadAt { file, offset }.take(limit.saturating_sub(offset)));
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if count == 0 || !line.ends_with(b"\n") {
            return Ok((limit < end).then_some(false));
        }
        let Ok(value) = serde_json::from_slice::<Value>(&line) else {
            return Ok(Some(false));
        };
        if provider.is_continuation(&value) {
            return Ok(Some(true));
        }
        if matches!(value["type"].as_str(), Some("user" | "assistant")) {
            return Ok(Some(false));
        }
    }
}

/// How long a final with `vendetta://` links waits for its integration's
/// check, which takes at most 3 s, before it is shown as it is.
const LINKS_WAIT_MS: i64 = 5_000;

/// A final reply whose links its integration checks before the turn ends.
/// A final whose harness marks a turn's true end waits for that mark; one
/// whose harness does not, only while it links `vendetta://`.
fn sent_back_maybe(provider: &Kit, value: &Value) -> bool {
    provider.checks_links()
        && provider.is_final_record(value)
        && (provider.marks_turn_end()
            || [&value["message"]["content"], &value["content"]]
                .iter()
                .any(|content| {
                    content
                        .to_string()
                        .to_ascii_lowercase()
                        .contains("vendetta://")
                }))
}

/// When a record was written: its `timestamp`, or agy's `created_at`.
fn stamp(value: &Value) -> Option<&str> {
    value["timestamp"]
        .as_str()
        .or_else(|| value["created_at"].as_str())
}

fn links_waited_out(value: &Value) -> bool {
    stamp(value)
        .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
        .is_none_or(|stamp| {
            chrono::Utc::now().timestamp_millis() - stamp.timestamp_millis() >= LINKS_WAIT_MS
        })
}

/// Whether the conversation record after `offset` sends the final before it
/// back for its links: `None` while none has been written yet.
fn links_continued(file: &File, provider: &Kit, offset: u64, end: u64) -> Result<Option<bool>> {
    let limit = end.min(offset.saturating_add(MAX_SCAN_BYTES));
    let mut reader = BufReader::new(ReadAt { file, offset }.take(limit.saturating_sub(offset)));
    let mut line = Vec::new();
    loop {
        line.clear();
        let count = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if count == 0 || !line.ends_with(b"\n") {
            return Ok((limit < end).then_some(false));
        }
        let Ok(value) = serde_json::from_slice::<Value>(&line) else {
            return Ok(Some(false));
        };
        if provider.is_links_continuation(&value) {
            return Ok(Some(true));
        }
        if provider.is_turn_end_record(&value)
            || matches!(
                value["type"].as_str(),
                Some("user" | "assistant" | "message")
            )
            || provider.is_user_input(&value)
            || provider.is_final_record(&value)
        {
            return Ok(Some(false));
        }
    }
}

fn baseline(file: &mut File, len: u64, provider: &Kit) -> Result<Scan> {
    Ok(Scan {
        messages: Vec::new(),
        offset: complete_end(file, len)?,
        text_offset: 0,
        line_hash: None,
        has_more: false,
        awaiting_user_since_ms: None,
        schedule_run: baseline_run(file, len, provider)?,
        claude_final: None,
    })
}

fn scan(
    file: &mut File,
    cursor: &Cursor,
    provider: &Kit,
    len: u64,
    blob_root: Option<&Path>,
    path: &Path,
) -> Result<Option<Scan>> {
    file.seek(SeekFrom::Start(cursor.offset))?;
    // Snapshot the length so an active writer cannot make one call unbounded.
    // A single record may exceed the scan budget, but never the record bound.
    let mut reader = BufReader::new(file.take(len.saturating_sub(cursor.offset)));
    let mut line = Vec::new();
    let mut result = Scan {
        messages: Vec::new(),
        offset: cursor.offset,
        text_offset: cursor.text_offset,
        line_hash: cursor.line_hash,
        has_more: false,
        awaiting_user_since_ms: cursor.awaiting_user_since_ms,
        schedule_run: cursor.schedule_run.clone(),
        claude_final: cursor.claude_final.clone(),
    };
    let mut text_bytes = 0;
    let mut image_bytes = 0;
    while result.offset < len {
        if result.offset - cursor.offset >= MAX_SCAN_BYTES
            || result.messages.len() >= MAX_MESSAGES
            || text_bytes >= MAX_TEXT_BYTES
            || image_bytes >= MAX_BATCH_IMAGE_BYTES
        {
            result.has_more = true;
            break;
        }
        line.clear();
        let count = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)?;
        if count > MAX_LINE_BYTES {
            // Never parsed: past the bound it is skipped whole, and said, so the
            // records after it still reach the owner.
            ensure!(
                result.text_offset == 0,
                "Invalid message continuation cursor"
            );
            let Some(rest) = skip_line(&mut reader)? else {
                // Not committed yet: keep its byte offset until it is.
                return Ok(Some(result));
            };
            result.messages.push(unreadable_record(
                result.offset,
                "a transcript record over 16 MiB was skipped",
                result.schedule_run.clone(),
            ));
            result.offset += (count + rest) as u64;
            continue;
        }
        if !line.ends_with(b"\n") {
            // A writer has not committed this record yet. Keep its byte offset.
            return Ok(if result.line_hash.is_some() {
                None
            } else {
                Some(result)
            });
        }
        let line_hash = hash_bytes(&line);
        if result
            .line_hash
            .is_some_and(|expected| expected != line_hash)
        {
            return Ok(None);
        }
        let value = serde_json::from_slice::<Value>(&line).ok();
        provider.validate_record(value.as_ref(), &cursor.session_id)?;
        if let Some(value) = &value
            && let Some(uuid) = provider.final_uuid(value)
            && let Some((id, digest)) = &result.claude_final
            && uuid == id
        {
            ensure!(
                *digest == line_hash,
                "Claude final UUID was reused with different content"
            );
            result.offset += count as u64;
            continue;
        }
        match value.as_ref() {
            Some(value) => {
                if let Some(key) = run_boundary(provider, value) {
                    result.schedule_run = key;
                }
            }
            None => result.schedule_run = None,
        }
        if let Some(since) = result.awaiting_user_since_ms {
            let user = value.as_ref().is_some_and(|value| {
                provider.is_user_input(value)
                    && stamp(value)
                        .and_then(|timestamp| chrono::DateTime::parse_from_rfc3339(timestamp).ok())
                        .is_some_and(|timestamp| timestamp.timestamp_millis() >= since)
            });
            if user {
                result.awaiting_user_since_ms = None;
            }
            result.offset += count as u64;
            continue;
        }
        if let Some(value) = &value
            && provider.is_transient_error(value)
        {
            let next = result.offset + count as u64;
            match continued(reader.get_ref().get_ref(), provider, next, len)? {
                // The agent was continued past it; its reply follows.
                Some(true) => {
                    result.offset = next;
                    continue;
                }
                // Wait for the continuation; an error nothing retries is shown.
                None if !waited_out(value) => break,
                _ => {}
            }
        }
        // A final its integration may send back for broken links waits to hear.
        if let Some(value) = &value
            && sent_back_maybe(provider, value)
        {
            let next = result.offset + count as u64;
            match links_continued(reader.get_ref().get_ref(), provider, next, len)? {
                // Sent back: the reply that fixes it follows.
                Some(true) => {
                    result.offset = next;
                    continue;
                }
                None if !links_waited_out(value) => break,
                _ => {}
            }
        }
        if let Some(value) = &value
            && provider.is_tool_result(value)
            && reads_owner_upload(
                provider,
                path,
                result.offset,
                value,
                &vendetta_protocol::notifications_directory(),
            )
        {
            // The owner sent this image; showing it back to them is only noise.
            result.offset += count as u64;
            continue;
        }
        let parsed = match parse_message(
            provider,
            value.as_ref(),
            result.offset,
            line_hash,
            blob_root,
            result
                .text_offset
                .saturating_add(MAX_TEXT_BYTES - text_bytes),
        ) {
            Ok(parsed) => parsed,
            // A record its provider cannot read is said once in its place and passed,
            // never holding back the replies after it.
            Err(error) if error.downcast_ref::<crate::NotYet>().is_some() => return Err(error),
            Err(_) if result.text_offset == 0 => {
                let tool = value
                    .as_ref()
                    .is_some_and(|value| provider.is_tool_result(value));
                result.messages.push(unreadable_record(
                    result.offset,
                    if tool {
                        "a tool's images could not be read"
                    } else {
                        "a reply could not be read"
                    },
                    result.schedule_run.clone(),
                ));
                result.offset += count as u64;
                result.line_hash = None;
                continue;
            }
            Err(error) => return Err(error),
        };
        if let Some(ParsedMessage { message, is_final }) = parsed {
            let message_len = message.text.len();
            ensure!(
                (result.text_offset < message_len || (message_len == 0 && result.text_offset == 0))
                    && message.text.is_char_boundary(result.text_offset),
                "Invalid message continuation cursor"
            );
            if result.text_offset == 0
                && text_bytes > 0
                && message_len > MAX_TEXT_BYTES - text_bytes
            {
                result.has_more = true;
                break;
            }
            let message_image_bytes: usize =
                message.images.iter().map(|image| image.data.len()).sum();
            if message_image_bytes > MAX_BATCH_IMAGE_BYTES - image_bytes {
                result.has_more = true;
                break;
            }
            let mut end = message_len.min(result.text_offset + MAX_TEXT_BYTES - text_bytes);
            while !message.text.is_char_boundary(end) {
                end -= 1;
            }
            if end == result.text_offset && message_len != 0 {
                result.has_more = true;
                break;
            }
            let final_reference = if is_final && end == message_len {
                let mut reference = FinalReference {
                    provider: provider.to_string(),
                    session_id: cursor.session_id.clone(),
                    conversation: cursor.conversation.clone(),
                    path: path.to_owned(),
                    record_id: message.id.clone(),
                    digest: String::new(),
                    offset: result.offset,
                    device: cursor.device,
                    inode: cursor.inode,
                    sandbox: None,
                    peer: None,
                    worker: None,
                };
                reference.digest = record_digest(&reference, &line);
                Some(reference)
            } else {
                None
            };
            let fragmented = result.text_offset != 0 || end < message_len;
            let id = if fragmented {
                format!(
                    "vendetta-part:{}:{}",
                    URL_SAFE_NO_PAD.encode(message.id.as_bytes()),
                    result.text_offset
                )
            } else {
                message.id
            };
            let text = if fragmented {
                message.text[result.text_offset..end].to_owned()
            } else {
                message.text
            };
            text_bytes += text.len();
            image_bytes += message_image_bytes;
            result.messages.push(Message {
                id,
                text,
                images: message.images,
                image_refs: message.image_refs,
                final_reference,
                schedule_run: result.schedule_run.clone(),
            });
            if end < message_len {
                result.text_offset = end;
                result.line_hash = Some(line_hash);
                result.has_more = true;
                break;
            }
            if is_final {
                result.schedule_run = None;
                if let Some(uuid) = value.as_ref().and_then(|value| provider.final_uuid(value)) {
                    result.claude_final = Some((uuid.to_owned(), line_hash));
                }
            }
        } else {
            ensure!(
                result.text_offset == 0,
                "Invalid message continuation cursor"
            );
        }
        result.offset += count as u64;
        result.text_offset = 0;
        result.line_hash = None;
    }
    Ok(Some(result))
}

/// How far before a tool result its call is looked for.
const CALL_LOOKBACK_BYTES: u64 = 4 * 1024 * 1024;

/// Whether a tool result answers a call that read one of the owner's own
/// uploads, which a plugin keeps beside its checkpoint as a `*.media` folder.
/// The call is found by ID in a bounded window before the result; one that
/// cannot be found counts as not an upload.
fn reads_owner_upload(
    provider: &Kit,
    path: &Path,
    offset: u64,
    value: &Value,
    notifications: &Path,
) -> bool {
    let ids = provider.result_ids(value);
    if ids.is_empty() {
        return false;
    }
    let start = offset.saturating_sub(CALL_LOOKBACK_BYTES);
    let mut window = Vec::new();
    let read = File::open(path).and_then(|mut file| {
        file.seek(SeekFrom::Start(start))?;
        file.take(offset - start).read_to_end(&mut window)
    });
    if read.is_err() {
        return false;
    }
    // A window that starts mid-record drops its first, partial line.
    let lines = window.split(|byte| *byte == b'\n');
    let lines: Vec<&[u8]> = if start == 0 {
        lines.collect()
    } else {
        lines.skip(1).collect()
    };
    for line in lines.into_iter().rev() {
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let calls = provider.call_inputs(&record);
        if let Some((_, input)) = calls.iter().find(|(id, _)| ids.contains(id)) {
            return ["file_path", "path"]
                .iter()
                .filter_map(|key| input[*key].as_str())
                .any(|file| owner_upload(file, notifications));
        }
    }
    false
}

fn owner_upload(file: &str, notifications: &Path) -> bool {
    let Ok(file) = fs::canonicalize(file) else {
        return false;
    };
    let Some(folder) = file.parent() else {
        return false;
    };
    let named = folder
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(vendetta_protocol::is_media_folder);
    named
        && folder
            .parent()
            .zip(fs::canonicalize(notifications).ok())
            .is_some_and(|(parent, state)| parent == state)
}

// Tool-result images share cursor delivery, but never final-answer references.
struct ParsedMessage {
    message: Message,
    is_final: bool,
}

fn parse_message(
    provider: &Kit,
    value: Option<&Value>,
    line_start: u64,
    line_hash: u64,
    blob_root: Option<&Path>,
    text_end: usize,
) -> Result<Option<ParsedMessage>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let context = ParseContext {
        line_start,
        line_hash,
        blob_root,
        text_end,
    };
    let is_tool_image = provider.is_tool_result(value);
    let mut message = if is_tool_image {
        provider.parse_tool_images(value, &context)?
    } else {
        provider.parse_final(value, &context)?
    };
    if let Some(message) = &mut message
        && !is_tool_image
        && message.text.len() <= text_end
    {
        // Preserve Markdown context across cursor fragments. Only an accepted final
        // message can provide references, and only its last fragment emits them.
        message.image_refs = attach_images(&mut message.text);
    }
    Ok(message.map(|message| ParsedMessage {
        message,
        is_final: !is_tool_image,
    }))
}

/// What stands in for a record that cannot be read: one line saying so, under an id of
/// its place in the transcript, so a reread never says it twice.
fn unreadable_record(offset: u64, what: &str, schedule_run: Option<String>) -> Message {
    Message {
        id: format!("vendetta-unreadable:{offset}"),
        text: format!("_Here {what}; see it in the agent's terminal._"),
        images: Vec::new(),
        image_refs: Vec::new(),
        final_reference: None,
        schedule_run,
    }
}

/// Consume the rest of an over-long record up to and including its newline, in bounded
/// chunks; `None` when the file ends first (the record is still being written).
fn skip_line(reader: &mut impl BufRead) -> Result<Option<usize>> {
    let mut skipped = 0;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(None);
        }
        if let Some(at) = buffer.iter().position(|byte| *byte == b'\n') {
            reader.consume(at + 1);
            return Ok(Some(skipped + at + 1));
        }
        let len = buffer.len();
        reader.consume(len);
        skipped += len;
    }
}

/// A final reply's images: past the bound, or with a malformed reference, it still reaches
/// the owner with the images it can attach, its text saying how many it left out. Refused,
/// it would hold back every later reply of its agent, whose cursor could never pass it.
fn attach_images(text: &mut String) -> Vec<String> {
    let (references, left_out) = vendetta_media::image_references_within(text);
    crate::note_images_left_out(text, left_out, 0);
    references
}

fn complete_end(file: &mut File, len: u64) -> Result<u64> {
    let lower = len.saturating_sub(MAX_LINE_BYTES as u64);
    let mut end = len;
    let mut buffer = [0u8; 8192];
    while end > lower {
        let start = lower.max(end.saturating_sub(buffer.len() as u64));
        let slice = &mut buffer[..(end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(slice)?;
        if let Some(position) = slice.iter().rposition(|byte| *byte == b'\n') {
            return Ok(start + position as u64 + 1);
        }
        end = start;
    }
    ensure!(
        lower == 0,
        "Transcript record exceeds the 16 MiB safety limit"
    );
    Ok(0)
}

fn anchor(file: &mut File, offset: u64) -> Result<Option<u64>> {
    if offset == 0 {
        return Ok(Some(hash_bytes(&[])));
    }
    let start = complete_end(file, offset - 1)?;
    file.seek(SeekFrom::Start(start))?;
    let mut line = Vec::new();
    file.take(offset - start).read_to_end(&mut line)?;
    if line.len() as u64 != offset - start || !line.ends_with(b"\n") {
        return Ok(None);
    }
    // Hash the last complete record, not OMP's mutable leading title slot.
    Ok(Some(hash_bytes(&line)))
}

fn encode_cursor(cursor: &Cursor) -> Result<String> {
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(cursor)?);
    ensure!(
        encoded.len() <= MAX_CURSOR_BYTES,
        "Cursor exceeds bounded size"
    );
    Ok(encoded)
}

fn decode_cursor(provider: &Kit, value: &str) -> Result<Cursor> {
    ensure!(
        !value.is_empty() && value.len() <= MAX_CURSOR_BYTES,
        "Cursor is empty or too large"
    );
    let bytes = URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| anyhow::anyhow!("Invalid cursor encoding"))?;
    let cursor: Cursor =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Invalid cursor"))?;
    ensure!(cursor.v == 2, "Unsupported cursor version");
    ensure!(
        (cursor.text_offset == 0) == cursor.line_hash.is_none(),
        "Invalid message continuation cursor"
    );
    ensure!(
        cursor.awaiting_user_since_ms.is_none()
            || ((provider.capabilities.defers_baseline || provider.capabilities.reads_since_start)
                && cursor.text_offset == 0
                && cursor.awaiting_user_since_ms.is_some_and(|since| since > 0)),
        "Invalid deferred transcript baseline"
    );
    ensure!(
        cursor
            .claude_final
            .as_ref()
            .is_none_or(|(id, _)| provider.capabilities.repeats_finals
                && !id.is_empty()
                && id.len() <= MAX_MESSAGE_ID_BYTES),
        "Invalid Claude final cursor identity"
    );
    Ok(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vendetta_protocol::Declaration;

    /// A harness whose tool calls are `{"call": {"id", "input"}}` and whose
    /// results are `{"result": id}`.
    struct Calls;

    impl crate::Plugin for Calls {
        fn id(&self) -> &'static str {
            "claude"
        }
        fn declaration(&self) -> Declaration {
            serde_json::from_value(json!({
                "id": "calls", "name": "Calls",
                "icon": {"glyph": "C", "fallback": "Calls", "color": "#000000"},
                "capabilities": ["transcripts"], "detect": {"names": ["calls"]},
            }))
            .unwrap()
        }
        fn result_ids<'v>(&self, value: &'v Value) -> Vec<&'v str> {
            value["result"].as_str().into_iter().collect()
        }
        fn call_inputs<'v>(&self, value: &'v Value) -> Vec<(&'v str, &'v Value)> {
            value["call"]["id"]
                .as_str()
                .map(|id| (id, &value["call"]["input"]))
                .into_iter()
                .collect()
        }
        /// `{"id", "final"}` is a final reply; `{"broken": true}` one it cannot read.
        fn parse_final(
            &self,
            value: &Value,
            _context: &crate::ParseContext<'_>,
        ) -> Result<Option<Message>> {
            ensure!(value["broken"] != true, "This reply cannot be parsed");
            Ok(value["final"].as_str().map(|text| Message {
                id: value["id"].as_str().unwrap().to_owned(),
                text: text.to_owned(),
                images: Vec::new(),
                image_refs: Vec::new(),
                final_reference: None,
                schedule_run: None,
            }))
        }
    }

    fn cursor_at(scan: Option<&Scan>) -> Cursor {
        Cursor {
            v: 2,
            conversation: "c".into(),
            provider: "claude".into(),
            session_id: "s".into(),
            path_hash: 0,
            device: 0,
            inode: 0,
            offset: scan.map_or(0, |scan| scan.offset),
            anchor: 0,
            text_offset: scan.map_or(0, |scan| scan.text_offset),
            line_hash: scan.and_then(|scan| scan.line_hash),
            awaiting_user_since_ms: None,
            schedule_run: None,
            claude_final: None,
        }
    }

    /// One scan of `records` from `cursor`, as `read` makes it.
    fn scan_records(path: &Path, cursor: &Cursor) -> Scan {
        let mut file = File::open(path).unwrap();
        let len = file.metadata().unwrap().len();
        scan(&mut file, cursor, &kit(), len, None, path)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn records_that_cannot_be_read_are_said_in_their_place_and_never_stop_the_replies_after_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let huge = format!("{{\"pad\":\"{}\"}}\n", "a".repeat(MAX_LINE_BYTES));
        let records = format!(
            "{}\n{}\n{huge}{}\n",
            json!({"id": "a", "final": "first"}),
            json!({"broken": true}),
            json!({"id": "b", "final": "after"})
        );
        fs::write(&path, &records).unwrap();
        // The skipped record spends the scan budget; the next read goes on after it.
        let first = scan_records(&path, &cursor_at(None));
        assert!(first.has_more);
        let scan = scan_records(&path, &cursor_at(Some(&first)));
        assert!(!scan.has_more);
        let mut messages = first.messages;
        messages.extend(scan.messages.iter().cloned());
        let texts: Vec<&str> = messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "first",
                "_Here a reply could not be read; see it in the agent's terminal._",
                "_Here a transcript record over 16 MiB was skipped; see it in the agent's terminal._",
                "after"
            ]
        );
        assert_eq!(scan.offset, records.len() as u64);
        // Its place names it: read again, it is the same message.
        assert!(messages[1].id.starts_with("vendetta-unreadable:"));
        assert_ne!(messages[1].id, messages[2].id);
    }

    #[test]
    fn an_over_long_record_still_being_written_waits_where_it_starts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let first = format!("{}\n", json!({"id": "a", "final": "first"}));
        fs::write(
            &path,
            format!("{first}{{\"pad\":\"{}", "a".repeat(MAX_LINE_BYTES + 8)),
        )
        .unwrap();
        let scan = scan_records(&path, &cursor_at(None));
        assert_eq!(scan.messages.len(), 1);
        assert_eq!(scan.offset, first.len() as u64);
    }

    #[test]
    fn a_reply_past_the_batch_text_bound_is_read_in_parts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let long = "é".repeat(200 * 1024);
        fs::write(
            &path,
            format!(
                "{}\n{}\n",
                json!({"id": "long", "final": long}),
                json!({"id": "b", "final": "after"})
            ),
        )
        .unwrap();
        let mut cursor = cursor_at(None);
        let mut text = String::new();
        let mut after = false;
        for _ in 0..4 {
            let scan = scan_records(&path, &cursor);
            for message in &scan.messages {
                assert!(message.text.len() <= MAX_TEXT_BYTES);
                if message.text == "after" {
                    after = true;
                } else {
                    text.push_str(&message.text);
                }
            }
            cursor = cursor_at(Some(&scan));
            if !scan.has_more {
                break;
            }
        }
        assert_eq!(text, long);
        assert!(after);
    }

    fn kit() -> Kit {
        super::super::Served::new(&Calls).kit
    }

    #[test]
    fn images_read_back_from_owner_uploads_are_recognized_by_their_call() {
        let dir = tempfile::tempdir().unwrap();
        let notifications = dir.path().join("notifications");
        let media = notifications.join("chats-owner.media");
        fs::create_dir_all(&media).unwrap();
        let upload = media.join("image-1.jpg");
        let other = dir.path().join("chart.png");
        fs::write(&upload, b"x").unwrap();
        fs::write(&other, b"x").unwrap();
        let transcript = dir.path().join("t.jsonl");
        let mut text = String::new();
        for (id, file) in [("own", &upload), ("other", &other)] {
            text += &format!(
                "{}\n",
                json!({"call": {"id": id, "input": {"file_path": file}}})
            );
        }
        fs::write(&transcript, &text).unwrap();
        let offset = text.len() as u64;
        let kit = kit();
        let reads = |id: &str, notifications: &Path| {
            reads_owner_upload(
                &kit,
                &transcript,
                offset,
                &json!({"result": id}),
                notifications,
            )
        };
        assert!(reads("own", &notifications));
        assert!(!reads("other", &notifications));
        assert!(!reads("missing", &notifications));
        // A folder that only looks like an upload folder elsewhere is not one.
        assert!(!reads("own", dir.path()));
        // A `path` input reads the upload too.
        let paths = dir.path().join("paths.jsonl");
        fs::write(
            &paths,
            format!(
                "{}\n",
                json!({"call": {"id": "c1", "input": {"path": upload}}})
            ),
        )
        .unwrap();
        let end = fs::metadata(&paths).unwrap().len();
        assert!(reads_owner_upload(
            &kit,
            &paths,
            end,
            &json!({"result": "c1"}),
            &notifications
        ));
    }

    #[test]
    fn a_reply_with_more_images_than_it_may_attach_is_read_with_ten_and_says_so() {
        let mut text: String = (0..12)
            .map(|n| format!("![shot {n}](/tmp/shot{n}.png)\n"))
            .collect();
        let attached = attach_images(&mut text);
        assert_eq!(attached.len(), 10);
        assert!(
            text.ends_with("_2 images not attached: a reply attaches at most ten._"),
            "{text}"
        );
        let mut plain = String::from("![one](/tmp/one.png)");
        assert_eq!(attach_images(&mut plain), ["/tmp/one.png"]);
        assert_eq!(plain, "![one](/tmp/one.png)");
    }

    #[test]
    fn progress_quotes_all_reasoning_lines_without_absorbing_commentary() {
        let mut text = String::new();
        append_progress_reasoning(&mut text, "First line\n\n**Second paragraph**\n");
        append_progress_suffix(&mut text, "\n\nVisible commentary");
        assert_eq!(
            text,
            "\n\n> First line\n> \n> **Second paragraph**\n> \n\nVisible commentary"
        );
    }

    #[test]
    fn progress_quote_tail_stays_bounded_with_unicode_and_many_lines() {
        for part in [
            format!("{}newest", "界".repeat(MAX_PROGRESS_TEXT_BYTES)),
            format!("{}newest", "界\n".repeat(MAX_PROGRESS_TEXT_BYTES)),
        ] {
            let mut text = String::from("Earlier commentary");
            append_progress_reasoning(&mut text, &part);
            assert!(text.starts_with("\n\n> "));
            assert!(text.ends_with("newest"));
            assert!(text.len() <= MAX_PROGRESS_TEXT_BYTES);
            assert!(!text.contains("Earlier"));
            for line in text.trim_start_matches('\n').split('\n') {
                assert!(line.starts_with("> "));
            }
        }
    }
}
