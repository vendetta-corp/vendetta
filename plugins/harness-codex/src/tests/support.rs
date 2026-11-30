//! What the moved tests call: the worker's reads of a conversation, answered
//! by this harness's `Served` in this process or over a loopback socket, as
//! each test's mode says (`vendetta_harness::testing`).

use crate::Codex;
use anyhow::Result;
use std::path::Path;
pub(super) use vendetta_harness::both_ways as both;
use vendetta_harness::{
    Harness,
    testing::{self, CursorFields, ProgressResult, ReadResult},
    wire::{HistoryContent, HistoryEntry, Usage},
};
use vendetta_protocol::{FinalReference, ProgressContent};

pub(super) fn harness() -> &'static dyn Harness {
    testing::harness(&Codex)
}

pub(super) fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// The only harness these tests reach.
fn codex(provider: &str) {
    assert_eq!(provider, "codex", "these tests read Codex transcripts");
}

pub(super) fn read(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    cursor: Option<&str>,
) -> Result<ReadResult> {
    codex(provider);
    testing::read(harness(), session_id, conversation, hint, cursor)
}

/// A read with no cursor from `since_ms`, as the worker makes one for an
/// agent from its process's start: its cursor.
pub(super) fn read_since(
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    since_ms: i64,
) -> String {
    let read = harness()
        .messages(&vendetta_harness::wire::MessagesRead {
            session: vendetta_harness::wire::SessionRef {
                session_id: session_id.into(),
                hint: hint.map(Path::to_path_buf),
            },
            conversation: conversation.into(),
            cursor: None,
            since_ms: Some(since_ms),
        })
        .unwrap();
    assert!(read.messages.is_empty() && !read.has_more && read.path.is_none());
    read.cursor.0
}

pub(super) fn read_progress(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    cursor: Option<&str>,
    from_turn_start: bool,
    content: ProgressContent,
) -> Result<ProgressResult> {
    codex(provider);
    testing::read_progress(
        harness(),
        session_id,
        conversation,
        hint,
        cursor,
        from_turn_start,
        content,
    )
}

pub(super) fn history_of(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    content: HistoryContent,
) -> Result<Option<Vec<HistoryEntry>>> {
    codex(provider);
    testing::history_of(harness(), session_id, hint, limit, content)
}

pub(super) fn history(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    responses: bool,
) -> Result<Option<Vec<HistoryEntry>>> {
    history_of(
        provider,
        session_id,
        hint,
        limit,
        HistoryContent {
            responses,
            reasoning: false,
        },
    )
}

pub(super) fn read_final(reference: &FinalReference) -> Result<String> {
    codex(&reference.provider);
    testing::read_final(harness(), reference)
}

pub(super) fn usage(session_id: &str, hint: Option<&Path>) -> Result<Usage> {
    testing::usage(harness(), session_id, hint)
}

pub(super) fn decode_progress_cursor(cursor: &str) -> Result<CursorFields> {
    testing::decode_cursor(cursor)
}

/// A rollout's first record, naming its conversation and working directory.
pub(super) fn codex_header(id: &str, cwd: &Path) -> String {
    format!(
        "{}\n",
        serde_json::json!({"type":"session_meta","payload":{"id":id,"source":"cli","cwd":cwd}})
    )
}

/// An assistant message of `phase` with `content`, under `id` when given.
pub(super) fn codex_message(id: Option<&str>, phase: &str, content: serde_json::Value) -> String {
    let mut value = serde_json::json!({
        "type":"response_item",
        "payload":{"type":"message","role":"assistant","phase":phase,"content":content},
    });
    if let Some(id) = id {
        value["payload"]["id"] = serde_json::json!(id);
    }
    format!("{value}\n")
}
