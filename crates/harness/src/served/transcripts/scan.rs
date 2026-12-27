//! Record scanning, continuation checks, upload filtering, and message parsing.

use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::FileExt,
    path::Path,
    time::Duration,
};

use super::super::Kit;
use super::log::{record_source, words_part};
use super::{
    Cursor, MAX_BATCH_IMAGE_BYTES, MAX_LINE_BYTES, MAX_MESSAGES, MAX_TEXT_BYTES, Scan,
    complete_end, record_digest, stamp,
};
use crate::Message;
use crate::wire::row_source;
use crate::{MAX_SCAN_BYTES, ParseContext, hash_bytes};
use vendetta_protocol::{FinalReference, deadline};

// The run's plugin still verifies the run before its output is held back.
pub(super) fn run_boundary(provider: &Kit, value: &Value) -> Option<Option<String>> {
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

/// How long a transient error waits for its continuation before it is shown;
/// the Claude mod's longest pause is 2 minutes.
const CONTINUATION_WAIT: Duration = Duration::from_secs(150);

/// When a record that waits `wait` for what may follow it is shown as it is
/// (Unix ms); `None` once it is.
fn held_until(value: &Value, wait: Duration) -> Option<i64> {
    let written = chrono::DateTime::parse_from_rfc3339(stamp(value)?).ok()?;
    let until = written.timestamp_millis() + wait.as_millis() as i64;
    (chrono::Utc::now().timestamp_millis() < until).then_some(until)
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
pub(super) fn continued(
    file: &File,
    provider: &Kit,
    offset: u64,
    end: u64,
) -> Result<Option<bool>> {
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
const LINKS_WAIT: Duration = Duration::from_secs(5);

/// A final reply whose links its integration checks before the turn ends.
/// A final whose harness marks a turn's true end waits for that mark; one
/// whose harness does not, only while it links `vendetta://`.
pub(super) fn sent_back_maybe(provider: &Kit, value: &Value) -> bool {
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

/// Whether the conversation record after `offset` sends the final before it
/// back for its links: `None` while none has been written yet.
pub(super) fn links_continued(
    file: &File,
    provider: &Kit,
    offset: u64,
    end: u64,
) -> Result<Option<bool>> {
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

pub(super) fn baseline(file: &mut File, len: u64, provider: &Kit) -> Result<Scan> {
    Ok(Scan {
        messages: Vec::new(),
        offset: complete_end(file, len)?,
        text_offset: 0,
        line_hash: None,
        has_more: false,
        awaiting_user_since_ms: None,
        schedule_run: baseline_run(file, len, provider)?,
        claude_final: None,
        held_until_ms: None,
    })
}

pub(super) fn scan(
    file: &mut File,
    cursor: &Cursor,
    provider: &Kit,
    len: u64,
    blob_root: Option<&Path>,
    path: &Path,
    ended: bool,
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
        held_until_ms: None,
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
                None if !ended => {
                    let wait = deadline("CONTINUATION_WAIT", CONTINUATION_WAIT);
                    result.held_until_ms = held_until(value, wait);
                    if result.held_until_ms.is_some() {
                        break;
                    }
                }
                Some(false) | None => {}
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
                None if !ended => {
                    result.held_until_ms = held_until(value, deadline("LINKS_WAIT", LINKS_WAIT));
                    if result.held_until_ms.is_some() {
                        break;
                    }
                }
                Some(false) | None => {}
            }
        }
        if let Some(value) = &value
            && provider.is_tool_result(value)
            && reads_owner_upload(
                provider,
                path,
                result.offset,
                value,
                &vendetta_protocol_rt::notifications_directory(),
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
            let source = value.as_ref().filter(|_| is_final).map(|value| {
                let context = ParseContext {
                    line_start: result.offset,
                    line_hash,
                    blob_root: None,
                    text_end: usize::MAX,
                };
                let source = record_source(provider, value, &context);
                row_source(&source, words_part(provider, value))
            });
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
                error: value.as_ref().is_some_and(|value| provider.is_error(value)),
                record: value.as_ref().and_then(stamp).and_then(|stamp| {
                    let at = chrono::DateTime::parse_from_rfc3339(stamp).ok()?;
                    Some(vendetta_protocol::relayed::Record {
                        ts_ms: at.timestamp_millis(),
                        key: line_hash,
                        source,
                    })
                }),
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
pub(super) fn reads_owner_upload(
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
        error: false,
        record: None,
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
pub(super) fn attach_images(text: &mut String) -> Vec<String> {
    let (references, left_out) = vendetta_media::image_references_within(text);
    crate::note_images_left_out(text, left_out, 0);
    references
}
