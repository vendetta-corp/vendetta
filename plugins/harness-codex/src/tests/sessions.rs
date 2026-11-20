//! Finding a Codex conversation's rollout under its session roots.

use super::support::*;
use crate::Codex;
use std::fs;
use vendetta_harness::served::find_session;

#[test]
fn recovery_requires_exact_header_identity_and_rejects_ambiguous_copies() {
    let dir = tempdir();
    let root = dir.path().join("sessions/2026/09/13");
    fs::create_dir_all(&root).unwrap();
    let candidate = root.join("rollout-time-thread-123.jsonl");
    let wrong = serde_json::json!({"type": "session_meta", "payload": {"id": "another-thread", "cwd": dir.path()}});
    fs::write(&candidate, format!("{wrong}\n")).unwrap();
    let roots = [dir.path().join("sessions")];
    assert!(
        find_session(&Codex, &roots, "thread-123")
            .unwrap()
            .is_none()
    );
    let exact = serde_json::json!({"type": "session_meta", "payload": {"id": "thread-123", "cwd": dir.path(), "instructions": "x".repeat(96 * 1024)}});
    fs::write(&candidate, format!("{exact}\nnot a JSON message\n")).unwrap();
    assert_eq!(
        find_session(&Codex, &roots, "thread-123").unwrap(),
        Some((candidate.clone(), dir.path().to_string_lossy().into_owned()))
    );
    fs::write(
        root.join("rollout-copy-thread-123.jsonl"),
        format!("{exact}\n"),
    )
    .unwrap();
    assert!(find_session(&Codex, &roots, "thread-123").is_err());
}
