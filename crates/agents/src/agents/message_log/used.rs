//! Whether a conversation is proved unused since a time. Only then does one deleted while its
//! computer was off go; whatever is missing or not known leaves it.

use super::{Key, copier, is_sandboxes, sandboxes, session};
use crate::agents::{harness_link, history, lifecycle};
use anyhow::{Context, Result};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use vendetta_harness::{Harness, wire::SaidSince};
use vendetta_message_log::Kind;
use vendetta_protocol::logged_identity;

/// Whether anything was said to `conversation` after `at_ms`, whoever said it: false only when each
/// transcript the history or the log names of it is there, and all it says since is known to be
/// nobody's words. An error is that it can't be told.
pub fn told_since(conversation: &str, at_ms: i64) -> Result<bool> {
    let (harness, session) = logged_identity(conversation).context("It names no conversation")?;
    // The worker links before its plugins run.
    let link = harness_link::held(harness)?;
    told(link.get(), &(harness.into(), session.into()), at_ms)
}

/// Whether a deleted conversation ran again after that: its receipt no longer stands. One whose
/// rows alone went has none and did not.
pub(super) fn ran_again(key: &Key) -> Result<bool> {
    let conversation = vendetta_protocol::conversation_key("", &key.0, 0, "", &key.1);
    let requests = lifecycle::list(&lifecycle::directory())?;
    Ok(lifecycle::carried_out(&requests, &conversation)
        .next()
        .is_some()
        && history::deleted_for_good(&[&conversation])?.is_empty())
}

pub(super) fn told(harness: &dyn Harness, key: &Key, at_ms: i64) -> Result<bool> {
    let mut files: BTreeSet<PathBuf> = if is_sandboxes(key) {
        let kept = sandboxes::kept(Some(key))?.pop().filter(|kept| kept.whole);
        let kept = kept.context("Its transcript is not all here")?;
        kept.files.into_iter().map(|(path, _)| path).collect()
    } else {
        let named = history::session_files_of(&key.0, &key.1)?;
        named.into_iter().map(PathBuf::from).collect()
    };
    if let Some(log) = copier::await_log()? {
        let log = copier::lock(&log);
        let rows = log.rows_after(&key.0, &key.1, at_ms)?;
        if rows.iter().any(|row| row.kind == Kind::Message) {
            return Ok(true);
        }
        let read = log.session_files(&key.0, &key.1)?;
        files.extend(read.into_iter().map(|(path, _)| PathBuf::from(path)));
    }
    if files.is_empty() {
        let found = harness.locate(&session(key, None))?;
        files.insert(found.context("It has no transcript here")?.path);
    }
    let mut unknown = None;
    for file in files {
        match said(harness, key, &file, at_ms) {
            Ok(false) => {}
            Ok(true) => return Ok(true),
            Err(error) => unknown = Some(error),
        }
    }
    unknown.map_or(Ok(false), Err)
}

fn said(harness: &dyn Harness, key: &Key, file: &Path, at_ms: i64) -> Result<bool> {
    let written = std::fs::metadata(file).and_then(|metadata| metadata.modified());
    let written = written.context("Its transcript is gone")?;
    // Not written since, it has nothing later: true of every harness.
    let at = Duration::from_millis(at_ms.max(0).cast_unsigned());
    if written < SystemTime::UNIX_EPOCH + at {
        return Ok(false);
    }
    harness.said_since(&SaidSince {
        session_id: session(key, None).session_id,
        path: file.to_owned(),
        at_ms,
    })
}
