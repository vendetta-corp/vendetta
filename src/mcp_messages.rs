use anyhow::{Context, Result, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
};

use crate::tmux;

const MAX_CURSOR_BYTES: usize = 8 * 1024;
const MAX_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MESSAGES: usize = 64;
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_MESSAGE_ID_BYTES: usize = 256;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_IMAGE_BASE64_BYTES: usize = MAX_IMAGE_BYTES.div_ceil(3) * 4;
const MAX_IMAGES: usize = 10;
// A full ten-image record must fit, but 64 records must not accumulate 5 GiB.
const MAX_BATCH_IMAGE_BYTES: usize = MAX_IMAGE_BASE64_BYTES * MAX_IMAGES;
const NOFOLLOW: i32 = 0x20000;
const NONBLOCK: i32 = 0x800;
const DIRECTORY: i32 = 0x10000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Message {
    pub id: String,
    pub text: String,
    pub images: Vec<MessageImage>,
    pub image_refs: Vec<String>,
    pub final_reference: Option<FinalReference>,
    pub reminder_key: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct MessageImage {
    pub mime_type: String,
    pub data: String,
}

impl std::fmt::Debug for MessageImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MessageImage")
            .field("mime_type", &self.mime_type)
            .field("encoded_bytes", &self.data.len())
            .finish()
    }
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

/// Durable identity only: never contains assistant text or image data.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FinalReference {
    pub provider: String,
    pub session_id: String,
    pub conversation: String,
    pub path: PathBuf,
    pub record_id: String,
    pub digest: String,
    pub offset: u64,
    pub device: u64,
    pub inode: u64,
}

impl FinalReference {
    pub fn validate(&self) -> Result<()> {
        ensure!(supports(&self.provider), "Unsupported final provider");
        ensure!(
            !self.session_id.is_empty()
                && self.session_id.len() <= MAX_CURSOR_BYTES
                && !self.conversation.is_empty()
                && self.conversation.len() <= MAX_CURSOR_BYTES
                && !self.record_id.is_empty()
                && self.record_id.len() <= MAX_MESSAGE_ID_BYTES
                && self.path.is_absolute()
                && self.path.as_os_str().len() <= MAX_CURSOR_BYTES
                && self.digest.len() == 64
                && self.digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Invalid final reference"
        );
        Ok(())
    }

    fn record_digest(&self, line: &[u8]) -> String {
        let mut digest = Sha256::new();
        for part in [
            self.provider.as_bytes(),
            self.session_id.as_bytes(),
            self.conversation.as_bytes(),
            self.path.as_os_str().as_bytes(),
            self.record_id.as_bytes(),
        ] {
            digest.update((part.len() as u64).to_le_bytes());
            digest.update(part);
        }
        digest.update(line);
        format!("{:x}", digest.finalize())
    }
}

/// Reopen only this transcript and require one unchanged final record.
/// OMP may relocate the record during an atomic rewrite, but never replace it.
pub(crate) fn read_final(reference: &FinalReference) -> Result<String> {
    reference.validate()?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(&reference.path)
        .context("Exact final transcript is unavailable")?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.dev() == reference.device
            && (reference.provider == "omp" || metadata.ino() == reference.inode),
        "Final transcript identity changed"
    );
    ensure!(
        tmux::session_metadata_file(&mut file, &reference.provider, &reference.session_id)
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
        if reference.provider == "claude" {
            validate_claude_record(&value, &reference.session_id)?;
        }
        let id = if reference.provider == "codex" {
            value["payload"]["id"]
                .as_str()
                .or_else(|| value["id"].as_str())
        } else if reference.provider == "claude" {
            value["uuid"].as_str()
        } else {
            value["id"].as_str()
        };
        let id = id
            .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
            .map(str::to_owned)
            .unwrap_or_else(|| fallback_id(&reference.provider, offset, hash_bytes(&line)));
        if id == reference.record_id {
            ensure!(found.is_none(), "Final record is ambiguous");
            ensure!(
                (reference.provider == "omp" || offset == reference.offset)
                    && reference.record_digest(&line) == reference.digest,
                "Final record changed"
            );
            let (content, text_type) = if matches!(reference.provider.as_str(), "omp" | "claude") {
                (&value["message"]["content"], "text")
            } else {
                (&value["payload"]["content"], "output_text")
            };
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
            let message = match reference.provider.as_str() {
                "omp" => parse_omp(&value, offset, hash_bytes(&line), None, 0)?,
                "codex" => parse_codex(&value, offset, hash_bytes(&line)),
                "claude" => parse_claude(&value, 0)?,
                _ => None,
            }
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
            && tmux::session_metadata_file(&mut file, &reference.provider, &reference.session_id)
                .is_some(),
        "Final transcript changed while reading"
    );
    found.context("Exact final record is unavailable")
}

pub(crate) fn supports(provider: &str) -> bool {
    matches!(provider, "omp" | "codex" | "claude")
}

/// Reserve a reply baseline before input when OMP/Claude has no transcript yet.
/// A later file must contain a new real user record before any replies are exported.
pub(crate) fn prepare_input(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
) -> Result<String> {
    let since = chrono::Utc::now().timestamp_millis();
    match read(provider, session_id, conversation, hint, None) {
        Ok(result) => Ok(result.cursor),
        Err(error) if matches!(provider, "omp" | "claude") && missing_file(&error) => {
            deferred_cursor(provider, session_id, conversation, since)
        }
        Err(error) => Err(error),
    }
}

fn deferred_cursor(
    provider: &str,
    session_id: &str,
    conversation: &str,
    since: i64,
) -> Result<String> {
    encode_cursor(&Cursor {
        v: 2,
        conversation: conversation.into(),
        provider: provider.into(),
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
    if !supports(provider) {
        return Ok(ReadResult {
            cursor: String::new(),
            messages: Vec::new(),
            supported: false,
            has_more: false,
            reset: false,
            path: None,
        });
    }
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
    let initial_claude_baseline =
        (provider == "claude" && supplied.is_none()).then(|| chrono::Utc::now().timestamp_millis());
    let source = (|| -> Result<_> {
        let path = tmux::resolve_session_file(provider, session_id, hint)?.ok_or_else(|| {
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
                supported: true,
                has_more: false,
                reset: false,
                path: None,
            });
        }
        Err(error) if initial_claude_baseline.is_some() && missing_file(&error) => {
            return Ok(ReadResult {
                cursor: deferred_cursor(
                    provider,
                    session_id,
                    conversation,
                    initial_claude_baseline.unwrap(),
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
    let header = tmux::session_metadata_file(&mut file, provider, session_id)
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
    let blob_root = (provider == "omp")
        .then(|| omp_blob_root(&path, &header.1))
        .flatten();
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
            && provider == "omp"
            && previous.path_hash == identity.path_hash
            && previous.device == identity.device
            && previous.line_hash.is_none()
            && previous.text_offset == 0
            && let Some(offset) = recover_omp_offset(&mut file, current_len, previous.anchor)?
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
        tmux::session_metadata_file(&mut file, provider, session_id).is_some(),
        "Transcript header changed while reading"
    );
    let cursor = encode_cursor(&Cursor {
        v: 2,
        conversation: conversation.into(),
        provider: provider.into(),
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

const MAX_PROGRESS_TEXT_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ProgressContent {
    pub commentary: bool,
    pub reasoning: bool,
}

impl Default for ProgressContent {
    fn default() -> Self {
        Self {
            commentary: true,
            reasoning: true,
        }
    }
}

pub(crate) struct ProgressResult {
    pub cursor: String,
    pub text: String,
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
    if !supports(provider) {
        return Ok(ProgressResult {
            cursor: String::new(),
            text: String::new(),
            supported: false,
            turn_id: None,
            reminder_key: None,
            reset: false,
            path: None,
        });
    }
    ensure!(
        !session_id.is_empty() && !conversation.is_empty(),
        "Exact progress identity required"
    );
    let previous = supplied_cursor.map(decode_progress_cursor).transpose()?;
    let path = tmux::resolve_session_file(provider, session_id, hint)?
        .context("Exact transcript is temporarily unavailable")?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(&path)
        .context("Exact transcript is temporarily unavailable")?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Transcript is not a regular file");
    ensure!(
        tmux::session_metadata_file(&mut file, provider, session_id).is_some(),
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
            } else if provider == "omp"
                && cursor.offset >= cursor.baseline_end
                && let Some(offset) = recover_omp_offset(&mut file, len, cursor.anchor)?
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
                provider: provider.into(),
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
        tmux::session_metadata_file(&mut file, provider, session_id).is_some(),
        "Transcript header changed while reading"
    );
    cursor.anchor =
        anchor(&mut file, cursor.offset)?.context("Transcript changed while reading progress")?;
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor)?);
    ensure!(
        encoded.len() <= MAX_CURSOR_BYTES,
        "Progress cursor exceeds bounded size"
    );
    Ok(ProgressResult {
        cursor: encoded,
        text,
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
    provider: &str,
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
            if provider == "claude" {
                validate_claude_record(&value, &cursor.session_id)?;
            }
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
    provider: &str,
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
            if provider == "claude" {
                validate_claude_record(&value, &cursor.session_id)?;
            }
            // Append before applying a closing boundary: a completed OMP
            // assistant record may contain reasoning as well as its final.
            // Previously closed turns must never admit stray later records.
            if cursor.offset >= cursor.baseline_end && cursor.turn_id.is_some() && !cursor.closed {
                append_progress(provider, &value, text, content);
            }
            if progress_turn(provider, &value, cursor.offset, cursor) {
                text.clear();
            }
        } else {
            // A malformed record might hide a boundary: never associate later
            // commentary with the preceding prompt.
            cursor.turn_id = None;
            cursor.reminder_key = None;
            cursor.closed = true;
            text.clear();
            *reset = true;
        }
        cursor.offset += count as u64;
    }
    Ok(())
}

// Association comes from the persisted input record, never an assistant echo.
// The scheduler still verifies ownership of the key before suppressing output.
fn reminder_boundary(provider: &str, value: &Value) -> Option<Option<String>> {
    let content = match provider {
        "claude" if claude_user(value) => &value["message"]["content"],
        "omp"
            if value["type"] == "message"
                && value["message"]["role"] == "user"
                && value["message"]["synthetic"] != true =>
        {
            &value["message"]["content"]
        }
        "codex"
            if value["type"] == "response_item"
                && value["payload"]["type"] == "message"
                && value["payload"]["role"] == "user" =>
        {
            &value["payload"]["content"]
        }
        "codex" if value["type"] == "event_msg" && value["payload"]["type"] == "user_message" => {
            &value["payload"]["message"]
        }
        _ => return None,
    };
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

fn baseline_reminder(file: &mut File, len: u64, provider: &str) -> Result<Option<String>> {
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
                let final_record = if provider == "omp" {
                    value["message"]["role"] == "assistant"
                        && matches!(
                            value["message"]["stopReason"].as_str(),
                            Some("stop" | "length")
                        )
                } else if provider == "claude" {
                    claude_final(&value)
                } else {
                    value["payload"]["role"] == "assistant"
                        && value["payload"]["phase"] == "final_answer"
                };
                if final_record {
                    key = None;
                }
            }
            Err(_) => key = None,
        }
    }
    Ok(key)
}

fn progress_turn(provider: &str, value: &Value, offset: u64, cursor: &mut ProgressCursor) -> bool {
    if let Some(key) = reminder_boundary(provider, value) {
        cursor.reminder_key = key;
    }
    let mut next = None;
    match provider {
        "claude" if claude_root(value) => {
            if claude_user(value) {
                next = value["uuid"].as_str().map(str::to_owned);
            } else if claude_final(value) {
                cursor.closed = true;
            }
        }
        "omp" if value["type"] == "message" => {
            let message = &value["message"];
            if message["role"] == "user" && message["synthetic"] != true {
                next = Some(format!("omp-user-{offset:016x}"));
            } else if message["role"] == "assistant"
                && matches!(message["stopReason"].as_str(), Some("stop" | "length"))
            {
                cursor.closed = true;
            }
        }
        "codex" => {
            let payload = &value["payload"];
            if value["type"] == "turn_context"
                || (value["type"] == "event_msg"
                    && matches!(
                        payload["type"].as_str(),
                        Some("task_started" | "turn_started")
                    ))
            {
                next = payload["turn_id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
                    .map(str::to_owned);
            } else if (value["type"] == "event_msg"
                && matches!(
                    payload["type"].as_str(),
                    Some("task_complete" | "task_completed" | "turn_completed" | "turn_aborted")
                ))
                || (value["type"] == "response_item"
                    && payload["type"] == "message"
                    && payload["role"] == "assistant"
                    && payload["phase"] == "final_answer")
            {
                cursor.closed = true;
            }
        }
        _ => {}
    }
    if let Some(next) = next
        && cursor.turn_id.as_ref() != Some(&next)
    {
        cursor.turn_id = Some(next);
        cursor.closed = false;
        return true;
    }
    false
}

fn append_progress(provider: &str, value: &Value, text: &mut String, selected: ProgressContent) {
    let (blocks, text_type, thinking_type, commentary) = match provider {
        "claude"
            if claude_root(value)
                && value["type"] == "assistant"
                && value["message"]["role"] == "assistant" =>
        {
            let Some(blocks) = value["message"]["content"].as_array() else {
                return;
            };
            let commentary = value["message"]["stop_reason"] == "tool_use";
            if !claude_final(value) && !commentary {
                return;
            }
            (blocks, "text", "thinking", commentary)
        }
        "omp" if value["type"] == "message" => {
            let message = &value["message"];
            let Some(blocks) = message["content"].as_array() else {
                return;
            };
            if message["role"] != "assistant"
                || matches!(message["stopReason"].as_str(), Some("error" | "aborted"))
            {
                return;
            }
            let completed = matches!(message["stopReason"].as_str(), Some("stop" | "length"));
            let commentary = !completed
                && (message["stopReason"] == "toolUse"
                    || blocks.iter().any(|block| block["type"] == "toolCall"));
            if !completed && !commentary {
                return;
            }
            (blocks, "text", "thinking", commentary)
        }
        "codex" if value["type"] == "response_item" => {
            let message = &value["payload"];
            if message["type"] == "reasoning" {
                let Some(blocks) = message["summary"].as_array() else {
                    return;
                };
                (blocks, "", "summary_text", false)
            } else if message["type"] == "message"
                && message["role"] == "assistant"
                && message["phase"] == "commentary"
            {
                let Some(blocks) = message["content"].as_array() else {
                    return;
                };
                (blocks, "output_text", "", true)
            } else {
                return;
            }
        }
        _ => return,
    };
    let mut commentary_started = false;
    for block in blocks {
        if selected.reasoning && !thinking_type.is_empty() && block["type"] == thinking_type {
            let field = if matches!(provider, "omp" | "claude") {
                "thinking"
            } else {
                "text"
            };
            if let Some(part) = block[field].as_str().filter(|part| !part.is_empty()) {
                append_progress_reasoning(text, part);
                commentary_started = false;
            }
        } else if selected.commentary
            && commentary
            && block["type"] == text_type
            && let Some(part) = block["text"].as_str().filter(|part| !part.is_empty())
        {
            if !commentary_started {
                // Include separators in deltas across successive polls too.
                append_progress_suffix(text, "\n\n");
                commentary_started = true;
            }
            append_progress_suffix(text, part);
        }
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

pub(crate) fn trim_progress(text: &mut String) {
    if text.len() <= MAX_PROGRESS_TEXT_BYTES {
        return;
    }
    let mut start = text.len() - MAX_PROGRESS_TEXT_BYTES;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let inside_quote = |start: usize| {
        let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
        start > line_start && text[line_start..].starts_with("> ")
    };
    let mut quoted = inside_quote(start);
    if quoted {
        // Reserve the marker, then recheck in case this crosses a line boundary.
        start += 2;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        quoted = inside_quote(start);
    }
    text.drain(..start);
    if quoted {
        text.insert_str(0, "> ");
    }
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

fn baseline(file: &mut File, len: u64, provider: &str) -> Result<Scan> {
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
    provider: &str,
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
        if provider == "claude" {
            let value = value.as_ref().context("Invalid Claude transcript record")?;
            validate_claude_record(value, &cursor.session_id)?;
            if claude_final(value)
                && let Some((id, digest)) = &result.claude_final
                && value["uuid"] == id.as_str()
            {
                ensure!(
                    *digest == line_hash,
                    "Claude final UUID was reused with different content"
                );
                result.offset += count as u64;
                continue;
            }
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
                ((provider == "omp"
                    && value["type"] == "message"
                    && value["message"]["role"] == "user"
                    && value["message"]["synthetic"] != true)
                    || (provider == "claude" && claude_user(value)))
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
                    provider: provider.into(),
                    session_id: cursor.session_id.clone(),
                    conversation: cursor.conversation.clone(),
                    path: path.to_owned(),
                    record_id: message.id.clone(),
                    digest: String::new(),
                    offset: result.offset,
                    device: cursor.device,
                    inode: cursor.inode,
                };
                reference.digest = reference.record_digest(&line);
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
                if provider == "claude" {
                    result.claude_final = Some((
                        value.as_ref().unwrap()["uuid"].as_str().unwrap().to_owned(),
                        line_hash,
                    ));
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

// Tool-result images share cursor delivery, but never final-answer references.
struct ParsedMessage {
    message: Message,
    is_final: bool,
}

fn parse_message(
    provider: &str,
    value: Option<&Value>,
    line_start: u64,
    line_hash: u64,
    blob_root: Option<&Path>,
    text_end: usize,
) -> Result<Option<ParsedMessage>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let is_tool_image = (provider == "omp"
        && value["type"] == "message"
        && value["message"]["role"] == "toolResult")
        || (provider == "claude" && claude_tool_result(value));
    let mut message = match provider {
        "omp" if is_tool_image => {
            parse_omp_content(value, line_start, line_hash, blob_root, text_end, false)?
        }
        "omp" => parse_omp(value, line_start, line_hash, blob_root, text_end)?,
        "codex" => parse_codex(value, line_start, line_hash),
        "claude" if is_tool_image => parse_claude_tool_images(value, text_end)?,
        "claude" => parse_claude(value, text_end)?,
        _ => None,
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

// Claude's queue records are not input boundaries. Tool results are persisted
// as user messages too; only real root text/image input opens a turn.
fn claude_root(value: &Value) -> bool {
    value["isSidechain"] == false
        && value["sessionId"].as_str().is_some_and(|id| !id.is_empty())
        && value["uuid"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
}

fn claude_user(value: &Value) -> bool {
    claude_root(value)
        && value["type"] == "user"
        && value["message"]["role"] == "user"
        && value["isMeta"] != true
        && value["isCompactSummary"] != true
        && (value["message"]["content"].is_string()
            || value["message"]["content"]
                .as_array()
                .is_some_and(|blocks| {
                    !blocks.is_empty()
                        && blocks
                            .iter()
                            .all(|block| matches!(block["type"].as_str(), Some("text" | "image")))
                }))
}

fn claude_tool_result(value: &Value) -> bool {
    claude_root(value)
        && value["type"] == "user"
        && value["message"]["role"] == "user"
        && value["isMeta"] != true
        && value["isCompactSummary"] != true
        && value["message"]["content"]
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(claude_tool_block))
}

fn claude_tool_block(block: &Value) -> bool {
    block["type"] == "tool_result"
        && block["tool_use_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
}

fn parse_claude_tool_images(value: &Value, text_end: usize) -> Result<Option<Message>> {
    let blocks = value["message"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|block| claude_tool_block(block))
        .filter_map(|block| block["content"].as_array())
        .flatten();
    parse_claude_content(value, blocks, text_end, false)
}

fn claude_final(value: &Value) -> bool {
    claude_root(value)
        && value["type"] == "assistant"
        && value["message"]["role"] == "assistant"
        && matches!(
            value["message"]["stop_reason"].as_str(),
            Some("end_turn" | "stop_sequence" | "max_tokens")
        )
        && value["message"]["content"]
            .as_array()
            .is_some_and(|blocks| !blocks.iter().any(|block| block["type"] == "tool_use"))
}

// Validate each newly consumed record; never rescan an unbounded history or
// infer ownership from the filename alone.
fn validate_claude_record(value: &Value, session_id: &str) -> Result<()> {
    ensure!(
        value["sessionId"]
            .as_str()
            .is_none_or(|id| id == session_id),
        "Claude record belongs to another session"
    );
    if matches!(value["type"].as_str(), Some("user" | "assistant")) && value["isSidechain"] != true
    {
        ensure!(
            claude_root(value) && value["sessionId"] == session_id,
            "Claude root record has no exact identity"
        );
    }
    Ok(())
}

fn parse_claude(value: &Value, text_end: usize) -> Result<Option<Message>> {
    if !claude_final(value) {
        return Ok(None);
    }
    parse_claude_content(
        value,
        value["message"]["content"].as_array().unwrap().iter(),
        text_end,
        true,
    )
}

fn parse_claude_content<'a>(
    value: &Value,
    content: impl Iterator<Item = &'a Value> + Clone,
    text_end: usize,
    include_text: bool,
) -> Result<Option<Message>> {
    let text = if include_text {
        content
            .clone()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<String>()
    } else {
        String::new()
    };
    let image_count = content
        .clone()
        .filter(|block| block["type"] == "image")
        .count();
    ensure!(
        image_count <= MAX_IMAGES,
        "Claude message exceeds the ten-image limit"
    );
    if text.trim().is_empty() && image_count == 0 {
        return Ok(None);
    }
    let mut images = Vec::new();
    if text_end != 0 && text.len() <= text_end {
        for block in content.filter(|block| block["type"] == "image") {
            let source = &block["source"];
            ensure!(
                source["type"] == "base64",
                "Unsupported Claude image source"
            );
            let mime = source["media_type"]
                .as_str()
                .context("Claude image has no media type")?;
            ensure!(
                matches!(mime, "image/png" | "image/jpeg" | "image/webp"),
                "Claude image must be JPEG, PNG, or WebP"
            );
            let data = source["data"]
                .as_str()
                .context("Claude image has no data")?;
            ensure!(
                !data.is_empty() && data.len() <= MAX_IMAGE_BASE64_BYTES,
                "Claude image exceeds the 8 MiB limit or is empty"
            );
            let bytes = STANDARD
                .decode(data)
                .context("Invalid Claude image base64")?;
            ensure!(
                !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
                "Claude image exceeds the 8 MiB limit or is empty"
            );
            images.push(MessageImage {
                mime_type: mime.to_owned(),
                data: data.to_owned(),
            });
        }
    }
    Ok(Some(Message {
        id: value["uuid"].as_str().unwrap().to_owned(),
        text,
        images,
        image_refs: Vec::new(),
        final_reference: None,
        reminder_key: None,
    }))
}

fn parse_omp(
    value: &Value,
    line_start: u64,
    line_hash: u64,
    blob_root: Option<&Path>,
    text_end: usize,
) -> Result<Option<Message>> {
    if value["type"] != "message" {
        return Ok(None);
    }
    let message = &value["message"];
    if message["role"] != "assistant"
        || !matches!(message["stopReason"].as_str(), Some("stop" | "length"))
    {
        return Ok(None);
    }
    parse_omp_content(value, line_start, line_hash, blob_root, text_end, true)
}

fn parse_omp_content(
    value: &Value,
    line_start: u64,
    line_hash: u64,
    blob_root: Option<&Path>,
    text_end: usize,
    is_final: bool,
) -> Result<Option<Message>> {
    let Some(content) = value["message"]["content"].as_array() else {
        return Ok(None);
    };
    let text = if is_final {
        content
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<String>()
    } else {
        // Tool text, arguments, paths and nested results are private. Only
        // explicit top-level image blocks are eligible for delivery.
        String::new()
    };
    let image_count = content
        .iter()
        .filter(|block| block["type"] == "image")
        .count();
    if text.trim().is_empty() && image_count == 0 {
        return Ok(None);
    }
    ensure!(
        image_count <= MAX_IMAGES,
        "OMP message exceeds the ten-image limit; cursor was not advanced"
    );
    // Resolve only on the final text fragment. Earlier continuations neither
    // read blobs nor emit images; v2 text-only cursors remain compatible.
    let images = if text_end != 0 && text.len() <= text_end {
        content
            .iter()
            .filter(|block| block["type"] == "image")
            .map(|block| read_omp_image(block, blob_root))
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let id = value["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        .map(str::to_owned)
        .unwrap_or_else(|| fallback_id("omp", line_start, line_hash));
    Ok(Some(Message {
        id,
        text,
        images,
        image_refs: Vec::new(),
        final_reference: None,
        reminder_key: None,
    }))
}

fn read_omp_image(block: &Value, blob_root: Option<&Path>) -> Result<MessageImage> {
    let mime = block["mimeType"]
        .as_str()
        .context("Final OMP image has no MIME type")?;
    let extension = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => anyhow::bail!("Final OMP image must be JPEG, PNG, or WebP; cursor was not advanced"),
    };
    let data = block["data"]
        .as_str()
        .context("Final OMP image has no data")?;
    let data = if let Some(hash) = data.strip_prefix("blob:sha256:") {
        ensure!(
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "Invalid OMP image blob reference; cursor was not advanced"
        );
        let root = blob_root.context("Cannot identify the exact OMP blob store for this session layout; cursor was not advanced")?;
        STANDARD.encode(read_omp_blob(root, hash, extension)?)
    } else {
        ensure!(
            !data.is_empty() && data.len() <= MAX_IMAGE_BASE64_BYTES,
            "Final OMP image exceeds the 8 MiB safety limit or is empty; cursor was not advanced"
        );
        let bytes = STANDARD.decode(data).map_err(|_| {
            anyhow::anyhow!("Invalid final OMP image base64; cursor was not advanced")
        })?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
            "Final OMP image exceeds the 8 MiB safety limit or is empty; cursor was not advanced"
        );
        data.to_owned()
    };
    Ok(MessageImage {
        mime_type: mime.to_owned(),
        data,
    })
}

// OMP 18.1.14 dirs.ts puts sessions/ and blobs/ under the same data root,
// including profiles and XDG. Its header does not record a blob root. Accept
// only the managed top-level layout verified against session-paths.ts and cwd;
// never guess the caller's config for a custom --session-dir or imported file.
fn omp_blob_root(session: &Path, cwd: &str) -> Option<PathBuf> {
    let project = session.parent()?;
    let sessions = project.parent()?;
    if sessions.file_name()? != "sessions" {
        return None;
    }
    let encode = |value: &str| value.replace(['/', '\\', ':'], "-");
    let legacy = format!("--{}--", encode(cwd.trim_start_matches(['/', '\\'])));
    let canonical = fs::canonicalize(cwd).ok()?;
    let home = std::env::var_os("HOME").and_then(|home| fs::canonicalize(home).ok());
    let temp = fs::canonicalize(std::env::temp_dir()).ok();
    let current = if let Some(relative) = home
        .as_ref()
        .and_then(|home| canonical.strip_prefix(home).ok())
    {
        format!("-{}", encode(relative.to_str()?))
    } else if let Some(relative) = temp
        .as_ref()
        .and_then(|temp| canonical.strip_prefix(temp).ok())
    {
        let relative = encode(relative.to_str()?);
        if relative.is_empty() {
            "-tmp".to_owned()
        } else {
            format!("-tmp-{relative}")
        }
    } else {
        format!(
            "--{}--",
            encode(canonical.to_str()?.trim_start_matches(['/', '\\']))
        )
    };
    let name = project.file_name()?.to_str()?;
    (name == current || name == legacy).then(|| sessions.parent().unwrap().join("blobs"))
}

fn open_blob_directory(root: &Path, owner: u32) -> Result<File> {
    ensure!(root.is_absolute(), "OMP blob store must be absolute");
    let mut directory = File::open("/")?;
    for component in root.components() {
        let std::path::Component::Normal(name) = component else {
            ensure!(
                matches!(component, std::path::Component::RootDir),
                "Invalid OMP blob store path"
            );
            continue;
        };
        // Each traversal is anchored to the already-open parent. The sole
        // intentional symlink is our own procfs fd, never a filesystem component.
        let path = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd())).join(name);
        directory = OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW | NONBLOCK | DIRECTORY)
            .open(path)
            .context("Cannot safely open OMP blob store directory")?;
        let metadata = directory.metadata()?;
        let root_sticky = metadata.uid() == 0 && metadata.mode() & 0o1000 != 0;
        ensure!(
            metadata.is_dir()
                && (metadata.uid() == owner || metadata.uid() == 0)
                && (metadata.mode() & 0o022 == 0 || root_sticky),
            "OMP blob store has an unsafe directory ancestor"
        );
    }
    ensure!(
        directory.metadata()?.uid() == owner,
        "OMP blob store must be owned by the current user"
    );
    Ok(directory)
}

fn same_blob_metadata(before: &fs::Metadata, after: &fs::Metadata) -> bool {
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

fn read_omp_blob(root: &Path, hash: &str, extension: &str) -> Result<Vec<u8>> {
    let owner = fs::metadata("/proc/self")?.uid();
    let directory = open_blob_directory(root, owner)?;
    let prefix = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
    let open = |name: &str| {
        OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW | NONBLOCK)
            .open(prefix.join(name))
    };
    let mut file = open(hash).context("Cannot safely open final OMP image blob")?;
    let before = file.metadata()?;
    ensure!(
        before.is_file()
            && before.uid() == owner
            && before.mode() & 0o022 == 0
            && matches!(before.nlink(), 1 | 2),
        "OMP image blob must be an owned regular file with only its optional SDK display hardlink"
    );
    ensure!(
        before.len() > 0 && before.len() <= MAX_IMAGE_BYTES as u64,
        "Final OMP image blob exceeds the 8 MiB safety limit or is empty"
    );
    // OMP's putSync creates exactly this typed display hardlink. Requiring a
    // single link would reject ordinary SDK-persisted images.
    let sidecar = if before.nlink() == 2 {
        let file = open(&format!("{hash}.{extension}"))
            .context("Cannot verify OMP image blob display hardlink")?;
        ensure!(
            same_blob_metadata(&before, &file.metadata()?),
            "OMP image blob display hardlink does not match its canonical blob"
        );
        Some(file)
    } else {
        None
    };
    let mut bytes = Vec::with_capacity(before.len() as usize + 1);
    file.by_ref()
        .take(MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == before.len()
            && same_blob_metadata(&before, &file.metadata()?)
            && same_blob_metadata(&before, &open(hash)?.metadata()?),
        "OMP image blob changed while being read"
    );
    if let Some(sidecar) = sidecar {
        ensure!(
            same_blob_metadata(&before, &sidecar.metadata()?)
                && same_blob_metadata(&before, &open(&format!("{hash}.{extension}"))?.metadata()?),
            "OMP image blob display hardlink changed while being read"
        );
    }
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == hash,
        "OMP image blob SHA-256 mismatch; cursor was not advanced"
    );
    Ok(bytes)
}

fn parse_codex(value: &Value, line_start: u64, line_hash: u64) -> Option<Message> {
    if value["type"] != "response_item" {
        return None;
    }
    let payload = &value["payload"];
    if payload["type"] != "message"
        || payload["role"] != "assistant"
        || payload["phase"] != "final_answer"
    {
        return None;
    }
    let text = payload["content"]
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "output_text")
        .filter_map(|block| block["text"].as_str())
        .collect::<String>();
    if text.trim().is_empty() {
        return None;
    }
    let id = payload["id"]
        .as_str()
        .or_else(|| value["id"].as_str())
        .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        .map(str::to_owned)
        .unwrap_or_else(|| fallback_id("codex", line_start, line_hash));
    Some(Message {
        id,
        text,
        images: Vec::new(),
        image_refs: Vec::new(),
        final_reference: None,
        reminder_key: None,
    })
}

fn fallback_id(provider: &str, line_start: u64, line_hash: u64) -> String {
    format!("{provider}-line-{line_start:016x}-{line_hash:016x}")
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

// OMP atomically rewrites earlier records during a live turn. Resume only after
// one unchanged, identified record already consumed in this exact conversation.
// Unknown replacements, duplicate records and out-of-budget history stay closed.
fn recover_omp_offset(file: &mut File, len: u64, expected: u64) -> Result<Option<u64>> {
    let start = len.saturating_sub(MAX_SCAN_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(len - start).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == len - start,
        "Transcript changed during cursor recovery"
    );
    let first = if start == 0 {
        0
    } else {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |index| index + 1)
    };
    let mut offset = start + first as u64;
    let mut found = None;
    for line in bytes[first..].split_inclusive(|byte| *byte == b'\n') {
        offset += line.len() as u64;
        if !line.ends_with(b"\n") {
            break;
        }
        if hash_bytes(line) == expected
            && let Ok(value) = serde_json::from_slice::<Value>(line)
            && value["type"].as_str().is_some_and(|kind| kind != "session")
            && value["id"]
                .as_str()
                .is_some_and(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        {
            if found.is_some() {
                return Ok(None);
            }
            found = Some(offset);
        }
    }
    Ok(found)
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

fn hash_bytes(bytes: &[u8]) -> u64 {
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
            || (matches!(cursor.provider.as_str(), "omp" | "claude")
                && cursor.text_offset == 0
                && cursor.awaiting_user_since_ms.is_some_and(|since| since > 0)),
        "Invalid deferred transcript baseline"
    );
    ensure!(
        cursor
            .claude_final
            .as_ref()
            .is_none_or(|(id, _)| cursor.provider == "claude"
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
    fn claude_native_finals_fragment_reference_and_resume_without_replay() {
        let dir = tempfile::tempdir().unwrap();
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
    fn claude_filters_private_records_and_accepts_only_native_final_images() {
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
                let dir = tempfile::tempdir().unwrap();
                let (path, mut file) = claude_file(dir.path());
                let selected = ProgressContent {
                    commentary,
                    reasoning,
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
    fn deferred_input_baseline_exports_only_replies_after_a_new_real_user() {
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        reference.digest = reference.record_digest(with_image.as_bytes());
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
                    let dir = tempfile::tempdir().unwrap();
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
            let dir = tempfile::tempdir().unwrap();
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
    fn progress_disabled_content_consumes_records_before_enabling() {
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
            let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert_eq!(next.text, "\n\nNext visible update");
    }

    #[test]
    fn progress_continues_through_omp_tool_only_steps_without_exporting_payloads() {
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert!(final_update.text.is_empty());
        assert!(
            !String::from_utf8(URL_SAFE_NO_PAD.decode(&tools.cursor).unwrap())
                .unwrap()
                .contains("PRIVATE")
        );
    }

    #[test]
    fn progress_codex_excludes_function_activity_arguments_and_output() {
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert!(unchanged.text.is_empty());
    }

    #[test]
    fn progress_omp_exports_only_proven_commentary_and_keeps_finals_independent() {
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert!(again.text.is_empty());
        assert_eq!(again.cursor, result.cursor);
    }

    #[test]
    fn progress_baseline_does_not_replay_partial_records_and_new_partials_wait() {
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert_eq!(ready.text, "\n\nNew complete commentary");
    }

    #[test]
    fn progress_user_and_steering_boundaries_drop_previous_reply_text() {
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert_ne!(next.turn_id, result.turn_id);
        assert!(next.text.is_empty());
    }

    #[test]
    fn progress_codex_uses_explicit_turns_and_never_reasoning_or_event_duplicates() {
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert!(finished.text.is_empty());
    }

    #[test]
    fn progress_replacement_truncation_and_session_change_rebaseline_without_replay() {
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert!(changed.reset);
        assert!(changed.text.is_empty());
    }

    #[test]
    fn progress_bounds_unicode_tail_and_fails_closed_without_turn_metadata() {
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert!(!unsupported.supported);
        assert!(unsupported.text.is_empty());
    }

    #[test]
    fn progress_read_errors_do_not_consume_final_messages() {
        let dir = tempfile::tempdir().unwrap();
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
                    reasoning: false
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
        let dir = tempfile::tempdir().unwrap();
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
            },
        )
        .unwrap();
        assert_eq!(newest.text, "\n\nNewest update");
        assert!(!newest.reset);
    }

    #[test]
    fn progress_malformed_record_cannot_hide_a_turn_boundary() {
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
            };
            reference.digest = reference.record_digest(record.as_bytes());
            assert!(read_final(&reference).is_err());
        }
    }

    #[test]
    fn image_attaches_only_to_last_text_fragment_and_reset_never_replays_it() {
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
        let dir = tempfile::tempdir().unwrap();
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
