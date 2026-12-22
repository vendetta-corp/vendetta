//! Recent conversation history and overview peek reading.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
};

use super::super::{Kit, back::complete_end};
use super::progress::agent_text;
use super::scan::{continued, links_continued, sent_back_maybe};
use super::stamp;
use crate::wire::{HistoryContent, HistoryEntry};
use crate::{ParseContext, ProgressItem, hash_bytes};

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
    let end = complete_end(&file, len)?;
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
            hidden: false,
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
    let mut entries: Vec<HistoryEntry> = Vec::new();
    // Entries before this are already bounded.
    let mut kept = 0;
    // Tool calls made since the last prompt shown: a follow-up of one continues its turn.
    let mut calls_since_prompt = std::collections::HashSet::new();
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
        let ts_ms = stamp(&value)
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
                    hidden: false,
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
                hidden: false,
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
                hidden: false,
            })
        } else if content.hidden
            && provider.is_logged_prompt(&value)
            && let Some(input) = provider.hidden_input(&value)
        {
            match input {
                crate::HiddenInput::FollowUp(Some(call)) if calls_since_prompt.contains(&call) => {
                    None
                }
                _ => Some(HistoryEntry {
                    owner: true,
                    text: String::new(),
                    ts_ms,
                    key,
                    response: false,
                    thinking: false,
                    anchor: None,
                    hidden: true,
                }),
            }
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
                    hidden: false,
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
                hidden: false,
            })
        } else {
            None
        };
        entries.extend(entry);
        if entries[kept..]
            .iter()
            .any(|entry| entry.owner && !entry.response)
        {
            calls_since_prompt.clear();
        }
        calls_since_prompt.extend(
            provider
                .calls(&value)
                .into_iter()
                .filter_map(|(id, _, _)| id.map(str::to_owned)),
        );
        for entry in &mut entries[kept..] {
            truncate_history(&mut entry.text);
        }
        let excess = entries.len().saturating_sub(limit);
        entries.drain(..excess);
        kept = entries.len();
    }
    Ok(entries)
}

/// A record's readable thinking blocks, in order: OMP/Claude/agy thinking text
/// and Codex reasoning summaries, never encrypted or redacted reasoning or signatures.
fn history_thinking(provider: &Kit, value: &Value) -> Vec<String> {
    provider
        .progress_items(value)
        .into_iter()
        .filter_map(|item| match item {
            ProgressItem::Thinking(part) => Some(part.trim()),
            ProgressItem::Commentary(_) => None,
        })
        .filter(|text| !text.is_empty())
        .map(|text| agent_text(text).into_owned())
        .collect()
}

/// What the agent wrote between steps: commentary text only, never reasoning or tools.
fn history_response(provider: &Kit, value: &Value) -> Option<String> {
    let text = provider
        .progress_items(value)
        .into_iter()
        .filter_map(|item| match item {
            ProgressItem::Commentary(part) => Some(part.trim()),
            ProgressItem::Thinking(_) => None,
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!text.is_empty()).then(|| agent_text(&text).into_owned())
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
