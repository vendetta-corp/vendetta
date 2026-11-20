//! What the moved tests call: the worker's reads of a conversation, answered
//! by this harness's `Served` either in this process or over a loopback
//! socket, as each test's mode says.

use crate::Codex;
use anyhow::Result;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    cell::Cell,
    path::Path,
    sync::{Arc, LazyLock},
};
use vendetta_harness::served::Served;
use vendetta_harness::{
    Harness,
    rpc::Remote,
    wire::{
        Cursor, HistoryContent, HistoryEntry, Message, MessagesRead, ProgressRead, SessionRef,
        ToolCall, Usage,
    },
};
use vendetta_protocol::{FinalReference, ProgressContent, ProviderId};

thread_local! {
    static OVER_SOCKET: Cell<bool> = const { Cell::new(false) };
}

/// This thread's test calls the harness over its loopback socket.
pub(super) fn over_socket(socket: bool) {
    OVER_SOCKET.set(socket);
}

static IN_PROCESS: LazyLock<Served> = LazyLock::new(|| Served::new(&Codex));

/// The same harness served on a socket of this process and reached as a
/// plugin's is.
static LOOPBACK: LazyLock<(tempfile::TempDir, Remote)> = LazyLock::new(|| {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("harnesses/codex.sock");
    let pid = std::process::id();
    vendetta_harness::rpc::serve_at(&path, Arc::new(Served::new(&Codex)), pid).unwrap();
    let remote = Remote::connect(
        &path,
        ProviderId::new("codex").unwrap(),
        pid,
        vendetta_protocol::process::process_start(pid),
    )
    .unwrap();
    (directory, remote)
});

pub(super) fn harness() -> &'static dyn Harness {
    if OVER_SOCKET.get() {
        &LOOPBACK.1
    } else {
        &*IN_PROCESS
    }
}

/// Runs each test twice: in process, and over the loopback socket.
macro_rules! both {
    ($(fn $name:ident() $body:block)*) => {$(
        mod $name {
            #[allow(unused_imports)]
            use super::*;

            #[test]
            fn in_process() {
                $crate::tests::support::over_socket(false);
                $body
            }

            #[test]
            fn over_socket() {
                $crate::tests::support::over_socket(true);
                $body
            }
        }
    )*};
}
pub(super) use both;

pub(super) fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn session(session_id: &str, hint: Option<&Path>) -> SessionRef {
    SessionRef {
        session_id: session_id.into(),
        hint: hint.map(Path::to_path_buf),
    }
}

/// The only harness these tests reach.
fn codex(provider: &str) {
    assert_eq!(provider, "codex", "these tests read Codex transcripts");
}

pub(super) struct ReadResult {
    pub(super) cursor: String,
    pub(super) messages: Vec<Message>,
    pub(super) has_more: bool,
}

pub(super) fn read(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    cursor: Option<&str>,
) -> Result<ReadResult> {
    codex(provider);
    let read = harness().messages(&MessagesRead {
        session: session(session_id, hint),
        conversation: conversation.into(),
        cursor: cursor.map(|cursor| Cursor(cursor.into())),
    })?;
    Ok(ReadResult {
        cursor: read.cursor.0,
        messages: read.messages,
        has_more: read.has_more,
    })
}

pub(super) struct ProgressResult {
    pub(super) cursor: String,
    pub(super) text: String,
    pub(super) tools: Vec<ToolCall>,
    pub(super) turn_id: Option<String>,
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
    let progress = harness().progress(&ProgressRead {
        read: MessagesRead {
            session: session(session_id, hint),
            conversation: conversation.into(),
            cursor: cursor.map(|cursor| Cursor(cursor.into())),
        },
        from_turn_start,
        content,
    })?;
    Ok(ProgressResult {
        cursor: progress.cursor.0,
        text: progress.text,
        tools: progress.tools,
        turn_id: progress.turn_id,
    })
}

pub(super) fn history_of(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    content: HistoryContent,
) -> Result<Option<Vec<HistoryEntry>>> {
    codex(provider);
    harness().history(&vendetta_harness::wire::HistoryRead {
        session: session(session_id, hint),
        limit,
        content,
    })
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
    harness().final_text(reference)
}

pub(super) fn usage(session_id: &str, hint: Option<&Path>) -> Result<Usage> {
    harness().usage(&session(session_id, hint))
}

/// What a progress cursor holds that these tests look at.
#[derive(serde::Deserialize)]
pub(super) struct CursorFields {
    #[serde(default)]
    pub(super) closed: bool,
}

pub(super) fn decode_progress_cursor(cursor: &str) -> Result<CursorFields> {
    Ok(serde_json::from_slice(&URL_SAFE_NO_PAD.decode(cursor)?)?)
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
