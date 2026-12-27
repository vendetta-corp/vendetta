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
struct Drawn {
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
    /// When the entry the apps get was.
    ts_ms: i64,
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
    let kept: Vec<Drawn> = apps.iter().map(|(entry, _)| *entry).collect();
    let ours = drawn(log, chat, &kept, kept.len())?;
    let mut ours = ours.into_iter().rev();
    for (agree, (apps, ts_ms)) in apps.into_iter().rev().enumerate() {
        let log = ours.next();
        if log != Some(apps) {
            return Ok(Some(Difference {
                agree,
                apps,
                ts_ms,
                log,
            }));
        }
    }
    Ok(None)
}

impl Difference {
    /// Whether both are about the same entry.
    pub(super) fn same(&self, other: &Self) -> bool {
        (self.apps, self.ts_ms) == (other.apps, other.ts_ms)
    }

    /// The history up to the entry, which newer ones may have pushed out of what is given at once.
    pub(super) fn read(&self, session: SessionRef) -> HistoryRead {
        HistoryRead {
            before_ms: Some(self.ts_ms),
            ..whole(session)
        }
    }

    /// Whether `apps` still has the entry, and the log has it nowhere. Reads all of the chat.
    pub(super) fn stays(&self, log: &Log, chat: &str, apps: &[HistoryEntry]) -> Result<bool> {
        Ok(given(apps).contains(&(self.apps, self.ts_ms))
            && !drawn(log, chat, &[self.apps], usize::MAX)?.contains(&self.apps))
    }
}

/// How many of the chat's records should have words in the log and have none.
pub(super) fn wordless(log: &Log, chat: &str) -> Result<i64> {
    log.wordless(chat, &["told", "too_long", "unreadable", "unknown_form"])
}

/// What the apps draw of the history and when it was, oldest first; a final reply its harness wrote
/// twice, once.
fn given(apps: &[HistoryEntry]) -> Vec<(Drawn, i64)> {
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
            Some((Drawn::of(kind, &entry.text)?, entry.ts_ms))
        })
        .collect()
}

/// At least the newest `most` things the log's rows draw as history does, oldest first.
fn drawn(log: &Log, chat: &str, apps: &[Drawn], most: usize) -> Result<Vec<Drawn>> {
    let mut found = Vec::new();
    // Messages the harness was given as one, last first: the apps draw them so.
    let mut one: Vec<Row> = Vec::new();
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
                let id = |row: &Row| row.source.as_ref().map(|source| source.id.clone());
                let given = |row: &Row| row.kind == Kind::Message && row.request.is_some();
                if !(given(&row) && one.last().is_some_and(|last| id(last) == id(&row))) {
                    found.extend(as_drawn(&std::mem::take(&mut one), apps));
                }
                if given(&row) {
                    one.push(row.clone());
                } else {
                    found.extend(Drawn::of(row.kind, &row.text));
                }
            }
            after = Some(row);
        }
        if !page.more || found.len() >= most {
            break;
        }
    }
    found.extend(as_drawn(&one, apps));
    found.reverse();
    Ok(found)
}

/// Rows of one record, last first: drawn as one where the apps draw them so, else each.
fn as_drawn(rows: &[Row], apps: &[Drawn]) -> Vec<Drawn> {
    let texts: Vec<&str> = rows.iter().rev().map(|row| row.text.as_str()).collect();
    match Drawn::of(Kind::Message, &texts.join("\n\n")) {
        Some(one) if apps.contains(&one) => vec![one],
        _ => rows
            .iter()
            .filter_map(|row| Drawn::of(row.kind, &row.text))
            .collect(),
    }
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
