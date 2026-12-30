//! What the moved tests call: the worker's reads of a conversation, answered
//! by this harness's `Served` in this process or over a loopback socket, as
//! each test's mode says (`vendetta_harness::testing`).

use anyhow::Result;
use std::path::Path;
use vendetta_harness::wire::{Peek, Usage};

vendetta_harness::support!(crate::Claude, "claude");

pub(super) fn usage(session_id: &str, hint: Option<&Path>) -> Result<Usage> {
    vendetta_harness::testing::usage(harness(), session_id, hint)
}

pub(super) fn peek(provider: &str, session_id: &str, hint: Option<&Path>) -> Result<Option<Peek>> {
    provider_is(provider);
    harness().peek(&vendetta_harness::wire::SessionRef {
        session_id: session_id.into(),
        hint: hint.map(Path::to_path_buf),
    })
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

/// The folder Claude keeps the outputs of the jobs of `transcript` in, `temporary` its temporary folder.
pub(super) fn own_tasks(temporary: &Path, transcript: &Path) -> std::path::PathBuf {
    let tasks = temporary
        .join(format!("claude-{}", vendetta_protocol_rt::process::uid()))
        .join(transcript.parent().unwrap().file_name().unwrap())
        .join(CLAUDE_SESSION)
        .join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    tasks
}
