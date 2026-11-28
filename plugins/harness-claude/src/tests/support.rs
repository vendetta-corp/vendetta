//! What the moved tests call: the worker's reads of a conversation, answered
//! by this harness's `Served` either in this process or over a loopback
//! socket, as each test's mode says.

use crate::Claude;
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

static IN_PROCESS: LazyLock<Served> = LazyLock::new(|| Served::new(&Claude));

/// The same harness served on a socket of this process and reached as a
/// plugin's is.
static LOOPBACK: LazyLock<(tempfile::TempDir, Remote)> = LazyLock::new(|| {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("harnesses/claude.sock");
    let pid = std::process::id();
    vendetta_harness::rpc::serve_at(&path, Arc::new(Served::new(&Claude)), pid).unwrap();
    let remote = Remote::connect(
        &path,
        ProviderId::new("claude").unwrap(),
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
fn claude(provider: &str) {
    assert_eq!(provider, "claude", "these tests read Claude transcripts");
}

pub(super) struct ReadResult {
    pub(super) cursor: String,
    pub(super) messages: Vec<Message>,
    pub(super) supported: bool,
    pub(super) has_more: bool,
    pub(super) reset: bool,
    pub(super) path: Option<std::path::PathBuf>,
}

pub(super) fn read(
    provider: &str,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    cursor: Option<&str>,
) -> Result<ReadResult> {
    claude(provider);
    let read = harness().messages(&MessagesRead {
        session: session(session_id, hint),
        conversation: conversation.into(),
        cursor: cursor.map(|cursor| Cursor(cursor.into())),
        since_ms: None,
    })?;
    Ok(ReadResult {
        cursor: read.cursor.0,
        messages: read.messages,
        supported: true,
        has_more: read.has_more,
        reset: read.reset,
        path: read.path,
    })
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
        .messages(&MessagesRead {
            session: session(session_id, hint),
            conversation: conversation.into(),
            cursor: None,
            since_ms: Some(since_ms),
        })
        .unwrap();
    assert!(read.messages.is_empty() && !read.has_more && read.path.is_none());
    read.cursor.0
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
    claude(provider);
    let progress = harness().progress(&ProgressRead {
        read: MessagesRead {
            session: session(session_id, hint),
            conversation: conversation.into(),
            cursor: cursor.map(|cursor| Cursor(cursor.into())),
            since_ms: None,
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
    claude(provider);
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
    claude(&reference.provider);
    harness().final_text(reference)
}

pub(super) fn usage(session_id: &str, hint: Option<&Path>) -> Result<Usage> {
    harness().usage(&session(session_id, hint))
}

pub(super) fn peek(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
) -> Result<Option<vendetta_harness::wire::Peek>> {
    claude(provider);
    harness().peek(&session(session_id, hint))
}

/// What a cursor holds that these tests look at.
#[derive(serde::Deserialize)]
pub(super) struct CursorFields {
    #[serde(default)]
    pub(super) awaiting_user_since_ms: Option<i64>,
}

pub(super) fn decode_cursor(cursor: &str) -> Result<CursorFields> {
    Ok(serde_json::from_slice(&URL_SAFE_NO_PAD.decode(cursor)?)?)
}

pub(super) const CLAUDE_SESSION: &str = "977e0895-9d0d-429f-976b-2241cf573f0a";
pub(super) const CLAUDE_ID: &str = CLAUDE_SESSION;

/// The root record of conversation [`CLAUDE_ID`] in `cwd`.
pub(super) fn claude_root(cwd: &Path) -> serde_json::Value {
    serde_json::json!({
        "type":"user", "sessionId":CLAUDE_ID, "isSidechain":false,
        "cwd":cwd, "uuid":"message", "parentUuid":null,
        "message":{"role":"user","content":"synthetic"}
    })
}

// Shape captured from Claude Code 2.1.226's isolated native JSONL probe.
pub(super) fn claude_record(
    cwd: &Path,
    id: &str,
    role: &str,
    stop: &str,
    content: serde_json::Value,
) -> serde_json::Value {
    serde_json::json!({
        "parentUuid": "1bbdaa26-3210-458a-957e-5b0f01dc5790",
        "isSidechain": false, "type": role, "uuid": id,
        "timestamp": "2026-10-13T17:31:26.830Z",
        "cwd": cwd, "sessionId": CLAUDE_SESSION, "version": "2.1.226",
        "message": {"id": "msg_probe", "type": "message", "role": role,
            "content": content, "stop_reason": stop}
    })
}

pub(super) fn claude_file(dir: &Path) -> (std::path::PathBuf, std::fs::File) {
    use std::io::Write;
    let path = dir.join(format!("{CLAUDE_SESSION}.jsonl"));
    let mut file = std::fs::File::create(&path).unwrap();
    writeln!(
        file,
        "{}",
        serde_json::json!({"type":"queue-operation","operation":"enqueue",
            "sessionId":CLAUDE_SESSION,"content":"PRIVATE_INPUT"})
    )
    .unwrap();
    writeln!(
        file,
        "{}",
        claude_record(
            dir,
            "user-initial",
            "user",
            "",
            serde_json::json!("PRIVATE_INPUT")
        )
    )
    .unwrap();
    (path, file)
}
