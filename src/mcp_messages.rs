use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

use crate::tmux;

const MAX_CURSOR_BYTES: usize = 8 * 1024;
const MAX_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MESSAGES: usize = 64;
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_MESSAGE_ID_BYTES: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Message {
    pub id: String,
    pub text: String,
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
}

pub(crate) fn supports(provider: &str) -> bool {
    matches!(provider, "omp" | "codex")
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
    let path = tmux::resolve_session_file(provider, session_id, hint)?
        .context("Exact transcript is temporarily unavailable")?;
    let mut file = File::open(&path).context("Exact transcript is temporarily unavailable")?;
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
    let mut reset = false;
    let scan = if let Some(previous) = supplied {
        if previous.path_hash != identity.path_hash
            || previous.device != identity.device
            || previous.inode != identity.inode
            || previous.offset > current_len
            || (previous.line_hash.is_some() && previous.offset == current_len)
            || anchor(&mut file, previous.offset)? != Some(previous.anchor)
        {
            reset = true;
            baseline(&mut file, current_len)?
        } else if let Some(scan) = scan(&mut file, &previous, provider, current_len)? {
            scan
        } else {
            // A partially delivered record was rewritten. Never join its old
            // prefix to a different reply or replay a replacement transcript.
            reset = true;
            baseline(&mut file, current_len)?
        }
    } else {
        baseline(&mut file, current_len)?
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
}

fn baseline(file: &mut File, len: u64) -> Result<Scan> {
    Ok(Scan {
        messages: Vec::new(),
        offset: complete_end(file, len)?,
        text_offset: 0,
        line_hash: None,
        has_more: false,
    })
}

fn scan(file: &mut File, cursor: &Cursor, provider: &str, len: u64) -> Result<Option<Scan>> {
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
    };
    let mut text_bytes = 0;
    while result.offset < len {
        if result.offset - cursor.offset >= MAX_SCAN_BYTES
            || result.messages.len() >= MAX_MESSAGES
            || text_bytes >= MAX_TEXT_BYTES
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
        if let Some(message) = parse_message(provider, &line, result.offset, line_hash) {
            let message_len = message.text.len();
            ensure!(
                result.text_offset < message_len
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
            let mut end = message_len.min(result.text_offset + MAX_TEXT_BYTES - text_bytes);
            while !message.text.is_char_boundary(end) {
                end -= 1;
            }
            if end == result.text_offset {
                result.has_more = true;
                break;
            }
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
            result.messages.push(Message { id, text });
            if end < message_len {
                result.text_offset = end;
                result.line_hash = Some(line_hash);
                result.has_more = true;
                break;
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

fn parse_message(provider: &str, line: &[u8], line_start: u64, line_hash: u64) -> Option<Message> {
    let value: Value = serde_json::from_slice(line).ok()?;
    match provider {
        "omp" => parse_omp(&value, line_start, line_hash),
        "codex" => parse_codex(&value, line_start, line_hash),
        _ => None,
    }
}

fn parse_omp(value: &Value, line_start: u64, line_hash: u64) -> Option<Message> {
    if value["type"] != "message" {
        return None;
    }
    let message = &value["message"];
    if message["role"] != "assistant"
        || !matches!(message["stopReason"].as_str(), Some("stop" | "length"))
    {
        return None;
    }
    let text = message["content"]
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<String>();
    if text.trim().is_empty() {
        return None;
    }
    let id = value["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        .map(str::to_owned)
        .unwrap_or_else(|| fallback_id("omp", line_start, line_hash));
    Some(Message { id, text })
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
    Some(Message { id, text })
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
    Ok(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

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
        assert_eq!(
            result.messages,
            [Message {
                id: "final".into(),
                text: "    yes\n".into()
            }]
        );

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
        assert_eq!(
            result.messages,
            [Message {
                id: "final".into(),
                text: "\tyes\n".into()
            }]
        );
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
        assert_eq!(
            second.messages,
            [Message {
                id: "after".into(),
                text: "visible".into()
            }]
        );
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
        let result = read("claude", "id", "conversation", None, None).unwrap();
        assert!(!result.supported);
        assert!(result.messages.is_empty());
        assert!(result.cursor.is_empty());
    }
}
