//! Open-turn live progress, reasoning, tool calls, and edit tracking.

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use super::super::Kit;
use super::log::{record_source, stamp_ms, words_part};
use super::scan::run_boundary;
use super::{MAX_LINE_BYTES, NOFOLLOW, NONBLOCK, anchor};
use crate::wire::{ToolCall, row_source};
use crate::{MAX_SCAN_BYTES, ParseContext, ProgressItem, TurnEvent, hash_bytes};
use vendetta_protocol::relayed::{EditStatus, LiveEdit};
use vendetta_protocol::{
    MAX_CURSOR_BYTES, MAX_MESSAGE_ID_BYTES, MAX_PROGRESS_TEXT_BYTES, Piece, ProgressContent,
    SOURCE_MARK, THINKING, take_pieces, trim_progress,
};

pub(crate) struct ProgressResult {
    pub(crate) cursor: String,
    pub(crate) text: String,
    /// The open turn's tool calls not yet answered, oldest first, or with
    /// none open its newest call, done.
    pub(crate) tools: Vec<ToolCall>,
    pub(crate) edits: Vec<LiveEdit>,
    /// Which records the text's responses are from, when edits are asked for.
    pub(crate) pieces: Vec<Piece>,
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
    /// Never compared, as in [`super::read_final`].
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
    /// The keys of the newest edits the turn made not yet answered, so a
    /// later poll settles them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    edit_keys: Vec<String>,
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
                && cursor.path_hash == path_hash =>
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
                edit_keys: Vec::new(),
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
    let mut accum = ProgressAccum {
        text: String::new(),
        edits: Vec::new(),
        reset,
    };
    // A baseline is already at the last committed record. An incomplete last
    // record remains unconsumed until its newline arrives.
    scan_progress(&mut file, len, provider, &mut cursor, &mut accum, content)?;
    let ProgressAccum {
        mut text,
        edits,
        reset,
    } = accum;
    let pieces = take_pieces(&mut text);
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
        edits,
        pieces,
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

struct ProgressAccum {
    text: String,
    edits: Vec<LiveEdit>,
    reset: bool,
}

fn scan_progress(
    file: &mut File,
    len: u64,
    provider: &Kit,
    cursor: &mut ProgressCursor,
    accum: &mut ProgressAccum,
    content: ProgressContent,
) -> Result<()> {
    let text = &mut accum.text;
    let edits = &mut accum.edits;
    let reset = &mut accum.reset;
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
                let context = ParseContext {
                    line_start: cursor.offset,
                    line_hash: hash_bytes(&line),
                    blob_root: None,
                    text_end: usize::MAX,
                };
                append_progress(provider, &value, &context, text, content);
                if content.tool_calls {
                    let marking = content
                        .edits
                        .then_some((&mut *edits, &mut cursor.edit_keys));
                    append_tool_calls(provider, &value, text, marking);
                }
                if content.edits {
                    settle_edits(provider, &value, edits, &mut cursor.edit_keys);
                }
                track_calls(provider, &value, &mut cursor.calls, &mut cursor.last);
            }
            if progress_turn(provider, &value, cursor.offset, cursor) {
                text.clear();
                edits.clear();
                cursor.edit_keys.clear();
                cursor.calls.clear();
                cursor.last = None;
            }
            if cursor.closed {
                cursor.edit_keys.clear();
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
            cursor.edit_keys.clear();
            text.clear();
            edits.clear();
            *reset = true;
        }
        cursor.offset += count as u64;
    }
    Ok(())
}

// Association comes from the persisted input record, never an assistant echo.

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

fn append_progress(
    provider: &Kit,
    value: &Value,
    context: &ParseContext<'_>,
    text: &mut String,
    selected: ProgressContent,
) {
    let mut commentary_started = false;
    let mut thoughts = 0;
    let mark = |part| {
        if !(selected.edits && selected.separate_responses) {
            return String::new();
        }
        Piece {
            at: 0,
            source: row_source(&record_source(provider, value, context), part),
            ts_ms: stamp_ms(value).unwrap_or(0),
        }
        .mark()
    };
    for item in provider.progress_items(value) {
        match item {
            ProgressItem::Thinking(part) if selected.reasoning && !part.is_empty() => {
                let blank = part.trim().is_empty();
                let part = agent_text(part);
                if selected.separate_responses {
                    let mark = if blank { String::new() } else { mark(thoughts) };
                    append_progress_thinking(text, &mark, &part);
                } else {
                    append_progress_reasoning(text, &part);
                }
                commentary_started = false;
                thoughts += u32::from(!blank);
            }
            ProgressItem::Commentary(part) if selected.commentary && !part.is_empty() => {
                if !commentary_started {
                    // Include separators in deltas across successive polls too.
                    let start = match selected.separate_responses {
                        true => format!("\n\n\u{2029}{}", mark(words_part(provider, value))),
                        false => "\n\n".into(),
                    };
                    append_progress_suffix(text, &start);
                    commentary_started = true;
                }
                append_progress_suffix(text, &agent_text(part));
            }
            _ => {}
        }
    }
}

/// Agent text without the markers, so only Vendetta places them.
pub(super) fn agent_text(text: &str) -> std::borrow::Cow<'_, str> {
    const MARKS: [char; 3] = [THINKING, vendetta_protocol::relayed::EDIT_MARK, SOURCE_MARK];
    if text.contains(MARKS) {
        text.replace(MARKS, "").into()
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

/// The most edits a poll returns, the newest, and the most open ones its cursor keeps.
const MAX_EDITS: usize = 48;
const MAX_EDIT_KEYS: usize = 32;

/// Appends each tool call's line; with `marking`, a call with an ID also
/// puts its key after its line, and one that edits files its diff in the edits.
fn append_tool_calls(
    provider: &Kit,
    value: &Value,
    text: &mut String,
    mut marking: Option<(&mut Vec<LiveEdit>, &mut Vec<String>)>,
) {
    let (found, ids) = if marking.is_some() {
        (
            provider.plugin.edit_calls(value),
            provider.plugin.call_ids(value),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    for (index, (_, name, input)) in provider.plugin.calls(value).into_iter().enumerate() {
        let line = crate::tool_line(name, &tool_input(provider, input));
        let mut line = agent_text(&line).into_owned();
        if let Some((edits, keys)) = marking.as_mut() {
            let call = found.iter().find(|call| call.index == index);
            let id = call
                .and_then(|call| call.id.clone())
                .or_else(|| ids.get(index).cloned().flatten());
            if let Some(id) = id {
                let key = crate::edits::key_of(&id);
                line.push(vendetta_protocol::relayed::EDIT_MARK);
                line.push_str(&key);
                line.push(vendetta_protocol::relayed::EDIT_MARK);
                if let Some(call) = call
                    && let Some(edit) = crate::edits::live_edit(key, call)
                {
                    if call.confirmed {
                        keys.retain(|key| key != &edit.key);
                        keys.push(edit.key.clone());
                        if keys.len() > MAX_EDIT_KEYS {
                            keys.remove(0);
                        }
                    }
                    edits.retain(|held| held.key != edit.key);
                    edits.push(edit);
                    if edits.len() > MAX_EDITS {
                        edits.remove(0);
                    }
                }
            }
        }
        append_progress_suffix(text, "\n\n");
        append_progress_suffix(text, &line);
    }
}

/// Settles the edits a record's results answer: one made in this poll takes
/// its status, an earlier one's comes as an update with no files.
fn settle_edits(provider: &Kit, value: &Value, edits: &mut Vec<LiveEdit>, keys: &mut Vec<String>) {
    if edits.is_empty() && keys.is_empty() {
        return;
    }
    let answered = provider.answered(value);
    if answered.is_empty() {
        return;
    }
    let failed = provider.plugin.failed(value);
    for id in answered {
        let key = crate::edits::key_of(id);
        let status = if failed.contains(&id) {
            EditStatus::Failed
        } else {
            EditStatus::Applied
        };
        if let Some(held) = edits.iter_mut().find(|held| held.key == key) {
            held.status = status;
        } else if keys.contains(&key) {
            edits.push(LiveEdit {
                key: key.clone(),
                status,
                files: Vec::new(),
            });
        } else {
            continue;
        }
        keys.retain(|open| open != &key);
    }
}

pub(super) fn append_progress_reasoning(text: &mut String, part: &str) {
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

/// Reasoning as a separate response: U+2029, the thinking marker and its record's `mark` begin it,
/// and U+2029 ends it so what follows is not thinking.
fn append_progress_thinking(text: &mut String, mark: &str, part: &str) {
    const START: &str = "\n\n\u{2029}";
    const END: &str = "\u{2029}";
    let room = MAX_PROGRESS_TEXT_BYTES - START.len() - THINKING.len_utf8() - mark.len() - END.len();
    let mut start = part.len().saturating_sub(room);
    while !part.is_char_boundary(start) {
        start += 1;
    }
    if start > 0 {
        text.clear();
    }
    text.push_str(START);
    text.push(THINKING);
    text.push_str(mark);
    text.push_str(&part[start..]);
    text.push_str(END);
    trim_progress(text);
}

pub(super) fn append_progress_suffix(text: &mut String, part: &str) {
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
