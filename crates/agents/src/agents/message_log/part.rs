//! One part of a transcript as rows of the log.

use super::given::split;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
};
use vendetta_harness::native::{DialogEnd, StoredRow};
use vendetta_harness::wire::{Asks, Decided, DecidedBy, LogRecord, LogSaid};
use vendetta_message_log::{Content, Entry, Kind, Log, NewFile, ReadTo, Result, Row, Source};
use vendetta_protocol::MessageImage;
use vendetta_protocol::rpc::conversation::{Origin, OriginKind};

/// A notice's `what`: how a permission dialog ended. A kind of its own could be read by no worker
/// before this one, nor by its copy.
pub(super) const DECISION: &str = "decision";

/// Who sent a message of these words up to a time, and when each did, the last first.
pub(super) type Senders<'a> = dyn Fn(&str, i64) -> Vec<(Origin, i64)> + 'a;

/// How much later a message is known to be sent than its harness may have stored it.
pub(super) const NOTED_MS: i64 = 5_000;

/// How many senders of a sandbox's prompts are looked for at once.
const SENDER_LOOKS: usize = 16;

/// What is known of a part's records beside the transcript.
pub(super) struct Told<'a> {
    /// The messages given that some of them are.
    pub(super) tied: &'a [StoredRow],
    pub(super) dialog_ends: Vec<DialogEnd>,
    /// Who may have sent a prompt that does not say it, by its words and time.
    pub(super) senders: &'a Senders<'a>,
    /// A row stays as it was first written, but for a call that gets its end: a sandbox's agents
    /// can write an old record anew, and a harness cuts old ones short to save context.
    pub(super) once: bool,
    /// There may be any number of them: a sandbox's.
    pub(super) many: bool,
}

impl Default for Told<'_> {
    fn default() -> Self {
        Self {
            tied: &[],
            dialog_ends: Vec::new(),
            senders: &|_, _| Vec::new(),
            once: false,
            many: false,
        }
    }
}

/// Writes `records` into `chat`, and with them how far the transcript was read.
pub(super) fn keep(
    log: &mut Log,
    chat: &str,
    records: Vec<LogRecord>,
    told: &Told,
    read_to: Option<(&str, ReadTo)>,
) -> Result<()> {
    let append = |log: &mut Log, entries: &[Entry], read_to| match told.once {
        true => log.append(chat, &once(log, chat, entries)?, read_to),
        false => log.append(chat, entries, read_to),
    };
    // Each look for a sender reads the chat's rows: a sandbox's transcript may ask for any number.
    let looks = Cell::new(0);
    let senders = |text: &str, at_ms| {
        if told.many && looks.get() >= SENDER_LOOKS {
            return Vec::new();
        }
        let senders = (told.senders)(text, at_ms);
        looks.set(looks.get() + senders.len());
        senders
    };
    // A call ends once, however often its transcript says so.
    let mut ended_calls = HashSet::new();
    let mut entries: Vec<Entry> = Vec::with_capacity(records.len());
    for (record, request) in split(records, told.tied) {
        let source = Source {
            id: record.source,
            part: record.part.into(),
        };
        match record.said {
            LogSaid::Result {
                call,
                failed,
                answer,
                decided,
            } => {
                let call = Source { id: call, part: 0 };
                let ended = |entry: &mut Entry| end(&mut entry.content.data, failed, record.ts_ms);
                let known = told.once && !ended_calls.insert(call.clone());
                match entries.iter_mut().rfind(|entry| entry.source == call) {
                    _ if known => {}
                    Some(entry) => ended(entry),
                    None => {
                        if let Some(mut entry) = log.find(chat, &call)?.map(again) {
                            ended(&mut entry);
                            entries.push(entry);
                        }
                    }
                }
                if let Some(answer) = answer {
                    // It names the question's row, which has its key once written.
                    append(log, &entries, None)?;
                    entries.clear();
                    let about = log.find(chat, &call)?.map(|question| question.key);
                    entries.push(Entry {
                        source,
                        kind: Kind::Answer,
                        request: None,
                        content: Content {
                            at_ms: record.ts_ms,
                            about,
                            text: answer,
                            ..Content::default()
                        },
                    });
                }
                if let Some(decided) = decided {
                    append(log, &entries, None)?;
                    entries.clear();
                    let row = log.find(chat, &call)?;
                    // A question that was turned away is no permission.
                    if let Some(row) = row.filter(|row| row.kind != Kind::Question) {
                        let end = (record.ts_ms, &*row.text, decided);
                        entries.push(decision(&call.id, Some(row.key), end));
                    }
                }
            }
            said => {
                let mut entry = Entry {
                    request,
                    ..entry(source, record.ts_ms, said)
                };
                // Read again, a call keeps its end: its result may come in a later part, or never.
                if read_to.is_none()
                    && matches!(entry.kind, Kind::Tool | Kind::Question | Kind::Approval)
                {
                    let known = log.find(chat, &entry.source)?.and_then(|row| row.data);
                    keep_end(&mut entry.content.data, known.as_deref());
                }
                if entry.kind == Kind::Message && entry.request.is_none() {
                    find_sender(log, chat, &mut entry, &entries, &senders)?;
                }
                entries.push(entry);
            }
        }
    }
    if !told.dialog_ends.is_empty() {
        append(log, &entries, None)?;
        entries.clear();
        for end in &told.dialog_ends {
            let known = log.find(chat, &decision_source(&end.call))?.is_some();
            let id = end.call.clone();
            let row = log.find(chat, &Source { id, part: 0 })?;
            // The call itself is read before it is told of.
            if known || !end.subagent && row.is_none() {
                continue;
            }
            let decided = Decided {
                allowed: end.allowed,
                by: match end.owner {
                    true => DecidedBy::Owner,
                    false => DecidedBy::Unknown,
                },
            };
            let about = row.map(|row| row.key);
            entries.push(decision(&end.call, about, (end.at_ms, &end.tool, decided)));
        }
    }
    append(log, &entries, read_to)
}

/// Those of `entries` the log lacks, each once, and the calls in it that they give their end.
fn once(log: &Log, chat: &str, entries: &[Entry]) -> Result<Vec<Entry>> {
    let has_end = |data: &Option<String>| told(data.clone()).contains_key("ended_ms");
    let is_call = |kind| matches!(kind, Kind::Tool | Kind::Question | Kind::Approval);
    let mut new: Vec<Entry> = Vec::with_capacity(entries.len());
    // Where each is in `new`; none of a row that stays as it is.
    let mut places: HashMap<&Source, Option<usize>> = HashMap::new();
    for entry in entries {
        let ends = is_call(entry.kind) && has_end(&entry.content.data);
        let place = match places.get(&entry.source) {
            Some(place) => *place,
            None => {
                let known = log.find(chat, &entry.source)?;
                // One still without its end may get it here.
                let open = |row: &Row| is_call(row.kind) && !has_end(&row.data);
                let first = match known {
                    None => Some(entry.clone()),
                    Some(row) if ends && open(&row) => Some(again(row)),
                    Some(row) if open(&row) => continue,
                    Some(_) => None,
                };
                let place = first.map(|first| {
                    new.push(first);
                    new.len() - 1
                });
                places.insert(&entry.source, place);
                place
            }
        };
        let Some(first) = place.map(|at| &mut new[at]).filter(|_| ends) else {
            continue;
        };
        if is_call(first.kind) && !has_end(&first.content.data) {
            keep_end(&mut first.content.data, entry.content.data.as_deref());
        }
    }
    Ok(new)
}

fn decision_source(call: &str) -> Source {
    Source {
        id: format!("vendetta:{DECISION}:{call}"),
        part: 0,
    }
}

/// How the permission of `call`, the row `about`, was decided: when, of which tool, and how.
fn decision(call: &str, about: Option<i64>, (at_ms, tool, decided): (i64, &str, Decided)) -> Entry {
    let data = json!({
        "what": DECISION, "call": vendetta_harness::edits::key_of(call),
        "allowed": decided.allowed, "by": decided.by,
    });
    Entry {
        source: decision_source(call),
        kind: Kind::Notice,
        request: None,
        content: Content {
            at_ms,
            about,
            text: tool.to_owned(),
            data: Some(data.to_string()),
            ..Content::default()
        },
    }
}

/// Whether `origin` is another than the owner, as far as anybody can say.
pub(super) fn another(origin: &Origin) -> bool {
    !matches!(origin.kind, OriginKind::Owner | OriginKind::Unconfirmed)
}

/// Who sent the prompt `entry`, where its words do not say it: as the worker remembers, else as
/// its row had it. A sending names one message: with the same words said since, by one in the log
/// or in `before`, that was it, and this may be the owner's. So was the row that the log itself made
/// of what the same one sent, whenever it was noted.
fn find_sender(
    log: &Log,
    chat: &str,
    entry: &mut Entry,
    before: &[Entry],
    senders: &Senders,
) -> Result<()> {
    let content = &mut entry.content;
    let mut data = told(content.data.take());
    if content.sender.is_none() && data.get("command") != Some(&true.into()) {
        let (text, at_ms) = (content.text.trim(), content.at_ms);
        let sent = senders(text, at_ms);
        let same = match sent.is_empty() {
            true => Vec::new(),
            false => log.messages(chat, text, at_ms)?,
        };
        let same: Vec<&Row> = (same.iter())
            .filter(|row| row.source.as_ref() != Some(&entry.source))
            .collect();
        let here = before.iter().filter(|before| {
            before.kind == Kind::Message
                && before.source != entry.source
                && before.content.text.trim() == text
        });
        let here: Vec<i64> = here.map(|before| before.content.at_ms).collect();
        let is_free = |(sender, sent_ms): &(Origin, i64)| {
            let since = sent_ms - NOTED_MS..=at_ms;
            let made = |row: &Row| {
                row.request.is_some()
                    && told(row.data.clone()).get("origin") == Some(&json!(sender))
            };
            !here.iter().any(|said_ms| since.contains(said_ms))
                && !(same.iter()).any(|row| since.contains(&row.at_ms) || made(row))
        };
        let origin = sent.into_iter().find(is_free).map(|(sender, _)| sender);
        let origin = match origin {
            Some(origin) => json!(origin),
            None => {
                let known = log.find(chat, &entry.source)?;
                let mut known = told(known.and_then(|row| row.data));
                known.remove("origin").unwrap_or_default()
            }
        };
        content.sender = origin["kind"].as_str().map(str::to_owned);
        if content.sender.is_some() {
            data.insert("origin".into(), origin);
        }
    }
    content.data = (!data.is_empty()).then(|| Value::Object(data).to_string());
    Ok(())
}

/// The end that `known`, a call's data in the log, has.
fn keep_end(data: &mut Option<String>, known: Option<&str>) {
    let known: Option<Value> = known.and_then(|known| serde_json::from_str(known).ok());
    let known = known.unwrap_or_default();
    if let (Some(failed), Some(at_ms)) = (known["failed"].as_bool(), known["ended_ms"].as_i64()) {
        end(data, failed, at_ms);
    }
}

fn told(data: Option<String>) -> Map<String, Value> {
    let data = data.and_then(|data| serde_json::from_str(&data).ok());
    data.unwrap_or_default()
}

/// A tool call's data once it ended.
fn end(data: &mut Option<String>, failed: bool, at_ms: i64) {
    let mut ended = told(data.take());
    ended.insert("failed".into(), failed.into());
    ended.insert("ended_ms".into(), at_ms.into());
    *data = Some(Value::Object(ended).to_string());
}

/// A tool call's row, to be written again with its end.
pub(super) fn again(row: Row) -> Entry {
    Entry {
        source: row.source.expect("it was found by its source"),
        kind: row.kind,
        request: None,
        content: Content {
            sender: row.sender,
            at_ms: row.at_ms,
            about: row.about,
            text: row.text,
            data: row.data,
            files: Vec::new(),
        },
    }
}

/// A message to the agent, and who sent it, `origin` or as its first line says.
pub(super) fn prompt(at_ms: i64, text: String, origin: Option<Origin>) -> Content {
    let origin = origin.or_else(|| vendetta_protocol::prompt_lines::read(&text));
    let origin = origin.map(|origin| json!(origin));
    Content {
        at_ms,
        sender: origin
            .as_ref()
            .and_then(|origin| origin["kind"].as_str())
            .map(str::to_owned),
        data: origin.map(|origin| json!({ "origin": origin }).to_string()),
        text,
        ..Content::default()
    }
}

fn entry(source: Source, at_ms: i64, said: LogSaid) -> Entry {
    let mut content = Content {
        at_ms,
        ..Content::default()
    };
    let mut data = Map::new();
    let kind = match said {
        LogSaid::Prompt {
            text,
            images,
            command,
            unshown,
            given: _,
            name: _,
        } => {
            if command {
                data.insert("command".into(), true.into());
                content.text = text;
            } else {
                content = prompt(at_ms, text, None);
                data = told(content.data.take());
            }
            if unshown {
                data.insert("unshown".into(), true.into());
            }
            content.files = files(images);
            Kind::Message
        }
        LogSaid::Reply {
            text,
            images,
            interim,
            error,
        } => {
            for (name, is) in [("interim", interim), ("error", error)] {
                if is {
                    data.insert(name.into(), true.into());
                }
            }
            content.text = text;
            content.files = files(images);
            Kind::Reply
        }
        LogSaid::Thinking { text } => {
            content.text = text;
            Kind::Thinking
        }
        LogSaid::Call {
            name,
            asks,
            input,
            line,
            asked,
        } => {
            content.text = name;
            data.insert("input".into(), input);
            data.insert("line".into(), line.into());
            if let Some(asked) = asked {
                data.insert("asked".into(), asked.into());
            }
            match asks {
                Some(Asks::Question) => Kind::Question,
                Some(Asks::Approval) => Kind::Approval,
                None => Kind::Tool,
            }
        }
        LogSaid::Notice { what, text } => {
            content.text = text;
            data.insert("what".into(), json!(what));
            Kind::Notice
        }
        LogSaid::Result { .. } => unreachable!("a result changes its call's row"),
    };
    if !data.is_empty() {
        content.data = Some(Value::Object(data).to_string());
    }
    Entry {
        source,
        kind,
        request: None,
        content,
    }
}

fn files(images: Vec<MessageImage>) -> Vec<NewFile> {
    let read = |image: MessageImage| {
        Some(NewFile {
            bytes: STANDARD.decode(image.data).ok()?,
            media_type: image.mime_type,
        })
    };
    images.into_iter().filter_map(read).collect()
}
