//! Whether anybody said anything to a conversation since a time: by the log, and by what its
//! transcript says after the place the log has read it to.

use super::{Key, copier, session};
use crate::agents::harness_link;
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::path::Path;
use vendetta_harness::{
    Harness,
    wire::{LogRead, Noted},
};
use vendetta_message_log::{Kind, ReadTo, Row};
use vendetta_protocol::conversation_identity;

/// Whether anything was said to `conversation` after `at_ms`, whoever said it
/// ([`vendetta_harness::wire::LogSaid::told`]); none where its harness keeps no log. `named` is the
/// transcript its history entry names. An error is that it can't be told: nothing says that it was
/// used, and something that would is missing.
pub fn told_since(conversation: &str, named: Option<&Path>, at_ms: i64) -> Result<Option<bool>> {
    let Some((harness, session)) = conversation_identity(conversation) else {
        return Ok(None);
    };
    // The worker links before its plugins run.
    let link = harness_link::held(harness)?;
    told(link.get(), &(harness.into(), session.into()), named, at_ms)
}

pub(super) fn told(
    harness: &dyn Harness,
    key: &Key,
    named: Option<&Path>,
    at_ms: i64,
) -> Result<Option<bool>> {
    let mut read = Vec::new();
    // The log opens a while after the worker started.
    if let Some(log) = copier::opened_log() {
        let log = copier::lock(&log);
        if log.rows_after(&key.0, &key.1, at_ms)?.iter().any(row_told) {
            return Ok(Some(true));
        }
        read = log.session_files(&key.0, &key.1)?;
    }
    // With its transcript gone since, the log has what was said.
    let logged = !read.is_empty();
    let is_named = |(path, _): &(String, ReadTo)| Some(Path::new(path)) == named;
    if let Some(path) = named.and_then(Path::to_str)
        && !read.iter().any(is_named)
    {
        read.push((path.to_owned(), ReadTo::default()));
    }
    let lost = !logged && !read.is_empty();
    read.retain(|(path, _)| Path::new(path).is_file());
    if read.is_empty() {
        ensure!(!lost, "Its transcript is gone");
        return match on(harness, key, None, ReadTo::default(), at_ms)? {
            Said::Nowhere if logged => Ok(Some(false)),
            Said::Nowhere => bail!("It has no transcript here"),
            said => Ok(said.told()),
        };
    }
    for (path, to) in read {
        match on(harness, key, Some(Path::new(&path)), to, at_ms)? {
            Said::Nothing => {}
            Said::Nowhere => bail!("Its transcript is gone"),
            said => return Ok(said.told()),
        }
    }
    Ok(Some(false))
}

/// What a transcript says from a place and a time on.
enum Said {
    Something,
    Nothing,
    /// It is not there.
    Nowhere,
    /// Its harness keeps no log.
    Unread,
}

impl Said {
    fn told(self) -> Option<bool> {
        match self {
            Self::Something => Some(true),
            Self::Nothing | Self::Nowhere => Some(false),
            Self::Unread => None,
        }
    }
}

fn on(
    harness: &dyn Harness,
    key: &Key,
    path: Option<&Path>,
    to: ReadTo,
    at_ms: i64,
) -> Result<Said> {
    let mut read = LogRead {
        session: session(key, path),
        offset: to.offset.cast_unsigned(),
        mark: to.mark.cast_unsigned(),
    };
    loop {
        let part = match harness.log_part(&read) {
            Ok(Some(part)) => part,
            Ok(None) => return Ok(Said::Nowhere),
            Err(error) if error.to_string().starts_with("unsupported") => return Ok(Said::Unread),
            Err(error) => return Err(error),
        };
        let mut records = part.records.iter();
        if records.any(|record| record.ts_ms > at_ms && record.said.told()) {
            return Ok(Said::Something);
        }
        if !part.more {
            return Ok(Said::Nothing);
        }
        (read.offset, read.mark) = (part.to, part.mark);
    }
}

/// [`vendetta_harness::wire::LogSaid::told`] of a row.
fn row_told(row: &Row) -> bool {
    match row.kind {
        Kind::Message | Kind::Answer => true,
        Kind::Notice => {
            let data = row.data.as_deref();
            data.and_then(|data| serde_json::from_str::<Value>(data).ok())
                .and_then(|data| serde_json::from_value(data["what"].clone()).ok())
                .is_some_and(|what: Noted| what == Noted::Told)
        }
        _ => false,
    }
}
