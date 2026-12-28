//! Compares the end of a chat in the log with the history the apps are given. It says where they
//! part, by kinds and sizes, never what either holds.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{borrow::Cow, collections::HashSet, fmt, sync::Mutex};
use vendetta_harness::{
    hash_bytes,
    wire::{HistoryContent, HistoryEntry, HistoryRead, SessionRef},
};
use vendetta_message_log::{Kind, Log, Result, Row, State};

/// The most the harness gives at once.
const ENTRIES: usize = crate::agents::transcripts::MAX_HISTORY_ENTRIES;
/// Where history cuts an entry's text.
const TEXT_BYTES: usize = 32 * 1024;
const ROWS: usize = 200;
/// How far apart the log and the history may time the same entry.
const SKEW_MS: i64 = 60 * 1000;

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
        let mut text = Cow::Borrowed(&text[..end]);
        if kind == Kind::Message {
            text = super::given::without_spaces(&text).into();
        }
        (!text.is_empty()).then(|| Self {
            kind,
            bytes: text.len(),
            hash: hash_bytes(text.as_bytes()),
        })
    }
}

/// An entry the log lacks, by when it was and its kind: enough to find it in the history again,
/// and nothing of what it says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Lost {
    ts_ms: i64,
    kind: Kind,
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
    let mut ours = ours.into_iter().rev().map(|(entry, _)| entry);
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
    pub(super) fn lost(&self) -> Lost {
        Lost {
            ts_ms: self.ts_ms,
            kind: self.apps.kind,
        }
    }
}

impl Lost {
    /// Whether the history, asked by `ask`, still has the entry and the log has it less often. None
    /// when the history cannot be asked. Reads all of the chat; the log is not held during `ask`.
    pub(super) fn stays(
        &self,
        log: &Mutex<Log>,
        chat: &str,
        session: &SessionRef,
        ask: impl Fn(&HistoryRead) -> Option<Vec<HistoryEntry>>,
    ) -> Result<Option<bool>> {
        // Up to the entry, which newer ones may have pushed out of what is given at once; and with
        // what was said right after it, which may be the same words again.
        for until in [self.ts_ms + SKEW_MS, self.ts_ms] {
            let Some(apps) = ask(&HistoryRead {
                before_ms: Some(until),
                ..whole(session.clone())
            }) else {
                return Ok(None);
            };
            let apps = given(&apps);
            let is =
                |(entry, ts_ms): &&(Drawn, i64)| (entry.kind, *ts_ms) == (self.kind, self.ts_ms);
            if !apps.iter().any(|entry| is(&entry)) {
                continue;
            }
            let kept: Vec<Drawn> = apps.iter().map(|(entry, _)| *entry).collect();
            let ours = drawn(&super::copier::lock(log), chat, &kept, usize::MAX)?;
            let ours = between(&ours, apps[0].1 - SKEW_MS, until + SKEW_MS);
            let times = |of: &[Drawn], entry| of.iter().filter(|one| *one == entry).count();
            let mut entries = apps.iter().filter(is).map(|(entry, _)| entry);
            return Ok(Some(
                entries.any(|entry| times(&kept, entry) > times(&ours, entry)),
            ));
        }
        Ok(Some(false))
    }
}

/// Those of `ours` from `from` to `until`, and rather more than fewer. A message has the time it was
/// sent at, long before the harness took it perhaps and never after: it goes with what is around it.
fn between(ours: &[(Drawn, i64)], from: i64, until: i64) -> Vec<Drawn> {
    let timed = |(entry, ts_ms): &(Drawn, i64)| entry.kind != Kind::Message && *ts_ms > 0;
    let first = ours.iter().position(|one| timed(one) && one.1 >= from);
    let last = ours.iter().rposition(|one| timed(one) && one.1 <= until);
    let start = first.and_then(|at| ours[..at].iter().rposition(timed));
    let start = start.map_or(0, |before| before + 1);
    let end = last.and_then(|at| Some(at + 1 + ours[at + 1..].iter().position(timed)?));
    let end = end.unwrap_or(ours.len());
    let sent = ours[start.min(end)..end].iter();
    sent.filter(|(entry, ts_ms)| entry.kind != Kind::Message || *ts_ms <= until)
        .map(|(entry, _)| *entry)
        .collect()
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

/// At least the newest `most` things the log's rows draw as history does, and when they were, oldest
/// first.
fn drawn(log: &Log, chat: &str, apps: &[Drawn], most: usize) -> Result<Vec<(Drawn, i64)>> {
    let mut found = Vec::new();
    // Messages the harness was given as one, last first: the apps draw them so.
    let mut one: Vec<Row> = Vec::new();
    let mut before = None;
    let mut after: Option<Row> = None;
    loop {
        let page = log.page(chat, before, ROWS)?;
        before = page.rows.first().and_then(|row| row.n);
        for row in page.rows.into_iter().rev() {
            // The agent never took it, as far as is known: no history has it.
            if row.state.is_some_and(|state| state != State::Read) {
                continue;
            }
            if !after.as_ref().is_some_and(takes_back)
                && matches!(row.kind, Kind::Message | Kind::Reply | Kind::Thinking)
                && !is(&row, |data| data["unshown"] == true)
                // A text saved as a command may be none its harness knows: then history has it.
                && (!is(&row, |data| data["command"] == true)
                    || Drawn::of(row.kind, &row.text).is_some_and(|one| apps.contains(&one)))
            {
                let id = |row: &Row| row.source.as_ref().map(|source| source.id.clone());
                let given = |row: &Row| row.kind == Kind::Message && row.request.is_some();
                if !(given(&row) && one.last().is_some_and(|last| id(last) == id(&row))) {
                    found.extend(as_drawn(&std::mem::take(&mut one), apps));
                }
                if given(&row) {
                    one.push(row.clone());
                } else {
                    found.extend(Drawn::of(row.kind, &row.text).map(|entry| (entry, row.at_ms)));
                }
            }
            // A decision is noted after the reply it was read with, before what takes that back.
            if !is(&row, |data| data["what"] == super::part::DECISION) {
                after = Some(row);
            }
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
fn as_drawn(rows: &[Row], apps: &[Drawn]) -> Vec<(Drawn, i64)> {
    let texts: Vec<&str> = rows.iter().rev().map(|row| row.text.as_str()).collect();
    match Drawn::of(Kind::Message, &texts.join("\n\n")) {
        Some(one) if apps.contains(&one) => vec![(one, rows[0].at_ms)],
        _ => rows
            .iter()
            .filter_map(|row| Some((Drawn::of(row.kind, &row.text)?, row.at_ms)))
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
