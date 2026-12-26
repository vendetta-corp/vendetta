//! Compares the end of a chat in the log with the history the apps are given. It says where they
//! part, by kinds and sizes, never what either holds.

use serde_json::Value;
use std::{collections::HashSet, fmt};
use vendetta_harness::{
    hash_bytes,
    wire::{HistoryContent, HistoryEntry, HistoryRead, SessionRef},
};
use vendetta_message_log::{Kind, Log, Result, Row};

/// The most the harness gives at once.
const ENTRIES: usize = crate::agents::transcripts::MAX_HISTORY_ENTRIES;
/// Where history cuts an entry's text.
const TEXT_BYTES: usize = 32 * 1024;
const ROWS: usize = 200;

/// A read of all that the apps may ask for.
pub(super) fn whole(session: SessionRef) -> HistoryRead {
    HistoryRead {
        session,
        limit: ENTRIES,
        content: HistoryContent {
            responses: true,
            reasoning: true,
            hidden: true,
        },
        started_ms: None,
        before_ms: None,
    }
}

/// One thing that is drawn: its kind, length, and hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Drawn {
    kind: Kind,
    bytes: usize,
    hash: u64,
}

impl Drawn {
    fn of(kind: Kind, text: &str) -> Option<Self> {
        let text = text.trim();
        // Long texts are compared as far as history has them whole.
        let mut end = text.len().min(TEXT_BYTES - 16);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        (!text.is_empty()).then(|| Self {
            kind,
            bytes: end,
            hash: hash_bytes(&text.as_bytes()[..end]),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Difference {
    /// How many of the newest entries agree.
    agree: usize,
    apps: Drawn,
    log: Option<Drawn>,
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the newest {} agree, then the apps get a {} of {} bytes, the log has ",
            self.agree,
            self.apps.kind.as_str(),
            self.apps.bytes
        )?;
        match &self.log {
            Some(log) => write!(f, "a {} of {} bytes", log.kind.as_str(), log.bytes),
            None => write!(f, "nothing"),
        }
    }
}

/// Where the log parts from `apps`, looking back from the newest.
pub(super) fn compare(log: &Log, chat: &str, apps: &[HistoryEntry]) -> Result<Option<Difference>> {
    let apps = given(apps);
    let ours = drawn(log, chat, apps.len())?;
    let mut ours = ours.into_iter().rev();
    for (agree, apps) in apps.into_iter().rev().enumerate() {
        let log = ours.next();
        if log != Some(apps) {
            return Ok(Some(Difference { agree, apps, log }));
        }
    }
    Ok(None)
}

/// How many of the chat's records should have words in the log and have none.
pub(super) fn wordless(log: &Log, chat: &str) -> Result<i64> {
    log.wordless(chat, &["told", "too_long", "unreadable", "unknown_form"])
}

/// What the apps draw of the history, oldest first; a final reply its harness wrote twice, once.
fn given(apps: &[HistoryEntry]) -> Vec<Drawn> {
    let mut records = HashSet::new();
    apps.iter()
        .filter(|entry| !entry.hidden)
        .filter(|entry| {
            let record = entry.record.as_ref();
            record.is_none_or(|record| records.insert(record))
        })
        .filter_map(|entry| {
            let kind = match entry {
                entry if entry.thinking => Kind::Thinking,
                entry if entry.owner => Kind::Message,
                _ => Kind::Reply,
            };
            Drawn::of(kind, &entry.text)
        })
        .collect()
}

/// At least the newest `wanted` things the log's rows draw as history does, oldest first.
fn drawn(log: &Log, chat: &str, wanted: usize) -> Result<Vec<Drawn>> {
    let mut found = Vec::new();
    let mut before = None;
    let mut after: Option<Row> = None;
    loop {
        let page = log.page(chat, before, ROWS)?;
        before = page.rows.first().and_then(|row| row.n);
        for row in page.rows.into_iter().rev() {
            if !after.as_ref().is_some_and(takes_back)
                && matches!(row.kind, Kind::Message | Kind::Reply | Kind::Thinking)
                && !is(&row, |data| {
                    data["command"] == true || data["unshown"] == true
                })
            {
                found.extend(Drawn::of(row.kind, &row.text));
            }
            after = Some(row);
        }
        if !page.more || found.len() >= wanted {
            break;
        }
    }
    found.reverse();
    Ok(found)
}

fn is(row: &Row, what: impl Fn(&Value) -> bool) -> bool {
    let data = row.data.as_deref();
    data.and_then(|data| serde_json::from_str(data).ok())
        .is_some_and(|data| what(&data))
}

/// A notice that the reply before it was sent back, or its error passed over.
fn takes_back(row: &Row) -> bool {
    row.kind == Kind::Notice
        && is(row, |data| {
            matches!(data["what"].as_str(), Some("sent_back" | "continued"))
        })
}
