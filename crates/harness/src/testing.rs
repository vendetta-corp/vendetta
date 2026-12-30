//! What a harness's own tests read its transcripts through: the calls the
//! worker makes, answered by the harness's [`Served`] in this process or over
//! a loopback socket as a plugin's are ([`over_socket`]), in the shapes the
//! worker reads them in. [`both_ways!`] runs each test both ways.

pub use crate::served::transcripts::{
    MAX_BATCH_IMAGE_BYTES, MAX_FINAL_TEXT_BYTES, MAX_LINE_BYTES, MAX_MESSAGES, MAX_TEXT_BYTES,
    record_digest,
};
use crate::{
    Harness, Plugin,
    rpc::Remote,
    served::Served,
    wire::{
        Cursor, HistoryContent, HistoryEntry, HistoryRead, LogPart, LogRead, Message, MessagesRead,
        ProgressRead, SessionRef, ToolCall, Usage,
    },
};
use anyhow::Context;
pub use anyhow::Result;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    cell::Cell,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use vendetta_protocol::{FinalReference, ProgressContent};

thread_local! {
    static OVER_SOCKET: Cell<bool> = const { Cell::new(false) };
}

/// This thread's test calls the harness over its loopback socket.
pub fn over_socket(socket: bool) {
    OVER_SOCKET.set(socket);
}

/// `plugin` as this thread's test calls it: in this process, or over a
/// socket it serves on in this process. Each is made once.
pub fn harness(plugin: &'static dyn Plugin) -> &'static dyn Harness {
    type Made = HashMap<String, (&'static Served, &'static Remote)>;
    static MADE: Mutex<Option<Made>> = Mutex::new(None);
    let id = plugin.declaration().id;
    let mut made = MADE.lock().unwrap();
    let (served, remote) = *made
        .get_or_insert_with(HashMap::new)
        .entry(id.to_string())
        .or_insert_with(|| {
            let served: &'static Served = Box::leak(Box::new(Served::new(plugin)));
            let path = vendetta_protocol_rt::dirs::of_test_process("harness-tests")
                .join(format!("{id}.sock"));
            let pid = std::process::id();
            crate::rpc::serve_at(&path, Arc::new(Served::new(plugin)), pid).unwrap();
            let remote = Remote::connect(
                &path,
                id.clone(),
                pid,
                vendetta_protocol_rt::process::process_start(pid),
            )
            .unwrap();
            (served, Box::leak(Box::new(remote)))
        });
    if OVER_SOCKET.get() { remote } else { served }
}

/// Runs each test twice: in this process, and over the loopback socket.
#[macro_export]
macro_rules! both_ways {
    ($(fn $name:ident() $body:block)*) => {$(
        mod $name {
            #[allow(unused_imports)]
            use super::*;

            #[test]
            fn in_process() {
                $crate::testing::over_socket(false);
                $body
            }

            #[test]
            fn over_socket() {
                $crate::testing::over_socket(true);
                $body
            }
        }
    )*};
}

fn session(session_id: &str, hint: Option<&Path>) -> SessionRef {
    SessionRef {
        session_id: session_id.into(),
        hint: hint.map(Path::to_path_buf),
    }
}

/// What the message log would keep of a transcript, whether or not `plugin` keeps one yet.
pub fn log_of(plugin: &'static dyn Plugin, session_id: &str, hint: &Path) -> Result<LogPart> {
    let read = LogRead {
        session: session(session_id, Some(hint)),
        offset: 0,
        mark: 0,
    };
    let log = Served::new(plugin).log_of(&read)?;
    log.context("No such transcript")
}

fn messages_read(
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    cursor: Option<&str>,
) -> MessagesRead {
    MessagesRead {
        session: session(session_id, hint),
        conversation: conversation.into(),
        cursor: cursor.map(|cursor| Cursor(cursor.into())),
        since_ms: None,
        ended: false,
    }
}

/// The completed replies past a cursor, as the worker reads them.
pub struct ReadResult {
    pub cursor: String,
    /// A harness's reads are of transcripts it keeps.
    pub supported: bool,
    pub messages: Vec<Message>,
    pub has_more: bool,
    pub reset: bool,
    pub path: Option<PathBuf>,
    pub local_root: Option<PathBuf>,
    pub held_until_ms: Option<i64>,
}

pub fn read(
    harness: &dyn Harness,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    cursor: Option<&str>,
) -> Result<ReadResult> {
    let read = harness.messages(&messages_read(session_id, conversation, hint, cursor))?;
    Ok(ReadResult {
        cursor: read.cursor.0,
        supported: true,
        messages: read.messages,
        has_more: read.has_more,
        reset: read.reset,
        path: read.path,
        local_root: read.local_root,
        held_until_ms: read.held_until_ms,
    })
}

/// The open turn's text and tool calls past a cursor, as the worker reads them.
pub struct ProgressResult {
    pub cursor: String,
    pub supported: bool,
    pub text: String,
    pub tools: Vec<ToolCall>,
    pub subagents: Vec<crate::native::Subagent>,
    pub edits: Vec<vendetta_protocol::relayed::LiveEdit>,
    pub pieces: Vec<vendetta_protocol::Piece>,
    pub turn_id: Option<String>,
    pub schedule_run: Option<String>,
    pub reset: bool,
    pub path: Option<PathBuf>,
}

pub fn read_progress(
    harness: &dyn Harness,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    cursor: Option<&str>,
    from_turn_start: bool,
    content: ProgressContent,
) -> Result<ProgressResult> {
    let progress = harness.progress(&ProgressRead {
        read: messages_read(session_id, conversation, hint, cursor),
        from_turn_start,
        content,
    })?;
    Ok(ProgressResult {
        cursor: progress.cursor.0,
        supported: true,
        text: progress.text,
        tools: progress.tools,
        subagents: progress.subagents,
        edits: progress.edits,
        pieces: progress.pieces,
        turn_id: progress.turn_id,
        schedule_run: progress.schedule_run,
        reset: progress.reset,
        path: progress.path,
    })
}

/// What the background jobs `ids` are, and `open` in full.
pub fn jobs(
    harness: &dyn Harness,
    session_id: &str,
    hint: Option<&Path>,
    ids: &[&str],
    open: Option<&str>,
    pid: Option<u32>,
) -> Result<crate::wire::JobsTold> {
    harness.jobs(&crate::wire::JobsRead {
        session: session(session_id, hint),
        conversation: "conversation".into(),
        ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        open: open.map(str::to_owned),
        pid,
    })
}

/// One tool call in full, as its line's key names it.
pub fn tool_detail(
    harness: &dyn Harness,
    session_id: &str,
    hint: Option<&Path>,
    key: &str,
) -> Result<Option<vendetta_protocol::relayed::ToolDetail>> {
    harness.tool_detail(&crate::wire::ToolRead {
        session: session(session_id, hint),
        conversation: "conversation".into(),
        key: key.into(),
    })
}

pub fn history_of(
    harness: &dyn Harness,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    content: HistoryContent,
) -> Result<Option<Vec<HistoryEntry>>> {
    history_since(harness, session_id, hint, limit, content, None)
}

/// [`history_of`] an agent whose process started then.
pub fn history_since(
    harness: &dyn Harness,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    content: HistoryContent,
    started_ms: Option<i64>,
) -> Result<Option<Vec<HistoryEntry>>> {
    harness.history(&HistoryRead {
        session: session(session_id, hint),
        limit,
        content,
        started_ms,
        before_ms: None,
    })
}

/// The newest `limit` entries up to `before_ms`.
pub fn history_before(
    harness: &dyn Harness,
    session_id: &str,
    hint: Option<&Path>,
    limit: usize,
    before_ms: i64,
) -> Result<Option<Vec<HistoryEntry>>> {
    harness.history(&HistoryRead {
        session: session(session_id, hint),
        limit,
        content: HistoryContent {
            responses: false,
            reasoning: false,
            hidden: false,
        },
        started_ms: None,
        before_ms: Some(before_ms),
    })
}

/// A read with no cursor from `since_ms`, as the worker makes one for an
/// agent from its process's start: its cursor.
pub fn read_since(
    harness: &dyn Harness,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
    since_ms: i64,
) -> String {
    let read = harness
        .messages(&MessagesRead {
            since_ms: Some(since_ms),
            ..messages_read(session_id, conversation, hint, None)
        })
        .unwrap();
    assert!(read.messages.is_empty() && !read.has_more && read.path.is_none());
    read.cursor.0
}

/// A cursor at the transcript's end, taken before a prompt is sent.
pub fn prepare_input(
    harness: &dyn Harness,
    session_id: &str,
    conversation: &str,
    hint: Option<&Path>,
) -> Result<String> {
    Ok(harness
        .prepare_input(&messages_read(session_id, conversation, hint, None))?
        .0)
}

pub fn read_final(harness: &dyn Harness, reference: &FinalReference) -> Result<String> {
    harness.final_text(reference)
}

pub fn usage(harness: &dyn Harness, session_id: &str, hint: Option<&Path>) -> Result<Usage> {
    harness.usage(&session(session_id, hint))
}

/// What a messages or progress cursor holds that tests look at.
#[derive(serde::Deserialize)]
pub struct CursorFields {
    #[serde(default)]
    pub offset: u64,
    #[serde(default)]
    pub awaiting_user_since_ms: Option<i64>,
    #[serde(default)]
    pub schedule_run: Option<String>,
    #[serde(default)]
    pub closed: bool,
}

pub fn decode_cursor(cursor: &str) -> Result<CursorFields> {
    Ok(serde_json::from_slice(&URL_SAFE_NO_PAD.decode(cursor)?)?)
}

/// `cursor` as it was kept before a reboot that gave its file's device another number.
pub fn before_a_reboot(cursor: &str) -> String {
    let mut fields: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(cursor).unwrap()).unwrap();
    assert!(fields["device"].is_u64());
    fields["device"] = serde_json::json!(u64::MAX);
    URL_SAFE_NO_PAD.encode(fields.to_string())
}

/// A harness's test support, in its tests' `support` module: `harness()`,
/// [`both_ways!`] as `both!`, and the worker's reads of the harness, each
/// asserting it is asked of `$provider`, the only harness the tests reach.
#[macro_export]
macro_rules! support {
    ($plugin:expr, $provider:literal) => {
        #[allow(unused_imports)]
        pub(super) use $crate::both_ways as both;
        #[allow(unused_imports)]
        pub(super) use $crate::testing::{
            CursorFields, ProgressResult, ReadResult, before_a_reboot, decode_cursor,
        };

        pub(super) fn harness() -> &'static dyn $crate::Harness {
            $crate::testing::harness(&$plugin)
        }

        #[allow(dead_code)]
        pub(super) fn tempdir() -> ::tempfile::TempDir {
            ::tempfile::tempdir().unwrap()
        }

        fn provider_is(provider: &str) {
            assert_eq!(
                provider, $provider,
                "these tests read {} transcripts",
                $provider
            );
        }

        #[allow(dead_code)]
        pub(super) fn read(
            provider: &str,
            session_id: &str,
            conversation: &str,
            hint: Option<&::std::path::Path>,
            cursor: Option<&str>,
        ) -> $crate::testing::Result<ReadResult> {
            provider_is(provider);
            $crate::testing::read(harness(), session_id, conversation, hint, cursor)
        }

        #[allow(dead_code)]
        pub(super) fn read_since(
            session_id: &str,
            conversation: &str,
            hint: Option<&::std::path::Path>,
            since_ms: i64,
        ) -> String {
            $crate::testing::read_since(harness(), session_id, conversation, hint, since_ms)
        }

        #[allow(dead_code)]
        pub(super) fn read_progress(
            provider: &str,
            session_id: &str,
            conversation: &str,
            hint: Option<&::std::path::Path>,
            cursor: Option<&str>,
            from_turn_start: bool,
            content: ::vendetta_protocol::ProgressContent,
        ) -> $crate::testing::Result<ProgressResult> {
            provider_is(provider);
            $crate::testing::read_progress(
                harness(),
                session_id,
                conversation,
                hint,
                cursor,
                from_turn_start,
                content,
            )
        }

        #[allow(dead_code)]
        pub(super) fn tool_detail(
            provider: &str,
            session_id: &str,
            hint: Option<&::std::path::Path>,
            key: &str,
        ) -> $crate::testing::Result<Option<::vendetta_protocol::relayed::ToolDetail>> {
            provider_is(provider);
            $crate::testing::tool_detail(harness(), session_id, hint, key)
        }

        #[allow(dead_code)]
        pub(super) fn jobs(
            session_id: &str,
            hint: Option<&::std::path::Path>,
            ids: &[&str],
            open: Option<&str>,
            pid: Option<u32>,
        ) -> $crate::testing::Result<$crate::wire::JobsTold> {
            $crate::testing::jobs(harness(), session_id, hint, ids, open, pid)
        }

        #[allow(dead_code)]
        pub(super) fn history_of(
            provider: &str,
            session_id: &str,
            hint: Option<&::std::path::Path>,
            limit: usize,
            content: $crate::wire::HistoryContent,
        ) -> $crate::testing::Result<Option<Vec<$crate::wire::HistoryEntry>>> {
            provider_is(provider);
            $crate::testing::history_of(harness(), session_id, hint, limit, content)
        }

        #[allow(dead_code)]
        pub(super) fn history(
            provider: &str,
            session_id: &str,
            hint: Option<&::std::path::Path>,
            limit: usize,
            responses: bool,
        ) -> $crate::testing::Result<Option<Vec<$crate::wire::HistoryEntry>>> {
            history_of(
                provider,
                session_id,
                hint,
                limit,
                $crate::wire::HistoryContent {
                    responses,
                    reasoning: false,
                    hidden: false,
                },
            )
        }

        #[allow(dead_code)]
        pub(super) fn prepare_input(
            provider: &str,
            session_id: &str,
            conversation: &str,
            hint: Option<&::std::path::Path>,
        ) -> $crate::testing::Result<String> {
            provider_is(provider);
            $crate::testing::prepare_input(harness(), session_id, conversation, hint)
        }

        #[allow(dead_code)]
        pub(super) fn read_final(
            reference: &::vendetta_protocol::FinalReference,
        ) -> $crate::testing::Result<String> {
            provider_is(&reference.provider);
            $crate::testing::read_final(harness(), reference)
        }
    };
}
