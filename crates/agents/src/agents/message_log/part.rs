//! One part of a transcript as rows of the log.

use super::given::split;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use vendetta_harness::native::{DialogEnd, StoredRow};
use vendetta_harness::wire::{Asks, Decided, DecidedBy, LogRecord, LogSaid};
use vendetta_message_log::{Content, Entry, Kind, Log, NewFile, ReadTo, Result, Row, Source};
use vendetta_protocol::MessageImage;
use vendetta_protocol::rpc::conversation::{Origin, OriginKind};

/// A notice's `what`: how a permission dialog ended. A kind of its own could be read by no worker
/// before this one, nor by its copy.
pub(super) const DECISION: &str = "decision";

/// What is known of a part's records beside the transcript.
pub(super) struct Told<'a> {
    /// The messages given that some of them are.
    pub(super) tied: &'a [StoredRow],
    pub(super) dialog_ends: Vec<DialogEnd>,
    /// Who sent a prompt that does not say it, by its words and time.
    pub(super) sender: &'a dyn Fn(&str, i64) -> Option<Origin>,
}

impl Default for Told<'_> {
    fn default() -> Self {
        Self {
            tied: &[],
            dialog_ends: Vec::new(),
            sender: &|_, _| None,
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
                match entries.iter_mut().rfind(|entry| entry.source == call) {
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
                    log.append(chat, &entries, None)?;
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
                    log.append(chat, &entries, None)?;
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
                    find_sender(log, chat, &mut entry, told.sender)?;
                }
                entries.push(entry);
            }
        }
    }
    if !told.dialog_ends.is_empty() {
        log.append(chat, &entries, None)?;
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
                by: DecidedBy::Owner,
            };
            let about = row.map(|row| row.key);
            entries.push(decision(&end.call, about, (end.at_ms, &end.tool, decided)));
        }
    }
    log.append(chat, &entries, read_to)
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
/// its row had it.
fn find_sender(
    log: &Log,
    chat: &str,
    entry: &mut Entry,
    sender: &dyn Fn(&str, i64) -> Option<Origin>,
) -> Result<()> {
    let content = &mut entry.content;
    let mut data = told(content.data.take());
    if content.sender.is_none() && data.get("command") != Some(&true.into()) {
        let origin = match sender(&content.text, content.at_ms) {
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
