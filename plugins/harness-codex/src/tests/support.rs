//! What the moved tests call: the worker's reads of a conversation, answered
//! by this harness's `Served` in this process or over a loopback socket, as
//! each test's mode says (`vendetta_harness::testing`).

use anyhow::Result;
use std::path::Path;
use vendetta_harness::wire::Usage;

vendetta_harness::support!(crate::Codex, "codex");

pub(super) fn usage(session_id: &str, hint: Option<&Path>) -> Result<Usage> {
    vendetta_harness::testing::usage(harness(), session_id, hint)
}

pub(super) fn decode_progress_cursor(cursor: &str) -> Result<CursorFields> {
    decode_cursor(cursor)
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
