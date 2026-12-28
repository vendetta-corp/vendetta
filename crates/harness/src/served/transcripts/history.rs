//! Recent conversation history and overview peek reading.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use super::super::Kit;
use super::log::{prompt_part, record_source, words_part};
use super::progress::agent_text;
use super::scan::{attach_images, continued, links_continued, sent_back_maybe};
use super::{complete_end, stamp};
use crate::wire::{HistoryContent, HistoryEntry, row_source};
use crate::{
    Background, HiddenInput, NotYet, OtherForm, ParseContext, ProgressItem, TurnEvent, hash_bytes,
};

const HISTORY_SCAN_BYTES: [u64; 2] = [4 * 1024 * 1024, 32 * 1024 * 1024];
/// How far back a page before a time is looked for.
const EARLIER_SCAN_BYTES: [u64; 3] = [4 * 1024 * 1024, 32 * 1024 * 1024, 256 * 1024 * 1024];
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
    started_ms: Option<i64>,
    before_ms: Option<i64>,
) -> Result<Option<Vec<HistoryEntry>>> {
    history_within(
        provider,
        session_id,
        hint,
        limit,
        content,
        (started_ms, before_ms),
        match before_ms {
            Some(_) => &EARLIER_SCAN_BYTES,
            None => &HISTORY_SCAN_BYTES,
        },
    )
}

fn history_within(
    provider: &Kit,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    content: HistoryContent,
    (started_ms, before_ms): (Option<i64>, Option<i64>),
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
    let (mut file, blob_root) = opened(provider, session_id, &path)?;
    let len = file.metadata()?.len();
    let end = complete_end(&mut file, len)?;
    let mut entries = Vec::new();
    for &window in windows {
        let start = end.saturating_sub(window);
        let window = Window {
            start,
            end,
            blob_root: blob_root.as_deref(),
            started_ms,
            before_ms,
            work: None,
        };
        (entries, ..) = scan_history(&mut file, provider, session_id, window, limit, content)?;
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

/// The transcript at `path`, checked to be this conversation's, and where its images are.
fn opened(provider: &Kit, session_id: &str, path: &Path) -> Result<(File, Option<PathBuf>)> {
    let mut file = File::open(path).context("Exact transcript is temporarily unavailable")?;
    let header = provider
        .session_metadata_file(&mut file, session_id)
        .context("Transcript header does not match this conversation")?;
    ensure!(
        header.0 == session_id,
        "Transcript header does not match this conversation"
    );
    let blob_root = provider.blob_root(path, &header.1);
    Ok((file, blob_root))
}

/// When a transcript was last written, if its newest turn is over by it: ended,
/// with nothing given to the agent since that it goes on with, and all of `work`
/// and of what the process started at `started_ms` runs in the background ended
/// before that. `None` with no turn, one whose end the newest part of the file does not show, or
/// more written since the process started than is read.
pub(crate) fn turn_over(
    provider: &Kit,
    session_id: &str,
    hint: Option<&Path>,
    work: &[String],
    started_ms: Option<i64>,
) -> Result<Option<i64>> {
    if !provider.capabilities.transcripts || session_id.is_empty() {
        return Ok(None);
    }
    let Some(path) = provider.resolve(session_id, hint)? else {
        return Ok(None);
    };
    let (mut file, blob_root) = opened(provider, session_id, &path)?;
    let len = file.metadata()?.len();
    let end = complete_end(&mut file, len)?;
    if end < len {
        // A record is being written.
        return Ok(None);
    }
    let content = HistoryContent {
        responses: false,
        reasoning: false,
        hidden: true,
    };
    // Asked further back until all that this process wrote is read, for work started there.
    for bytes in HISTORY_SCAN_BYTES {
        let window = Window {
            start: end.saturating_sub(bytes),
            end,
            blob_root: blob_root.as_deref(),
            started_ms,
            before_ms: None,
            work: Some(work),
        };
        let (_, over, all) = scan_history(&mut file, provider, session_id, window, 1, content)?;
        if over.is_none() || all {
            return Ok(over);
        }
    }
    // What it started before that part is unknown.
    Ok(None)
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
        (None, None),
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

/// The part of a transcript one scan reads, where its images are, and when the agent's process
/// started.
struct Window<'a> {
    start: u64,
    end: u64,
    blob_root: Option<&'a Path>,
    started_ms: Option<i64>,
    /// Nothing recorded after it is read.
    before_ms: Option<i64>,
    /// The background work that keeps its turn from being over until it ended, besides what
    /// the records say was started. `None` where that isn't asked.
    work: Option<&'a [String]>,
}

/// The background work of a scan, by its ids.
struct Work<'a> {
    named: &'a [String],
    started: HashSet<String>,
    /// Calls that asked for some, until their results say what became of it.
    asked: HashSet<String>,
    /// What ended, and whether a turn ended since.
    ended: HashMap<String, bool>,
    /// Some was started that no end can be told of.
    unknown: bool,
}

impl<'a> Work<'a> {
    fn new(named: &'a [String]) -> Self {
        Self {
            named,
            started: HashSet::new(),
            asked: HashSet::new(),
            ended: HashMap::new(),
            unknown: false,
        }
    }

    /// The process that started it is gone, and it with it.
    fn left(&mut self) {
        self.started.clear();
        self.asked.clear();
        self.unknown = false;
    }

    fn read(&mut self, provider: &Kit, value: &Value, line: &[u8]) {
        for work in provider.background(value) {
            let answered = provider.result_ids(value);
            match work {
                Background::Asked(call) => {
                    self.asked.insert(call.to_owned());
                    continue;
                }
                Background::Started(id) => {
                    self.ended.remove(id);
                    self.started.insert(id.to_owned());
                }
                Background::Unknown => self.unknown = true,
                Background::Nothing => {}
            }
            self.asked.retain(|call| !answered.contains(&call.as_str()));
        }
        if let Some(id) = provider.ended_work(value) {
            if self.started.contains(id) || self.named.iter().any(|named| named == id) {
                self.ended.insert(id.to_owned(), false);
            }
        } else if self.ended.keys().any(|id| self.named.contains(id))
            && !provider.result_ids(value).is_empty()
        {
            // A call that names it after its end may have started it again.
            let line = String::from_utf8_lossy(line);
            self.ended
                .retain(|id, _| !(self.named.contains(id) && line.contains(id.as_str())));
        }
    }

    fn turn_ended(&mut self) {
        self.ended.values_mut().for_each(|since| *since = true);
    }

    fn over(&self) -> bool {
        !self.unknown
            && self.asked.is_empty()
            && self
                .named
                .iter()
                .chain(&self.started)
                .all(|id| self.ended.get(id) == Some(&true))
    }
}

/// Where the turn a transcript shows is.
#[derive(PartialEq)]
enum Stage {
    /// Nothing done since its prompt.
    Prompted,
    Working,
    /// Answered, stopped, failed, or left by a process that ended.
    Over,
}

/// The newest entries of the window, oldest first, and when its last record was
/// written if the turn it shows is over ([`turn_over`]), and whether the window holds all that the
/// agent's process wrote.
fn scan_history(
    file: &mut File,
    provider: &Kit,
    session_id: &str,
    window: Window<'_>,
    limit: usize,
    content: HistoryContent,
) -> Result<(Vec<HistoryEntry>, Option<i64>, bool)> {
    let Window {
        mut start,
        end,
        blob_root,
        mut started_ms,
        before_ms,
        work,
    } = window;
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::new(file.take(end - start));
    if start > 0 {
        // Resume at the first whole line inside the window.
        let mut partial = Vec::new();
        start += reader.read_until(b'\n', &mut partial)? as u64;
    }
    let mut entries: Vec<HistoryEntry> = Vec::new();
    // Where the agent was stopped, or failed: shown once what follows it isn't more of its work.
    let mut ended: Option<HistoryEntry> = None;
    // That was a step's stop, so more than a prompt may follow within the turn.
    let mut step_stopped = false;
    // Input that came since: shown once the agent works on it, dropped if a prompt comes first.
    let mut woken: Option<HistoryEntry> = None;
    // That is work by itself, or opened a turn: not only context for what comes next.
    let mut woken_goes_on = false;
    // The turn is over, but the agent was given something to go on with since.
    let mut goes_on = false;
    let mut stage = if start == 0 {
        Stage::Over
    } else {
        Stage::Working
    };
    // A turn was seen to end, and when the newest record was written.
    let mut any_ended = false;
    let mut newest_ms = 0;
    let process_ms = started_ms;
    let mut all = start == 0;
    let mut work = work.map(Work::new);
    // Its process ended, and nothing came since: it stopped its work itself.
    let mut exited = false;
    // Tool calls made since the last prompt shown, and their jobs: a follow-up of one continues
    // its turn.
    let mut calls_since_prompt = HashSet::new();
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
        if before_ms.is_some_and(|before| ts_ms > before) {
            break;
        }
        newest_ms = newest_ms.max(ts_ms);
        all |= ts_ms > 0 && process_ms.is_some_and(|started| ts_ms < started);
        let key = hash_bytes(&line);
        // The first record of the agent's process, or the last of one before it.
        let starts = started_ms.take_if(|started| ts_ms >= *started).is_some();
        let exits = provider.is_exit(&value);
        if starts || exits {
            stage = Stage::Over;
            goes_on = false;
            calls_since_prompt.clear();
            exited = exits;
            work.iter_mut().for_each(Work::left);
        }
        if let Some(work) = &mut work {
            work.read(provider, &value, &line);
        }
        let works = works_on(provider, &value);
        let mut input = content
            .hidden
            .then(|| provider.hidden_input(&value))
            .flatten();
        let left = exited && input.as_ref().is_some_and(HiddenInput::stops);
        if left {
            input = None;
        }
        let is_error = left || provider.is_error(&value);
        let ends = is_error || input.as_ref().is_some_and(HiddenInput::stops);
        let is_step = input == Some(HiddenInput::StepStop);
        let is_command = input == Some(HiddenInput::Command);
        // Without `hidden`, what stopped the turn before isn't known.
        let joined = content.hidden && (stage != Stage::Over || goes_on);
        let is_work = matches!(input, Some(HiddenInput::FollowUp(_))) || provider.goes_on(&value);
        if is_work && input != Some(HiddenInput::Wake) && !woken_goes_on {
            // It is this the agent works on, the context before it no turn of its own.
            woken = None;
        }
        let mut shown: Vec<HistoryEntry> = Vec::new();
        if works || ends {
            if let Some(woken) = woken.take() {
                shown.extend(ended.take().filter(|_| !step_stopped));
                shown.push(woken);
            } else if works {
                // One tool call can be stopped, or one request fail, and the turn go on.
                ended = None;
            }
        }
        // Where this record stops or fails the turn.
        let mut mark: Option<HistoryEntry> = None;
        if content.reasoning {
            // A record's thinking precedes its text, and its keys sort before it.
            let thinking = history_thinking(provider, &value);
            let count = thinking.len() as u64;
            for (index, text) in thinking.into_iter().enumerate() {
                shown.push(HistoryEntry {
                    owner: false,
                    text,
                    ts_ms,
                    key: key.wrapping_sub(count - index as u64),
                    response: true,
                    thinking: true,
                    ..Default::default()
                });
            }
        }
        // What the message log calls the row of each of the record's prompts.
        let source = |part: u32| {
            let context = ParseContext {
                line_start,
                line_hash: key,
                blob_root,
                text_end: usize::MAX,
            };
            Some(row_source(&record_source(provider, &value, &context), part))
        };
        // Prompts delivered mid-turn, inside a tool result, as typed ones are.
        let steered = provider.steered_prompts(&value);
        let first = words_part(provider, &value) - steered.len() as u32;
        for (index, (text, _)) in steered.into_iter().enumerate() {
            shown.push(HistoryEntry {
                owner: true,
                text,
                ts_ms,
                key: key.wrapping_add(index as u64 + 1),
                source: source(first + index as u32),
                joined,
                ..Default::default()
            });
        }
        let entry = if let Some(input) = input {
            let entry = HistoryEntry {
                owner: true,
                ts_ms,
                key,
                hidden: true,
                interrupted: input.stops(),
                ..Default::default()
            };
            match input {
                HiddenInput::Owner | HiddenInput::Command => Some(entry),
                HiddenInput::Interrupt | HiddenInput::StepStop => {
                    let words = content.responses.then(|| stopped_words(provider, &value));
                    shown.extend(words.flatten().map(|text| HistoryEntry {
                        text,
                        ts_ms,
                        key: key.wrapping_sub(1),
                        response: true,
                        ..Default::default()
                    }));
                    mark = Some(entry);
                    None
                }
                HiddenInput::FollowUp(calls) => {
                    let continues = (ended.is_none() || step_stopped)
                        && !calls.is_empty()
                        && calls.iter().all(|call| calls_since_prompt.contains(call));
                    let opens = stage == Stage::Over && !continues;
                    if opens && step_stopped {
                        ended = None;
                    }
                    opens.then_some(entry)
                }
                HiddenInput::Wake => {
                    let opens = matches!(
                        provider.turn_event(&value, line_start),
                        TurnEvent::Opened(_)
                    );
                    if stage == Stage::Over && (is_work || !goes_on) || opens {
                        woken.get_or_insert(entry);
                        woken_goes_on |= is_work || opens;
                    }
                    None
                }
            }
        } else if let Some(text) = history_prompt(provider, &value) {
            Some(HistoryEntry {
                owner: true,
                source: source(prompt_part(provider, &value, &text)),
                text,
                ts_ms,
                key,
                joined,
                ..Default::default()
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
                blob_root,
                text_end: usize::MAX,
            };
            let message = match provider.parse_final(&value, &context) {
                Err(error) if error.downcast_ref::<NotYet>().is_some() => None,
                parsed => parsed?,
            };
            message
                .map(|mut message| {
                    // Its text is its live copy's, what is left out of it said.
                    attach_images(&mut message.text);
                    message
                })
                .filter(|message| content.hidden || !message.text.trim().is_empty())
                .map(|message| HistoryEntry {
                    owner: false,
                    anchor: (!message.text.trim().is_empty())
                        .then(|| vendetta_protocol::reference::reply_anchor(&message.text)),
                    text: message.text,
                    ts_ms,
                    key,
                    error: is_error,
                    record: Some(message.id),
                    ..Default::default()
                })
        } else if content.hidden && is_error {
            mark = Some(HistoryEntry {
                ts_ms,
                key,
                hidden: true,
                error: true,
                ..Default::default()
            });
            None
        } else if content.responses {
            history_response(provider, &value).map(|text| HistoryEntry {
                owner: false,
                text,
                ts_ms,
                key,
                response: true,
                ..Default::default()
            })
        } else {
            None
        };
        shown.extend(entry);
        if !shown.is_empty() {
            shown.splice(0..0, ended.take());
        }
        if mark.is_some() {
            ended = mark;
            step_stopped = is_step;
        }
        let prompted = shown.iter().any(|entry| entry.owner && !entry.response);
        if prompted {
            woken = None;
            calls_since_prompt.clear();
        }
        woken_goes_on &= woken.is_some();
        exited &= !works && !prompted;
        // The end of a turn without a reply is recorded too, maybe once the next has its prompt.
        let closes = matches!(provider.turn_event(&value, line_start), TurnEvent::Closed)
            || stage == Stage::Working && provider.is_turn_end_record(&value);
        if ends || closes || provider.is_final_record(&value) {
            stage = Stage::Over;
            any_ended = true;
            work.iter_mut().for_each(Work::turn_ended);
        } else if works {
            stage = Stage::Working;
        } else if prompted && !is_command {
            stage = Stage::Prompted;
        }
        goes_on = stage == Stage::Over && (is_work || goes_on && !(ends || closes || works));
        calls_since_prompt.extend(provider.jobs(&value));
        calls_since_prompt.extend(
            provider
                .calls(&value)
                .into_iter()
                .filter_map(|(id, _, _)| id.map(str::to_owned)),
        );
        for entry in &mut shown {
            truncate_history(&mut entry.text);
        }
        entries.extend(shown);
        let excess = entries.len().saturating_sub(limit);
        entries.drain(..excess);
    }
    entries.extend(ended);
    let excess = entries.len().saturating_sub(limit);
    entries.drain(..excess);
    let over = any_ended && stage == Stage::Over && !goes_on && !woken_goes_on;
    if started_ms.is_some() {
        // Its process has recorded nothing yet.
        work.iter_mut().for_each(Work::left);
    }
    let over = over && work.is_none_or(|work| work.over());
    Ok((entries, over.then_some(newest_ms).filter(|at| *at > 0), all))
}

/// Whether a record is the agent's own work, not the stopping or failing of it.
fn works_on(provider: &Kit, value: &Value) -> bool {
    !provider
        .hidden_input(value)
        .is_some_and(|input| input.stops())
        && !provider.is_error(value)
        && (provider.is_final_record(value)
            || !provider.calls(value).is_empty()
            || !provider.progress_items(value).is_empty())
}

/// A record's readable thinking blocks, in order: OMP/Claude/agy thinking text
/// and Codex reasoning summaries, never encrypted or redacted reasoning or signatures.
pub(super) fn history_thinking(provider: &Kit, value: &Value) -> Vec<String> {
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
pub(super) fn history_response(provider: &Kit, value: &Value) -> Option<String> {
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

/// What was written of a reply before its owner stopped it.
pub(super) fn stopped_words(provider: &Kit, value: &Value) -> Option<String> {
    let words = provider.stopped_words(value)?.trim();
    (!words.is_empty()).then(|| agent_text(words).into_owned())
}

/// The text of a real user prompt; command wrappers, reminders, and empty input are not prompts.
pub(super) fn history_prompt(provider: &Kit, value: &Value) -> Option<String> {
    let others = provider.other_forms(value);
    if !others.is_empty() {
        return others.into_iter().find_map(|other| match other {
            OtherForm::Prompt {
                text, shown: true, ..
            } if !text.is_empty() => Some(text),
            _ => None,
        });
    }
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
    let text = crate::native::unmarked(text.trim());
    let context = text.starts_with('<') && !provider.is_given(value);
    (!text.is_empty() && !context).then(|| text.to_owned())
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
