use super::*;
#[test]
fn dead_native_bridge_cannot_recover_readiness_from_observer_records() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut record = HookState {
        provider: "claude".into(),
        pid: std::process::id(),
        process_start: process_start(std::process::id()),
        session_id: "native-session".into(),
        state: State::Idle,
        activity: Some(Activity::Completed),
        question_pending: Some(false),
        detail: "claude-native-idle".into(),
        updated_ms: chrono::Utc::now().timestamp_millis(),
        heartbeat_ms: chrono::Utc::now().timestamp_millis(),
        stale: false,
    };
    let native = dir.path().join(format!(
        "claude-native-{}-{}-{}-0.json",
        record.pid,
        record.process_start,
        u32::MAX
    ));
    fs::write(&native, serde_json::to_vec(&record).unwrap()).unwrap();
    record.updated_ms += 1000;
    record.detail = "Ready for a prompt".into();
    fs::write(
        dir.path().join("observer.json"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    let loaded = load_from(dir.path());
    let records = &loaded[&record.pid];
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].state, State::Unknown);
    assert_eq!(records[0].session_id, "native-session");
    assert_eq!(records[0].activity, None);
    // Marked stale, with when its Mod last reported.
    assert!(records[0].stale);
    assert_eq!(records[0].heartbeat_ms, record.heartbeat_ms);
    assert!(native.exists());
}

#[test]
fn loading_reclaims_dead_records_but_preserves_live_and_unknown_files() {
    let dir = crate::test_support::tempdir().unwrap();
    let live = HookState {
        provider: "codex".into(),
        pid: std::process::id(),
        process_start: process_start(std::process::id()),
        session_id: "fixture".into(),
        state: State::Idle,
        activity: None,
        question_pending: None,
        detail: String::new(),
        updated_ms: 0,
        heartbeat_ms: 0,
        stale: false,
    };
    let live_path = dir.path().join("live.json");
    fs::write(&live_path, serde_json::to_vec(&live).unwrap()).unwrap();
    let dead_path = dir.path().join("dead.json");
    let dead = HookState {
        pid: u32::MAX,
        ..live
    };
    fs::write(&dead_path, serde_json::to_vec(&dead).unwrap()).unwrap();
    let unknown = dir.path().join("unknown.json");
    fs::write(&unknown, b"{}").unwrap();
    let hooks = load_from(dir.path());
    assert_eq!(hooks[&std::process::id()][0].session_id, "fixture");
    assert!(!hooks.contains_key(&u32::MAX));
    assert!(!dead_path.exists());
    assert!(live_path.exists());
    assert!(unknown.exists());
}

#[test]
fn merge_preserves_existing_hooks_and_is_idempotent() {
    let existing =
        json!({"matcher":"Bash","hooks":[{"command":"existing-observer","type":"command"}]});
    let mut value = json!({"description":"mine","hooks":{"PreToolUse":[existing.clone()]}});
    assert!(merge(&mut value, "/tmp/it's here/vendetta", Provider::Codex).unwrap());
    assert_eq!(value["hooks"]["PreToolUse"][0], existing);
    assert_eq!(value["description"], "mine");
    assert!(!merge(&mut value, "/tmp/it's here/vendetta", Provider::Codex).unwrap());
}
#[test]
fn approval_question_and_completion_have_distinct_activities() {
    assert_eq!(
        transition(Provider::Codex, "PermissionRequest", &json!({}), None)
            .unwrap()
            .2,
        Activity::Approval
    );
    assert_eq!(
        transition(
            Provider::Codex,
            "PreToolUse",
            &json!({"tool_name":"request_user_input"}),
            None
        )
        .unwrap()
        .2,
        Activity::Input
    );
    assert_eq!(
        transition(Provider::Codex, "Stop", &json!({}), None)
            .unwrap()
            .2,
        Activity::Completed
    );
}

#[test]
fn codex_events_reject_a_foreign_thread() {
    let root = json!({"session_id": "root-thread", "tool_name": "Bash"});
    assert!(transition(Provider::Codex, "Stop", &root, Some("codex-parent")).is_none());
    assert_eq!(
        transition(Provider::Codex, "Stop", &root, Some("root-thread"))
            .unwrap()
            .0,
        State::Input
    );
}

#[test]
fn provider_ancestry_stays_on_the_matching_branch() {
    let tree = std::collections::HashMap::from([
        (10, (1, "codex".into())),
        (20, (10, "gemini".into())),
        (30, (20, "sh".into())),
        (40, (30, "vendetta".into())),
        (50, (10, "gemini".into())),
    ]);
    assert_eq!(hook_ancestor(40, &tree, Provider::Gemini), Some(20));
    assert_eq!(hook_ancestor(40, &tree, Provider::Codex), Some(10));
    assert_eq!(hook_ancestor(10, &tree, Provider::Gemini), None);
}

#[test]
fn gemini_permission_notifications_only_allow_explicit_questions() {
    for (details, expected) in [
        (json!({"type":"ask_user"}), State::Input),
        (json!({"type":"exec","prompt":"ask_user"}), State::Approval),
        (json!({"type":"future_permission"}), State::Approval),
        (json!({"type":null}), State::Approval),
        (json!(null), State::Approval),
    ] {
        let value = json!({"notification_type":"ToolPermission","details":details});
        assert_eq!(
            transition(Provider::Gemini, "Notification", &value, None)
                .unwrap()
                .0,
            expected
        );
    }
    for value in [
        json!({"notification_type":"future","details":{"type":"ask_user"}}),
        json!({"message":"ToolPermission","details":{"type":"ask_user"}}),
        json!({"notification_type":{"type":"ToolPermission"}}),
        json!(null),
    ] {
        assert_eq!(
            transition(Provider::Gemini, "Notification", &value, None)
                .unwrap()
                .0,
            State::Unknown
        );
    }
}

#[test]
fn gemini_lifecycle_records_metadata_without_prompt_or_tool_content() {
    let value = json!({
        "session_id":"gemini-session",
        "prompt":"private sentinel",
        "prompt_response":"private sentinel",
        "tool_name":"private sentinel",
        "tool_input":{"command":"private sentinel"},
        "tool_response":{"error":"private sentinel"},
        "transcript_path":"private sentinel",
        "message":"private sentinel",
        "notification_type":"ToolPermission",
        "details":{"type":"exec","command":"private sentinel"}
    });
    for (event, expected_state, expected_activity) in [
        ("SessionStart", State::Idle, Activity::Started),
        ("BeforeAgent", State::Running, Activity::Working),
        ("BeforeTool", State::Running, Activity::Working),
        ("AfterTool", State::Running, Activity::Working),
        ("Notification", State::Approval, Activity::Approval),
        ("AfterAgent", State::Input, Activity::Completed),
        ("SessionEnd", State::Idle, Activity::Stopped),
        ("", State::Unknown, Activity::Detected),
    ] {
        let (state, detail, activity) =
            transition(Provider::Gemini, event, &value, Some("outer-codex")).unwrap();
        assert_eq!((state, activity), (expected_state, expected_activity));
        let record = HookState {
            provider: "gemini".into(),
            pid: 1,
            process_start: "123".into(),
            session_id: "gemini-session".into(),
            state,
            activity: Some(activity),
            question_pending: Some(activity == Activity::Input),
            detail,
            updated_ms: 0,
            heartbeat_ms: 0,
            stale: false,
        };
        assert!(
            !serde_json::to_string(&record)
                .unwrap()
                .contains("private sentinel")
        );
    }
}

#[test]
fn gemini_install_preserves_user_hooks_and_security_settings() {
    let existing = json!({
        "matcher":"run_shell_command",
        "hooks":[{"type":"command","command":"check-permission","timeout":9000}]
    });
    let mut value = json!({
        "hooksConfig":{"enabled":false,"disabled":["vendetta","other"]},
        "security":{"folderTrust":{"enabled":true}},
        "hooks":{"Notification":[existing.clone()],"BeforeModel":[existing.clone()]}
    });
    let original = value.clone();
    assert!(merge(&mut value, "/tmp/it's here/vendetta", Provider::Gemini).unwrap());
    assert_eq!(value["hooksConfig"], original["hooksConfig"]);
    assert_eq!(value["security"], original["security"]);
    assert_eq!(value["hooks"]["Notification"][0], existing);
    assert_eq!(
        value["hooks"]["BeforeModel"],
        original["hooks"]["BeforeModel"]
    );
    for event in GEMINI_EVENTS {
        let handler = &value["hooks"][*event].as_array().unwrap().last().unwrap()["hooks"][0];
        assert_eq!(handler["name"], "vendetta");
        assert_eq!(handler["timeout"], 3000);
        assert_eq!(
            handler["command"],
            "'/tmp/it'\"'\"'s here/vendetta' hook --provider gemini >/dev/null 2>&1 || true"
        );
    }
    let installed = value.clone();
    assert!(!merge(&mut value, "/tmp/it's here/vendetta", Provider::Gemini).unwrap());
    assert_eq!(value, installed);
}

#[test]
fn aider_hooks_require_the_exact_opt_in_python_launcher() {
    assert!(hook_process_matches(
        Provider::Aider,
        "python3.13",
        b"python3.13\0/home/me/.local/bin/vendetta-aider\0--model\0example\0"
    ));
    assert!(hook_process_matches(
        Provider::Aider,
        "python3",
        b"python3\0-B\0-I\0/home/me/.local/bin/vendetta-aider\0"
    ));
    for (name, command) in [
        ("aider", b"aider\0".as_slice()),
        ("python3", b"python3\0-m\0aider\0".as_slice()),
        ("python3", b"python3\0/usr/bin/aider\0".as_slice()),
        ("python3", b"python3\0-c\0vendetta-aider\0".as_slice()),
        (
            "python3",
            b"python3\0/tmp/tool.py\0vendetta-aider\0".as_slice(),
        ),
        ("python3", b"python3\0-B\0-c\0vendetta-aider\0".as_slice()),
        ("python3", b"python3\0-I\0-m\0vendetta-aider\0".as_slice()),
        ("node", b"node\0/tmp/vendetta-aider\0".as_slice()),
    ] {
        assert!(!hook_process_matches(Provider::Aider, name, command));
    }
}

#[test]
fn aider_identity_is_process_only_and_never_a_resume_id() {
    assert!(valid_session_id(Provider::Aider, ""));
    assert!(!valid_session_id(Provider::Aider, "invented-session"));
    for provider in [Provider::Codex, Provider::Gemini] {
        assert!(!valid_session_id(provider, ""));
        assert!(valid_session_id(provider, "session-123"));
        assert!(!valid_session_id(provider, "../session"));
    }
}

#[test]
fn aider_only_becomes_writable_at_an_explicit_normal_prompt() {
    let value = json!({"session_id":"","completed":false,"prompt":"private sentinel"});
    for (event, expected_state, expected_activity) in [
        ("SessionStart", State::Unknown, Activity::Detected),
        ("InputReady", State::Input, Activity::Started),
        ("UserPromptSubmit", State::Running, Activity::Working),
        ("BeforeModel", State::Running, Activity::Working),
        ("PermissionRequest", State::Approval, Activity::Approval),
        ("PermissionResolved", State::Running, Activity::Working),
        ("SessionEnd", State::Unknown, Activity::Stopped),
    ] {
        let (state, detail, activity) =
            transition(Provider::Aider, event, &value, Some("outer-codex")).unwrap();
        assert_eq!((state, activity), (expected_state, expected_activity));
        assert!(!detail.contains("private sentinel"));
    }
    let (state, _, activity) = transition(
        Provider::Aider,
        "InputReady",
        &json!({"completed":true}),
        None,
    )
    .unwrap();
    assert_eq!((state, activity), (State::Input, Activity::Completed));
    for completed in [json!(null), json!("true")] {
        assert_eq!(
            transition(
                Provider::Aider,
                "InputReady",
                &json!({"completed":completed}),
                None,
            )
            .unwrap()
            .0,
            State::Unknown
        );
    }
}

#[test]
fn a_native_record_a_listing_missed_keeps_its_session() {
    let dir = crate::test_support::tempdir().unwrap();
    let pid = std::process::id();
    let start = process_start(pid);
    let record = HookState {
        provider: "claude".into(),
        pid,
        process_start: start.clone(),
        session_id: "native-session".into(),
        state: State::Idle,
        activity: None,
        question_pending: Some(false),
        detail: "claude-native-idle".into(),
        updated_ms: chrono::Utc::now().timestamp_millis(),
        heartbeat_ms: chrono::Utc::now().timestamp_millis(),
        stale: false,
    };
    let native = dir
        .path()
        .join(format!("claude-native-{pid}-{start}-{}-0.json", u32::MAX));
    fs::write(&native, serde_json::to_vec(&record).unwrap()).unwrap();
    let mut seen = std::collections::HashSet::new();
    let listed = |paths: Vec<PathBuf>, seen: &mut std::collections::HashSet<PathBuf>| {
        let found = crate::listing::complete(paths, seen, |_: &std::path::Path| true);
        load_paths(found.into_iter().map(|(path, _)| path))
    };
    assert_eq!(
        listed(vec![native.clone()], &mut seen)[&pid][0].session_id,
        "native-session"
    );
    // The helper's heartbeat renamed over it while the directory was listed.
    let temporary = native.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec(&record).unwrap()).unwrap();
    fs::rename(&temporary, &native).unwrap();
    let missed = listed(Vec::new(), &mut seen);
    assert_eq!(missed[&pid].len(), 1);
    assert_eq!(missed[&pid][0].session_id, "native-session");
}
