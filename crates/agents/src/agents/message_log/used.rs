//! Whether anybody said anything to a conversation since a time: by the log, and by what its
//! transcript says after the place the log has read it to.

use super::{Key, copier, session};
use crate::agents::harness_link;
use anyhow::Result;
use serde_json::Value;
use std::path::Path;
use vendetta_harness::{
    Harness,
    wire::{LogRead, Noted},
};
use vendetta_message_log::{Kind, ReadTo, Row};
use vendetta_protocol::conversation_identity;

/// Whether anything was said to `conversation` after `at_ms`, whoever said it
/// ([`vendetta_harness::wire::LogSaid::told`]); none where its harness keeps no log. An error is
/// that it can't be told now.
pub fn told_since(conversation: &str, at_ms: i64) -> Result<Option<bool>> {
    let Some((harness, session)) = conversation_identity(conversation) else {
        return Ok(None);
    };
    let link = harness_link::link(harness)?;
    told(link.get(), &(harness.into(), session.into()), at_ms)
}

pub(super) fn told(harness: &dyn Harness, key: &Key, at_ms: i64) -> Result<Option<bool>> {
    let mut read = Vec::new();
    if let Some(log) = copier::opened_log() {
        let log = copier::lock(&log);
        if log.rows_after(&key.0, &key.1, at_ms)?.iter().any(row_told) {
            return Ok(Some(true));
        }
        read = log.session_files(&key.0, &key.1)?;
    }
    read.retain(|(path, _)| Path::new(path).is_file());
    if read.is_empty() {
        return on(harness, key, None, ReadTo::default(), at_ms);
    }
    for (path, to) in read {
        let told = on(harness, key, Some(Path::new(&path)), to, at_ms)?;
        if told != Some(false) {
            return Ok(told);
        }
    }
    Ok(Some(false))
}

/// The same of a transcript, from `to` on.
fn on(
    harness: &dyn Harness,
    key: &Key,
    path: Option<&Path>,
    to: ReadTo,
    at_ms: i64,
) -> Result<Option<bool>> {
    let mut read = LogRead {
        session: session(key, path),
        offset: to.offset.cast_unsigned(),
        mark: to.mark.cast_unsigned(),
    };
    loop {
        let part = match harness.log_part(&read) {
            Ok(Some(part)) => part,
            Ok(None) => return Ok(Some(false)),
            Err(error) if error.to_string().starts_with("unsupported") => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut records = part.records.iter();
        if records.any(|record| record.ts_ms > at_ms && record.said.told()) {
            return Ok(Some(true));
        }
        if !part.more {
            return Ok(Some(false));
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
