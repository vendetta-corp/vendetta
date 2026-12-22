//! Reading a harness's transcripts: completed replies and the images they
//! carry, the open turn's progress, recent history, and prompts that landed.
//! Every call resumes from an opaque cursor and survives rewrites.

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    ops::ControlFlow,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use super::{Kit, back};
use crate::{MAX_IMAGE_BASE64_BYTES, MAX_IMAGES, ParseContext, TurnEvent, hash_bytes};
use vendetta_protocol::{FinalReference, MAX_CURSOR_BYTES, MAX_MESSAGE_ID_BYTES, NoFinal};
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
    pub(crate) held_until_ms: Option<i64>,
}

/// Where a read goes on: after the record `anchor` hashes, ending at `offset`.
/// A field a cursor kept by another build has and this one lacks is ignored.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Cursor {
    pub(super) v: u8,
    pub(super) conversation: String,
    pub(super) provider: String,
    pub(super) session_id: String,
    pub(super) path_hash: u64,
    /// Told apart from a rewrite or a copy by it ([`in_place`]).
    pub(super) inode: u64,
    pub(super) offset: u64,
    pub(super) anchor: u64,
    /// The record a rewrite or a copy is gone on after ([`place_after`]);
    /// none for a reply delivered in part, which never is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) place: Option<u64>,
    pub(super) text_offset: usize,
    pub(super) line_hash: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) awaiting_user_since_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) schedule_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) claude_final: Option<(String, u64)>,
}

pub const MAX_FINAL_TEXT_BYTES: usize = 1024 * 1024;

/// What `reference` says its record is of, to hash with the record itself.
fn identity_digest(reference: &FinalReference) -> Sha256 {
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
    digest
}

/// The digest of `line` as the record `reference` names, in two halves. The
/// first is of the line alone: a pass over a transcript hashes each line once,
/// however many references it looks for. The second binds the line's whole hash
/// to what the reference says of it, and no other reference's second half fits.
pub fn record_digest(reference: &FinalReference, line: &[u8]) -> String {
    let line = Sha256::digest(line);
    let bound = identity_digest(reference).chain_update(line).finalize();
    format!("{:032x}{:032x}", half(&line), half(&bound))
}

/// The first half of a SHA-256.
fn half(digest: &[u8]) -> u128 {
    u128::from_be_bytes(digest[..16].try_into().expect("a SHA-256 has 32 bytes"))
}

/// How far back a record is looked for.
const RECORD_BYTES: u64 = 512 * 1024 * 1024;
/// How long the look may take, below its calls' deadlines.
pub(crate) const RECORD_TIME: Duration = Duration::from_secs(6);

/// The one record `reference` names, and where it is now. The session's header
/// and the digest over the whole record prove it, so nothing else of the file
/// has to have stayed: not its inode, nor its device's number, which a mount
/// gives anew. It is read where it was, else looked for from the newest
/// record back, as a harness that rewrites its transcript moves it. The
/// digest covers the path too: a transcript moved elsewhere reads as gone.
fn read_record(provider: &Kit, reference: &FinalReference) -> Result<(u64, Vec<u8>)> {
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(&reference.path);
    let mut file = opened.map_err(|error| match error.raw_os_error() {
        // A link in its place is never followed.
        Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP) => {
            NoFinal::gone("its transcript is removed or moved")
        }
        _ => anyhow::Error::new(error).context("Exact final transcript is unavailable"),
    })?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || provider
            .session_metadata_file(&mut file, &reference.session_id)
            .is_none()
    {
        return Err(NoFinal::gone("its transcript is another's now"));
    }
    let own = u128::from_str_radix(&reference.digest[..32], 16)?;
    let named = |line: &[u8]| {
        half(&Sha256::digest(line)) == own && record_digest(reference, line) == reference.digest
    };
    let mut line = Vec::new();
    file.seek(SeekFrom::Start(reference.offset))?;
    BufReader::new((&mut file).take(MAX_LINE_BYTES as u64)).read_until(b'\n', &mut line)?;
    if line.ends_with(b"\n") && named(&line) {
        return Ok((reference.offset, line));
    }
    let mut found = None;
    back::search(
        &file,
        metadata.len(),
        RECORD_BYTES,
        RECORD_TIME,
        |start, line| {
            if !named(line) {
                return ControlFlow::Continue(());
            }
            found = Some((start, line.to_vec()));
            ControlFlow::Break(())
        },
    )?;
    found.ok_or_else(|| NoFinal::gone("its record is no longer in its transcript"))
}

/// The full text of the final reply `reference` names, never of a record that
/// changed or is not a final. [`NoFinal`] says why there is none.
pub(crate) fn read_final(provider: &Kit, reference: &FinalReference) -> Result<String> {
    reference.validate().map_err(NoFinal::refused)?;
    if !provider.capabilities.transcripts || reference.provider != provider.id {
        return Err(NoFinal::refused("Unsupported final provider"));
    }
    let (offset, line) = read_record(provider, reference)?;
    final_text(provider, reference, offset, &line).map_err(NoFinal::refused)
}

/// The full text of the final reply `line` records.
fn final_text(
    provider: &Kit,
    reference: &FinalReference,
    offset: u64,
    line: &[u8],
) -> Result<String> {
    let value: Value = serde_json::from_slice(line).context("Invalid final transcript record")?;
    provider.validate_record(Some(&value), &reference.session_id)?;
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
                line_hash: hash_bytes(line),
                blob_root: None,
                text_end: 0,
            },
        )?
        .context("Referenced record is not a final answer")?;
    ensure!(
        !message.text.trim().is_empty() && message.text.len() <= MAX_FINAL_TEXT_BYTES,
        "Full final text exceeds the speech reference limit or is empty"
    );
    Ok(message.text)
}

/// The place a cursor keeps once it has passed the record `value` with the hash
/// `line_hash`, `before` the one it kept: the hash of the last record that
/// tells its place in the conversation wherever a rewrite or a copy has it. One
/// with an id of its own does; the transcript's header, or a line that may be
/// written again and again, does not. Reading on from it reads what came
/// after it again, so a record there that says anything leaves no place.
fn place_after(
    provider: &Kit,
    session_id: &str,
    before: Option<u64>,
    value: &Value,
    line_hash: u64,
) -> Option<u64> {
    let own_id = provider
        .record_id(value)
        .is_some_and(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES && id != session_id);
    if own_id {
        return Some(line_hash);
    }
    let says_nothing = !provider.is_final_record(value)
        && !provider.is_tool_result(value)
        && !provider.is_user_input(value)
        && provider.reminder_content(value).is_none()
        && provider.answered(value).is_empty()
        && provider.plugin.calls(value).is_empty()
        && provider.progress_items(value).is_empty()
        && matches!(provider.turn_event(value, 0), TurnEvent::None);
    before.filter(|_| says_nothing)
}

/// Whether the record a cursor was left after, `anchor` its hash, still ends at
/// `offset`. The same file is told by its inode, whatever number its device is
/// mounted under; in another, a rewrite or a copy, the record has to be the
/// one that tells the cursor's `place`.
fn in_place(
    file: &File,
    (offset, anchor, inode): (u64, u64, u64),
    place: Option<u64>,
) -> Result<bool> {
    let metadata = file.metadata()?;
    if offset > metadata.len() || (metadata.ino() != inode && place != Some(anchor)) {
        return Ok(false);
    }
    Ok(back::line_before(file, offset)?.is_some_and(|line| hash_bytes(&line) == anchor))
}

/// Where a cursor whose `place` moved goes on: after the one record of the last
/// `within` bytes that is it. Twice there, it tells none.
fn recover_offset(file: &File, len: u64, within: u64, place: u64) -> Result<Option<u64>> {
    let mut found = None;
    let mut twice = false;
    back::search(file, len, within, RECORD_TIME, |start, line| {
        if hash_bytes(line) == place {
            twice = found.replace(start + line.len() as u64).is_some();
        }
        if twice {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })?;
    Ok(found.filter(|_| !twice))
}

/// Reserve a reply baseline before input when OMP/Claude has no transcript yet.
/// A later file must contain a new real user record before any replies are exported.
/// How far back recent history looks, from the transcript's last complete line:
/// the first window usually suffices; long tool-heavy turns need the second.
mod history;
mod progress;
mod scan;
#[cfg(test)]
mod tests;

pub(crate) use history::{history_of, peek};
pub(crate) use progress::read_progress;
#[cfg(test)]
use progress::{append_progress_reasoning, append_progress_suffix};
#[cfg(test)]
use scan::{attach_images, reads_owner_upload};
use scan::{baseline, scan};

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
        inode: 0,
        offset: 0,
        anchor: 0,
        place: None,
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
                held_until_ms: None,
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
                held_until_ms: None,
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
    let path_hash = hash_bytes(path.as_os_str().as_bytes());
    let metadata = file.metadata()?;
    let (inode, current_len) = (metadata.ino(), metadata.len());
    let blob_root = provider.blob_root(&path, &header.1);
    let mut reset = false;
    let scan = if let Some(mut previous) = supplied {
        if previous.awaiting_user_since_ms.is_some()
            && previous.path_hash == 0
            && previous.offset == 0
        {
            previous.path_hash = path_hash;
            previous.inode = inode;
            previous.anchor = anchor(&file, 0)?.context("Transcript changed while reading")?;
        }
        let same_path = previous.path_hash == path_hash;
        let mut positioned = same_path
            && !(previous.line_hash.is_some() && previous.offset == current_len)
            && in_place(
                &file,
                (previous.offset, previous.anchor, previous.inode),
                previous.place,
            )?;
        if !positioned
            && same_path
            && let Some(place) = previous.place
            && let Some(offset) = recover_offset(&file, current_len, RECORD_BYTES, place)?
        {
            previous.offset = offset;
            positioned = true;
        }
        if !positioned {
            reset = true;
            baseline(&mut file, current_len, provider, session_id)?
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
            baseline(&mut file, current_len, provider, session_id)?
        }
    } else {
        baseline(&mut file, current_len, provider, session_id)?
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
        path_hash,
        inode,
        offset: scan.offset,
        anchor: anchor(&file, scan.offset)?.context("Transcript changed while reading")?,
        place: scan.place.filter(|_| scan.line_hash.is_none()),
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
        held_until_ms: scan.held_until_ms,
    })
}

pub(super) struct Scan {
    pub(super) messages: Vec<Message>,
    pub(super) offset: u64,
    pub(super) place: Option<u64>,
    pub(super) text_offset: usize,
    pub(super) line_hash: Option<u64>,
    pub(super) has_more: bool,
    pub(super) awaiting_user_since_ms: Option<i64>,
    pub(super) schedule_run: Option<String>,
    pub(super) claude_final: Option<(String, u64)>,
    /// It stopped at a record still held back: when that is shown (Unix ms).
    pub(super) held_until_ms: Option<i64>,
}

impl Scan {
    /// Goes on after a record of `count` bytes, which leaves `place`.
    fn pass(&mut self, count: usize, place: Option<u64>) {
        self.offset += count as u64;
        self.place = place;
        self.text_offset = 0;
        self.line_hash = None;
    }
}

/// When a record was written: its `timestamp`, or agy's `created_at`.
pub(super) fn stamp(value: &Value) -> Option<&str> {
    value["timestamp"]
        .as_str()
        .or_else(|| value["created_at"].as_str())
}

/// The hash of the last complete record, not of OMP's mutable leading title slot.
pub(super) fn anchor(file: &File, offset: u64) -> Result<Option<u64>> {
    Ok(back::line_before(file, offset)?.map(|line| hash_bytes(&line)))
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
