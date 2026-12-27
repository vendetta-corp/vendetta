//! Which file is a Claude conversation's: its root record's exact identity,
//! never a subagent's, a prefix's, or an ambiguous copy.

use super::support::*;
use std::fs;

both! {
    fn claude_metadata_skips_native_prefix_and_rejects_untrusted_roots() {
        let dir = tempdir();
        let path = dir.path().join(format!("{CLAUDE_ID}.jsonl"));
        let root = claude_root(dir.path());
        let prefix = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            serde_json::json!({"type":"last-prompt","sessionId":CLAUDE_ID,"lastPrompt":"not identity"}),
            serde_json::json!({"type":"agent-name","sessionId":CLAUDE_ID,"agentName":"Named fixture"}),
            serde_json::json!({"type":"queue-operation","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"summary","summary":"not identity"}),
            serde_json::json!({"type":"mode","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"permission-mode","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"atis-latch","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"system","subtype":"local_command","sessionId":CLAUDE_ID,
                "isSidechain":false,"cwd":dir.path(),"uuid":"local-menu"}),
            serde_json::json!({"type":"attachment","sessionId":CLAUDE_ID,
                "isSidechain":false,"cwd":dir.path(),"uuid":"native-attachment"}),
            serde_json::json!({"type":"file-history-snapshot","messageId":"not session identity"})
        );
        fs::write(&path, format!("{prefix}{root}\n")).unwrap();
        assert_eq!(
            vendetta_harness::session_metadata(&crate::Claude, &path, CLAUDE_ID),
            Some((CLAUDE_ID.into(), dir.path().to_string_lossy().into_owned()))
        );
        for (field, value) in [
            (
                "sessionId",
                serde_json::json!("11111111-1111-4111-8111-111111111111"),
            ),
            ("isSidechain", serde_json::json!(true)),
            ("isSidechain", serde_json::Value::Null),
            ("cwd", serde_json::json!("relative")),
            ("cwd", serde_json::json!("/tmp/control\n")),
        ] {
            let mut invalid = root.clone();
            invalid[field] = value;
            fs::write(&path, format!("{prefix}{invalid}\n{root}\n")).unwrap();
            assert!(
                vendetta_harness::session_metadata(&crate::Claude, &path, CLAUDE_ID).is_none(),
                "{field}"
            );
        }
        for contents in [
            format!("{prefix}{root}"),
            format!("{{malformed}}\n{root}\n"),
            format!(
                "{}\n{root}\n",
                serde_json::json!({"type":"queue-operation","sessionId":"11111111-1111-4111-8111-111111111111"})
            ),
            format!("{}{root}\n", "{\"type\":\"summary\"}\n".repeat(256)),
            format!(
                "{{\"type\":\"summary\",\"summary\":\"{}\"}}\n{root}\n",
                "x".repeat(2 * 1024 * 1024)
            ),
        ] {
            fs::write(&path, contents).unwrap();
            assert!(vendetta_harness::session_metadata(&crate::Claude, &path, CLAUDE_ID).is_none());
        }
    }

    fn claude_discovery_requires_exact_root_filename_and_unambiguous_identity() {
        let dir = tempdir();
        let project = dir.path().join("encoded-project");
        let subagents = project.join(CLAUDE_ID).join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        let record = format!("{}\n", claude_root(dir.path()));
        let nested = subagents.join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(&nested, &record).unwrap();
        fs::write(project.join(format!("prefix-{CLAUDE_ID}.jsonl")), &record).unwrap();
        let roots = [dir.path().to_owned()];
        assert!(vendetta_harness::served::find_session(&crate::Claude, &roots, CLAUDE_ID).unwrap().is_none());
        assert!(
            harness()
                .locate(&vendetta_harness::wire::SessionRef {
                    session_id: CLAUDE_ID.into(),
                    hint: Some(nested.clone()),
                })
                .is_err()
        );
        let exact = project.join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(&exact, &record).unwrap();
        assert_eq!(
            vendetta_harness::served::find_session(&crate::Claude, &roots, CLAUDE_ID)
                .unwrap()
                .unwrap()
                .0,
            exact
        );
        assert!(vendetta_harness::served::find_session(&crate::Claude, &roots, "not-a-uuid").is_err());
        let copy = dir.path().join("other-project");
        fs::create_dir(&copy).unwrap();
        fs::write(copy.join(format!("{CLAUDE_ID}.jsonl")), record).unwrap();
        assert!(vendetta_harness::served::find_session(&crate::Claude, &roots, CLAUDE_ID).is_err());
    }
}

/// Claude moves a transcript as its session enters a worktree: the path known
/// before then still leads to it, and to no other conversation's.
#[test]
fn a_transcript_that_moved_is_found_by_its_id() {
    let dir = tempdir();
    // SAFETY: nextest runs each test in a process of its own.
    unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", dir.path()) };
    let project = dir.path().join("projects/project");
    let worktree = dir.path().join("projects/project--claude-worktrees-owned");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&worktree).unwrap();
    let before = project.join(format!("{CLAUDE_ID}.jsonl"));
    let after = worktree.join(format!("{CLAUDE_ID}.jsonl"));
    let harness = harness();
    let located = || {
        harness.locate(&vendetta_harness::wire::SessionRef {
            session_id: CLAUDE_ID.into(),
            hint: Some(before.clone()),
        })
    };
    let gone = located().unwrap_err().to_string();
    assert!(gone.contains("Transcript file is unavailable"), "{gone}");
    fs::write(&after, format!("{}\n", claude_root(dir.path()))).unwrap();
    let found = located().unwrap().unwrap();
    assert_eq!(found.path, fs::canonicalize(&after).unwrap());
    // It is looked for no more, which a second one would fail, until it is gone from there.
    let copy = dir.path().join(format!("projects/other/{CLAUDE_ID}.jsonl"));
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::copy(&after, &copy).unwrap();
    assert_eq!(located().unwrap().unwrap().path, found.path);
    fs::remove_file(&after).unwrap();
    let found = located().unwrap().unwrap();
    assert_eq!(found.path, fs::canonicalize(&copy).unwrap());
    // One still there that is not this conversation's is no reason to look elsewhere.
    fs::write(&before, "{}\n").unwrap();
    assert!(located().is_err());
}

/// Absence is proved by name: a transcript the header checks pass over still
/// counts, and so does one under the config folder a process was given.
#[test]
fn a_conversation_is_unsaved_only_where_no_file_is_named_for_it() {
    let (worker, process) = (tempdir(), tempdir());
    let environment = |assignment: String| {
        let environment = ["HOME=/home/owner".to_owned(), assignment];
        vendetta_harness::Plugin::process_session_roots(&crate::Claude, &environment)
    };
    let own = environment(format!("CLAUDE_CONFIG_DIR={}", process.path().display())).unwrap();
    assert_eq!(own, [process.path().join("projects")]);
    assert_eq!(
        environment("CLAUDE_CONFIG_DIR=".into()),
        Some(vec!["/home/owner/.claude/projects".into()])
    );
    assert_eq!(environment("CLAUDE_CONFIG_DIR=relative".into()), None);

    let roots = [worker.path().join("projects"), own[0].clone()];
    let unsaved = || vendetta_harness::served::no_session(&crate::Claude, &roots, CLAUDE_ID);
    assert!(
        vendetta_harness::served::no_session(&crate::Claude, &[], CLAUDE_ID).is_err(),
        "no folders prove nothing"
    );
    assert!(unsaved().is_err(), "an unread folder proves nothing");
    for root in &roots {
        fs::create_dir_all(root.join("project")).unwrap();
    }
    assert!(unsaved().unwrap());
    let long = "x".repeat(2 * 1024 * 1024);
    for root in &roots {
        let saved = root.join("project").join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(
            &saved,
            format!("{{\"type\":\"summary\",\"summary\":\"{long}\"}}\n"),
        )
        .unwrap();
        assert!(!unsaved().unwrap(), "{saved:?}");
        fs::remove_file(saved).unwrap();
    }
    assert!(unsaved().unwrap());
}
