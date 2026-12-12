use super::*;
use serde_json::json;
use std::collections::HashMap;
use vendetta_harness::{conformance, hooks::ancestor};
use vendetta_protocol::State;

const ID: &str = "8450c25d-669c-4a04-9749-d85544c1b90c";

#[test]
fn it_conforms() {
    conformance::run(
        &Agy,
        &conformance::Fixtures {
            agents: &[
                ("agy", b"agy\0"),
                (
                    "agy",
                    b"agy\0--model\0gemini-4-hydrogen-low\0--effort=high\0",
                ),
                ("agy", b"agy\0--conversation\0usage\0"),
                ("agy", b"agy\0--dangerously-skip-permissions\0"),
            ],
            not_agents: &[
                ("agy", b"agy\0acp\0"),
                ("agy", b"agy\0remote-control\0start\0"),
                ("agy", b"agy\0--settings\0{}\0usage\0"),
                ("agy", b"agy\0mic-serve\0"),
                ("bash", b"bash\0agy\0"),
                ("node", b"node\0agy\0"),
            ],
            hook_events: &[
                ("SessionStart", json!({}), Some(State::Idle)),
                (
                    "PreInvocation",
                    json!({"invocationNum": 0}),
                    Some(State::Running),
                ),
                (
                    "PreToolUse",
                    json!({"toolCall": {"name": "ask_question"}}),
                    Some(State::Input),
                ),
                (
                    "Stop",
                    json!({"terminationReason": "NO_TOOL_CALL", "fullyIdle": true}),
                    Some(State::Input),
                ),
                ("Future", json!({}), None),
            ],
            pane_titles: &[("  A task  ", Some("Named"), "app", "/w/app", "A task")],
        },
    );
}

#[test]
fn its_hook_is_found_on_its_own_branch_of_the_process_tree() {
    let tree = HashMap::from([
        (10, (1, "codex".into())),
        (20, (10, "agy".into())),
        (30, (20, "sh".into())),
        (40, (30, "vendetta-harness-agy".into())),
        (50, (10, "agy".into())),
    ]);
    let detect = Agy.declaration().detect;
    assert_eq!(ancestor(40, &tree, &Agy, &detect), Some(20));
    assert_eq!(ancestor(10, &tree, &Agy, &detect), None);
}

#[test]
fn conversations_are_uuids_at_their_own_path() {
    assert!(valid_id(ID));
    assert!(!valid_id("../8450c25d-669c-4a04-9749-d85544c1b90"));
    assert!(!valid_id("session"));
    let path = PathBuf::from(format!(
        "/h/.gemini/antigravity-cli/brain/{ID}/.system_generated/logs/transcript_full.jsonl"
    ));
    assert!(Agy.accepts_session_path(&path, ID));
    assert!(!Agy.accepts_session_path(&path, "11111111-669c-4a04-9749-d85544c1b90c"));
    let layout = Agy.session_layout(ID).unwrap();
    assert!(layout.matches_file(TRANSCRIPT));
    assert!(!layout.matches_file("transcript.jsonl"));
    assert_eq!(
        Agy.resume_arguments(&ResumeTarget {
            session_id: ID,
            session_file: "",
            cwd: "/w"
        })
        .unwrap(),
        ["--conversation", ID]
    );
    assert_eq!(
        Agy.effort_argument("xhigh").as_deref(),
        Some("--effort=xhigh")
    );
    assert_eq!(
        Agy.model_argument("gemini-4-hydrogen-low"),
        "--model=gemini-4-hydrogen-low"
    );
}

#[test]
fn the_owners_request_is_what_they_typed() {
    let input = json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
        "content": "<USER_REQUEST>\nRun it\nthen say done\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: now.\n</ADDITIONAL_METADATA>"});
    assert!(Agy.is_user_input(&input));
    assert_eq!(
        Agy.user_text(&input).as_deref(),
        Some("Run it\nthen say done")
    );
    assert_eq!(
        Agy.history_text(&input).as_deref(),
        Some("Run it\nthen say done")
    );
    assert!(matches!(Agy.turn_event(&input, 0), TurnEvent::Opened(id) if id == "step-0"));
    let system = json!({"type": "SYSTEM_MESSAGE", "source": "SYSTEM_SDK", "content": "x"});
    assert!(!Agy.is_user_input(&system));
    assert_eq!(request("plain"), "plain");
}

#[test]
fn a_reply_without_tool_calls_is_final() {
    let context = ParseContext {
        line_start: 0,
        line_hash: 1,
        blob_root: None,
        text_end: 0,
    };
    let reply = json!({"step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "content": "done ![shot](/tmp/a.png)"});
    let message = Agy.parse_final(&reply, &context).unwrap().unwrap();
    assert_eq!(
        (message.id.as_str(), message.text.as_str()),
        ("agy-step-3", "done ![shot](/tmp/a.png)")
    );
    assert!(matches!(Agy.turn_event(&reply, 0), TurnEvent::Closed));
    let commentary = json!({"type": "PLANNER_RESPONSE", "status": "DONE", "content": "Let me look",
        "tool_calls": [{"name": "run_command", "args": {"CommandLine": "ls"}}]});
    assert!(!Agy.is_final_record(&commentary));
    assert!(Agy.parse_final(&commentary, &context).unwrap().is_none());
    assert_eq!(Agy.calls(&commentary)[0].1, "run_command");
    let calls_only =
        json!({"type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "x"}]});
    assert!(!Agy.is_final_record(&calls_only));
}

#[test]
fn a_stop_hooks_links_notice_sends_the_final_back() {
    let block = json!({"type": "SYSTEM_MESSAGE", "source": "SYSTEM", "content":
        format!("The following is a <SYSTEM_MESSAGE>...\n<SYSTEM_MESSAGE>\nStop hook blocked termination: {}\n- vendetta://x: gone", vendetta_harness::native::LINKS_NOTICE)});
    assert!(Agy.is_links_continuation(&block));
    let start = json!({"type": "SYSTEM_MESSAGE", "content": "The following system message was injected by a SessionStart hook:\nnote"});
    assert!(!Agy.is_links_continuation(&start));
}

#[test]
fn models_are_its_listed_ids_and_names() {
    let text = "Fetching available models...\ngemini-4-hydrogen-high\tGemini 4 Hydrogen (High)\ngemini-4-hydrogen-low\tGemini 4 Hydrogen (Low)\nbad id\tx\n";
    let models = models(text);
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "gemini-4-hydrogen-high");
    assert_eq!(models[1].name, "Gemini 4 Hydrogen (Low)");
}

#[test]
fn its_commands_are_typed_built_ins() {
    let (live, commands) = Agy.commands(None, true, "/w");
    assert!(!live);
    assert!(commands.iter().any(|command| command.name == "model"));
    assert!(
        !commands
            .iter()
            .any(|command| command.name == "config" || command.name == "clear")
    );
    assert!(Agy.commands(None, false, "/w").1.is_empty());
}

#[test]
fn its_open_database_stands_for_the_transcript() {
    let data = Path::new("/h/.gemini/antigravity-cli");
    let transcript = Agy
        .open_transcript(&data.join(format!("conversations/{ID}.db")))
        .unwrap();
    assert_eq!(transcript, super::transcript(data, ID));
    assert_eq!(Agy.transcript_session(&transcript).as_deref(), Some(ID));
    assert!(
        Agy.open_transcript(&data.join(format!("conversations/{ID}.db-wal")))
            .is_none()
    );
    assert!(
        Agy.open_transcript(&data.join("conversations/x.db"))
            .is_none()
    );
    assert!(Agy.transcript_session(Path::new("/tmp/t.jsonl")).is_none());
}

#[test]
fn a_running_conversations_folder_comes_from_its_hook_records() {
    let dir = tempfile::tempdir().unwrap();
    assert!(hooked_cwd(dir.path(), ID).is_none());
    std::fs::write(
        dir.path().join(format!("7-{ID}.json")),
        r#"{"cwd": "/w/app"}"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("7-other.json"), r#"{"cwd": "/elsewhere"}"#).unwrap();
    assert_eq!(hooked_cwd(dir.path(), ID).as_deref(), Some("/w/app"));
}

#[test]
fn a_running_conversation_not_yet_indexed_is_found() {
    let data = index::data_dir(None).unwrap();
    let logs = data.join(format!("brain/{ID}/.system_generated/logs"));
    std::fs::create_dir_all(&logs).unwrap();
    let input = json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
        "created_at": "2026-12-08T20:03:04Z", "content": "<USER_REQUEST>\nhi\n</USER_REQUEST>"});
    std::fs::write(logs.join(TRANSCRIPT), format!("{input}\n")).unwrap();
    let state = vendetta_protocol::state_directory();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join(format!("7-{ID}.json")), r#"{"cwd": "/w/app"}"#).unwrap();
    let found = vendetta_harness::served::find_session(&Agy, &Agy.session_roots(None), ID).unwrap();
    assert_eq!(
        found,
        Some((
            std::fs::canonicalize(logs.join(TRANSCRIPT)).unwrap(),
            "/w/app".into()
        ))
    );
}

#[test]
fn settings_schema_is_current() {
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
        "harness-agy",
        env!("CARGO_MANIFEST_DIR"),
    );
}

#[test]
fn a_model_naming_its_effort_takes_no_effort_flag() {
    let listed = |id: &str| ["gemini-4-neon-medium", "gemini-4-neon-high"].contains(&id);
    let args = |model, effort| crate::choice_arguments(model, effort, listed);
    // The effort picks the listed id at that effort.
    assert_eq!(
        args(Some("gemini-4-neon-medium"), Some("high")),
        ["--model=gemini-4-neon-high"]
    );
    // One not listed keeps the model asked for, still without --effort.
    assert_eq!(
        args(Some("gemini-4-neon-medium"), Some("max")),
        ["--model=gemini-4-neon-medium"]
    );
    assert_eq!(
        args(Some("gemini-4-neon-medium"), None),
        ["--model=gemini-4-neon-medium"]
    );
    // A model whose id names no effort takes the flag.
    assert_eq!(
        args(Some("gemini-pro-orchestrator"), Some("high")),
        ["--model=gemini-pro-orchestrator", "--effort=high"]
    );
    assert_eq!(args(None, Some("low")), ["--effort=low"]);
}

#[test]
fn transcript_entries_carry_the_time_agy_wrote_them() {
    // agy stamps a record `created_at`; a reply read as written at 0 is
    // stale at once, and a turn's end reached managers with no reply.
    let path = transcript(&index::data_dir(None).unwrap(), ID);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let state = vendetta_protocol::state_directory();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join(format!("7-{ID}.json")), r#"{"cwd": "/w/app"}"#).unwrap();
    let input = json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
        "created_at": "2026-12-08T20:03:04Z", "content": "<USER_REQUEST>\nhi\n</USER_REQUEST>"});
    let reply = json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2026-12-08T20:03:09Z", "content": "Done."});
    std::fs::write(&path, format!("{input}\n{reply}\n")).unwrap();
    let entries = vendetta_harness::testing::history_of(
        vendetta_harness::testing::harness(&Agy),
        ID,
        Some(&path),
        10,
        vendetta_harness::wire::HistoryContent {
            responses: false,
            reasoning: false,
        },
    )
    .unwrap()
    .unwrap();
    let times: Vec<_> = entries
        .iter()
        .map(|entry| (entry.owner, entry.ts_ms))
        .collect();
    assert_eq!(times, [(true, 1796760184000), (false, 1796760189000)]);
}
