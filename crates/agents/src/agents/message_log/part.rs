//! One part of a transcript as rows of the log.

use super::given::split;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Value, json};
use std::path::Path;
use vendetta_harness::native::StoredRow;
use vendetta_harness::wire::{Asks, LogPart, LogSaid};
use vendetta_message_log::{Content, Entry, Kind, Log, NewFile, ReadTo, Result, Row, Source};
use vendetta_protocol::MessageImage;

/// Writes what `part` says into `chat`, and with it how far the transcript was read.
/// `tied` are the messages given that its records are.
pub(super) fn keep(
    log: &mut Log,
    chat: &str,
    path: &Path,
    part: LogPart,
    tied: &[StoredRow],
) -> Result<()> {
    let to = ReadTo {
        offset: part.to.cast_signed(),
        mark: part.mark.cast_signed(),
    };
    let mut entries: Vec<Entry> = Vec::with_capacity(part.records.len());
    for (record, request) in split(part.records, tied) {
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
            said => entries.push(Entry {
                request,
                ..entry(source, record.ts_ms, said)
            }),
        }
    }
    log.append(chat, &entries, Some((&path.to_string_lossy(), to)))
}

/// A tool call's data once it ended.
fn end(data: &mut Option<String>, failed: bool, at_ms: i64) {
    let known = data
        .as_deref()
        .and_then(|data| serde_json::from_str(data).ok());
    let mut ended: Map<String, Value> = known.unwrap_or_default();
    ended.insert("failed".into(), failed.into());
    ended.insert("ended_ms".into(), at_ms.into());
    *data = Some(Value::Object(ended).to_string());
}

/// A tool call's row, to be written again with its end.
fn again(row: Row) -> Entry {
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
            given: _,
        } => {
            if command {
                data.insert("command".into(), true.into());
                content.text = text;
            } else {
                content = prompt(at_ms, text);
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
        LogSaid::Call { name, asks, input } => {
            content.text = name;
            data.insert("input".into(), input);
            match asks {
                Some(Asks::Question) => Kind::Question,
                Some(Asks::Approval) => Kind::Approval,
                None => Kind::Tool,
            }
        }
        LogSaid::Notice { what } => {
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
