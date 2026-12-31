//! What an app draws of a chat read from the message log (`log.rs`): its messages in the log's
//! own order, and a quiet line for what draws none, as its tool calls and what the log notes.

use crate::{
    models::Message,
    rows::{ChatRows, RowsOptions, chat_rows},
    transcript::ViewMode,
};
use serde::Serialize;
use std::collections::HashMap;
use vendetta_app_wire::{self as wire, LogRow};

/// A line between a chat's rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct LogLine {
    /// The first of its rows, as a message's ID names one.
    pub id: String,
    /// The drawn row it stands under; none above the first.
    pub after: Option<String>,
    pub kind: LogLineKind,
    pub lead: String,
    pub what: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum LogLineKind {
    Tools,
    Question,
    Approval,
    Note,
}

/// A row as a message's ID names it.
pub(crate) fn id(row: &LogRow) -> String {
    format!("{}.{}", row.chat, row.key)
}

/// What the attachment IDs of a chat's files start with: a deleted one's go by it.
pub fn blobs_of(worker: &str, chat: &str) -> String {
    format!("log:{chat}:{worker}:")
}

/// The attachment ID of a chat's stored file, which the app reads with `log file`.
fn blob(worker: &str, chat: &str, file: &wire::LogFile) -> String {
    format!("{}{}:{}", blobs_of(worker, chat), file.hash, file.mime)
}

/// The computer, the chat, the file's hash and its type, as an attachment ID of [`blob`] names them;
/// none for any other.
pub fn file_of(blob: &str) -> Option<[&str; 4]> {
    let (rest, mime) = blob.strip_prefix("log:")?.rsplit_once(':')?;
    let (rest, hash) = rest.rsplit_once(':')?;
    let (chat, worker) = rest.split_once(':')?;
    Some([worker, chat, hash, mime])
}

/// The messages of `rows`, a chat's of `worker`, in their order, with their files.
pub fn messages(worker: &str, rows: &[&LogRow]) -> Vec<Message> {
    let drawn = rows.iter().filter_map(|row| message(worker, row));
    drawn.collect()
}

/// The message a row of a chat of `worker` draws, with its files; none for one that draws none.
pub(crate) fn message(worker: &str, row: &LogRow) -> Option<Message> {
    let mut message = match &row.message {
        Some(message) => message.clone(),
        None if row.kind == "file" && !row.files.is_empty() => {
            let (from, kind) = (wire::Sender::Agent, wire::Kind::Text);
            let chat = Some(row.chat.clone());
            wire::Message::new(id(row), chat, from, row.ts, kind, String::new())
        }
        None => return None,
    };
    let files = row.files.iter().map(|file| wire::BlobRef {
        id: blob(worker, &row.chat, file),
        mime: file.mime.clone(),
        size: u32::try_from(file.size).unwrap_or(u32::MAX),
        width: None,
        height: None,
        file_name: None,
        duration: None,
        duration_ms: None,
        frame_rate: None,
        subtitles: Vec::new(),
    });
    message.blobs.extend(files);
    // All of it is from the log: none says so of itself.
    message.history = false;
    Some(Message::from_wire(message))
}

/// What a chat of `worker` draws of its `rows`: its messages, their rows as `options` show them, and
/// the lines between those.
pub fn draw(
    worker: &str,
    rows: &[&LogRow],
    options: &RowsOptions,
) -> (Vec<Message>, ChatRows, Vec<LogLine>) {
    let list = messages(worker, rows);
    let drawn = chat_rows(&list, options);
    let tools = options.show_tool_calls && options.mode != ViewMode::Reply;
    let lines = lines(rows, &drawn, tools);
    (list, drawn, lines)
}

/// The lines between the rows `drawn` of the same `rows`; those of tool calls only with `tools`.
/// Calls with no drawn row between them share one.
pub fn lines(rows: &[&LogRow], drawn: &ChatRows, tools: bool) -> Vec<LogLine> {
    let mut row_of: HashMap<&str, &str> = HashMap::new();
    for row in &drawn.rows {
        for &at in &row.messages {
            // A reply between two calls is drawn as a response of its message: `ID~0`.
            let id = &drawn.shown[at].id;
            row_of.insert(
                id.split_once('~').map_or(id.as_str(), |(id, _)| id),
                &row.id,
            );
        }
    }
    let mut lines: Vec<LogLine> = Vec::new();
    let mut calls: Vec<&LogRow> = Vec::new();
    let mut after: Option<&str> = None;
    // Said once the agent does something: a command the owner ran starts the same way.
    let mut woken: Option<&LogRow> = None;
    let line = |row: &LogRow, after: Option<&str>, kind, lead: &str, what: &str| LogLine {
        id: id(row),
        after: after.map(str::to_owned),
        kind,
        lead: lead.to_owned(),
        what: what.to_owned(),
    };
    let end = |calls: &mut Vec<&LogRow>, after: Option<&str>, lines: &mut Vec<LogLine>| {
        if let Some(first) = calls.first() {
            let (lead, what) = (count(calls.len()), named(calls));
            lines.push(line(first, after, LogLineKind::Tools, &lead, &what));
        }
        calls.clear();
    };
    for row in rows {
        match row.kind.as_str() {
            "message" => woken = None,
            "reply" | "thinking" | "tool" | "question" | "approval" => {
                if let Some(row) = woken.take() {
                    end(&mut calls, after, &mut lines);
                    lines.push(line(row, after, LogLineKind::Note, noted("woken"), ""));
                }
            }
            _ => {}
        }
        if let Some(own) = row_of.get(id(row).as_str()).copied() {
            if after != Some(own) {
                end(&mut calls, after, &mut lines);
                after = Some(own);
            }
            continue;
        }
        if row.kind == "tool" && !row.erased {
            if tools {
                calls.push(row);
            }
            continue;
        }
        if row.kind == "notice" && !row.erased && row.name.as_deref() == Some("woken") {
            woken = Some(row);
            continue;
        }
        let about = row.about.and_then(|key| {
            let mut rows = rows.iter().copied();
            rows.find(|other| other.key == key)
        });
        let Some((kind, lead, what)) = noted_of(row, about) else {
            continue;
        };
        end(&mut calls, after, &mut lines);
        // Several deleted in a row say so once.
        let last = lines.last();
        if row.erased && last.is_some_and(|l| l.lead == lead && l.after.as_deref() == after) {
            continue;
        }
        lines.push(line(row, after, kind, &lead, &what));
    }
    end(&mut calls, after, &mut lines);
    lines
}

/// What a line for a deleted row says.
pub(crate) const DELETED: &str = "Deleted";

/// The line of a row that draws no message and is no tool call: its kind, what it says first and
/// the rest; none for one that says nothing. `about`: the row it names.
pub(crate) fn noted_of(
    row: &LogRow,
    about: Option<&LogRow>,
) -> Option<(LogLineKind, String, String)> {
    let name = row.name.clone().unwrap_or_default();
    Some(match row.kind.as_str() {
        // Nobody deleted it: it left the queue, or became the row its harness wrote.
        "message" if row.erased && row.state.as_deref() == Some("cancelled") => return None,
        _ if row.erased => (LogLineKind::Note, DELETED.into(), String::new()),
        "question" => (LogLineKind::Question, "Question".into(), name),
        "approval" => (LogLineKind::Approval, "Approval".into(), name),
        "decision" => {
            let decision = row.decision.as_ref()?;
            let is_rule = decision.by == "rule";
            // Most calls go by a rule: the call says it ran.
            if decision.allowed && is_rule {
                return None;
            }
            let lead = match (decision.allowed, is_rule) {
                (true, _) => "Allowed",
                (false, true) => "Denied by a rule",
                (false, false) => "Denied",
            };
            let call = about.and_then(|call| {
                let line = call
                    .line
                    .as_deref()
                    .map(|line| line.trim_start_matches("⏺ "));
                line.or(call.name.as_deref())
            });
            (
                LogLineKind::Approval,
                lead.into(),
                call.map_or(name, str::to_owned),
            )
        }
        // It was saved on after all.
        "notice" if name == "saved_on" => return None,
        // A group's says itself what happened: who joined, left, was renamed or stopped.
        "notice" => {
            let says = row.line.clone().unwrap_or_else(|| noted(&name).into());
            (LogLineKind::Note, says, String::new())
        }
        _ => return None,
    })
}

fn count(calls: usize) -> String {
    match calls {
        1 => "1 tool call".into(),
        _ => format!("{calls} tool calls"),
    }
}

/// "Bash ×3, Read · 1 failed", each tool where it was first called.
fn named(calls: &[&LogRow]) -> String {
    let mut names: Vec<(&str, usize)> = Vec::new();
    for call in calls {
        let name = call.name.as_deref().unwrap_or("tool");
        match names.iter_mut().find(|(known, _)| *known == name) {
            Some((_, times)) => *times += 1,
            None => names.push((name, 1)),
        }
    }
    let names: Vec<_> = (names.iter())
        .map(|(name, times)| match times {
            1 => (*name).to_owned(),
            _ => format!("{name} ×{times}"),
        })
        .collect();
    let failed = calls.iter().filter(|call| call.failed == Some(true));
    match failed.count() {
        0 => names.join(", "),
        failed => format!("{} · {failed} failed", names.join(", ")),
    }
}

/// What the log notes (`Noted`), in words.
fn noted(what: &str) -> &'static str {
    match what {
        "interrupted" => "Interrupted",
        "follow_up" => "Background work ended",
        "woken" => "Continued by itself",
        "told" => "Told something from elsewhere",
        "reloaded" => "Plugins loaded again",
        "sent_back" => "A reply was sent back to the agent",
        "continued" => "An error was passed over",
        "too_long" => "Too long to show",
        "saved_up_to" => "Saved only up to here: the chat, or all of its sandbox, is too large",
        _ => "Something here can't be shown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: u64, kind: &str, name: &str) -> LogRow {
        LogRow {
            chat: "c".into(),
            key,
            n: Some(key),
            kind: kind.into(),
            ts: 1000,
            name: (!name.is_empty()).then(|| name.into()),
            ..LogRow::default()
        }
    }

    fn said(key: u64, ts: i64, from: wire::Sender) -> LogRow {
        let (id, chat) = (format!("c.{key}"), Some("c".into()));
        let text = format!("words {key}");
        let kind = match from {
            wire::Sender::Owner => "message",
            _ => "reply",
        };
        let message = wire::Message::new(id, chat, from, ts, wire::Kind::Text, text);
        LogRow {
            message: Some(message),
            ts,
            ..row(key, kind, "")
        }
    }

    fn drawn(rows: &[&LogRow]) -> ChatRows {
        let options = RowsOptions {
            rows: usize::MAX,
            show_thinking: true,
            show_tool_calls: true,
            show_live_diffs: true,
            running: false,
            mode: ViewMode::Normal,
        };
        chat_rows(&messages("here", rows), &options)
    }

    #[test]
    fn a_chat_is_drawn_in_the_logs_order_not_by_time() {
        let waiting = said(1, 100, wire::Sender::Owner);
        let reply = said(2, 200, wire::Sender::Agent);
        let shown = drawn(&[&reply, &waiting]).shown;
        let ids: Vec<_> = shown.iter().map(|message| message.id.as_str()).collect();
        assert_eq!(ids, ["c.2", "c.1"]);
    }

    #[test]
    fn calls_between_two_messages_share_a_line_and_notes_have_their_own() {
        let failed = LogRow {
            failed: Some(true),
            ..row(4, "tool", "Bash")
        };
        let deleted = |key| LogRow {
            erased: true,
            ..row(key, "message", "")
        };
        let rows = [
            row(1, "tool", "Read"),
            said(2, 1000, wire::Sender::Owner),
            row(3, "tool", "Bash"),
            failed,
            row(5, "place", ""),
            row(6, "tool", "Read"),
            row(7, "notice", "interrupted"),
            said(8, 1000, wire::Sender::Agent),
            row(9, "question", "Which port?"),
            LogRow {
                state: Some("cancelled".into()),
                ..deleted(12)
            },
            deleted(10),
            deleted(11),
        ];
        let rows: Vec<_> = rows.iter().collect();
        let says = |tools| -> Vec<_> {
            let lines = lines(&rows, &drawn(&rows), tools).into_iter();
            lines
                .map(|line| {
                    let after = line.after.unwrap_or_default();
                    format!("{after}|{}|{}", line.lead, line.what)
                })
                .collect()
        };
        assert_eq!(
            says(true),
            [
                "|1 tool call|Read",
                "c.2|3 tool calls|Bash ×2, Read · 1 failed",
                "c.2|Interrupted|",
                "c.8|Question|Which port?",
                "c.8|Deleted|",
            ]
        );
        assert_eq!(
            says(false),
            [
                "c.2|Interrupted|",
                "c.8|Question|Which port?",
                "c.8|Deleted|"
            ]
        );
    }

    #[test]
    fn a_groups_notice_reads_as_the_sentence_it_came_with() {
        let joined = LogRow {
            line: Some("Ana joined".into()),
            ..row(1, "notice", "joined")
        };
        let rows = [&joined];
        let lines = lines(&rows, &drawn(&rows), true);
        let says: Vec<_> = lines.iter().map(|line| line.lead.as_str()).collect();
        assert_eq!(says, ["Ana joined"]);
    }

    #[test]
    fn calls_stand_where_they_were_made_between_the_texts_of_one_turn() {
        // As the server sends a reply the agent went on after.
        let between = |key| {
            let mut said = said(key, 1000, wire::Sender::Agent);
            let message = said.message.as_mut().unwrap();
            message.format = wire::TextFormat::Progress;
            message.responses = vec![std::mem::take(&mut message.text)];
            said
        };
        let rows = [
            row(1, "notice", "woken"),
            said(2, 1000, wire::Sender::Owner),
            between(3),
            row(4, "tool", "Bash"),
            between(5),
            row(6, "tool", "Read"),
            row(7, "notice", "woken"),
            said(8, 1000, wire::Sender::Agent),
        ];
        let rows: Vec<_> = rows.iter().collect();
        let lines = lines(&rows, &drawn(&rows), true).into_iter();
        let lines: Vec<_> = lines
            .map(|line| (line.after.unwrap_or_default(), line.lead, line.what))
            .collect();
        let line = |after: &str, lead: &str, what: &str| (after.into(), lead.into(), what.into());
        // Nothing went on by itself at the start: the owner's command and message came next.
        assert_eq!(
            lines,
            [
                line("c.3~0", "1 tool call", "Bash"),
                line("c.5~0", "1 tool call", "Read"),
                line("c.5~0", "Continued by itself", ""),
            ]
        );
    }

    #[test]
    fn a_stored_picture_shows_with_its_message_and_alone() {
        let file = wire::LogFile {
            hash: "ab12".into(),
            size: 5,
            mime: "image/png".into(),
        };
        let mut with = said(1, 1000, wire::Sender::Owner);
        with.files = vec![file.clone()];
        let alone = LogRow {
            files: vec![file],
            ..row(2, "file", "")
        };
        let messages = messages("w:1", &[&with, &alone]);
        let blobs: Vec<_> = messages.iter().map(|m| m.blobs[0].id.as_str()).collect();
        assert_eq!(blobs, ["log:c:w:1:ab12:image/png"; 2]);
        assert!(blobs[0].starts_with(&blobs_of("w:1", "c")));
        assert_eq!(file_of(blobs[0]), Some(["w:1", "c", "ab12", "image/png"]));
        assert_eq!(file_of("m-1"), None);
    }
}
