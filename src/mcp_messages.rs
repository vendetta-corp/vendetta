//! Completed transcript replies and the images they carry.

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

use crate::providers;
pub(crate) use muxscope_protocol::{
    FinalReference, MAX_CURSOR_BYTES, MAX_MESSAGE_ID_BYTES, MAX_PROGRESS_TEXT_BYTES, MessageImage,
    ProgressContent, trim_progress,
};
use muxscope_protocol::{Provider, THINKING};

pub(crate) const MAX_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MESSAGES: usize = 64;
const MAX_TEXT_BYTES: usize = 256 * 1024;
pub(crate) const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_IMAGE_BASE64_BYTES: usize = MAX_IMAGE_BYTES.div_ceil(3) * 4;
pub(crate) const MAX_IMAGES: usize = 10;
// A full ten-image record must fit, but 64 records must not accumulate 5 GiB.
const MAX_BATCH_IMAGE_BYTES: usize = MAX_IMAGE_BASE64_BYTES * MAX_IMAGES;
pub(crate) const NOFOLLOW: i32 = libc::O_NOFOLLOW;
pub(crate) const NONBLOCK: i32 = libc::O_NONBLOCK;
pub(crate) const DIRECTORY: i32 = libc::O_DIRECTORY;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Message {
    pub id: String,
    pub text: String,
    pub images: Vec<MessageImage>,
    pub image_refs: Vec<String>,
    pub final_reference: Option<FinalReference>,
    pub reminder_key: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct ReadResult {
    pub cursor: String,
    pub messages: Vec<Message>,
    pub supported: bool,
    pub has_more: bool,
    pub reset: bool,
    pub path: Option<PathBuf>,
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
    reminder_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude_final: Option<(String, u64)>,
}

const MAX_FINAL_TEXT_BYTES: usize = 1024 * 1024;

fn record_digest(reference: &FinalReference, line: &[u8]) -> String {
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
pub(crate) fn read_final(reference: &FinalReference) -> Result<String> {
    reference.validate()?;
    let provider = Provider::parse(&reference.provider).context("Unsupported final provider")?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(&reference.path)
        .context("Exact final transcript is unavailable")?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.dev() == reference.device
            && (providers::rewrites_transcripts(provider) || metadata.ino() == reference.inode),
        "Final transcript identity changed"
    );
    ensure!(
        providers::session_metadata_file(&mut file, provider, &reference.session_id).is_some(),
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
        providers::validate_record(provider, Some(&value), &reference.session_id)?;
        let id = providers::record_id(provider, &value)
            .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
            .map(str::to_owned)
            .unwrap_or_else(|| providers::fallback_id(provider, offset, hash_bytes(&line)));
        if id == reference.record_id {
            ensure!(found.is_none(), "Final record is ambiguous");
            ensure!(
                (providers::rewrites_transcripts(provider) || offset == reference.offset)
                    && record_digest(reference, &line) == reference.digest,
                "Final record changed"
            );
            let (content, text_type) = providers::final_text_blocks(provider, &value);
            let text_bytes: usize = content
                .as_array()
                .into_iter()
                .flatten()
                .filter(|block| block["type"] == text_type)
                .filter_map(|block| block["text"].as_str())
                .map(str::len)
                .sum();
            ensure!(
                text_bytes > 0 && text_bytes <= MAX_FINAL_TEXT_BYTES,
                "Full final text exceeds the speech reference limit or is empty"
            );
            // A zero text end suppresses image/blob resolution. Only the
            // existing final-only parsers can supply speech text.
            let message = providers::parse_final(
                provider,
                &value,
                &providers::ParseContext {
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
            && providers::session_metadata_file(&mut file, provider, &reference.session_id)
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

/// One user prompt or final assistant reply from a transcript.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct HistoryEntry {
    pub owner: bool,
    pub text: String,
    pub ts_ms: i64,
    /// Stable for the same record, so repeated reads identify it.
    pub key: u64,
    /// The agent's text between steps, not a final reply.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub response: bool,
    /// The agent's readable thinking, a response of its own.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub thinking: bool,
    /// A final reply's reference anchor, over all its text before any
    /// truncation, as its live copy has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

/// What history includes besides prompts and final replies.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HistoryContent {
    /// The agent's text between steps.
    pub responses: bool,
    /// Readable thinking: OMP/Claude thinking text and Codex reasoning summaries.
    pub reasoning: bool,
}

/// The newest user prompts and exact final replies, oldest first. Records that do
/// not validate as this conversation's are skipped; tool text never appears.
pub(crate) fn history(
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
        },
    )
}

/// [`history`] with the chosen content.
pub(crate) fn history_of(
    provider: &str,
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
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    content: HistoryContent,
    windows: &[u64],
) -> Result<Option<Vec<HistoryEntry>>> {
    let Some(provider) = Provider::parse(provider).filter(|p| providers::supports_transcripts(*p))
    else {
        return Ok(None);
    };
    ensure!(
        !session_id.is_empty(),
        "Transcript requires an exact session ID"
    );
    let limit = limit.clamp(1, MAX_HISTORY_ENTRIES);
    let Some(path) = crate::providers::resolve_session_file(provider, session_id, hint)? else {
        return Ok(Some(Vec::new()));
    };
    let mut file = File::open(&path).context("Exact transcript is temporarily unavailable")?;
    let header = providers::session_metadata_file(&mut file, provider, session_id)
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

/// A conversation's newest prompts, replies, and in-between text, as of its
/// transcript's size and modification time.
#[derive(Clone, Debug)]
pub(crate) struct Peek {
    path: PathBuf,
    len: u64,
    modified: Option<std::time::SystemTime>,
    pub messages: Vec<HistoryEntry>,
}

/// The newest few messages of an exact transcript, reusing `cached` while the
/// file is unchanged. `None` for providers without transcripts.
pub(crate) fn peek(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    cached: Option<&Peek>,
) -> Result<Option<Peek>> {
    let Some(parsed) = Provider::parse(provider).filter(|p| providers::supports_transcripts(*p))
    else {
        return Ok(None);
    };
    if session_id.is_empty() {
        return Ok(None);
    }
    // A found transcript is the hint from then on, so it is never searched for again.
    let hint = cached.map(|peek| peek.path.as_path()).or(hint);
    let Some(path) = crate::providers::resolve_session_file(parsed, session_id, hint)? else {
        return Ok(None);
    };
    let metadata = fs::metadata(&path)?;
    let (len, modified) = (metadata.len(), metadata.modified().ok());
    if let Some(peek) =
        cached.filter(|peek| peek.path == path && peek.len == len && peek.modified == modified)
    {
        return Ok(Some(peek.clone()));
    }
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
    Ok(Some(Peek {
        path,
        len,
        modified,
        messages,
    }))
}

fn scan_history(
    file: &mut File,
    provider: Provider,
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
        if providers::validate_record(provider, Some(&value), session_id).is_err() {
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
        } else if providers::is_final_record(provider, &value)
            && !(providers::is_transient_error(provider, &value)
                && continued(reader.get_ref().get_ref(), provider, offset, end)? == Some(true))
        {
            let context = providers::ParseContext {
                line_start,
                line_hash: key,
                blob_root: None,
                text_end: usize::MAX,
            };
            providers::parse_final(provider, &value, &context)?
                .map(|message| message.text)
                .filter(|text| !text.trim().is_empty())
                .map(|text| HistoryEntry {
                    owner: false,
                    anchor: Some(muxscope_protocol::reference::reply_anchor(&text)),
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
fn history_thinking(provider: Provider, value: &Value) -> Vec<String> {
    let Some(blocks) = providers::progress_blocks(provider, value) else {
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
fn history_response(provider: Provider, value: &Value) -> Option<String> {
    let blocks = providers::progress_blocks(provider, value)?;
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
fn history_prompt(provider: Provider, value: &Value) -> Option<String> {
    // Codex logs each prompt twice; the event is the one without injected context.
    if provider == Provider::Codex && value["type"] != "event_msg" {
        return None;
    }
    let content = providers::reminder_content(provider, value)?;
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
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
) -> Result<String> {
    let since = chrono::Utc::now().timestamp_millis();
    match read(provider, session_id, conversation, hint, None) {
        Ok(result) => Ok(result.cursor),
        Err(error) if missing_file(&error) => match Provider::parse(provider) {
            Some(provider) if providers::defers_baseline(provider) => {
                deferred_cursor(provider, session_id, conversation, since)
            }
            _ => Err(error),
        },
        Err(error) => Err(error),
    }
}

fn deferred_cursor(
    provider: Provider,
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
        reminder_key: None,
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
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    supplied_cursor: Option<&str>,
) -> Result<ReadResult> {
    let Some(provider) = Provider::parse(provider).filter(|p| providers::supports_transcripts(*p))
    else {
        return Ok(ReadResult {
            cursor: String::new(),
            messages: Vec::new(),
            supported: false,
            has_more: false,
            reset: false,
            path: None,
        });
    };
    ensure!(
        !session_id.is_empty(),
        "Transcript requires an exact session ID"
    );
    ensure!(
        !conversation.is_empty(),
        "Transcript requires a conversation key"
    );
    let supplied = supplied_cursor.map(decode_cursor).transpose()?;
    if let Some(cursor) = &supplied {
        ensure!(
            cursor.conversation == conversation
                && cursor.provider == provider
                && cursor.session_id == session_id,
            "Cursor belongs to another conversation"
        );
    }
    // OMP and Claude announce a session before writing its transcript.
    let initial_deferred_baseline = (providers::defers_baseline(provider) && supplied.is_none())
        .then(|| chrono::Utc::now().timestamp_millis());
    let source = (|| -> Result<_> {
        let path = crate::providers::resolve_session_file(provider, session_id, hint)?.ok_or_else(
            || {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Exact transcript is temporarily unavailable",
                )
            },
        )?;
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
                supported: true,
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
                supported: true,
                has_more: false,
                reset: false,
                path: None,
            });
        }
        Err(error) => return Err(error),
    };
    let header = providers::session_metadata_file(&mut file, provider, session_id)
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
    let blob_root = providers::blob_root(provider, &path, &header.1);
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
                providers::recover_offset(provider, &mut file, current_len, previous.anchor)?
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
        providers::session_metadata_file(&mut file, provider, session_id).is_some(),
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
        reminder_key: scan.reminder_key,
        claude_final: scan.claude_final,
    })?;
    Ok(ReadResult {
        cursor,
        messages: scan.messages,
        supported: true,
        has_more: scan.has_more,
        reset,
        path: Some(path),
    })
}

pub(crate) struct ProgressResult {
    pub cursor: String,
    pub text: String,
    /// The open turn's tool calls not yet answered, oldest first, or with
    /// none open its newest call, done.
    pub tools: Vec<ToolCall>,
    pub supported: bool,
    pub turn_id: Option<String>,
    pub reminder_key: Option<String>,
    pub reset: bool,
    pub path: Option<PathBuf>,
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
    reminder_key: Option<String>,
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

/// A tool call as shown: `⏺ Bash(cargo test)` is `Bash` and `cargo test`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(crate) struct ToolCall {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Its result arrived.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

/// The most tool calls a turn has open at once that progress keeps, the
/// newest, so the cursor stays within its bound.
const MAX_OPEN_CALLS: usize = 4;

/// An agent's calls in flight with its subagents', the newest few, oldest
/// first; with none open, its own last call, else its subagents'.
pub(crate) fn with_subagent_tools(own: Vec<ToolCall>, subagents: Vec<ToolCall>) -> Vec<ToolCall> {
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

pub(crate) fn read_progress(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    supplied_cursor: Option<&str>,
    from_turn_start: bool,
    content: ProgressContent,
) -> Result<ProgressResult> {
    let Some(provider) = Provider::parse(provider).filter(|p| providers::supports_transcripts(*p))
    else {
        return Ok(ProgressResult {
            cursor: String::new(),
            text: String::new(),
            tools: Vec::new(),
            supported: false,
            turn_id: None,
            reminder_key: None,
            reset: false,
            path: None,
        });
    };
    ensure!(
        !session_id.is_empty() && !conversation.is_empty(),
        "Exact progress identity required"
    );
    let previous = supplied_cursor.map(decode_progress_cursor).transpose()?;
    let path = crate::providers::resolve_session_file(provider, session_id, hint)?
        .context("Exact transcript is temporarily unavailable")?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(&path)
        .context("Exact transcript is temporarily unavailable")?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Transcript is not a regular file");
    ensure!(
        providers::session_metadata_file(&mut file, provider, session_id).is_some(),
        "Transcript header does not match this conversation"
    );
    let len = metadata.len();
    let path_hash = hash_bytes(path.as_os_str().as_bytes());
    let mut reset = false;
    let previous = match previous {
        Some(mut cursor)
            if cursor.conversation == conversation
                && cursor.provider == provider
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
                && let Some(offset) =
                    providers::recover_offset(provider, &mut file, len, cursor.anchor)?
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
                reminder_key: None,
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
                cursor.reminder_key = None;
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
        providers::session_metadata_file(&mut file, provider, session_id).is_some(),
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
        supported: true,
        turn_id: cursor.turn_id,
        reminder_key: cursor.reminder_key,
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
    provider: Provider,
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
            providers::validate_record(provider, Some(&value), &cursor.session_id)?;
            if progress_turn(provider, &value, offset, cursor) {
                turn_start = Some(offset);
            }
        } else {
            cursor.turn_id = None;
            cursor.reminder_key = None;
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
    provider: Provider,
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
            providers::validate_record(provider, Some(&value), &cursor.session_id)?;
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
            cursor.reminder_key = None;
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
// The scheduler still verifies ownership of the key before suppressing output.
fn reminder_boundary(provider: Provider, value: &Value) -> Option<Option<String>> {
    let content = providers::reminder_content(provider, value)?;
    let text = content.as_str().or_else(|| {
        content.as_array()?.iter().find_map(|block| {
            matches!(block["type"].as_str(), Some("text" | "input_text"))
                .then(|| block["text"].as_str())
                .flatten()
        })
    });
    Some(text.and_then(|text| {
        let rest = text.strip_prefix("[personal-hub-reminder ")?;
        let (key, suffix) = rest.split_once(']')?;
        (!key.is_empty()
            && key.len() <= 256
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
            && (suffix.is_empty() || suffix.starts_with('\n')))
        .then(|| key.to_owned())
    }))
}

fn baseline_reminder(file: &mut File, len: u64, provider: Provider) -> Result<Option<String>> {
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
                if let Some(next) = reminder_boundary(provider, &value) {
                    key = next;
                }
                let final_record = providers::is_final_record(provider, &value);
                if final_record {
                    key = None;
                }
            }
            Err(_) => key = None,
        }
    }
    Ok(key)
}

fn progress_turn(
    provider: Provider,
    value: &Value,
    offset: u64,
    cursor: &mut ProgressCursor,
) -> bool {
    if let Some(key) = reminder_boundary(provider, value) {
        cursor.reminder_key = key;
    }
    match providers::turn_event(provider, value, offset) {
        providers::TurnEvent::Closed => cursor.closed = true,
        providers::TurnEvent::Opened(next) if cursor.turn_id.as_ref() != Some(&next) => {
            cursor.turn_id = Some(next);
            cursor.closed = false;
            return true;
        }
        _ => {}
    }
    false
}

fn append_progress(
    provider: Provider,
    value: &Value,
    text: &mut String,
    selected: ProgressContent,
) {
    let Some(providers::ProgressBlocks {
        blocks,
        text_type,
        thinking_type,
        thinking_field,
        commentary,
    }) = providers::progress_blocks(provider, value)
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

/// Agent text without the thinking marker, so only Muxscope places it.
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
    provider: Provider,
    value: &Value,
    open: &mut Vec<PendingCall>,
    last: &mut Option<ToolCall>,
) {
    let answered = providers::answered(provider, value);
    open.retain(|call| !answered.contains(&call.id.as_str()));
    for (id, name, input) in providers::calls(provider, value) {
        let Some(id) = id.filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES) else {
            continue;
        };
        let (name, detail) = providers::tool_call(name, &tool_input(provider, input));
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

/// A tool call's input as an object where Codex sends its arguments as JSON text.
fn tool_input(provider: Provider, input: &Value) -> std::borrow::Cow<'_, Value> {
    input
        .as_str()
        .filter(|_| provider == Provider::Codex)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .filter(Value::is_object)
        .map_or(std::borrow::Cow::Borrowed(input), std::borrow::Cow::Owned)
}

fn append_tool_calls(provider: Provider, value: &Value, text: &mut String) {
    for (name, input) in providers::tool_calls(provider, value) {
        let line = providers::tool_line(name, &tool_input(provider, input));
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
    reminder_key: Option<String>,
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

/// Whether the conversation went on past a transient error with Muxscope's
/// continuation (true) or anything else (false); None while nothing followed.
fn continued(file: &File, provider: Provider, offset: u64, end: u64) -> Result<Option<bool>> {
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
        if providers::is_continuation(provider, &value) {
            return Ok(Some(true));
        }
        if matches!(value["type"].as_str(), Some("user" | "assistant")) {
            return Ok(Some(false));
        }
    }
}

fn baseline(file: &mut File, len: u64, provider: Provider) -> Result<Scan> {
    Ok(Scan {
        messages: Vec::new(),
        offset: complete_end(file, len)?,
        text_offset: 0,
        line_hash: None,
        has_more: false,
        awaiting_user_since_ms: None,
        reminder_key: baseline_reminder(file, len, provider)?,
        claude_final: None,
    })
}

fn scan(
    file: &mut File,
    cursor: &Cursor,
    provider: Provider,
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
        reminder_key: cursor.reminder_key.clone(),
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
        ensure!(
            count <= MAX_LINE_BYTES,
            "Transcript record exceeds the 16 MiB safety limit; cursor was not advanced"
        );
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
        providers::validate_record(provider, value.as_ref(), &cursor.session_id)?;
        if let Some(value) = &value
            && let Some(uuid) = providers::final_uuid(provider, value)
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
                if let Some(key) = reminder_boundary(provider, value) {
                    result.reminder_key = key;
                }
            }
            None => result.reminder_key = None,
        }
        if let Some(since) = result.awaiting_user_since_ms {
            let user = value.as_ref().is_some_and(|value| {
                providers::is_user_input(provider, value)
                    && value["timestamp"]
                        .as_str()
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
            && providers::is_transient_error(provider, value)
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
        if let Some(value) = &value
            && providers::is_tool_result(provider, value)
            && reads_owner_upload(
                provider,
                path,
                result.offset,
                value,
                &muxscope_protocol::notifications_directory(),
            )
        {
            // The owner sent this image; showing it back to them is only noise.
            result.offset += count as u64;
            continue;
        }
        if let Some(ParsedMessage { message, is_final }) = parse_message(
            provider,
            value.as_ref(),
            result.offset,
            line_hash,
            blob_root,
            result
                .text_offset
                .saturating_add(MAX_TEXT_BYTES - text_bytes),
        )? {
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
                    machine: None,
                    peer: None,
                };
                reference.digest = record_digest(&reference, &line);
                Some(reference)
            } else {
                None
            };
            let fragmented = result.text_offset != 0 || end < message_len;
            let id = if fragmented {
                format!(
                    "muxscope-part:{}:{}",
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
                reminder_key: result.reminder_key.clone(),
            });
            if end < message_len {
                result.text_offset = end;
                result.line_hash = Some(line_hash);
                result.has_more = true;
                break;
            }
            if is_final {
                result.reminder_key = None;
                if let Some(uuid) = value
                    .as_ref()
                    .and_then(|value| providers::final_uuid(provider, value))
                {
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
/// uploads, which messaging keeps beside its state as `messaging-*.media`.
/// The call is found by ID in a bounded window before the result; one that
/// cannot be found counts as not an upload.
fn reads_owner_upload(
    provider: Provider,
    path: &Path,
    offset: u64,
    value: &Value,
    notifications: &Path,
) -> bool {
    let ids = providers::result_ids(provider, value);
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
        let calls = providers::call_inputs(provider, &record);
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
        .is_some_and(|name| name.starts_with("messaging-") && name.ends_with(".media"));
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
    provider: Provider,
    value: Option<&Value>,
    line_start: u64,
    line_hash: u64,
    blob_root: Option<&Path>,
    text_end: usize,
) -> Result<Option<ParsedMessage>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let context = providers::ParseContext {
        line_start,
        line_hash,
        blob_root,
        text_end,
    };
    let is_tool_image = providers::is_tool_result(provider, value);
    let mut message = if is_tool_image {
        providers::parse_tool_images(provider, value, &context)?
    } else {
        providers::parse_final(provider, value, &context)?
    };
    if let Some(message) = &mut message
        && !is_tool_image
        && message.text.len() <= text_end
    {
        // Preserve Markdown context across cursor fragments. Only an accepted final
        // message can provide references, and only its last fragment emits them.
        message.image_refs = crate::media::image_references(&message.text)?;
    }
    Ok(message.map(|message| ParsedMessage {
        message,
        is_final: !is_tool_image,
    }))
}

pub(crate) fn same_blob_metadata(before: &fs::Metadata, after: &fs::Metadata) -> bool {
    after.is_file()
        && before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.uid() == after.uid()
        && before.mode() == after.mode()
        && before.nlink() == after.nlink()
        && before.len() == after.len()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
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

pub(crate) fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn encode_cursor(cursor: &Cursor) -> Result<String> {
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(cursor)?);
    ensure!(
        encoded.len() <= MAX_CURSOR_BYTES,
        "Cursor exceeds bounded size"
    );
    Ok(encoded)
}

fn decode_cursor(value: &str) -> Result<Cursor> {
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
            || (Provider::parse(&cursor.provider).is_some_and(providers::defers_baseline)
                && cursor.text_offset == 0
                && cursor.awaiting_user_since_ms.is_some_and(|since| since > 0)),
        "Invalid deferred transcript baseline"
    );
    ensure!(
        cursor
            .claude_final
            .as_ref()
            .is_none_or(|(id, _)| cursor.provider == Provider::Claude.as_str()
                && !id.is_empty()
                && id.len() <= MAX_MESSAGE_ID_BYTES),
        "Invalid Claude final cursor identity"
    );
    Ok(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{
        claude::parse_final as parse_claude,
        omp::{read_blob as read_omp_blob, read_image as read_omp_image},
    };
    use base64::engine::general_purpose::STANDARD;
    use serde_json::json;
    use std::io::Write;

    const CLAUDE_SESSION: &str = "977e0895-9d0d-429f-976b-2241cf573f0a";

    // Shape captured from Claude Code 2.1.226's isolated native JSONL probe.
    fn claude_record(cwd: &Path, id: &str, role: &str, stop: &str, content: Value) -> Value {
        json!({
            "parentUuid": "1bbdaa26-3210-458a-957e-5b0f01dc5790",
            "isSidechain": false, "type": role, "uuid": id,
            "timestamp": "2026-10-13T17:31:26.830Z",
            "cwd": cwd, "sessionId": CLAUDE_SESSION, "version": "2.1.226",
            "message": {"id": "msg_probe", "type": "message", "role": role,
                "content": content, "stop_reason": stop}
        })
    }

    fn claude_file(dir: &Path) -> (PathBuf, File) {
        let path = dir.join(format!("{CLAUDE_SESSION}.jsonl"));
        let mut file = File::create(&path).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"queue-operation","operation":"enqueue",
            "sessionId":CLAUDE_SESSION,"content":"PRIVATE_INPUT"})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            claude_record(dir, "user-initial", "user", "", json!("PRIVATE_INPUT"))
        )
        .unwrap();
        (path, file)
    }

    #[test]
    fn history_lists_prompts_and_finals_without_tool_text_or_wrappers() {
        let dir = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(dir.path());
        let records = [
            claude_record(
                dir.path(),
                "wrapper",
                "user",
                "",
                json!("<command-name>/clear</command-name>"),
            ),
            claude_record(
                dir.path(),
                "tool",
                "assistant",
                "tool_use",
                json!([{"type":"thinking","thinking":"PRIVATE_STEP_REASONING"},{"type":"text","text":"Checking first"},
                    {"type":"tool_use","id":"t","name":"Bash","input":{"command":"PRIVATE_TOOL"}}]),
            ),
            claude_record(
                dir.path(),
                "result",
                "user",
                "",
                json!([{"type":"tool_result","tool_use_id":"t","content":"PRIVATE_RESULT"}]),
            ),
            claude_record(
                dir.path(),
                "final",
                "assistant",
                "end_turn",
                json!([{"type":"thinking","thinking":"PRIVATE_REASONING"},{"type":"text","text":"Done **here**"}]),
            ),
            claude_record(
                dir.path(),
                "next",
                "user",
                "",
                json!([{"type":"text","text":"  Ship it  "}]),
            ),
        ];
        for record in &records {
            writeln!(file, "{record}").unwrap();
        }
        let entries = history("claude", CLAUDE_SESSION, Some(&path), 10, false)
            .unwrap()
            .unwrap();
        let shown: Vec<_> = entries
            .iter()
            .map(|entry| (entry.owner, entry.text.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                (true, "PRIVATE_INPUT"),
                (false, "Done **here**"),
                (true, "Ship it")
            ]
        );
        assert_eq!(entries[1].ts_ms, 1_791_912_686_830);
        let again = history("claude", CLAUDE_SESSION, Some(&path), 10, false)
            .unwrap()
            .unwrap();
        assert_eq!(again, entries);
        let newest = history("claude", CLAUDE_SESSION, Some(&path), 2, false)
            .unwrap()
            .unwrap();
        assert_eq!(newest, entries[1..]);
        assert!(history("aider", "x", None, 10, false).unwrap().is_none());
        let full = history("claude", CLAUDE_SESSION, Some(&path), 10, true)
            .unwrap()
            .unwrap();
        let shown: Vec<_> = full
            .iter()
            .map(|entry| (entry.owner, entry.response, entry.text.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                (true, false, "PRIVATE_INPUT"),
                (false, true, "Checking first"),
                (false, false, "Done **here**"),
                (true, false, "Ship it")
            ],
            "responses between steps, never reasoning or tools"
        );
        let peeked = peek("claude", CLAUDE_SESSION, Some(&path), None)
            .unwrap()
            .unwrap();
        assert_eq!(peeked.messages, full[1..], "the newest three");
        // The cached transcript is the hint, and unchanged it is not reread.
        let mut stale = peeked.clone();
        stale.messages.clear();
        let reused = peek("claude", CLAUDE_SESSION, None, Some(&stale))
            .unwrap()
            .unwrap();
        assert!(reused.messages.is_empty());
        writeln!(
            file,
            "{}",
            claude_record(
                dir.path(),
                "shipped",
                "assistant",
                "end_turn",
                json!([{"type":"text","text":"Shipped"}]),
            )
        )
        .unwrap();
        let changed = peek("claude", CLAUDE_SESSION, None, Some(&stale))
            .unwrap()
            .unwrap();
        assert_eq!(changed.messages.last().unwrap().text, "Shipped");
        assert!(peek("aider", "x", None, None).unwrap().is_none());
    }

    #[test]
    fn a_long_final_reply_keeps_the_anchor_of_all_its_text() {
        let dir = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(dir.path());
        let long = "x".repeat(MAX_HISTORY_TEXT_BYTES + 100);
        let record = claude_record(
            dir.path(),
            "final",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":long}]),
        );
        writeln!(file, "{record}").unwrap();
        let entries = history("claude", CLAUDE_SESSION, Some(&path), 10, false)
            .unwrap()
            .unwrap();
        let reply = entries.last().unwrap();
        assert!(reply.text.ends_with('…') && reply.text.len() < long.len());
        assert_eq!(
            reply.anchor.as_deref(),
            Some(muxscope_protocol::reference::reply_anchor(&long).as_str())
        );
        assert!(
            entries[0].owner && entries[0].anchor.is_none(),
            "prompts have none"
        );
    }

    #[test]
    fn history_carries_readable_thinking_only_when_asked() {
        let dir = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(dir.path());
        for record in [
            claude_record(
                dir.path(),
                "think",
                "assistant",
                "tool_use",
                json!([{"type":"thinking","thinking":" Plan it ","signature":"PRIVATE_SIGNATURE"}]),
            ),
            claude_record(
                dir.path(),
                "step",
                "assistant",
                "tool_use",
                json!([{"type":"redacted_thinking","data":"PRIVATE_REDACTED"},
                    {"type":"thinking","thinking":"","signature":"PRIVATE_EMPTY"},
                    {"type":"text","text":"Checking"},
                    {"type":"tool_use","id":"t","name":"Bash","input":{"command":"PRIVATE_TOOL"}}]),
            ),
            claude_record(
                dir.path(),
                "result",
                "user",
                "",
                json!([{"type":"tool_result","tool_use_id":"t","content":"PRIVATE_RESULT"}]),
            ),
            claude_record(
                dir.path(),
                "final",
                "assistant",
                "end_turn",
                json!([{"type":"thinking","thinking":"Wrap up"},{"type":"thinking","thinking":"Say it"},
                    {"type":"text","text":"Done"}]),
            ),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        let read = |limit, reasoning| {
            history_of(
                "claude",
                CLAUDE_SESSION,
                Some(&path),
                limit,
                HistoryContent {
                    responses: true,
                    reasoning,
                },
            )
            .unwrap()
            .unwrap()
        };
        let shown = |entries: &[HistoryEntry]| {
            entries
                .iter()
                .map(|entry| (entry.response, entry.thinking, entry.text.clone()))
                .collect::<Vec<_>>()
        };
        let without = read(10, false);
        assert_eq!(
            shown(&without),
            [
                (false, false, "PRIVATE_INPUT".into()),
                (true, false, "Checking".into()),
                (false, false, "Done".into())
            ]
        );
        let with = read(10, true);
        assert_eq!(
            shown(&with),
            [
                (false, false, "PRIVATE_INPUT".into()),
                (true, true, "Plan it".into()),
                (true, false, "Checking".into()),
                (true, true, "Wrap up".into()),
                (true, true, "Say it".into()),
                (false, false, "Done".into())
            ]
        );
        assert!(
            with.iter()
                .all(|entry| !entry.text.contains("PRIVATE_") || entry.text == "PRIVATE_INPUT")
        );
        // Other entries keep their keys; a record's thinking keys sort before it.
        assert_eq!(with[2], without[1]);
        assert_eq!(with[5], without[2]);
        assert_eq!(with[3].key, with[5].key.wrapping_sub(2));
        assert_eq!(with[4].key, with[5].key.wrapping_sub(1));
        assert_eq!(read(3, true), with[3..], "thinking counts toward the limit");
        let value = serde_json::to_value(&with[1]).unwrap();
        assert_eq!(value["thinking"], true);
        assert!(
            serde_json::to_value(&with[2])
                .unwrap()
                .get("thinking")
                .is_none()
        );
        // The overview's peek shows no thinking.
        let peeked = peek("claude", CLAUDE_SESSION, Some(&path), None)
            .unwrap()
            .unwrap();
        assert!(peeked.messages.iter().all(|entry| !entry.thinking));

        let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(codex, "{}", codex_header("codex-thinking", dir.path())).unwrap();
        for record in [
            json!({"type":"event_msg","payload":{"type":"user_message","message":"Fix it"}}),
            json!({"type":"event_msg","payload":{"type":"agent_reasoning","text":"Consider"}}),
            json!({"type":"response_item","payload":{"type":"reasoning",
                "summary":[{"type":"summary_text","text":"Consider"},{"type":"text","text":"PRIVATE_OTHER"}],
                "encrypted_content":"PRIVATE_ENCRYPTED","signature":"PRIVATE_SIGNATURE",
                "content":[{"type":"reasoning_text","text":"PRIVATE_RAW"}]}}),
            json!({"type":"response_item","payload":{"type":"reasoning",
                "summary":[],"encrypted_content":"PRIVATE_ENCRYPTED_ONLY"}}),
        ] {
            writeln!(codex, "{record}").unwrap();
        }
        write!(
            codex,
            "{}",
            codex_message(
                Some("final"),
                "final_answer",
                json!([{"type":"output_text","text":"Fixed"}])
            )
        )
        .unwrap();
        let entries = history_of(
            "codex",
            "codex-thinking",
            Some(codex.path()),
            10,
            HistoryContent {
                responses: true,
                reasoning: true,
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            shown(&entries),
            [
                (false, false, "Fix it".into()),
                (true, true, "Consider".into()),
                (false, false, "Fixed".into())
            ]
        );
    }

    #[test]
    fn codex_history_uses_the_prompt_event_once() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", codex_header("hist", dir.path())).unwrap();
        writeln!(
            file,
            "{}",
            json!({"timestamp":"2026-10-13T17:31:26.830Z","type":"response_item","payload":{
            "type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>\nFix it"}]}})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"timestamp":"2026-10-13T17:31:26.830Z","type":"event_msg","payload":{
            "type":"user_message","message":"Fix it"}})
        )
        .unwrap();
        write!(
            file,
            "{}",
            codex_message(
                Some("final"),
                "final_answer",
                json!([{"type":"output_text","text":"Fixed"}])
            )
        )
        .unwrap();
        let entries = history("codex", "hist", Some(file.path()), 10, false)
            .unwrap()
            .unwrap();
        let shown: Vec<_> = entries
            .iter()
            .map(|entry| (entry.owner, entry.text.as_str()))
            .collect();
        assert_eq!(shown, [(true, "Fix it"), (false, "Fixed")]);
    }

    #[test]
    fn claude_native_finals_fragment_reference_and_resume_without_replay() {
        let dir = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(dir.path());
        let old = claude_record(
            dir.path(),
            "old",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"historical"}]),
        );
        writeln!(file, "{old}").unwrap();
        let base = read("claude", CLAUDE_SESSION, "conversation", Some(&path), None).unwrap();
        assert!(base.supported && base.messages.is_empty());
        let text = format!(
            "**Markdown**\n{}\n[photo](https://example.com/image.png)",
            "界".repeat(MAX_TEXT_BYTES / 2)
        );
        let record = claude_record(
            dir.path(),
            "b98bc46e-7b95-44bf-b6d5-ee20249f3066",
            "assistant",
            "end_turn",
            json!([
                {"type":"thinking","thinking":"PRIVATE_REASONING"},
                {"type":"text","text":text}
            ]),
        );
        writeln!(file, "{record}").unwrap();
        let first = read(
            "claude",
            CLAUDE_SESSION,
            "conversation",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.has_more);
        assert!(first.messages[0].final_reference.is_none());
        assert!(first.messages[0].image_refs.is_empty());
        let last = read(
            "claude",
            CLAUDE_SESSION,
            "conversation",
            Some(&path),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(
            format!("{}{}", first.messages[0].text, last.messages[0].text),
            text
        );
        assert_ne!(first.messages[0].id, last.messages[0].id);
        let reference = last.messages[0].final_reference.as_ref().unwrap();
        assert_eq!(read_final(reference).unwrap(), text);
        let resumed = read(
            "claude",
            CLAUDE_SESSION,
            "conversation",
            Some(&path),
            Some(&last.cursor),
        )
        .unwrap();
        assert!(resumed.messages.is_empty());
        writeln!(file, "{record}").unwrap();
        let duplicate = read(
            "claude",
            CLAUDE_SESSION,
            "conversation",
            Some(&path),
            Some(&resumed.cursor),
        )
        .unwrap();
        assert!(duplicate.messages.is_empty());
        let mut changed = record;
        changed["message"]["content"] = json!([{"type":"text","text":"changed"}]);
        writeln!(file, "{changed}").unwrap();
        assert!(
            read(
                "claude",
                CLAUDE_SESSION,
                "conversation",
                Some(&path),
                Some(&duplicate.cursor)
            )
            .is_err()
        );
        assert!(
            read(
                "claude",
                CLAUDE_SESSION,
                "different",
                Some(&path),
                Some(&last.cursor)
            )
            .is_err()
        );
    }

    #[test]
    fn claude_transient_errors_are_hidden_only_when_continued() {
        let dir = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(dir.path());
        let error = |id: &str, fresh: bool| {
            let mut record = claude_record(
                dir.path(),
                id,
                "assistant",
                "stop_sequence",
                json!([{"type":"text","text":format!("API Error: {id}")}]),
            );
            record["isApiErrorMessage"] = json!(true);
            record["error"] = json!("server_error");
            record["message"]["model"] = json!("<synthetic>");
            if fresh {
                record["timestamp"] = json!(chrono::Utc::now().to_rfc3339());
            }
            record
        };
        let continuation = |id: &str| {
            let mut record = claude_record(dir.path(), id, "user", "", json!("Continue"));
            record["origin"] = json!({"kind":"plugin","name":"muxscope"});
            record
        };
        let answer = |id: &str| {
            claude_record(
                dir.path(),
                id,
                "assistant",
                "end_turn",
                json!([{"type":"text","text":id}]),
            )
        };
        let turn_end =
            json!({"type":"system","subtype":"turn_duration","sessionId":CLAUDE_SESSION});
        // The continued turn stays open for progress until its answer.
        assert!(matches!(
            providers::turn_event(Provider::Claude, &error("e0", false), 0),
            providers::TurnEvent::None
        ));
        let base = read("claude", CLAUDE_SESSION, "conversation", Some(&path), None).unwrap();
        let mut cursor = base.cursor;
        let mut texts = |records: Vec<Value>| {
            for record in records {
                writeln!(file, "{record}").unwrap();
            }
            let result = read(
                "claude",
                CLAUDE_SESSION,
                "conversation",
                Some(&path),
                Some(&cursor),
            )
            .unwrap();
            cursor = result.cursor;
            result
                .messages
                .into_iter()
                .map(|message| message.text)
                .collect::<Vec<_>>()
        };
        // A fresh error waits for its continuation, then stays hidden.
        assert!(texts(vec![error("e1", true), turn_end.clone()]).is_empty());
        assert!(texts(vec![continuation("c1")]).is_empty());
        assert_eq!(texts(vec![answer("done")]), ["done"]);
        // An error nothing continued is shown: the owner went on, or the wait ran out.
        let prompt = claude_record(dir.path(), "owner", "user", "", json!("again"));
        assert_eq!(texts(vec![error("e2", true), prompt]), ["API Error: e2"]);
        assert_eq!(texts(vec![error("e3", false)]), ["API Error: e3"]);

        let history = history("claude", CLAUDE_SESSION, Some(&path), 50, false)
            .unwrap()
            .unwrap();
        let texts = history
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            texts,
            [
                "PRIVATE_INPUT",
                "done",
                "API Error: e2",
                "again",
                "API Error: e3"
            ]
        );
    }

    #[test]
    fn claude_filters_private_records_and_accepts_only_native_final_images() {
        let dir = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(dir.path());
        let base = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
        for stop in ["tool_use", "", "error", "pause_turn"] {
            let record = claude_record(
                dir.path(),
                &format!("intermediate-{stop}"),
                "assistant",
                stop,
                json!([{"type":"text","text":"PRIVATE_INTERMEDIATE"},
                    {"type":"tool_use","input":{"secret":"PRIVATE_TOOL"}}]),
            );
            writeln!(file, "{record}").unwrap();
        }
        let mut side = claude_record(
            dir.path(),
            "side",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"PRIVATE_SIDECHAIN"}]),
        );
        side["isSidechain"] = json!(true);
        writeln!(file, "{side}").unwrap();
        writeln!(
            file,
            "{}",
            claude_record(
                dir.path(),
                "tool-result",
                "user",
                "",
                json!([{"type":"tool_result","content":[{"type":"image",
                "source":{"type":"base64","media_type":"image/png","data":"invalid"}}]}])
            )
        )
        .unwrap();
        for stop in ["end_turn", "stop_sequence", "max_tokens"] {
            writeln!(
                file,
                "{}",
                claude_record(
                    dir.path(),
                    stop,
                    "assistant",
                    stop,
                    json!([{"type":"text","text":stop},{"type":"image",
                    "source":{"type":"base64","media_type":"image/png","data":PNG}}])
                )
            )
            .unwrap();
        }
        let result = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages.len(), 3);
        for message in &result.messages {
            assert!(!message.text.contains("PRIVATE"));
            assert_eq!(message.images.len(), 1);
            assert_eq!(message.images[0].data, PNG);
        }
        let mut foreign = claude_record(
            dir.path(),
            "foreign",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"PRIVATE_FOREIGN"}]),
        );
        foreign["sessionId"] = json!("00000000-0000-0000-0000-000000000000");
        writeln!(file, "{foreign}").unwrap();
        assert!(
            read(
                "claude",
                CLAUDE_SESSION,
                "c",
                Some(&path),
                Some(&result.cursor)
            )
            .is_err()
        );
        let invalid = claude_record(
            dir.path(),
            "bad-image",
            "assistant",
            "end_turn",
            json!([{"type":"image","source":{"type":"url","url":"https://example.com/private"}}]),
        );
        assert!(parse_claude(&invalid, MAX_TEXT_BYTES).is_err());
        assert!(parse_claude(&invalid, 0).unwrap().is_some());
    }

    #[test]
    fn claude_tool_previews_exclude_user_images_text_and_final_references() {
        let dir = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(dir.path());
        let base = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
        let image = json!({"type":"image","source":{"type":"base64",
            "media_type":"image/png","data":STANDARD.encode(b"owned-preview")}});
        let tool = claude_record(
            dir.path(),
            "preview",
            "user",
            "",
            json!([
                {"type":"text","text":"PRIVATE_USER_TEXT"},
                image.clone(),
                {"type":"tool_result","tool_use_id":"toolu_preview","content":[
                    {"type":"text","text":"PRIVATE_TOOL_TEXT ![private](/tmp/private.png)"},
                    image.clone()
                ]}
            ]),
        );
        for field in ["isSidechain", "isMeta", "isCompactSummary"] {
            let mut excluded = tool.clone();
            excluded[field] = json!(true);
            writeln!(file, "{excluded}").unwrap();
        }
        let user = claude_record(dir.path(), "attachment", "user", "", json!([image]));
        writeln!(file, "{user}").unwrap();
        writeln!(file, "{tool}").unwrap();
        let final_reply = claude_record(
            dir.path(),
            "final",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"Final answer"}]),
        );
        writeln!(file, "{final_reply}").unwrap();
        let result = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages.len(), 2);
        let preview = &result.messages[0];
        assert_eq!(preview.id, "preview");
        assert!(preview.text.is_empty() && preview.image_refs.is_empty());
        assert!(preview.final_reference.is_none());
        assert_eq!(preview.images.len(), 1);
        assert_eq!(
            STANDARD.decode(&preview.images[0].data).unwrap(),
            b"owned-preview"
        );
        assert_eq!(result.messages[1].text, "Final answer");
        assert!(result.messages[1].final_reference.is_some());
        assert!(
            read(
                "claude",
                CLAUDE_SESSION,
                "c",
                Some(&path),
                Some(&result.cursor)
            )
            .unwrap()
            .messages
            .is_empty()
        );

        let mut invalid = tool;
        invalid["uuid"] = json!("invalid-preview");
        invalid["message"]["content"][2]["content"][1]["source"]["data"] = json!("invalid base64");
        writeln!(file, "{invalid}").unwrap();
        assert!(
            read(
                "claude",
                CLAUDE_SESSION,
                "c",
                Some(&path),
                Some(&result.cursor)
            )
            .is_err()
        );
    }

    #[test]
    fn claude_deferred_baseline_requires_fresh_real_root_user() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join(format!("{CLAUDE_SESSION}.jsonl"));
        let initial = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
        assert!(initial.supported && initial.messages.is_empty() && !initial.reset);
        assert!(initial.path.is_none());
        let base = initial.cursor;
        let since = decode_cursor(&base)
            .unwrap()
            .awaiting_user_since_ms
            .unwrap();
        assert!(
            read("claude", CLAUDE_SESSION, "c", Some(&path), Some(&base))
                .unwrap()
                .messages
                .is_empty()
        );
        let mut file = File::create(&path).unwrap();
        let mut old = claude_record(dir.path(), "old-user", "user", "", json!("private"));
        old["timestamp"] = json!(
            chrono::DateTime::from_timestamp_millis(since - 1)
                .unwrap()
                .to_rfc3339()
        );
        writeln!(file, "{old}").unwrap();
        writeln!(
            file,
            "{}",
            claude_record(
                dir.path(),
                "old-reply",
                "assistant",
                "end_turn",
                json!([{"type":"text","text":"old"}])
            )
        )
        .unwrap();
        let waiting = read("claude", CLAUDE_SESSION, "c", Some(&path), Some(&base)).unwrap();
        assert!(waiting.messages.is_empty());
        let mut user = old;
        user["uuid"] = json!("new-user");
        user["timestamp"] = json!(
            chrono::DateTime::from_timestamp_millis(since + 1)
                .unwrap()
                .to_rfc3339()
        );
        user["message"]["content"] = json!([{"type":"tool_result","content":"PRIVATE"}]);
        writeln!(file, "{user}").unwrap();
        writeln!(
            file,
            "{}",
            claude_record(
                dir.path(),
                "tool-reply",
                "assistant",
                "end_turn",
                json!([{"type":"text","text":"not authorized"}])
            )
        )
        .unwrap();
        user["uuid"] = json!("real-user");
        user["message"]["content"] = json!("new private input");
        writeln!(file, "{user}").unwrap();
        writeln!(
            file,
            "{}",
            claude_record(
                dir.path(),
                "new-reply",
                "assistant",
                "end_turn",
                json!([{"type":"text","text":"new"}])
            )
        )
        .unwrap();
        let reply = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&waiting.cursor),
        )
        .unwrap();
        assert_eq!(reply.messages.len(), 1);
        assert_eq!(reply.messages[0].text, "new");
    }

    #[test]
    fn claude_progress_is_opt_in_and_tracks_real_user_and_final_boundaries() {
        for commentary in [false, true] {
            for reasoning in [false, true] {
                let dir = crate::test_support::tempdir().unwrap();
                let (path, mut file) = claude_file(dir.path());
                let selected = ProgressContent {
                    commentary,
                    reasoning,
                    tool_calls: false,
                    separate_responses: false,
                };
                let base = read_progress(
                    "claude",
                    CLAUDE_SESSION,
                    "c",
                    Some(&path),
                    None,
                    false,
                    selected,
                )
                .unwrap();
                assert!(base.text.is_empty());
                writeln!(
                    file,
                    "{}",
                    claude_record(
                        dir.path(),
                        "step",
                        "assistant",
                        "tool_use",
                        json!([{"type":"thinking","thinking":"selected reasoning"},
                        {"type":"text","text":"selected commentary"},
                        {"type":"tool_use","input":{"secret":"PRIVATE_TOOL"}}])
                    )
                )
                .unwrap();
                writeln!(
                    file,
                    "{}",
                    claude_record(
                        dir.path(),
                        "tool",
                        "user",
                        "",
                        json!([{"type":"tool_result","content":"PRIVATE_TOOL_RESULT"}])
                    )
                )
                .unwrap();
                let delta = read_progress(
                    "claude",
                    CLAUDE_SESSION,
                    "c",
                    Some(&path),
                    Some(&base.cursor),
                    false,
                    selected,
                )
                .unwrap();
                assert_eq!(delta.text.contains("selected commentary"), commentary);
                assert_eq!(delta.text.contains("> selected reasoning"), reasoning);
                assert!(!delta.text.contains("PRIVATE"));
                assert_eq!(base.turn_id, delta.turn_id);
                writeln!(
                    file,
                    "{}",
                    claude_record(
                        dir.path(),
                        "done",
                        "assistant",
                        "end_turn",
                        json!([{"type":"text","text":"final, not commentary"}])
                    )
                )
                .unwrap();
                writeln!(
                    file,
                    "{}",
                    claude_record(
                        dir.path(),
                        "stray",
                        "assistant",
                        "tool_use",
                        json!([{"type":"text","text":"stray"}])
                    )
                )
                .unwrap();
                let closed = read_progress(
                    "claude",
                    CLAUDE_SESSION,
                    "c",
                    Some(&path),
                    Some(&delta.cursor),
                    false,
                    selected,
                )
                .unwrap();
                assert!(closed.text.is_empty());
                writeln!(
                    file,
                    "{}",
                    claude_record(dir.path(), "next", "user", "", json!("PRIVATE"))
                )
                .unwrap();
                let next = read_progress(
                    "claude",
                    CLAUDE_SESSION,
                    "c",
                    Some(&path),
                    Some(&closed.cursor),
                    false,
                    selected,
                )
                .unwrap();
                assert_ne!(next.turn_id, closed.turn_id);
            }
        }
    }

    #[test]
    fn claude_replacement_resets_and_invalidates_exact_final_reference() {
        let dir = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(dir.path());
        let base = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
        writeln!(
            file,
            "{}",
            claude_record(
                dir.path(),
                "final",
                "assistant",
                "end_turn",
                json!([{"type":"text","text":"answer"}])
            )
        )
        .unwrap();
        let reply = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        let replacement = dir.path().join("replacement");
        fs::copy(&path, &replacement).unwrap();
        fs::rename(&replacement, &path).unwrap();
        let reset = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&reply.cursor),
        )
        .unwrap();
        assert!(reset.reset && reset.messages.is_empty());
        assert!(read_final(reply.messages[0].final_reference.as_ref().unwrap()).is_err());
        let resumed = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&reset.cursor),
        )
        .unwrap();
        assert!(!resumed.reset && resumed.messages.is_empty());
    }

    #[test]
    fn claude_large_history_is_incremental_and_reread_is_exact() {
        let dir = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(dir.path());
        let padding = json!({"type":"queue-operation","sessionId":CLAUDE_SESSION,
            "content":"x".repeat(1024 * 1024)})
        .to_string();
        for _ in 0..17 {
            writeln!(file, "{padding}").unwrap();
        }
        let base = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
        assert!(base.messages.is_empty());
        writeln!(
            file,
            "{}",
            claude_record(
                dir.path(),
                "large-history-final",
                "assistant",
                "end_turn",
                json!([{"type":"text","text":"new final"}])
            )
        )
        .unwrap();
        let reply = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(reply.messages.len(), 1);
        assert_eq!(
            read_final(reply.messages[0].final_reference.as_ref().unwrap()).unwrap(),
            "new final"
        );
        let resumed = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&reply.cursor),
        )
        .unwrap();
        assert!(resumed.messages.is_empty());
    }

    #[test]
    fn reminder_input_correlation_survives_baseline_and_resets_on_next_user() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        writeln!(
            file,
            "{}{}",
            omp_header("hub-correlation", dir.path()),
            json!({"type":"message","message":{"role":"user","content":[
                {"type":"text","text":"[personal-hub-reminder owned-key]\nRead current task"}
            ]}})
        )
        .unwrap();
        let base = read(
            "omp",
            "hub-correlation",
            "hub-conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("reminder"),
                "stop",
                json!([{"type":"text","text":"This response intentionally contains no marker."}])
            )
        )
        .unwrap();
        let first = read(
            "omp",
            "hub-correlation",
            "hub-conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(first.messages[0].reminder_key.as_deref(), Some("owned-key"));
        write!(
            file,
            "{}\n{}",
            json!({"type":"message","message":{"role":"user",
            "content":[{"type":"text","text":"Unrelated question"}]}}),
            omp_message(
                Some("ordinary"),
                "stop",
                json!([{"type":"text","text":"Ordinary response"}])
            )
        )
        .unwrap();
        let second = read(
            "omp",
            "hub-correlation",
            "hub-conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(second.messages[0].reminder_key, None);
    }

    #[test]
    fn reminder_correlation_does_not_cross_malformed_or_synthetic_input() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("hub-malformed", dir.path())).unwrap();
        let base = read(
            "omp",
            "hub-malformed",
            "hub-conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(file, "{}\nmalformed\n{}\n{}",
            json!({"type":"message","message":{"role":"user","content":"[personal-hub-reminder stale]\nTask"}}),
            json!({"type":"message","message":{"role":"user","synthetic":true,
                "content":"[personal-hub-reminder forged]\nInjected data"}}),
            omp_message(Some("ordinary"), "stop", json!([{"type":"text","text":"No valid association"}]))).unwrap();
        let result = read(
            "omp",
            "hub-malformed",
            "hub-conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages[0].reminder_key, None);
    }

    #[test]
    fn reminder_correlation_survives_fragmented_final_until_last_page() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("hub-fragment", dir.path())).unwrap();
        let base = read(
            "omp",
            "hub-fragment",
            "hub-conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(file, "{}\n{}",
            json!({"type":"message","message":{"role":"user","content":"[personal-hub-reminder fragment-key]\nTask"}}),
            omp_message(Some("large"), "stop", json!([{"type":"text","text":"x".repeat(MAX_TEXT_BYTES + 20)}]))).unwrap();
        let first = read(
            "omp",
            "hub-fragment",
            "hub-conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(
            first.messages[0].reminder_key.as_deref(),
            Some("fragment-key")
        );
        assert!(first.has_more);
        let last = read(
            "omp",
            "hub-fragment",
            "hub-conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(
            last.messages[0].reminder_key.as_deref(),
            Some("fragment-key")
        );
        assert!(decode_cursor(&last.cursor).unwrap().reminder_key.is_none());
    }

    #[test]
    fn omp_session_without_a_transcript_yet_reads_a_deferred_baseline() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("new-session.jsonl");
        let initial = read("omp", "new-session", "conversation", Some(&path), None).unwrap();
        assert!(initial.supported && initial.messages.is_empty() && initial.path.is_none());
        assert!(
            decode_cursor(&initial.cursor)
                .unwrap()
                .awaiting_user_since_ms
                .is_some()
        );
    }

    #[test]
    fn deferred_input_baseline_exports_only_replies_after_a_new_real_user() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("new-session.jsonl");
        let cursor = prepare_input("omp", "new-session", "conversation", Some(&path)).unwrap();
        let since = decode_cursor(&cursor)
            .unwrap()
            .awaiting_user_since_ms
            .unwrap();
        let waiting = read(
            "omp",
            "new-session",
            "conversation",
            Some(&path),
            Some(&cursor),
        )
        .unwrap();
        assert_eq!(waiting.cursor, cursor);
        assert!(waiting.messages.is_empty());
        let user = |millis, synthetic| {
            json!({
                "type": "message",
                "timestamp": chrono::DateTime::from_timestamp_millis(millis).unwrap().to_rfc3339(),
                "message": {"role":"user", "synthetic":synthetic, "content":"PRIVATE_INPUT"}
            })
        };
        let mut file = File::create(&path).unwrap();
        write!(
            file,
            "{}{}\n{}{}\n{}",
            omp_header("new-session", dir.path()),
            user(since - 1, false),
            omp_message(
                Some("old"),
                "stop",
                json!([{"type":"text","text":"old private reply"}])
            ),
            user(since + 1, true),
            omp_message(
                Some("synthetic"),
                "stop",
                json!([{"type":"text","text":"synthetic reply"}])
            ),
        )
        .unwrap();
        let history = read(
            "omp",
            "new-session",
            "conversation",
            Some(&path),
            Some(&waiting.cursor),
        )
        .unwrap();
        assert!(history.messages.is_empty());
        assert_eq!(
            decode_cursor(&history.cursor)
                .unwrap()
                .awaiting_user_since_ms,
            Some(since)
        );
        write!(
            file,
            "{}\n{}",
            user(since + 2, false),
            omp_message(
                Some("fresh"),
                "stop",
                json!([{"type":"text","text":"fresh reply"}])
            ),
        )
        .unwrap();
        let fresh = read(
            "omp",
            "new-session",
            "conversation",
            Some(&path),
            Some(&history.cursor),
        )
        .unwrap();
        assert_eq!(
            fresh
                .messages
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            ["fresh reply"]
        );
        assert!(
            decode_cursor(&fresh.cursor)
                .unwrap()
                .awaiting_user_since_ms
                .is_none()
        );
        assert_eq!(
            read_final(fresh.messages[0].final_reference.as_ref().unwrap()).unwrap(),
            "fresh reply"
        );
        assert!(
            read(
                "omp",
                "new-session",
                "conversation",
                Some(&path),
                Some(&fresh.cursor)
            )
            .unwrap()
            .messages
            .is_empty()
        );
    }

    #[test]
    fn deferred_input_baseline_never_accepts_a_different_or_invalid_transcript() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("new-session.jsonl");
        let cursor = prepare_input("omp", "new-session", "conversation", Some(&path)).unwrap();
        fs::write(&path, omp_header("other-session", dir.path())).unwrap();
        assert!(
            read(
                "omp",
                "new-session",
                "conversation",
                Some(&path),
                Some(&cursor)
            )
            .is_err()
        );
        assert!(prepare_input("omp", "new-session", "conversation", Some(&path)).is_err());
        fs::write(&path, b"{invalid\n").unwrap();
        assert!(prepare_input("omp", "new-session", "conversation", Some(&path)).is_err());
    }

    fn omp_header(id: &str, cwd: &Path) -> String {
        format!("{}\n", json!({"type":"session","id":id,"cwd":cwd}))
    }

    fn omp_message(id: Option<&str>, stop: &str, content: Value) -> String {
        let mut value = json!({
            "type":"message",
            "message":{"role":"assistant","stopReason":stop,"content":content},
        });
        if let Some(id) = id {
            value["id"] = json!(id);
        }
        format!("{value}\n")
    }

    fn omp_tool_result(id: &str, content: Value) -> String {
        format!(
            "{}\n",
            json!({
                "type":"message",
                "id":id,
                "message":{"role":"toolResult","toolName":"read","content":content}
            })
        )
    }

    #[test]
    fn final_reference_multipart_restart_and_exact_identity() {
        let dir = crate::test_support::tempdir().unwrap();
        for provider in ["omp", "codex"] {
            let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            let header = if provider == "omp" {
                omp_header("final-reference", dir.path())
            } else {
                codex_header("final-reference", dir.path())
            };
            write!(file, "{header}").unwrap();
            let base = read(
                provider,
                "final-reference",
                "conversation",
                Some(file.path()),
                None,
            )
            .unwrap();
            let text = format!("{}\nEXACT END", "文".repeat(MAX_TEXT_BYTES / 3 + 1));
            let record = if provider == "omp" {
                omp_message(
                    Some("full-final"),
                    "stop",
                    json!([
                        {"type":"thinking","thinking":"PRIVATE_REASONING"},
                        {"type":"text","text":text}
                    ]),
                )
            } else {
                codex_message(
                    Some("full-final"),
                    "final_answer",
                    json!([
                        {"type":"reasoning","text":"PRIVATE_REASONING"},
                        {"type":"output_text","text":text}
                    ]),
                )
            };
            write!(file, "{record}").unwrap();
            let first = read(
                provider,
                "final-reference",
                "conversation",
                Some(file.path()),
                Some(&base.cursor),
            )
            .unwrap();
            assert!(first.has_more);
            assert!(first.messages[0].final_reference.is_none());
            let last = read(
                provider,
                "final-reference",
                "conversation",
                Some(file.path()),
                Some(&first.cursor),
            )
            .unwrap();
            assert_eq!(
                first.messages[0].text.clone() + &last.messages[0].text,
                text
            );
            let reference = last.messages[0].final_reference.as_ref().unwrap();
            let persisted = serde_json::to_string(reference).unwrap();
            assert!(!persisted.contains("EXACT END"));
            assert!(!persisted.contains("PRIVATE_REASONING"));
            let restored: FinalReference = serde_json::from_str(&persisted).unwrap();
            assert_eq!(read_final(&restored).unwrap(), text);
            assert!(
                read(
                    provider,
                    "final-reference",
                    "conversation",
                    Some(file.path()),
                    None
                )
                .unwrap()
                .messages
                .is_empty()
            );
            let mut wrong = restored.clone();
            wrong.session_id = "wrong-session".into();
            assert!(read_final(&wrong).is_err());
            wrong = restored.clone();
            wrong.conversation = "wrong-conversation".into();
            assert!(read_final(&wrong).is_err());
            fs::write(
                file.path(),
                format!("{header}{}", record.replace("EXACT END", "CHANGED END")),
            )
            .unwrap();
            assert!(read_final(&restored).is_err());
            fs::write(file.path(), format!("{header}{record}{record}")).unwrap();
            // Unchanged inode plus exact offset still identifies the delivered
            // record, even when a later record reuses its provider ID.
            assert_eq!(read_final(&restored).unwrap(), text);
        }
    }

    #[test]
    fn final_reference_omp_rewrite_and_missing_image_blob() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let header = omp_header("rewrite-final", dir.path());
        fs::write(&path, &header).unwrap();
        let base = read("omp", "rewrite-final", "conversation", Some(&path), None).unwrap();
        let record = omp_message(
            Some("exact"),
            "stop",
            json!([{"type":"text","text":"Full final"}]),
        );
        fs::write(&path, format!("{header}{record}")).unwrap();
        let delivered = read(
            "omp",
            "rewrite-final",
            "conversation",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        let mut reference = delivered.messages[0].final_reference.clone().unwrap();
        let replacement = dir.path().join("replacement");
        fs::write(&replacement, format!("{header}{}{record}", progress_user())).unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert_eq!(read_final(&reference).unwrap(), "Full final");
        fs::write(&path, format!("{header}{record}{record}")).unwrap();
        assert!(read_final(&reference).is_err());
        // Deliberately unavailable image data must not be opened by text-only
        // rereads, even when the exact final has an explicit image block.
        let with_image = omp_message(
            Some("exact"),
            "stop",
            json!([
                {"type":"text","text":"Full final"},
                {"type":"image","mimeType":"image/png","data":"blob:missing"}
            ]),
        );
        reference.digest = record_digest(&reference, with_image.as_bytes());
        fs::write(&path, format!("{header}{with_image}")).unwrap();
        assert_eq!(read_final(&reference).unwrap(), "Full final");
        fs::write(
            &path,
            format!("{}{with_image}", omp_header("wrong", dir.path())),
        )
        .unwrap();
        assert!(read_final(&reference).is_err());
    }

    #[test]
    fn final_reference_large_transcript_and_newer_partial_append() {
        let dir = crate::test_support::tempdir().unwrap();
        for provider in ["omp", "codex"] {
            let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            let header = if provider == "omp" {
                omp_header("large-final", dir.path())
            } else {
                codex_header("large-final", dir.path())
            };
            let padding = format!(
                "{}\n",
                json!({
                    "type":"custom", "padding":"x".repeat(MAX_SCAN_BYTES as usize)
                })
            );
            write!(file, "{header}{padding}").unwrap();
            let base = read(
                provider,
                "large-final",
                "conversation",
                Some(file.path()),
                None,
            )
            .unwrap();
            let record = if provider == "omp" {
                omp_message(
                    Some("target"),
                    "stop",
                    json!([{"type":"text","text":"Exact full final"}]),
                )
            } else {
                codex_message(
                    Some("target"),
                    "final_answer",
                    json!([{"type":"output_text","text":"Exact full final"}]),
                )
            };
            write!(file, "{record}").unwrap();
            let result = read(
                provider,
                "large-final",
                "conversation",
                Some(file.path()),
                Some(&base.cursor),
            )
            .unwrap();
            let reference = result.messages[0].final_reference.as_ref().unwrap();
            assert_eq!(read_final(reference).unwrap(), "Exact full final");
            write!(file, "{{\"type\":\"unfinished").unwrap();
            assert_eq!(read_final(reference).unwrap(), "Exact full final");
            if provider == "omp" {
                let replacement = dir.path().join("large-replacement");
                fs::write(
                    &replacement,
                    format!(
                        "{header}{padding}{}{record}{{\"type\":\"unfinished",
                        progress_user()
                    ),
                )
                .unwrap();
                fs::rename(&replacement, file.path()).unwrap();
                assert_eq!(read_final(reference).unwrap(), "Exact full final");
                fs::write(file.path(), format!("{header}{padding}{record}{record}")).unwrap();
                assert!(read_final(reference).is_err());
            }
        }
    }

    #[test]
    fn final_reference_rejects_oversized_full_text_without_partial_reference() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("too-long", dir.path())).unwrap();
        let mut cursor = read("omp", "too-long", "conversation", Some(file.path()), None)
            .unwrap()
            .cursor;
        let text = "x".repeat(MAX_FINAL_TEXT_BYTES + 1);
        write!(
            file,
            "{}",
            omp_message(
                Some("oversized"),
                "stop",
                json!([{"type":"text","text":text}])
            )
        )
        .unwrap();
        let mut delivered = String::new();
        loop {
            let result = read(
                "omp",
                "too-long",
                "conversation",
                Some(file.path()),
                Some(&cursor),
            )
            .unwrap();
            for message in result.messages {
                if result.has_more {
                    assert!(message.final_reference.is_none());
                } else {
                    let reference = message.final_reference.as_ref().unwrap();
                    assert!(read_final(reference).is_err());
                }
                delivered.push_str(&message.text);
            }
            cursor = result.cursor;
            if !result.has_more {
                break;
            }
        }
        assert_eq!(delivered, text);
    }

    fn progress_user() -> String {
        format!(
            "{}\n",
            json!({"type":"message","message":{"role":"user","content":"PRIVATE_PROMPT"}})
        )
    }

    fn progress_comment(text: &str) -> String {
        omp_message(
            None,
            "toolUse",
            json!([
                {"type":"thinking","thinking":"PRIVATE_REASONING"},
                {"type":"text","text":text},
                {"type":"toolCall","arguments":{"text":"PRIVATE_ARGUMENTS"}}
            ]),
        )
    }

    #[test]
    fn progress_content_selection_preserves_order_and_excludes_private_payloads() {
        for provider in ["omp", "codex"] {
            for commentary in [false, true] {
                for reasoning in [false, true] {
                    let dir = crate::test_support::tempdir().unwrap();
                    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
                    if provider == "omp" {
                        write!(
                            file,
                            "{}{}",
                            omp_header("selection", dir.path()),
                            progress_user()
                        )
                        .unwrap();
                        write!(file, "{}", omp_message(None, "toolUse", json!([
                            {"type":"text","text":"Before"},
                            {"type":"thinking","thinking":"Consider","signature":"PRIVATE_SIGNATURE"},
                            {"type":"redacted_thinking","data":"PRIVATE_REDACTED"},
                            {"type":"encrypted_thinking","thinking":"PRIVATE_ENCRYPTED"},
                            {"type":"text","text":"After"},
                            {"type":"toolCall","arguments":{"thinking":"PRIVATE_ARGS"}}
                        ]))).unwrap();
                        write!(
                            file,
                            "{}",
                            omp_tool_result(
                                "tool",
                                json!([
                                    {"type":"thinking","thinking":"PRIVATE_OUTPUT"}
                                ])
                            )
                        )
                        .unwrap();
                    } else {
                        write!(file, "{}", codex_header("selection", dir.path())).unwrap();
                        writeln!(
                            file,
                            "{}",
                            json!({"type":"event_msg","payload":{
                                "type":"task_started","turn_id":"turn"
                            }})
                        )
                        .unwrap();
                        write!(
                            file,
                            "{}",
                            codex_message(
                                None,
                                "commentary",
                                json!([
                                    {"type":"output_text","text":"Before"}
                                ])
                            )
                        )
                        .unwrap();
                        for record in [
                            json!({"type":"event_msg","payload":{"type":"agent_reasoning","text":"Consider"}}),
                            json!({"type":"response_item","payload":{"type":"reasoning",
                                "summary":[{"type":"summary_text","text":"Consider"},{"type":"text","text":"PRIVATE_OTHER"}],
                                "encrypted_content":"PRIVATE_ENCRYPTED","signature":"PRIVATE_SIGNATURE",
                                "content":[{"type":"reasoning_text","text":"PRIVATE_RAW"}]}}),
                            json!({"type":"response_item","payload":{"type":"reasoning",
                                "summary":[],"encrypted_content":"PRIVATE_ENCRYPTED_ONLY"}}),
                            json!({"type":"event_msg","payload":{"type":"agent_message","phase":"commentary","message":"After"}}),
                            json!({"type":"response_item","payload":{"type":"function_call","arguments":"PRIVATE_ARGS"}}),
                            json!({"type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE_OUTPUT"}}),
                            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"output_text","text":"PRIVATE_USER"}]}}),
                        ] {
                            writeln!(file, "{record}").unwrap();
                        }
                        write!(
                            file,
                            "{}",
                            codex_message(
                                None,
                                "commentary",
                                json!([
                                    {"type":"output_text","text":"After"}
                                ])
                            )
                        )
                        .unwrap();
                    }
                    let result = read_progress(
                        provider,
                        "selection",
                        "conversation",
                        Some(file.path()),
                        None,
                        true,
                        ProgressContent {
                            commentary,
                            reasoning,
                            tool_calls: false,
                            separate_responses: false,
                        },
                    )
                    .unwrap();
                    let expected = match (commentary, reasoning) {
                        (true, true) => "\n\nBefore\n\n> Consider\n\nAfter",
                        (true, false) => "\n\nBefore\n\nAfter",
                        (false, true) => "\n\n> Consider",
                        (false, false) => "",
                    };
                    // Adjacent OMP text blocks retain their existing concatenation
                    // when the intervening reasoning block is disabled.
                    let expected = if provider == "omp" && commentary && !reasoning {
                        "\n\nBeforeAfter"
                    } else {
                        expected
                    };
                    assert_eq!(
                        result.text, expected,
                        "{provider}: {commentary}/{reasoning}"
                    );
                    let enabled = read_progress(
                        provider,
                        "selection",
                        "conversation",
                        Some(file.path()),
                        Some(&result.cursor),
                        false,
                        ProgressContent::default(),
                    )
                    .unwrap();
                    assert!(enabled.text.is_empty());
                    assert_eq!(enabled.cursor, result.cursor);
                    if provider == "codex" {
                        write!(
                            file,
                            "{}",
                            codex_message(
                                None,
                                "final_answer",
                                json!([
                                    {"type":"output_text","text":"PRIVATE_FINAL"}
                                ])
                            )
                        )
                        .unwrap();
                        writeln!(file, "{}", json!({"type":"response_item","payload":{
                            "type":"reasoning","summary":[{"type":"summary_text","text":"PRIVATE_STRAY"}]
                        }})).unwrap();
                        let closed = read_progress(
                            provider,
                            "selection",
                            "conversation",
                            Some(file.path()),
                            Some(&enabled.cursor),
                            false,
                            ProgressContent::default(),
                        )
                        .unwrap();
                        assert!(closed.text.is_empty());
                        assert!(decode_progress_cursor(&closed.cursor).unwrap().closed);
                    }
                }
            }
        }
    }

    #[test]
    fn progress_omp_completed_reasoning_precedes_close_without_final_text_or_strays() {
        for stop in ["stop", "length"] {
            let dir = crate::test_support::tempdir().unwrap();
            let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            write!(
                file,
                "{}{}",
                omp_header("completed", dir.path()),
                progress_user()
            )
            .unwrap();
            let base = read_progress(
                "omp",
                "completed",
                "conversation",
                Some(file.path()),
                None,
                false,
                ProgressContent::default(),
            )
            .unwrap();
            for rejected in ["error", "aborted"] {
                write!(
                    file,
                    "{}",
                    omp_message(
                        None,
                        rejected,
                        json!([
                            {"type":"thinking","thinking":"PRIVATE_FAILED"},
                            {"type":"text","text":"PRIVATE_FAILED"}
                        ])
                    )
                )
                .unwrap();
            }
            write!(
                file,
                "{}",
                omp_message(
                    None,
                    stop,
                    json!([
                        {"type":"thinking","thinking":"Completed reasoning"},
                        {"type":"text","text":"Separate final"},
                        {"type":"thinking","thinking":"Last reasoning"}
                    ])
                )
            )
            .unwrap();
            write!(file, "{}", progress_comment("PRIVATE_STRAY")).unwrap();
            write!(
                file,
                "{}",
                omp_message(
                    None,
                    stop,
                    json!([
                        {"type":"thinking","thinking":"PRIVATE_LATE_FINAL"}
                    ])
                )
            )
            .unwrap();
            let result = read_progress(
                "omp",
                "completed",
                "conversation",
                Some(file.path()),
                Some(&base.cursor),
                false,
                ProgressContent::default(),
            )
            .unwrap();
            assert_eq!(result.text, "\n\n> Completed reasoning\n\n> Last reasoning");
            assert!(decode_progress_cursor(&result.cursor).unwrap().closed);
            let recovered = read_progress(
                "omp",
                "completed",
                "conversation",
                Some(file.path()),
                None,
                true,
                ProgressContent::default(),
            )
            .unwrap();
            assert_eq!(recovered.text, result.text);
            write!(file, "{}", progress_user()).unwrap();
            write!(file, "{}", progress_comment("Next turn")).unwrap();
            let next = read_progress(
                "omp",
                "completed",
                "conversation",
                Some(file.path()),
                Some(&result.cursor),
                false,
                ProgressContent::default(),
            )
            .unwrap();
            assert_eq!(next.text, "\n\n> PRIVATE_REASONING\n\nNext turn");
            assert_ne!(next.turn_id, result.turn_id);
        }
    }

    #[test]
    fn progress_tool_calls_are_one_line_summaries_and_never_output() {
        let selected = ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: true,
            separate_responses: false,
        };
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("tools", dir.path()),
            progress_user()
        )
        .unwrap();
        write!(file, "{}", omp_message(None, "toolUse", json!([
            {"type":"text","text":"Checking"},
            {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"cargo test\n--locked"}},
            {"type":"toolCall","id":"b","name":"read","intent":"Reading the router","arguments":{"path":"src/router.rs"}}
        ]))).unwrap();
        write!(
            file,
            "{}",
            omp_tool_result("a", json!([{"type":"text","text":"PRIVATE_OUTPUT"}]))
        )
        .unwrap();
        let omp = read_progress(
            "omp",
            "tools",
            "conversation",
            Some(file.path()),
            None,
            true,
            selected,
        )
        .unwrap();
        assert_eq!(
            omp.text,
            "\n\nChecking\n\n⏺ Bash(cargo test)\n\n⏺ Read(Reading the router)"
        );
        let hidden = read_progress(
            "omp",
            "tools",
            "conversation",
            Some(file.path()),
            None,
            true,
            ProgressContent::default(),
        )
        .unwrap();
        assert_eq!(hidden.text, "\n\nChecking", "off by default");

        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", codex_header("tools", dir.path())).unwrap();
        for record in [
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}}),
            json!({"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"rg\",\"tool_line\"]}"}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE_OUTPUT"}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","input":"*** Begin Patch\n*** Update File: a.rs"}}),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        let codex = read_progress(
            "codex",
            "tools",
            "conversation",
            Some(file.path()),
            None,
            true,
            selected,
        )
        .unwrap();
        assert_eq!(
            codex.text,
            "\n\n⏺ Shell(rg tool_line)\n\n⏺ Apply_patch(*** Begin Patch)"
        );
        assert!(!codex.text.contains("PRIVATE"));
    }

    #[test]
    fn progress_lists_the_turns_open_tool_calls_or_its_newest_done() {
        let call = |name: &str, detail: &str| ToolCall {
            name: name.into(),
            detail: Some(detail.into()),
            done: false,
        };
        let done = |name: &str, detail: &str| ToolCall {
            done: true,
            ..call(name, detail)
        };
        let dir = crate::test_support::tempdir().unwrap();
        let read = |path: &Path, provider: &str, session: &str, cursor: Option<&str>| {
            read_progress(
                provider,
                session,
                "conversation",
                Some(path),
                cursor,
                true,
                ProgressContent::default(),
            )
            .unwrap()
        };

        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("open", dir.path()),
            progress_user()
        )
        .unwrap();
        write!(file, "{}", omp_message(None, "toolUse", json!([
            {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"cargo test"}},
            {"type":"toolCall","id":"b","name":"read","intent":"Reading the router","arguments":{"path":"src/router.rs"}}
        ]))).unwrap();
        let first = read(file.path(), "omp", "open", None);
        assert_eq!(
            first.tools,
            [
                call("Bash", "cargo test"),
                call("Read", "Reading the router")
            ],
            "whatever content is picked"
        );
        let mut answer: Value = serde_json::from_str(&omp_tool_result(
            "r",
            json!([{"type":"text","text":"PRIVATE_OUTPUT"}]),
        ))
        .unwrap();
        answer["message"]["toolCallId"] = json!("a");
        writeln!(file, "{answer}").unwrap();
        let next = read(file.path(), "omp", "open", Some(&first.cursor));
        assert_eq!(next.tools, [call("Read", "Reading the router")]);
        let still = read(file.path(), "omp", "open", Some(&next.cursor));
        assert_eq!(still.tools, next.tools, "an unchanged poll keeps them");
        answer["message"]["toolCallId"] = json!("b");
        writeln!(file, "{answer}").unwrap();
        let thinking = read(file.path(), "omp", "open", Some(&still.cursor));
        assert_eq!(
            thinking.tools,
            [done("Read", "Reading the router")],
            "with none open, the newest stays until the next"
        );
        let still = read(file.path(), "omp", "open", Some(&thinking.cursor));
        assert_eq!(still.tools, thinking.tools);
        write!(
            file,
            "{}",
            omp_message(None, "stop", json!([{"type":"text","text":"Done"}]))
        )
        .unwrap();
        assert!(
            read(file.path(), "omp", "open", Some(&still.cursor))
                .tools
                .is_empty(),
            "the turn ended"
        );

        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", codex_header("open", dir.path())).unwrap();
        for record in [
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}}),
            json!({"type":"response_item","payload":{"type":"function_call","call_id":"c1","name":"shell","arguments":"{\"command\":[\"rg\",\"tool_line\"]}"}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call","call_id":"c2","name":"apply_patch","input":"*** Begin Patch"}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"PRIVATE_OUTPUT"}}),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        assert_eq!(
            read(file.path(), "codex", "open", None).tools,
            [call("Apply_patch", "*** Begin Patch")]
        );

        let claude = crate::test_support::tempdir().unwrap();
        let (path, mut file) = claude_file(claude.path());
        let base = read(&path, "claude", CLAUDE_SESSION, None);
        assert!(base.tools.is_empty());
        writeln!(file, "{}", claude_record(claude.path(), "step", "assistant", "tool_use",
            json!([{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"cargo build"}}]))).unwrap();
        let running = read(&path, "claude", CLAUDE_SESSION, Some(&base.cursor));
        assert_eq!(running.tools, [call("Bash", "cargo build")]);
        writeln!(
            file,
            "{}",
            claude_record(
                claude.path(),
                "tool",
                "user",
                "",
                json!([{"type":"tool_result","tool_use_id":"toolu_1","content":"PRIVATE_OUTPUT"}])
            )
        )
        .unwrap();
        assert_eq!(
            read(&path, "claude", CLAUDE_SESSION, Some(&running.cursor)).tools,
            [done("Bash", "cargo build")]
        );
    }

    #[test]
    fn subagents_calls_join_the_agents_own_newest_last() {
        let call = |name: &str, done: bool| ToolCall {
            name: name.into(),
            detail: Some("x".into()),
            done,
        };
        let done = |name: &str, _: &str| call(name, true);
        let calls = |names: &[&str]| {
            names
                .iter()
                .map(|name| call(name, false))
                .collect::<Vec<_>>()
        };
        // Open calls: the agent's, then its subagents', the newest four.
        assert_eq!(
            with_subagent_tools(calls(&["Agent"]), calls(&["Bash", "Read"])),
            calls(&["Agent", "Bash", "Read"])
        );
        assert_eq!(
            with_subagent_tools(calls(&["A", "B"]), calls(&["C", "D", "E"])),
            calls(&["B", "C", "D", "E"])
        );
        // An open call outranks any done one.
        assert_eq!(
            with_subagent_tools(vec![done("Edit", "x")], calls(&["Bash"])),
            calls(&["Bash"])
        );
        assert_eq!(
            with_subagent_tools(calls(&["Bash"]), vec![done("Read", "x")]),
            calls(&["Bash"])
        );
        // With none open, the agent's own last call, else a subagent's.
        assert_eq!(
            with_subagent_tools(vec![done("Edit", "x")], vec![done("Read", "x")]),
            [done("Edit", "x")]
        );
        assert_eq!(
            with_subagent_tools(Vec::new(), vec![done("Read", "x")]),
            [done("Read", "x")]
        );
        assert!(with_subagent_tools(Vec::new(), Vec::new()).is_empty());
    }

    #[test]
    fn progress_marks_each_separate_response_when_asked() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("separate", dir.path()),
            progress_user()
        )
        .unwrap();
        for text in ["First look", "Then a fix\n\nwith two paragraphs"] {
            write!(
                file,
                "{}",
                omp_message(
                    None,
                    "toolUse",
                    json!([
                        {"type":"text","text":text},
                        {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"ls"}}
                    ])
                )
            )
            .unwrap();
        }
        let read = |separate_responses| {
            read_progress(
                "omp",
                "separate",
                "conversation",
                Some(file.path()),
                None,
                true,
                ProgressContent {
                    separate_responses,
                    ..ProgressContent::default()
                },
            )
            .unwrap()
            .text
        };
        assert_eq!(
            read(true),
            "\n\n\u{2029}First look\n\n\u{2029}Then a fix\n\nwith two paragraphs"
        );
        assert_eq!(
            read(false),
            "\n\nFirst look\n\nThen a fix\n\nwith two paragraphs"
        );
    }

    #[test]
    fn separated_progress_marks_each_thinking_block_as_its_own_response() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("thinking", dir.path()),
            progress_user()
        )
        .unwrap();
        write!(
            file,
            "{}",
            omp_message(
                None,
                "toolUse",
                json!([
                    {"type":"thinking","thinking":"Weigh it\n\n> carefully\u{FDD0}","signature":"PRIVATE_SIGNATURE"},
                    {"type":"redacted_thinking","data":"PRIVATE_REDACTED"},
                    {"type":"encrypted_thinking","thinking":"PRIVATE_ENCRYPTED"},
                    {"type":"text","text":"Looking\u{FDD0} now"},
                    {"type":"thinking","thinking":"Then this"},
                    {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"ls \u{FDD0}x"}}
                ])
            )
        )
        .unwrap();
        let read = |separate_responses, reasoning| {
            read_progress(
                "omp",
                "thinking",
                "conversation",
                Some(file.path()),
                None,
                true,
                ProgressContent {
                    commentary: true,
                    reasoning,
                    tool_calls: true,
                    separate_responses,
                },
            )
            .unwrap()
            .text
        };
        assert_eq!(
            read(true, true),
            "\n\n\u{2029}\u{FDD0}Weigh it\n\n> carefully\u{2029}\n\n\u{2029}Looking now\n\n\u{2029}\u{FDD0}Then this\u{2029}\n\n⏺ Bash(ls x)"
        );
        assert_eq!(read(true, false), "\n\n\u{2029}Looking now\n\n⏺ Bash(ls x)");
        // Without separate responses, reasoning stays quoted as before.
        assert_eq!(
            read(false, true),
            "\n\n> Weigh it\n> \n> > carefully\n\nLooking now\n\n> Then this\n\n⏺ Bash(ls x)"
        );
        for text in [read(true, true), read(false, true)] {
            assert!(!text.contains("PRIVATE"), "{text:?}");
        }
    }

    #[test]
    fn progress_disabled_content_consumes_records_before_enabling() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("disabled", dir.path()),
            progress_user()
        )
        .unwrap();
        let disabled = ProgressContent {
            commentary: false,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        };
        let base = read_progress(
            "omp",
            "disabled",
            "conversation",
            Some(file.path()),
            None,
            false,
            disabled,
        )
        .unwrap();
        write!(file, "{}", progress_comment("Skipped commentary")).unwrap();
        let consumed = read_progress(
            "omp",
            "disabled",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            disabled,
        )
        .unwrap();
        assert!(consumed.text.is_empty());
        assert!(
            decode_progress_cursor(&consumed.cursor).unwrap().offset
                > decode_progress_cursor(&base.cursor).unwrap().offset
        );
        write!(
            file,
            "{}",
            omp_message(
                None,
                "toolUse",
                json!([
                    {"type":"thinking","thinking":"New reasoning"},
                    {"type":"text","text":"New commentary"}
                ])
            )
        )
        .unwrap();
        let enabled = read_progress(
            "omp",
            "disabled",
            "conversation",
            Some(file.path()),
            Some(&consumed.cursor),
            false,
            ProgressContent::default(),
        )
        .unwrap();
        assert_eq!(enabled.text, "\n\n> New reasoning\n\nNew commentary");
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

    #[test]
    fn progress_omp_replacement_header_alone_never_proves_continuity() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let header = omp_header("header-only", dir.path());
        fs::write(&path, &header).unwrap();
        let progress = read_progress(
            "omp",
            "header-only",
            "conversation",
            Some(&path),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        let finals = read("omp", "header-only", "conversation", Some(&path), None).unwrap();
        let replacement = dir.path().join("replacement");
        fs::write(
            &replacement,
            format!(
                "{header}{}{}{}",
                progress_user(),
                progress_comment("Do not replay"),
                omp_message(
                    Some("old-final"),
                    "stop",
                    json!([{"type":"text","text":"Do not replay"}])
                ),
            ),
        )
        .unwrap();
        fs::rename(replacement, &path).unwrap();
        let next = read_progress(
            "omp",
            "header-only",
            "conversation",
            Some(&path),
            Some(&progress.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        let reply = read(
            "omp",
            "header-only",
            "conversation",
            Some(&path),
            Some(&finals.cursor),
        )
        .unwrap();
        assert!(next.reset && next.text.is_empty());
        assert!(reply.reset && reply.messages.is_empty());
    }

    #[test]
    fn progress_omp_rewrite_requires_unique_consumed_record_continuity() {
        for ambiguous in [false, true] {
            let dir = crate::test_support::tempdir().unwrap();
            let path = dir.path().join("session.jsonl");
            let header = omp_header("rewrite", dir.path());
            let first = omp_message(
                Some("known-record"),
                "toolUse",
                json!([{"type":"text","text":"First update"}]),
            );
            fs::write(&path, format!("{header}{}{first}", progress_user())).unwrap();
            let progress = read_progress(
                "omp",
                "rewrite",
                "conversation",
                Some(&path),
                None,
                true,
                ProgressContent {
                    commentary: true,
                    reasoning: false,
                    tool_calls: false,
                    separate_responses: false,
                },
            )
            .unwrap();
            let finals = read("omp", "rewrite", "conversation", Some(&path), None).unwrap();
            let replacement = dir.path().join("replacement");
            fs::write(
                &replacement,
                format!(
                    "{header}{{\"type\":\"custom\",\"id\":\"metadata\"}}\n{}{first}{}{}{}",
                    progress_user(),
                    if ambiguous { first.as_str() } else { "" },
                    progress_comment("Later update"),
                    omp_message(
                        Some("new-final"),
                        "stop",
                        json!([{"type":"text","text":"Separate final"}])
                    ),
                ),
            )
            .unwrap();
            fs::rename(replacement, &path).unwrap();
            let next = read_progress(
                "omp",
                "rewrite",
                "conversation",
                Some(&path),
                Some(&progress.cursor),
                false,
                ProgressContent {
                    commentary: true,
                    reasoning: false,
                    tool_calls: false,
                    separate_responses: false,
                },
            )
            .unwrap();
            let reply = read(
                "omp",
                "rewrite",
                "conversation",
                Some(&path),
                Some(&finals.cursor),
            )
            .unwrap();
            if ambiguous {
                assert!(next.reset && next.text.is_empty());
                assert!(reply.reset && reply.messages.is_empty());
            } else {
                assert!(!next.reset);
                assert_eq!(next.text, "\n\nLater update");
                assert_eq!(next.turn_id, progress.turn_id);
                assert!(!reply.reset);
                assert_eq!(
                    reply
                        .messages
                        .iter()
                        .map(|message| message.text.as_str())
                        .collect::<Vec<_>>(),
                    ["Separate final"]
                );
                let unchanged = read(
                    "omp",
                    "rewrite",
                    "conversation",
                    Some(&path),
                    Some(&reply.cursor),
                )
                .unwrap();
                assert!(unchanged.messages.is_empty());
            }
        }
    }

    #[test]
    fn progress_new_run_recovers_latest_commentary_from_late_transcript() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}{}{}{}{}",
            omp_header("late-progress", dir.path()),
            progress_user(),
            progress_comment("Earlier turn"),
            omp_message(
                None,
                "stop",
                json!([{"type":"text","text":"Earlier final"}])
            ),
            progress_user(),
            progress_comment("Current visible update"),
        )
        .unwrap();
        let baseline = read_progress(
            "omp",
            "late-progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(baseline.text.is_empty());
        let current = read_progress(
            "omp",
            "late-progress",
            "conversation",
            Some(file.path()),
            None,
            true,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(current.text, "\n\nCurrent visible update");
        write!(file, "{}", progress_comment("Next visible update")).unwrap();
        let next = read_progress(
            "omp",
            "late-progress",
            "conversation",
            Some(file.path()),
            Some(&current.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(next.text, "\n\nNext visible update");
    }

    #[test]
    fn progress_continues_through_omp_tool_only_steps_without_exporting_payloads() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("tool-progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "tool-progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        write!(file, "{}", progress_comment("First commentary")).unwrap();
        let first = read_progress(
            "omp",
            "tool-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(first.text, "\n\nFirst commentary");
        for (name, failed) in [("read", false), ("write", true)] {
            write!(file, "{}", omp_message(None, "toolUse", json!([
                {"type":"thinking","thinking":"PRIVATE_REASONING"},
                {"type":"toolCall","id":"call","name":name,"arguments":{"path":"PRIVATE_ARGUMENT"}},
            ]))).unwrap();
            writeln!(
                file,
                "{}",
                json!({"type":"message","message":{
                    "role":"toolResult","toolName":name,"toolCallId":"call","isError":failed,
                    "content":[{"type":"text","text":"PRIVATE_OUTPUT"}],
                }})
            )
            .unwrap();
        }
        let tools = read_progress(
            "omp",
            "tool-progress",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(tools.text.is_empty());
        assert_eq!(tools.turn_id, first.turn_id);
        write!(file, "{}", progress_comment("Continued commentary")).unwrap();
        let continued = read_progress(
            "omp",
            "tool-progress",
            "conversation",
            Some(file.path()),
            Some(&tools.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(continued.text, "\n\nContinued commentary");
        write!(
            file,
            "{}",
            omp_message(
                None,
                "stop",
                json!([{"type":"text","text":"Separate final"}])
            )
        )
        .unwrap();
        let final_update = read_progress(
            "omp",
            "tool-progress",
            "conversation",
            Some(file.path()),
            Some(&continued.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(final_update.text.is_empty());
        let decoded =
            |cursor: &str| String::from_utf8(URL_SAFE_NO_PAD.decode(cursor).unwrap()).unwrap();
        // Mid-turn the cursor holds only the newest call's summary, as `tools` shows it.
        let mid = decoded(&tools.cursor);
        assert!(!mid.contains("PRIVATE_REASONING") && !mid.contains("PRIVATE_OUTPUT"));
        assert!(tools.tools.len() == 1 && tools.tools[0].done);
        assert!(!decoded(&final_update.cursor).contains("PRIVATE"));
    }

    #[test]
    fn progress_codex_excludes_function_activity_arguments_and_output() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", codex_header("tool-progress", dir.path())).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}})
        )
        .unwrap();
        let base = read_progress(
            "codex",
            "tool-progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        for (kind, name) in [
            ("function_call", "exec_command"),
            ("custom_tool_call", "apply_patch"),
        ] {
            writeln!(file, "{}", json!({"type":"response_item","payload":{
                "type":kind,"name":name,"call_id":"call","arguments":"PRIVATE_ARGUMENT","input":"PRIVATE_INPUT",
            }})).unwrap();
            writeln!(
                file,
                "{}",
                json!({"type":"response_item","payload":{
                    "type":format!("{kind}_output"),"call_id":"call","output":"PRIVATE_OUTPUT",
                }})
            )
            .unwrap();
        }
        writeln!(
            file,
            "{}",
            json!({"type":"response_item","payload":{
                "type":"function_call","name":"unsafe\nPRIVATE_NAME","arguments":"PRIVATE_ARGUMENT",
            }})
        )
        .unwrap();
        let tools = read_progress(
            "codex",
            "tool-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(tools.text.is_empty());
        let unchanged = read_progress(
            "codex",
            "tool-progress",
            "conversation",
            Some(file.path()),
            Some(&tools.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(unchanged.text.is_empty());
    }

    #[test]
    fn progress_omp_exports_only_proven_commentary_and_keeps_finals_independent() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        let final_base = read("omp", "progress", "conversation", Some(file.path()), None).unwrap();
        for role in ["toolResult", "developer", "bashExecution"] {
            writeln!(file, "{}", json!({"type":"message","message":{"role":role,"stopReason":"toolUse","content":[{"type":"text","text":"PRIVATE_ROLE"}]}})).unwrap();
        }
        for stop in ["error", "aborted", "unknown"] {
            write!(
                file,
                "{}",
                omp_message(None, stop, json!([{"type":"text","text":"PRIVATE_STOP"}]))
            )
            .unwrap();
        }
        write!(file, "{}", progress_comment("Visible update")).unwrap();
        writeln!(file, "{}", json!({"type":"message","message":{"role":"assistant","content":[
            {"type":"text","text":"Tool-bearing update"}, {"type":"toolCall","arguments":{"text":"PRIVATE_ARGUMENTS"}}
        ]}})).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                None,
                "length",
                json!([
                    {"type":"text","text":"Separate final"},
                    {"type":"toolCall","arguments":{"text":"PRIVATE_FINAL_TOOL"}}
                ])
            )
        )
        .unwrap();
        let result = read_progress(
            "omp",
            "progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(result.text, "\n\nVisible update\n\nTool-bearing update");
        assert_eq!(result.turn_id, base.turn_id);
        let decoded = String::from_utf8(URL_SAFE_NO_PAD.decode(&result.cursor).unwrap()).unwrap();
        assert!(!decoded.contains("PRIVATE"));
        assert!(!decoded.contains("Visible update"));
        let finals = read(
            "omp",
            "progress",
            "conversation",
            Some(file.path()),
            Some(&final_base.cursor),
        )
        .unwrap();
        assert_eq!(
            finals
                .messages
                .iter()
                .map(|message| message.text.as_str())
                .collect::<Vec<_>>(),
            ["Separate final"]
        );
        let again = read_progress(
            "omp",
            "progress",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(again.text.is_empty());
        assert_eq!(again.cursor, result.cursor);
    }

    #[test]
    fn progress_baseline_does_not_replay_partial_records_and_new_partials_wait() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let historical = progress_comment("Historical partial");
        write!(
            file,
            "{}{}{}",
            omp_header("partial-progress", dir.path()),
            progress_user(),
            &historical[..historical.len() - 1]
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "partial-progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(base.text.is_empty());
        assert!(base.turn_id.is_some());
        writeln!(file).unwrap();
        let committed = read_progress(
            "omp",
            "partial-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(committed.text.is_empty());
        let record = progress_comment("New complete commentary");
        write!(file, "{}", &record[..record.len() - 1]).unwrap();
        let pending = read_progress(
            "omp",
            "partial-progress",
            "conversation",
            Some(file.path()),
            Some(&committed.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(pending.text.is_empty());
        assert_eq!(pending.cursor, committed.cursor);
        writeln!(file).unwrap();
        let ready = read_progress(
            "omp",
            "partial-progress",
            "conversation",
            Some(file.path()),
            Some(&pending.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(ready.text, "\n\nNew complete commentary");
    }

    #[test]
    fn progress_user_and_steering_boundaries_drop_previous_reply_text() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("turns-progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "turns-progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        write!(
            file,
            "{}{}{}",
            progress_comment("Old turn"),
            progress_user(),
            progress_comment("New turn")
        )
        .unwrap();
        writeln!(file, "{}", json!({"type":"message","message":{"role":"user","steering":true,"content":"PRIVATE_STEER"}})).unwrap();
        write!(file, "{}", progress_comment("Steered reply")).unwrap();
        let result = read_progress(
            "omp",
            "turns-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_ne!(result.turn_id, base.turn_id);
        assert_eq!(result.text, "\n\nSteered reply");
        write!(file, "{}", progress_user()).unwrap();
        let next = read_progress(
            "omp",
            "turns-progress",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_ne!(next.turn_id, result.turn_id);
        assert!(next.text.is_empty());
    }

    #[test]
    fn progress_codex_uses_explicit_turns_and_never_reasoning_or_event_duplicates() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", codex_header("codex-progress", dir.path())).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn-one"}})
        )
        .unwrap();
        write!(
            file,
            "{}",
            codex_message(
                None,
                "commentary",
                json!([{"type":"output_text","text":"History"}])
            )
        )
        .unwrap();
        let base = read_progress(
            "codex",
            "codex-progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(base.turn_id.as_deref(), Some("turn-one"));
        assert!(base.text.is_empty());
        writeln!(
            file,
            "{}",
            json!({"type":"event_msg","payload":{"type":"turn_started","turn_id":"turn-two"}})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"event_msg","payload":{"type":"user_message","message":"PRIVATE_USER"}})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"turn_context","payload":{"turn_id":"turn-two"}})
        )
        .unwrap();
        for role in ["user", "tool", "developer"] {
            writeln!(file, "{}", json!({"type":"response_item","payload":{"type":"message","role":role,"phase":"commentary","content":[{"type":"output_text","text":"PRIVATE_ROLE"}]}})).unwrap();
        }
        writeln!(file, "{}", json!({"type":"event_msg","payload":{"type":"agent_message","phase":"commentary","message":"PRIVATE_DUPLICATE"}})).unwrap();
        writeln!(file, "{}", json!({"type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE_RESULT"}})).unwrap();
        write!(
            file,
            "{}",
            codex_message(
                None,
                "analysis",
                json!([{"type":"output_text","text":"PRIVATE_ANALYSIS"}])
            )
        )
        .unwrap();
        write!(file, "{}", codex_message(None, "commentary", json!([
            {"type":"reasoning","text":"PRIVATE_REASONING"}, {"type":"output_text","text":"Codex update"}
        ]))).unwrap();
        let result = read_progress(
            "codex",
            "codex-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(result.turn_id.as_deref(), Some("turn-two"));
        assert_eq!(result.text, "\n\nCodex update");
        write!(
            file,
            "{}",
            codex_message(
                None,
                "final_answer",
                json!([{"type":"output_text","text":"FINAL"}])
            )
        )
        .unwrap();
        let finished = read_progress(
            "codex",
            "codex-progress",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(finished.text.is_empty());
    }

    #[test]
    fn progress_replacement_truncation_and_session_change_rebaseline_without_replay() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("progress.jsonl");
        fs::write(
            &path,
            format!(
                "{}{}{}",
                omp_header("reset-progress", dir.path()),
                progress_user(),
                progress_comment("Old historical text")
            ),
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "reset-progress",
            "conversation",
            Some(&path),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        fs::write(
            &path,
            format!(
                "{}{}",
                omp_header("reset-progress", dir.path()),
                progress_user()
            ),
        )
        .unwrap();
        let truncated = read_progress(
            "omp",
            "reset-progress",
            "conversation",
            Some(&path),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(truncated.reset);
        assert!(truncated.text.is_empty());
        let replacement = dir.path().join("replacement");
        fs::write(
            &replacement,
            format!(
                "{}{}{}",
                omp_header("reset-progress", dir.path()),
                progress_user(),
                progress_comment("Replacement history")
            ),
        )
        .unwrap();
        fs::rename(&replacement, &path).unwrap();
        let replaced = read_progress(
            "omp",
            "reset-progress",
            "conversation",
            Some(&path),
            Some(&truncated.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(replaced.reset);
        assert!(replaced.text.is_empty());
        fs::write(
            &path,
            format!(
                "{}{}{}",
                omp_header("new-session", dir.path()),
                progress_user(),
                progress_comment("New session history")
            ),
        )
        .unwrap();
        let changed = read_progress(
            "omp",
            "new-session",
            "new-conversation",
            Some(&path),
            Some(&replaced.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(changed.reset);
        assert!(changed.text.is_empty());
    }

    #[test]
    fn progress_bounds_unicode_tail_and_fails_closed_without_turn_metadata() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("bounded-progress", dir.path())).unwrap();
        let base = read_progress(
            "omp",
            "bounded-progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        write!(file, "{}", progress_comment("No trustworthy turn")).unwrap();
        let unknown = read_progress(
            "omp",
            "bounded-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(unknown.text.is_empty());
        assert!(unknown.turn_id.is_none());
        write!(
            file,
            "{}{}",
            progress_user(),
            progress_comment(&format!("{}newest", "界".repeat(MAX_PROGRESS_TEXT_BYTES)))
        )
        .unwrap();
        let result = read_progress(
            "omp",
            "bounded-progress",
            "conversation",
            Some(file.path()),
            Some(&unknown.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(
            result.text,
            format!("{}newest", "界".repeat((MAX_PROGRESS_TEXT_BYTES - 6) / 3))
        );
        let unsupported = read_progress(
            "opencode",
            "",
            "",
            None,
            Some("invalid"),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(!unsupported.supported);
        assert!(unsupported.text.is_empty());
    }

    #[test]
    fn progress_read_errors_do_not_consume_final_messages() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("independent-progress", dir.path())).unwrap();
        let base = read(
            "omp",
            "independent-progress",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(
            file,
            "{}",
            omp_message(
                None,
                "stop",
                json!([{"type":"text","text":"Still delivered"}])
            )
        )
        .unwrap();
        assert!(
            read_progress(
                "omp",
                "independent-progress",
                "conversation",
                Some(file.path()),
                Some("invalid"),
                false,
                ProgressContent {
                    commentary: true,
                    reasoning: false,
                    tool_calls: false,
                    separate_responses: false,
                },
            )
            .is_err()
        );
        let finals = read(
            "omp",
            "independent-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(finals.messages[0].text, "Still delivered");
    }

    #[test]
    fn progress_large_backlog_resets_to_recent_turn_without_replaying() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("backlog-progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "backlog-progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        writeln!(file, "{}", json!({"type":"message","message":{"role":"toolResult","content":"x".repeat(MAX_SCAN_BYTES as usize)}})).unwrap();
        write!(
            file,
            "{}{}",
            progress_user(),
            progress_comment("Skipped backlog")
        )
        .unwrap();
        let reset = read_progress(
            "omp",
            "backlog-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(reset.reset);
        assert!(reset.text.is_empty());
        assert_ne!(reset.turn_id, base.turn_id);
        write!(file, "{}", progress_comment("Newest update")).unwrap();
        let newest = read_progress(
            "omp",
            "backlog-progress",
            "conversation",
            Some(file.path()),
            Some(&reset.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(newest.text, "\n\nNewest update");
        assert!(!newest.reset);
    }

    #[test]
    fn progress_malformed_record_cannot_hide_a_turn_boundary() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("malformed-progress", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "malformed-progress",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        write!(
            file,
            "{}invalid json\n{}",
            progress_comment("Old text"),
            progress_comment("Ambiguous turn")
        )
        .unwrap();
        let result = read_progress(
            "omp",
            "malformed-progress",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert!(result.reset);
        assert!(result.text.is_empty());
        assert!(result.turn_id.is_none());
        write!(
            file,
            "{}{}",
            progress_user(),
            progress_comment("Verified new turn")
        )
        .unwrap();
        let recovered = read_progress(
            "omp",
            "malformed-progress",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        assert_eq!(recovered.text, "\n\nVerified new turn");
    }

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";

    fn image_block(data: &str) -> Value {
        json!({"type":"image","mimeType":"image/png","data":data})
    }

    fn managed_image_session() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = crate::test_support::tempdir().unwrap();
        let cwd = dir.path().to_str().unwrap();
        let project = format!(
            "--{}--",
            cwd.trim_start_matches('/').replace(['/', '\\', ':'], "-")
        );
        let session = dir
            .path()
            .join("sessions")
            .join(project)
            .join("time_images.jsonl");
        fs::create_dir_all(session.parent().unwrap()).unwrap();
        let blobs = dir.path().join("blobs");
        fs::create_dir(&blobs).unwrap();
        fs::write(&session, omp_header("images", dir.path())).unwrap();
        (dir, session, blobs)
    }

    #[test]
    fn final_inline_image_only_advances_once_and_private_images_are_never_resolved() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("images", dir.path())).unwrap();
        let base = read("omp", "images", "conversation", Some(file.path()), None).unwrap();
        let private = image_block("blob:sha256:../../PRIVATE");
        let private_text = json!({"type":"text","text":"![private](local://../private.png)"});
        for role in ["user", "developer", "bashExecution", "fileMention"] {
            writeln!(file, "{}", json!({"type":"message","message":{"role":role,"stopReason":"stop","content":[private.clone(), private_text.clone()]}})).unwrap();
        }
        for stop in ["toolUse", "error", "aborted"] {
            write!(
                file,
                "{}",
                omp_message(None, stop, json!([private.clone(), private_text.clone()]))
            )
            .unwrap();
        }
        writeln!(file, "{}", json!({"type":"custom","images":[private]})).unwrap();
        write!(
            file,
            "{}",
            omp_message(Some("photo"), "stop", json!([image_block(PNG)]))
        )
        .unwrap();
        let result = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].id, "photo");
        assert!(result.messages[0].text.is_empty());
        assert_eq!(
            result.messages[0].images,
            vec![MessageImage {
                mime_type: "image/png".into(),
                data: PNG.into(),
            }]
        );
        assert!(result.messages[0].image_refs.is_empty());
        assert!(read_final(result.messages[0].final_reference.as_ref().unwrap()).is_err());
        let end = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
        )
        .unwrap();
        assert_eq!(end.cursor, result.cursor);
        assert!(end.messages.is_empty());
    }

    #[test]
    fn images_read_back_from_owner_uploads_are_recognized_by_their_call() {
        let dir = crate::test_support::tempdir().unwrap();
        let notifications = dir.path().join("notifications");
        let media = notifications.join("messaging-app-native-owner.media");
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
                json!({"type":"assistant","message":{"role":"assistant","content":[
                    {"type":"tool_use","id":id,"name":"Read","input":{"file_path":file}}]}})
            );
        }
        fs::write(&transcript, &text).unwrap();
        let offset = text.len() as u64;
        let result = |id: &str| {
            json!({"type":"user","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":id,"content":[{"type":"image"}]}]}})
        };
        let claude = Provider::Claude;
        assert!(reads_owner_upload(
            claude,
            &transcript,
            offset,
            &result("own"),
            &notifications
        ));
        assert!(!reads_owner_upload(
            claude,
            &transcript,
            offset,
            &result("other"),
            &notifications
        ));
        assert!(!reads_owner_upload(
            claude,
            &transcript,
            offset,
            &result("missing"),
            &notifications
        ));
        // A folder that only looks like an upload folder elsewhere is not one.
        assert!(!reads_owner_upload(
            claude,
            &transcript,
            offset,
            &result("own"),
            dir.path()
        ));

        let omp = dir.path().join("omp.jsonl");
        let call = json!({"type":"message","message":{"role":"assistant","content":[
            {"type":"toolCall","id":"c1","name":"read","arguments":{"path":upload}}]}});
        fs::write(&omp, format!("{call}\n")).unwrap();
        let answer = json!({"type":"message","message":{"role":"toolResult","toolCallId":"c1","content":[]}});
        let end = fs::metadata(&omp).unwrap().len();
        assert!(reads_owner_upload(
            Provider::Omp,
            &omp,
            end,
            &answer,
            &notifications
        ));
    }

    #[test]
    fn tool_images_deliver_once_without_private_text_or_final_references() {
        for use_blob in [false, true] {
            let (_dir, session, blobs) = managed_image_session();
            let mut file = OpenOptions::new().append(true).open(&session).unwrap();
            // Baseline must not resolve or replay historical tool images.
            write!(
                file,
                "{}",
                omp_tool_result("old", json!([image_block("not base64")]))
            )
            .unwrap();
            let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
            assert!(base.messages.is_empty());
            let bytes = STANDARD.decode(PNG).unwrap();
            let hash = format!("{:x}", Sha256::digest(&bytes));
            let data = if use_blob {
                format!("blob:sha256:{hash}")
            } else {
                PNG.into()
            };
            let record = omp_tool_result(
                "preview",
                json!([
                    {"type":"text","text":"PRIVATE ![secret](local://../secret.png)"},
                    {"type":"toolCall","arguments":{"path":"/private.png","image":image_block("invalid")}},
                    {"type":"result","content":[image_block("invalid")]},
                    image_block(&data)
                ]),
            );
            let offset = file.metadata().unwrap().len();
            file.write_all(&record.as_bytes()[..record.len() - 1])
                .unwrap();
            let incomplete = read(
                "omp",
                "images",
                "conversation",
                Some(&session),
                Some(&base.cursor),
            )
            .unwrap();
            assert!(incomplete.messages.is_empty());
            assert_eq!(incomplete.cursor, base.cursor);
            file.write_all(b"\n").unwrap();
            if use_blob {
                // Missing blobs fail atomically; the same cursor can retry once
                // the exact content-addressed blob becomes available.
                assert!(
                    read(
                        "omp",
                        "images",
                        "conversation",
                        Some(&session),
                        Some(&base.cursor)
                    )
                    .is_err()
                );
                fs::write(blobs.join(&hash), &bytes).unwrap();
            }
            let result = read(
                "omp",
                "images",
                "conversation",
                Some(&session),
                Some(&base.cursor),
            )
            .unwrap();
            assert_eq!(result.messages.len(), 1);
            let message = &result.messages[0];
            assert_eq!(message.id, "preview");
            assert!(message.text.is_empty());
            assert!(message.image_refs.is_empty());
            assert!(message.final_reference.is_none());
            assert_eq!(
                message.images,
                vec![MessageImage {
                    mime_type: "image/png".into(),
                    data: PNG.into()
                }]
            );
            let end = read(
                "omp",
                "images",
                "conversation",
                Some(&session),
                Some(&result.cursor),
            )
            .unwrap();
            assert_eq!(end.cursor, result.cursor);
            assert!(end.messages.is_empty());

            // Even a correctly bound, digest-valid reference cannot authorize
            // speaking the private text of a tool result.
            let metadata = file.metadata().unwrap();
            let mut reference = FinalReference {
                provider: "omp".into(),
                session_id: "images".into(),
                conversation: "conversation".into(),
                path: session.clone(),
                record_id: "preview".into(),
                digest: String::new(),
                offset,
                device: metadata.dev(),
                inode: metadata.ino(),
                machine: None,
                peer: None,
            };
            reference.digest = record_digest(&reference, record.as_bytes());
            assert!(read_final(&reference).is_err());
        }
    }

    #[test]
    fn image_attaches_only_to_last_text_fragment_and_reset_never_replays_it() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("images", dir.path());
        write!(file, "{header}").unwrap();
        let base = read("omp", "images", "conversation", Some(file.path()), None).unwrap();
        let text = format!(
            "```markdown\n{}\n![example](/private/image.png)\n```\n![real](local://later.png)",
            "界".repeat(MAX_TEXT_BYTES / 3 + 19)
        );
        let record = omp_message(
            Some("reply"),
            "length",
            json!([
                {"type":"text","text":text}, image_block(PNG)
            ]),
        );
        write!(file, "{record}").unwrap();
        let first = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.messages[0].images.is_empty());
        assert!(first.messages[0].image_refs.is_empty());
        let second = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(
            format!("{}{}", first.messages[0].text, second.messages[0].text),
            text
        );
        assert_ne!(first.messages[0].id, second.messages[0].id);
        assert_eq!(second.messages[0].images[0].data, PNG);
        assert_eq!(second.messages[0].image_refs, ["local://later.png"]);
        let retry = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(retry.messages, second.messages);
        let end = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&second.cursor),
        )
        .unwrap();
        assert!(end.messages.is_empty());
        let changed = omp_message(
            Some("new"),
            "stop",
            json!([
                {"type":"text","text":"![replacement](local://replacement.png)"}, image_block(PNG)
            ]),
        );
        fs::write(file.path(), format!("{header}{changed}")).unwrap();
        let reset = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert!(reset.reset && reset.messages.is_empty());
        let after = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&reset.cursor),
        )
        .unwrap();
        assert!(after.messages.is_empty());
    }

    #[test]
    fn managed_blob_and_sdk_display_hardlink_resolve_to_inline_bytes() {
        let (_dir, session, blobs) = managed_image_session();
        let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
        let bytes = STANDARD.decode(PNG).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        fs::write(blobs.join(&hash), bytes).unwrap();
        fs::hard_link(blobs.join(&hash), blobs.join(format!("{hash}.png"))).unwrap();
        let mut file = OpenOptions::new().append(true).open(&session).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("blob"),
                "stop",
                json!([image_block(&format!("blob:sha256:{hash}"))])
            )
        )
        .unwrap();
        let result = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages[0].images[0].data, PNG);
        assert!(
            read(
                "omp",
                "images",
                "conversation",
                Some(&session),
                Some(&result.cursor)
            )
            .unwrap()
            .messages
            .is_empty()
        );
        fs::remove_file(blobs.join(format!("{hash}.png"))).unwrap();
        let single = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(single.messages, result.messages);
    }

    #[test]
    fn unsafe_or_corrupt_blobs_fail_without_falling_back_to_other_paths() {
        use std::os::unix::fs::symlink;
        let (dir, _session, blobs) = managed_image_session();
        let bytes = STANDARD.decode(PNG).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let path = blobs.join(&hash);
        fs::write(&path, b"corrupt").unwrap();
        assert!(read_omp_blob(&blobs, &hash, "png").is_err());
        fs::write(&path, &bytes).unwrap();
        fs::hard_link(&path, blobs.join("unknown")).unwrap();
        assert!(read_omp_blob(&blobs, &hash, "png").is_err());
        fs::hard_link(&path, blobs.join(format!("{hash}.png"))).unwrap();
        assert!(read_omp_blob(&blobs, &hash, "png").is_err());
        fs::remove_file(blobs.join("unknown")).unwrap();
        assert!(read_omp_blob(&blobs, &hash, "webp").is_err());
        fs::remove_file(blobs.join(format!("{hash}.png"))).unwrap();
        let saved = blobs.join("saved");
        fs::rename(&path, &saved).unwrap();
        symlink(&saved, &path).unwrap();
        assert!(read_omp_blob(&blobs, &hash, "png").is_err());
        fs::remove_file(&path).unwrap();
        fs::rename(&saved, &path).unwrap();
        let alias = dir.path().join("alias");
        symlink(&blobs, &alias).unwrap();
        assert!(read_omp_blob(&alias, &hash, "png").is_err());
        let reference = image_block(&format!("blob:sha256:{hash}"));
        assert!(read_omp_image(&reference, None).is_err());
        assert!(read_omp_image(&image_block("blob:sha256:../../outside"), Some(&blobs)).is_err());
    }

    #[test]
    fn invalid_images_fail_boundedly_and_leave_cursor_recoverable() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("images", dir.path());
        write!(file, "{header}").unwrap();
        let base = read("omp", "images", "conversation", Some(file.path()), None).unwrap();
        for content in [
            json!([{"type":"image","mimeType":"image/gif","data":PNG}]),
            json!([image_block("not base64!")]),
            json!([image_block("")]),
            json!(vec![image_block(PNG); MAX_IMAGES + 1]),
            json!([image_block(&STANDARD.encode(vec![0; MAX_IMAGE_BYTES + 1]))]),
        ] {
            for record in [
                omp_message(None, "stop", content.clone()),
                omp_tool_result("invalid-tool-image", content),
            ] {
                fs::write(file.path(), format!("{header}{record}")).unwrap();
                assert!(
                    read(
                        "omp",
                        "images",
                        "conversation",
                        Some(file.path()),
                        Some(&base.cursor)
                    )
                    .is_err()
                );
            }
        }
        fs::write(
            file.path(),
            format!(
                "{header}{}",
                omp_message(Some("fixed"), "stop", json!([image_block(PNG)]))
            ),
        )
        .unwrap();
        let recovered = read(
            "omp",
            "images",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(recovered.messages[0].id, "fixed");
        assert_eq!(recovered.messages[0].images[0].data, PNG);
    }

    #[test]
    fn blob_batches_bound_total_payload_and_resume_at_next_whole_message() {
        let (_dir, session, blobs) = managed_image_session();
        let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
        let bytes = vec![0; MAX_IMAGE_BYTES];
        let hash = format!("{:x}", Sha256::digest(&bytes));
        fs::write(blobs.join(&hash), &bytes).unwrap();
        let mut file = OpenOptions::new().append(true).open(&session).unwrap();
        for index in 0..=MAX_IMAGES {
            write!(
                file,
                "{}",
                omp_message(
                    Some(&format!("photo-{index}")),
                    "stop",
                    json!([image_block(&format!("blob:sha256:{hash}"))])
                )
            )
            .unwrap();
        }
        let first = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&base.cursor),
        )
        .unwrap();
        let total: usize = first
            .messages
            .iter()
            .flat_map(|message| &message.images)
            .map(|image| image.data.len())
            .sum();
        assert_eq!(total, MAX_BATCH_IMAGE_BYTES);
        assert!(first.has_more);
        let second = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(second.messages.len(), 1);
        assert_eq!(second.messages[0].id, format!("photo-{MAX_IMAGES}"));
        assert_eq!(
            STANDARD.decode(&second.messages[0].images[0].data).unwrap(),
            bytes
        );
        assert!(!second.has_more);
    }

    fn codex_header(id: &str, cwd: &Path) -> String {
        format!(
            "{}\n",
            json!({"type":"session_meta","payload":{"id":id,"source":"cli","cwd":cwd}})
        )
    }

    fn codex_message(id: Option<&str>, phase: &str, content: Value) -> String {
        let mut value = json!({
            "type":"response_item",
            "payload":{"type":"message","role":"assistant","phase":phase,"content":content},
        });
        if let Some(id) = id {
            value["payload"]["id"] = json!(id);
        }
        format!("{value}\n")
    }

    #[test]
    fn codex_final_references_preserve_whole_markdown_and_skip_private_sources() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", codex_header("refs", dir.path())).unwrap();
        let private = "![private](local://../private.png)";
        write!(
            file,
            "{}",
            codex_message(
                Some("history"),
                "final_answer",
                json!([{"type":"output_text","text":private}])
            )
        )
        .unwrap();
        let base = read("codex", "refs", "conversation", Some(file.path()), None).unwrap();
        assert!(base.messages.is_empty());
        write!(
            file,
            "{}",
            codex_message(
                Some("commentary"),
                "commentary",
                json!([{"type":"output_text","text":private}])
            )
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"response_item","payload":{
            "type":"function_call_output","output":private}})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"response_item","payload":{
            "type":"message","role":"user","phase":"final_answer",
            "content":[{"type":"output_text","text":private}]}})
        )
        .unwrap();
        let text = format!(
            "```markdown\n{}\n![example](/private/image.png)\n```\n\
            [real](local://later.png) ![remote](https://example.com/image.png) /tmp/plain.png",
            "x".repeat(MAX_TEXT_BYTES)
        );
        write!(
            file,
            "{}",
            codex_message(
                Some("final"),
                "final_answer",
                json!([{"type":"reasoning","text":private},{"type":"output_text","text":text}])
            )
        )
        .unwrap();
        let first = read(
            "codex",
            "refs",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.messages[0].image_refs.is_empty());
        let second = read(
            "codex",
            "refs",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(
            format!("{}{}", first.messages[0].text, second.messages[0].text),
            text
        );
        assert_eq!(second.messages[0].image_refs, ["local://later.png"]);
        assert!(second.messages[0].images.is_empty());
        let end = read(
            "codex",
            "refs",
            "conversation",
            Some(file.path()),
            Some(&second.cursor),
        )
        .unwrap();
        assert!(end.messages.is_empty());
    }

    #[test]
    fn partial_json_waits_for_a_complete_newline() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("omp-partial", dir.path())).unwrap();
        let baseline = read(
            "omp",
            "omp-partial",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        write!(file, "{{\"type\":\"message\",\"message\":").unwrap();
        let pending = read(
            "omp",
            "omp-partial",
            "conversation",
            Some(file.path()),
            Some(&baseline.cursor),
        )
        .unwrap();
        assert!(pending.messages.is_empty());
        assert_eq!(pending.cursor, baseline.cursor);
        assert!(!pending.has_more);
        writeln!(file, "{{\"role\":\"assistant\",\"stopReason\":\"stop\",\"content\":[{{\"type\":\"text\",\"text\":\"done\"}}]}}}}").unwrap();
        let complete = read(
            "omp",
            "omp-partial",
            "conversation",
            Some(file.path()),
            Some(&pending.cursor),
        )
        .unwrap();
        assert_eq!(complete.messages[0].text, "done");
    }

    #[test]
    fn wrong_header_and_cursor_conversation_are_rejected() {
        let dir = crate::test_support::tempdir().unwrap();
        let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        std::fs::write(file.path(), omp_header("exact", dir.path())).unwrap();
        assert!(read("omp", "different", "conversation", Some(file.path()), None).is_err());
        let baseline = read("omp", "exact", "conversation", Some(file.path()), None).unwrap();
        assert!(
            read(
                "omp",
                "exact",
                "other-conversation",
                Some(file.path()),
                Some(&baseline.cursor)
            )
            .is_err()
        );
        let other = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        std::fs::write(other.path(), omp_header("other-session", dir.path())).unwrap();
        assert!(
            read(
                "omp",
                "other-session",
                "conversation",
                Some(other.path()),
                Some(&baseline.cursor)
            )
            .is_err()
        );
    }

    #[test]
    fn filters_non_final_and_private_content_for_both_providers() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut omp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(omp, "{}", omp_header("omp-filter", dir.path())).unwrap();
        let base = read("omp", "omp-filter", "conversation", Some(omp.path()), None).unwrap();
        write!(
            omp,
            "{}",
            omp_message(
                Some("tool"),
                "toolUse",
                json!([{"type":"text","text":"no"}])
            )
        )
        .unwrap();
        for stop in ["error", "aborted"] {
            write!(
                omp,
                "{}",
                omp_message(None, stop, json!([{"type":"text","text":"PRIVATE_FAILED"}]))
            )
            .unwrap();
        }
        for role in ["user", "toolResult"] {
            writeln!(omp, "{}", json!({"type":"message","message":{"role":role,"stopReason":"stop","content":[{"type":"text","text":"PRIVATE_ROLE"}]}})).unwrap();
        }
        write!(
            omp,
            "{}",
            omp_message(
                Some("thinking"),
                "stop",
                json!([{"type":"thinking","thinking":"no"}])
            )
        )
        .unwrap();
        write!(omp, "{}", omp_message(Some("final"), "length", json!([{"type":"thinking","thinking":"no"},{"type":"text","text":"    yes\n"},{"type":"toolCall","name":"no"}]))).unwrap();
        let result = read(
            "omp",
            "omp-filter",
            "conversation",
            Some(omp.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].id, "final");
        assert_eq!(result.messages[0].text, "    yes\n");
        assert!(result.messages[0].images.is_empty());
        assert!(result.messages[0].image_refs.is_empty());

        let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(codex, "{}", codex_header("codex-filter", dir.path())).unwrap();
        let base = read(
            "codex",
            "codex-filter",
            "conversation",
            Some(codex.path()),
            None,
        )
        .unwrap();
        writeln!(codex, "{}", json!({"type":"event_msg","payload":{"type":"agent_message","message":"\tyes\n","phase":"final_answer"}})).unwrap();
        write!(
            codex,
            "\n{}\n",
            codex_message(
                Some("reasoning"),
                "commentary",
                json!([{"type":"output_text","text":"no"}])
            )
        )
        .unwrap();
        writeln!(codex, "{}", json!({"type":"response_item","payload":{"type":"message","role":"user","phase":"final_answer","content":[{"type":"output_text","text":"PRIVATE_USER"}]}})).unwrap();
        writeln!(codex, "{}", json!({"type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE_TOOL"}})).unwrap();
        write!(
            codex,
            "{}",
            codex_message(
                Some("final"),
                "final_answer",
                json!([{"type":"reasoning","text":"no"},{"type":"output_text","text":"\tyes\n"}])
            )
        )
        .unwrap();
        let result = read(
            "codex",
            "codex-filter",
            "conversation",
            Some(codex.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages.len(), 1);
        assert_eq!(result.messages[0].id, "final");
        assert_eq!(result.messages[0].text, "\tyes\n");
        assert!(result.messages[0].images.is_empty());
        assert!(result.messages[0].image_refs.is_empty());
    }

    #[test]
    fn oversized_provider_ids_use_bounded_stable_fallbacks() {
        let dir = crate::test_support::tempdir().unwrap();
        let oversized_id = "x".repeat(MAX_MESSAGE_ID_BYTES + 1);
        for provider in ["omp", "codex"] {
            let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            let (header, message) = if provider == "omp" {
                (
                    omp_header("ids", dir.path()),
                    omp_message(
                        Some(&oversized_id),
                        "stop",
                        json!([{"type":"text","text":"visible"}]),
                    ),
                )
            } else {
                (
                    codex_header("ids", dir.path()),
                    codex_message(
                        Some(&oversized_id),
                        "final_answer",
                        json!([{"type":"output_text","text":"visible"}]),
                    ),
                )
            };
            write!(file, "{header}").unwrap();
            let baseline = read(provider, "ids", "conversation", Some(file.path()), None).unwrap();
            write!(file, "{message}").unwrap();
            let delta = read(
                provider,
                "ids",
                "conversation",
                Some(file.path()),
                Some(&baseline.cursor),
            )
            .unwrap();
            assert_eq!(delta.messages[0].text, "visible");
            assert!(delta.messages[0].id.len() <= MAX_MESSAGE_ID_BYTES);
            let replay = read(
                provider,
                "ids",
                "conversation",
                Some(file.path()),
                Some(&baseline.cursor),
            )
            .unwrap();
            assert_eq!(delta.messages, replay.messages);
        }
    }

    #[test]
    fn bounded_continuation_advances_without_replaying_messages() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("omp-bounded", dir.path())).unwrap();
        let mut cursor = read(
            "omp",
            "omp-bounded",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap()
        .cursor;
        for index in 0..(MAX_MESSAGES + 2) {
            write!(
                file,
                "{}",
                omp_message(
                    Some(&format!("m{index}")),
                    "stop",
                    json!([{ "type":"text", "text":format!("reply-{index}") }])
                )
            )
            .unwrap();
        }
        let first = read(
            "omp",
            "omp-bounded",
            "conversation",
            Some(file.path()),
            Some(&cursor),
        )
        .unwrap();
        assert_eq!(first.messages.len(), MAX_MESSAGES);
        assert!(first.has_more);
        cursor = first.cursor;
        let second = read(
            "omp",
            "omp-bounded",
            "conversation",
            Some(file.path()),
            Some(&cursor),
        )
        .unwrap();
        assert_eq!(second.messages.len(), 2);
        assert_eq!(second.messages[0].text, format!("reply-{MAX_MESSAGES}"));
        assert_eq!(
            second.messages[1].text,
            format!("reply-{}", MAX_MESSAGES + 1)
        );
        assert!(!second.has_more);
    }

    #[test]
    fn truncation_resets_to_current_complete_end_without_replay() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("omp-reset", dir.path());
        write!(file, "{}", header).unwrap();
        let baseline = read("omp", "omp-reset", "conversation", Some(file.path()), None).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("old"),
                "stop",
                json!([{ "type":"text", "text":"old" }])
            )
        )
        .unwrap();
        let old = read(
            "omp",
            "omp-reset",
            "conversation",
            Some(file.path()),
            Some(&baseline.cursor),
        )
        .unwrap();
        file.as_file_mut().set_len(header.len() as u64).unwrap();
        let reset = read(
            "omp",
            "omp-reset",
            "conversation",
            Some(file.path()),
            Some(&old.cursor),
        )
        .unwrap();
        assert!(reset.reset);
        assert!(reset.messages.is_empty());
        file.seek(SeekFrom::End(0)).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("new"),
                "stop",
                json!([{ "type":"text", "text":"new" }])
            )
        )
        .unwrap();
        let fresh = read(
            "omp",
            "omp-reset",
            "conversation",
            Some(file.path()),
            Some(&reset.cursor),
        )
        .unwrap();
        assert_eq!(fresh.messages[0].id, "new");
    }

    #[test]
    fn long_unicode_replies_paginate_losslessly_with_stable_distinct_ids() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("long", dir.path())).unwrap();
        let base = read("omp", "long", "conversation", Some(file.path()), None).unwrap();
        let text = "界".repeat(MAX_TEXT_BYTES / 3 + 19);
        let oversized_id = "x".repeat(MAX_MESSAGE_ID_BYTES + 1);
        write!(
            file,
            "{}",
            omp_message(
                Some(&oversized_id),
                "stop",
                json!([{"type":"text","text":text}])
            )
        )
        .unwrap();
        let first = read(
            "omp",
            "long",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.has_more);
        assert!(first.messages[0].id.len() <= MAX_MESSAGE_ID_BYTES);
        assert!(first.messages[0].text.len() <= MAX_TEXT_BYTES);
        let replay = read(
            "omp",
            "long",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(first.messages, replay.messages);
        let second = read(
            "omp",
            "long",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert!(!second.has_more);
        assert_ne!(first.messages[0].id, second.messages[0].id);
        assert_eq!(
            format!("{}{}", first.messages[0].text, second.messages[0].text),
            text
        );
        let end = read(
            "omp",
            "long",
            "conversation",
            Some(file.path()),
            Some(&second.cursor),
        )
        .unwrap();
        assert!(end.messages.is_empty());
        assert_eq!(end.cursor, second.cursor);
    }

    #[test]
    fn a_record_larger_than_scan_budget_does_not_stall_following_replies() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("large", dir.path())).unwrap();
        let base = read("omp", "large", "conversation", Some(file.path()), None).unwrap();
        writeln!(file, "{}", json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":"x".repeat(MAX_SCAN_BYTES as usize)}]}})).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("after"),
                "stop",
                json!([{"type":"text","text":"visible"}])
            )
        )
        .unwrap();
        let first = read(
            "omp",
            "large",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.messages.is_empty());
        assert!(first.has_more);
        let second = read(
            "omp",
            "large",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(second.messages.len(), 1);
        assert_eq!(second.messages[0].id, "after");
        assert_eq!(second.messages[0].text, "visible");
        assert!(second.messages[0].images.is_empty());
        assert!(second.messages[0].image_refs.is_empty());
        assert!(!second.has_more);
    }

    #[test]
    fn oversized_records_and_cursors_fail_explicitly_without_advancing() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(file, "{}", omp_header("bounds", dir.path())).unwrap();
        let base = read("omp", "bounds", "conversation", Some(file.path()), None).unwrap();
        assert!(
            read(
                "omp",
                "bounds",
                "conversation",
                Some(file.path()),
                Some(&"x".repeat(MAX_CURSOR_BYTES + 1))
            )
            .is_err()
        );
        assert!(
            read(
                "omp",
                "bounds",
                "conversation",
                Some(file.path()),
                Some("invalid")
            )
            .is_err()
        );
        file.write_all(&vec![b'x'; MAX_LINE_BYTES + 1]).unwrap();
        assert!(
            read(
                "omp",
                "bounds",
                "conversation",
                Some(file.path()),
                Some(&base.cursor)
            )
            .is_err()
        );
        file.as_file_mut()
            .set_len(decode_cursor(&base.cursor).unwrap().offset)
            .unwrap();
        file.seek(SeekFrom::End(0)).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("recovered"),
                "stop",
                json!([{"type":"text","text":"visible"}])
            )
        )
        .unwrap();
        let recovered = read(
            "omp",
            "bounds",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(recovered.messages[0].text, "visible");
    }

    #[test]
    fn replacement_and_in_place_rewrite_reset_without_replaying_history() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("exact.jsonl");
        let header = omp_header("reset", dir.path());
        let old = omp_message(Some("old"), "stop", json!([{"type":"text","text":"old"}]));
        std::fs::write(&path, format!("{header}{old}")).unwrap();
        let base = read("omp", "reset", "conversation", Some(&path), None).unwrap();
        let new = omp_message(Some("new"), "stop", json!([{"type":"text","text":"new"}]));
        std::fs::write(&path, format!("{header}{new}")).unwrap();
        let rewritten = read(
            "omp",
            "reset",
            "conversation",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(rewritten.reset && rewritten.messages.is_empty());
        let replacement = dir.path().join("replacement.jsonl");
        std::fs::write(&replacement, format!("{header}{old}")).unwrap();
        std::fs::rename(replacement, &path).unwrap();
        let replaced = read(
            "omp",
            "reset",
            "conversation",
            Some(&path),
            Some(&rewritten.cursor),
        )
        .unwrap();
        assert!(replaced.reset && replaced.messages.is_empty());
        std::fs::remove_file(&path).unwrap();
        assert!(
            read(
                "omp",
                "reset",
                "conversation",
                Some(&path),
                Some(&replaced.cursor)
            )
            .is_err()
        );
    }

    #[test]
    fn rewriting_pending_long_reply_never_joins_unrelated_fragments() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = omp_header("parts", dir.path());
        write!(file, "{header}").unwrap();
        let base = read("omp", "parts", "conversation", Some(file.path()), None).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                Some("reply"),
                "stop",
                json!([{"type":"text","text":"a".repeat(MAX_TEXT_BYTES + 10)}])
            )
        )
        .unwrap();
        let first = read(
            "omp",
            "parts",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.has_more);
        let changed = omp_message(
            Some("reply"),
            "stop",
            json!([{"type":"text","text":"b".repeat(MAX_TEXT_BYTES + 10)}]),
        );
        std::fs::write(file.path(), format!("{header}{changed}")).unwrap();
        let reset = read(
            "omp",
            "parts",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert!(reset.reset && reset.messages.is_empty());
    }

    #[test]
    fn baseline_skips_old_replies_but_retains_an_incomplete_final_record() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let old = omp_message(Some("old"), "stop", json!([{"type":"text","text":"old"}]));
        let pending = omp_message(None, "stop", json!([{"type":"text","text":"pending"}]));
        write!(
            file,
            "{}{old}{}",
            omp_header("baseline", dir.path()),
            pending.trim_end()
        )
        .unwrap();
        let base = read("omp", "baseline", "conversation", Some(file.path()), None).unwrap();
        assert!(base.messages.is_empty());
        writeln!(file).unwrap();
        let completed = read(
            "omp",
            "baseline",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(completed.messages.len(), 1);
        assert_eq!(completed.messages[0].text, "pending");
        let replay = read(
            "omp",
            "baseline",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(replay.messages[0].id, completed.messages[0].id);
    }

    #[test]
    fn unsupported_providers_return_an_empty_supported_false_result() {
        let result = read("unknown", "id", "conversation", None, None).unwrap();
        assert!(!result.supported);
        assert!(result.messages.is_empty());
        assert!(result.cursor.is_empty());
    }
}
