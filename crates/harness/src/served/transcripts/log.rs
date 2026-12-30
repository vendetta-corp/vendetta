//! A transcript as the message log keeps it: what its records say, in their order, read on from an
//! offset in parts. Unlike history it leaves nothing out for being old, long, or superseded.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::FileExt,
};

use super::super::Kit;
use super::history::{history_prompt, history_response, history_thinking, stopped_words};
use super::progress::agent_text;
use super::scan::attach_images;
use super::{MAX_LINE_BYTES, stamp};
use crate::wire::{LogPart, LogRead, LogRecord, LogSaid, Noted, SaidSince};
use crate::{HiddenInput, NotYet, OtherForm, ParseContext, hash_bytes};

/// How much one call reads, a transcript's bytes and its pictures', past which it ends with the
/// line it is in.
const PART_BYTES: u64 = 1024 * 1024;
/// How much before an offset its mark is made of.
const MARK_BYTES: u64 = 4096;
/// Raised when this reader takes in a form it passed over before: what was read by an earlier one
/// is then read again. Part of each mark.
const READER: u64 = 3;
/// The most of a tool call's input that is kept.
const MAX_INPUT_BYTES: usize = 64 * 1024;

/// What the transcript says from `read.offset` on; `None` when there is none. One written
/// anew since, by its length or its mark, is read from its start.
pub(crate) fn log_part(provider: &Kit, read: &LogRead) -> Result<Option<LogPart>> {
    let session_id = &read.session.session_id;
    ensure!(
        !session_id.is_empty(),
        "invalid: a log needs an exact session ID"
    );
    let Some(path) = provider.resolve(session_id, read.session.hint.as_deref())? else {
        return Ok(None);
    };
    let mut file = File::open(&path).context("Exact transcript is temporarily unavailable")?;
    let header = provider
        .session_metadata_file(&mut file, session_id)
        .context("Transcript header does not match this conversation")?;
    let blob_root = provider.blob_root(&path, &header.1);
    let len = file.metadata()?.len();
    let same = read.offset <= len && mark(&file, read.offset)? == read.mark;
    let from = if same { read.offset } else { 0 };
    file.seek(SeekFrom::Start(from))?;
    let mut reader = BufReader::new((&file).take(len - from));
    let mut records = Vec::new();
    let mut line = Vec::new();
    let mut to = from;
    let mut more = false;
    let mut pictures = 0;
    loop {
        if to - from + pictures >= PART_BYTES {
            more = to < len;
            break;
        }
        line.clear();
        let count = (&mut reader)
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)? as u64;
        if !line.ends_with(b"\n") && line.len() > MAX_LINE_BYTES {
            // Too long for any reader here: passed, and said.
            let rest = skip_line(&mut reader)?;
            let Some(rest) = rest else { break };
            records.push(LogRecord {
                source: provider.fallback_id(to, 0),
                part: 0,
                ts_ms: 0,
                said: noted(Noted::TooLong),
            });
            to += count + rest;
            continue;
        }
        if !line.ends_with(b"\n") {
            // The end, or a line still being written.
            break;
        }
        let context = ParseContext {
            line_start: to,
            line_hash: hash_bytes(&line),
            blob_root: blob_root.as_deref(),
            text_end: usize::MAX,
        };
        if let Ok(value) = serde_json::from_slice::<Value>(&line)
            && provider.validate_record(Some(&value), session_id).is_ok()
        {
            let value = provider.placed(value, &mut records_before(&file, to));
            let before = || records_before(&file, to)();
            match said(provider, &value, &context, &before) {
                Ok(said) => {
                    // Its harness gives such a record an id when it next loads the conversation, and
                    // the log would have it twice.
                    ensure!(
                        said.is_empty()
                            || !provider.rewrites_transcripts()
                            || provider.record_id(&value).is_some(),
                        "A record has no id yet"
                    );
                    pictures += picture_bytes(&said);
                    add(provider, &value, &context, said, &mut records);
                }
                // Its picture is still being written: read on from here next time.
                Err(error) if error.downcast_ref::<NotYet>().is_some() => break,
                Err(_) => records.push(LogRecord {
                    source: provider.fallback_id(to, context.line_hash),
                    part: 0,
                    ts_ms: 0,
                    said: noted(Noted::Unreadable),
                }),
            }
        }
        to += count;
    }
    Ok(Some(LogPart {
        path,
        from,
        to,
        mark: mark(&file, to)?,
        more,
        records,
    }))
}

/// Whether the transcript has anything said to the agent after `since.at_ms`. It is read whole;
/// an error is that it can't be told, as by a record nobody knows, or one still being written.
pub(crate) fn said_since(provider: &Kit, since: &SaidSince) -> Result<bool> {
    let path = provider
        .resolve(&since.session_id, Some(&since.path))?
        .context("Its transcript is not there")?;
    let file = File::open(&path)?;
    let mut reader = BufReader::new(&file);
    let mut line = Vec::new();
    let mut unknown = None;
    let mut at = 0;
    loop {
        line.clear();
        let count = (&mut reader)
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)? as u64;
        if count == 0 {
            break;
        }
        ensure!(
            line.ends_with(b"\n"),
            "A record is too long, or not whole yet"
        );
        let value: Value = serde_json::from_slice(&line).context("A record is not readable")?;
        let value = provider.placed(value, &mut records_before(&file, at));
        let context = ParseContext {
            line_start: at,
            line_hash: 0,
            blob_root: None,
            text_end: usize::MAX,
        };
        at += count;
        if provider.quiet(&value) || stamp_ms(&value).is_some_and(|ms| ms <= since.at_ms) {
            continue;
        }
        if stamp_ms(&value).is_some()
            && let Ok(said) = said(provider, &value, &context, &|| None)
            && said.iter().any(|(_, said)| said.told())
        {
            return Ok(true);
        }
        unknown.get_or_insert(at);
    }
    ensure!(
        unknown.is_none(),
        "A record that ends at byte {} is of no known kind",
        unknown.unwrap_or_default()
    );
    Ok(false)
}

pub(super) fn stamp_ms(value: &Value) -> Option<i64> {
    let stamp = chrono::DateTime::parse_from_rfc3339(stamp(value)?).ok()?;
    Some(stamp.timestamp_millis())
}

/// A hash of the transcript's last bytes before `end`, as this reader makes it.
fn mark(file: &File, end: u64) -> Result<u64> {
    let length = end.min(MARK_BYTES);
    let mut last = vec![0; length as usize];
    file.read_exact_at(&mut last, end - length)?;
    Ok(hash_bytes(&last).wrapping_add(READER))
}

/// Reads the records before the line at `start`, the nearest first, up to one that is too long or
/// not readable.
pub(in crate::served) fn records_before(file: &File, start: u64) -> impl FnMut() -> Option<Value> {
    let mut start = start;
    move || {
        let (record, at) = line_before(file, start)?;
        start = at;
        Some(record)
    }
}

/// The record whose line ends where the one at `start` begins, and where it begins itself; none for
/// one too long.
fn line_before(file: &File, start: u64) -> Option<(Value, u64)> {
    const STEP: u64 = 64 * 1024;
    let mut from = start.checked_sub(1)?;
    let mut line = Vec::new();
    while from > 0 && line.len() <= MAX_LINE_BYTES {
        // Twice as much each time: a line with pictures is long.
        let length = STEP.max(line.len() as u64).min(from);
        let mut more = vec![0; length as usize];
        file.read_exact_at(&mut more, from - length).ok()?;
        let begins = more.iter().rposition(|byte| *byte == b'\n');
        let begins = begins.map(|at| at + 1);
        more.drain(..begins.unwrap_or(0));
        from -= more.len() as u64;
        more.append(&mut line);
        line = more;
        if begins.is_some() {
            break;
        }
    }
    Some((serde_json::from_slice(&line).ok()?, from))
}

/// The bytes of a record's pictures, which its line may only name.
fn picture_bytes(said: &[(Option<String>, LogSaid)]) -> u64 {
    let images = said.iter().flat_map(|(_, said)| match said {
        LogSaid::Prompt { images, .. } | LogSaid::Reply { images, .. } => images.as_slice(),
        _ => &[],
    });
    images.map(|image| image.data.len() as u64).sum()
}

/// Reads past the rest of a line: its bytes, or `None` when it has no end yet.
fn skip_line(reader: &mut impl BufRead) -> Result<Option<u64>> {
    let mut skipped = 0;
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(None);
        }
        let end = buffer.iter().position(|byte| *byte == b'\n');
        let used = end.map_or(buffer.len(), |end| end + 1);
        reader.consume(used);
        skipped += used as u64;
        if end.is_some() {
            return Ok(Some(skipped));
        }
    }
}

/// What a record is called in the log: by its own id, else by its place.
pub(super) fn record_source(provider: &Kit, value: &Value, context: &ParseContext<'_>) -> String {
    provider
        .record_id(value)
        .filter(|id| !id.is_empty())
        .map_or_else(
            || provider.fallback_id(context.line_start, context.line_hash),
            str::to_owned,
        )
}

/// The part of its record the agent's words are, as [`said`] orders them: after its thinking, a
/// part each, and what was said to it meanwhile.
pub(super) fn words_part(provider: &Kit, value: &Value) -> u32 {
    let before = history_thinking(provider, value).len() + provider.steered_prompts(value).len();
    before as u32
}

/// The part of its record the prompt `text` is, that history shows of it: after the forms before it.
pub(super) fn prompt_part(provider: &Kit, value: &Value, text: &str) -> u32 {
    let forms = provider.other_forms(value).into_iter();
    let is = |form: OtherForm| matches!(form, OtherForm::Prompt { text: said, .. } if said == text);
    let before = forms.map(is).position(|is| is).unwrap_or(0);
    words_part(provider, value) + before as u32
}

/// Names what a record said by the record's own id, tool calls by theirs, so that reading it again
/// names it the same.
fn add(
    provider: &Kit,
    value: &Value,
    context: &ParseContext<'_>,
    said: Vec<(Option<String>, LogSaid)>,
    records: &mut Vec<LogRecord>,
) {
    if said.is_empty() {
        return;
    }
    let source = record_source(provider, value, context);
    let ts_ms = stamp_ms(value).unwrap_or(0);
    for (part, (id, said)) in (0..).zip(said) {
        let (source, part) = match id {
            Some(id) => (id, 0),
            None => (source.clone(), part),
        };
        records.push(LogRecord {
            source,
            part,
            ts_ms,
            said,
        });
    }
}

/// What a record says, in the order it is drawn, as history reads it; a tool call with its id.
fn said(
    provider: &Kit,
    value: &Value,
    context: &ParseContext<'_>,
    before: &dyn Fn() -> Option<Value>,
) -> Result<Vec<(Option<String>, LogSaid)>> {
    let mut said: Vec<LogSaid> = history_thinking(provider, value)
        .into_iter()
        .map(|text| LogSaid::Thinking { text })
        .collect();
    let prompt = |(text, given)| LogSaid::Prompt {
        text,
        images: Vec::new(),
        command: false,
        unshown: false,
        given,
        name: None,
    };
    said.extend(provider.steered_prompts(value).into_iter().map(prompt));
    let is_error = provider.is_error(value);
    let others = provider.other_forms(value);
    if !others.is_empty() {
        said.extend(others.into_iter().map(|other| match other {
            OtherForm::Command(text) => LogSaid::Prompt {
                text: provider.command_typed(value).unwrap_or(text),
                images: Vec::new(),
                command: true,
                unshown: true,
                given: false,
                name: None,
            },
            OtherForm::Prompt {
                text,
                images,
                shown,
            } => LogSaid::Prompt {
                text,
                images,
                command: false,
                unshown: !shown,
                given: provider.is_given(value),
                name: provider.given_name(value),
            },
            OtherForm::Told(text) => LogSaid::Notice {
                what: Noted::Told,
                text,
            },
            OtherForm::Reload => noted(Noted::Reloaded),
        }));
    } else if provider.is_links_continuation(value) {
        said.push(noted(Noted::SentBack));
    } else if provider.is_continuation(value) {
        said.push(noted(Noted::Continued));
    } else if let Some(input) = provider.hidden_input(value) {
        said.extend(stopped_words(provider, value).map(|text| LogSaid::Reply {
            text,
            images: Vec::new(),
            interim: true,
            error: false,
        }));
        said.push(match input {
            HiddenInput::Owner | HiddenInput::Command => LogSaid::Prompt {
                text: provider
                    .command_typed(value)
                    .unwrap_or_else(|| typed(provider, value)),
                images: Vec::new(),
                command: true,
                unshown: true,
                given: false,
                name: None,
            },
            input => match provider.noted(value, &input) {
                Some(what) => noted(what),
                // It may still say how a call ended.
                None if provider.answered(value).is_empty() => return Ok(Vec::new()),
                None => return Ok(results(provider, value)),
            },
        });
    } else if let Some(text) = history_prompt(provider, value) {
        said.push(LogSaid::Prompt {
            text,
            images: provider.prompt_images(value, context, before)?,
            command: false,
            unshown: false,
            given: provider.is_given(value),
            name: provider.given_name(value),
        });
    } else if provider.is_final_record(value) {
        if let Some(mut message) = provider.parse_final(value, context)? {
            // Its text is its live copy's, what is left out of it said.
            attach_images(&mut message.text);
            said.push(LogSaid::Reply {
                text: message.text,
                images: message.images,
                interim: false,
                error: is_error,
            });
        }
    } else if is_error {
        said.push(LogSaid::Reply {
            text: String::new(),
            images: Vec::new(),
            interim: false,
            error: true,
        });
    } else if let Some(text) = history_response(provider, value) {
        said.push(LogSaid::Reply {
            text,
            images: Vec::new(),
            interim: true,
            error: false,
        });
    } else {
        // A prompt of pictures alone.
        let images = provider.prompt_images(value, context, before)?;
        if !images.is_empty() {
            said.push(LogSaid::Prompt {
                text: String::new(),
                images,
                command: false,
                unshown: false,
                given: provider.is_given(value),
                name: provider.given_name(value),
            });
        }
    }
    // Also beside a tool's result.
    if said.is_empty() && provider.holds_words(value) {
        said.push(noted(Noted::UnknownForm));
    }
    let mut said: Vec<_> = said.into_iter().map(|said| (None, said)).collect();
    said.extend(results(provider, value));
    for ((id, (_, name, input)), (_, _, shown)) in provider
        .call_ids(value)
        .into_iter()
        .zip(provider.full_calls(value))
        .zip(provider.calls(value))
    {
        let input = provider.call_input(input);
        let line = crate::tool_line(name, &provider.call_input(shown));
        said.push((
            id,
            LogSaid::Call {
                name: name.to_owned(),
                asks: provider.asks(name),
                asked: provider.asked(name, &input),
                input: kept_input(&input),
                line: agent_text(&line).into_owned(),
            },
        ));
    }
    Ok(said)
}

/// The calls a record says ended, each with what was answered or decided.
fn results(provider: &Kit, value: &Value) -> Vec<(Option<String>, LogSaid)> {
    let failed = provider.failed(value);
    let result = |id: &str| LogSaid::Result {
        call: id.to_owned(),
        failed: failed.contains(&id),
        answer: provider.answer(value, id),
        decided: provider.decided(value, id),
    };
    let ids = provider.answered(value).into_iter();
    ids.map(|id| (None, result(id))).collect()
}

fn noted(what: Noted) -> LogSaid {
    LogSaid::Notice {
        what,
        text: String::new(),
    }
}

/// The words of input the harness logs in a form of its own, as it logged them.
fn typed(provider: &Kit, value: &Value) -> String {
    provider
        .reminder_content(value)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// A call's input, or the beginning of its JSON text when it is very long.
fn kept_input(input: &Value) -> Value {
    let text = input.to_string();
    if text.len() <= MAX_INPUT_BYTES {
        return input.clone();
    }
    let mut end = MAX_INPUT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Value::String(format!("{}…", &text[..end]))
}
