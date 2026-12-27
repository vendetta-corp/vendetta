//! One part of a transcript as rows of the log.

use super::given::split;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use vendetta_harness::native::StoredRow;
use vendetta_harness::wire::{Asks, LogRecord, LogSaid};
use vendetta_message_log::{Content, Entry, Kind, Log, NewFile, ReadTo, Result, Row, Source};
use vendetta_protocol::MessageImage;

/// Writes `records` into `chat`, and with them how far the transcript was read. `tied` are the
/// messages given that they are.
pub(super) fn keep(
    log: &mut Log,
    chat: &str,
    records: Vec<LogRecord>,
    tied: &[StoredRow],
    read_to: Option<(&str, ReadTo)>,
) -> Result<()> {
    let mut entries: Vec<Entry> = Vec::with_capacity(records.len());
    for (record, request) in split(records, tied) {
        let source = Source {
            id: record.source,
            part: record.part.into(),
        };
        match record.said {
            LogSaid::Result {
                call,
                failed,
                answer,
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
                entries.push(entry);
            }
        }
    }
    log.append(chat, &entries, read_to)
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

/// A message to the agent, and who sent it as its first line says.
pub(super) fn prompt(at_ms: i64, text: String) -> Content {
    let origin = vendetta_protocol::prompt_lines::read(&text).map(|origin| json!(origin));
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
                content = prompt(at_ms, text);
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
        } => {
            content.text = name;
            data.insert("input".into(), input);
            data.insert("line".into(), line.into());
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
