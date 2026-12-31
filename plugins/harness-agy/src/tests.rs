//! Conformance and transcript tests for the Antigravity harness plugin.

use super::*;
use serde_json::json;
use std::collections::HashMap;
use vendetta_harness::{
    conformance,
    hooks::{Holder, holder},
};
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
                (
                    "antigravity",
                    b"/opt/homebrew/Caskroom/antigravity-cli/1.6.3,6436761342181376/antigravity\0--model\0gemini-4-neon-low\0",
                ),
                (
                    "antigravity",
                    b"/home/linuxbrew/.linuxbrew/Caskroom/antigravity-cli/1.6.3/antigravity\0",
                ),
            ],
            not_agents: &[
                ("agy", b"agy\0acp\0"),
                ("agy", b"agy\0remote-control\0start\0"),
                ("agy", b"agy\0--settings\0{}\0usage\0"),
                ("agy", b"agy\0mic-serve\0"),
                (
                    "antigravity",
                    b"/opt/homebrew/Caskroom/antigravity-cli/1.6.3/antigravity\0server\0run\0",
                ),
                // The desktop app.
                (
                    "Antigravity",
                    b"/Applications/Antigravity.app/Contents/MacOS/Antigravity\0",
                ),
                (
                    "antigravity",
                    b"/Applications/Antigravity.app/Contents/MacOS/antigravity\0",
                ),
                ("antigravity", b"/usr/share/antigravity/antigravity\0"),
                (
                    "antigravity",
                    b"/usr/share/antigravity/antigravity\0--type=renderer\0",
                ),
                (
                    "antigravity",
                    b"/usr/share/antigravity/antigravity\0/src/antigravity-cli\0",
                ),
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
    assert_eq!(holder(40, &tree, &Agy, &detect), Some(Holder::Agent(20)));
    assert_eq!(holder(10, &tree, &Agy, &detect), None);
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
    let mut reply = json!({"step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2026-12-28T09:00:00Z", "content": "done ![shot](/tmp/a.png)"});
    let message = Agy.parse_final(&reply, &context).unwrap().unwrap();
    assert_eq!(
        (message.id.as_str(), message.text.as_str()),
        ("agy-2026-12-28T09:00:00Z-3", "done ![shot](/tmp/a.png)")
    );
    // After a `/rewind` the numbers come again.
    reply["created_at"] = "2026-12-28T09:05:00Z".into();
    let again = Agy.parse_final(&reply, &context).unwrap().unwrap();
    assert_eq!(again.id, "agy-2026-12-28T09:05:00Z-3");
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

const LISTED: &str = "Fetching available models...\n\
    gemini-4-neon-high\tGemini Neon (High)\ngemini-4-neon-xhigh\tGemini Neon (XHigh)\n\
    gemini-4-neon-low\tGemini Neon (Low)\ngemini-4-carbon-medium\tGemini Carbon (Medium)\n\
    gemini-4-carbon-low\tGemini Carbon (Low)\n\
    gemini-pro-orchestrator-neon\tOrchestrator (Neon)\nbad id\tx\n";

#[test]
fn a_model_is_listed_once_with_the_efforts_it_has() {
    let models = models(LISTED);
    let listed: Vec<_> = models
        .iter()
        .map(|model| (&*model.id, &*model.name, model.efforts.clone().unwrap()))
        .collect();
    let efforts = |names: &[&str]| vendetta_harness::owned(names);
    assert_eq!(
        listed,
        [
            (
                "gemini-4-neon",
                "Gemini Neon",
                efforts(&["low", "high", "xhigh"])
            ),
            (
                "gemini-4-carbon",
                "Gemini Carbon",
                efforts(&["low", "medium"])
            ),
            // What its name ends in is no effort.
            (
                "gemini-pro-orchestrator-neon",
                "Orchestrator (Neon)",
                efforts(&[])
            ),
        ]
    );
}

#[test]
fn it_starts_on_its_own_model_at_that_models_effort() {
    let start = r#"{"command": {"data": {"id": "gemini-4-neon-high", "label": "Gemini Neon (High)", "effort": "high"}}}"#;
    let efforts = r#"{"gemini-4-neon": "medium", "gemini-4-carbon": "medium"}"#;
    let shown = |configured: &[&str], listed: &str, start: &str| {
        let request = DefaultsRequest {
            configured: vendetta_harness::owned(configured),
            ..DefaultsRequest::default()
        };
        let default = crate::start_default(&request, listed, start, efforts);
        let effort = default.effort_on(None).map(str::to_owned);
        assert!(default.effort_on(Some("gemini-4-carbon")).is_some());
        (default.model, default.name, effort)
    };
    let some = |model: &str, name: &str, effort: Option<&str>| {
        (
            Some(model.to_owned()),
            Some(name.to_owned()),
            effort.map(str::to_owned),
        )
    };
    let neon = |effort| some("gemini-4-neon", "Gemini Neon", Some(effort));
    assert_eq!(shown(&[], LISTED, start), neon("high"));
    // Not listed yet, it goes by the name `/model` gives.
    assert_eq!(shown(&[], "", start), neon("high"));
    assert_eq!(shown(&["--effort", "low"], LISTED, start), neon("low"));
    assert_eq!(
        shown(&["--model=gemini-4-carbon"], LISTED, start),
        some("gemini-4-carbon", "Gemini Carbon", Some("medium"))
    );
    assert_eq!(
        shown(&["--model=gemini-4-neon-xhigh"], LISTED, start),
        neon("xhigh")
    );
    // Beside an effort too, as without a terminal it starts.
    assert_eq!(
        shown(
            &["--model=gemini-4-neon-xhigh", "--effort=low"],
            LISTED,
            start
        ),
        neon("xhigh")
    );
    assert_eq!(
        shown(&["--model=gemini-pro-orchestrator-neon"], LISTED, start),
        some("gemini-pro-orchestrator-neon", "Orchestrator (Neon)", None)
    );
    assert_eq!(shown(&[], LISTED, ""), (None, None, None));
    // At a start it vouches for none of it, so what was shown is named.
    let starting = DefaultsRequest {
        configured: vec!["--model=gemini-4-neon-high".into()],
        starting: true,
        ..DefaultsRequest::default()
    };
    assert!(Agy.start_defaults(&starting).is_empty());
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
fn without_a_terminal_its_server_says_which_commands_it_takes() {
    let goal = vendetta_harness::wire::Reported {
        name: "goal".into(),
        description: "Go on until it is done".into(),
        source: "builtin".into(),
    };
    let (live, commands) = Agy.commands(Some(vec![goal]), false, "/w");
    assert!(live);
    let names: Vec<_> = commands.iter().map(|command| &*command.name).collect();
    assert_eq!(names, ["effort", "model", "goal"]);
    assert_eq!(commands[2].hint.as_deref(), Some("<goal>"));
}

#[test]
fn its_presence_lock_stands_for_the_transcript() {
    let data = Path::new("/h/.gemini/antigravity-cli");
    let transcript = Agy
        .open_transcript(&data.join(format!("presence/{ID}.lock")))
        .unwrap();
    assert_eq!(transcript, super::transcript(data, ID));
    assert_eq!(Agy.transcript_session(&transcript).as_deref(), Some(ID));
    assert_eq!(Agy.open_transcript(&transcript), Some(transcript.clone()));
    assert!(
        Agy.open_transcript(&data.join(format!("conversations/{ID}.db")))
            .is_none()
    );
    assert!(Agy.open_transcript(&data.join("presence/x.lock")).is_none());
    assert!(Agy.transcript_session(Path::new("/tmp/t.jsonl")).is_none());
}

/// agy never titles its pane: in tmux, its pane reads the host's name (no
/// title), and the title agy wrote into its index stands in.
#[test]
fn its_pane_reads_as_the_conversations_title() {
    let pane = Agy.declaration().pane_title;
    assert_eq!(
        pane.apply("", Some("Fix the release notes"), "shop", "/p/shop"),
        "Fix the release notes"
    );
    assert_eq!(pane.apply("agy", None, "shop", "/p/shop"), "agy");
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
    let state = vendetta_protocol_rt::state_directory();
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
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("harness-agy");
}

#[test]
fn a_model_and_an_effort_are_flags_of_their_own() {
    let listed = models(LISTED);
    let args = |model, effort| {
        crate::choice_arguments(model, effort, &listed, r#"{"gemini-4-neon": "high"}"#)
            .map_err(|error| error.to_string())
    };
    let flags = |names: &[&str]| Ok(vendetta_harness::owned(names));
    let neon = |effort: &str| {
        Ok(vec![
            "--model=gemini-4-neon".into(),
            format!("--effort={effort}"),
        ])
    };
    assert_eq!(args(Some("gemini-4-neon"), Some("low")), neon("low"));
    // Alone, it starts at its own effort.
    assert_eq!(args(Some("gemini-4-neon"), None), neon("high"));
    // An id that names its effort is that model at it, and at no other.
    assert_eq!(args(Some("gemini-4-neon-xhigh"), None), neon("xhigh"));
    assert_eq!(
        args(Some("gemini-4-neon-xhigh"), Some("low")),
        Err("The model names the effort xhigh, not low".into())
    );
    assert_eq!(args(None, Some("low")), flags(&["--effort=low"]));
    let orchestrator = Some("gemini-pro-orchestrator-neon");
    assert_eq!(
        args(orchestrator, None),
        flags(&["--model=gemini-pro-orchestrator-neon"])
    );
    // No pair goes to agy that it doesn't list.
    assert_eq!(
        args(orchestrator, Some("low")),
        Err("Orchestrator (Neon) takes no effort".into())
    );
    assert_eq!(
        args(Some("gemini-4-carbon"), Some("xhigh")),
        Err("Gemini Carbon's effort is one of low, medium".into())
    );
}

#[test]
fn transcript_entries_carry_the_time_agy_wrote_them() {
    // agy stamps a record `created_at`; a reply read as written at 0 is
    // stale at once, and a turn's end reached managers with no reply.
    let path = transcript(&index::data_dir(None).unwrap(), ID);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let state = vendetta_protocol_rt::state_directory();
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
            hidden: false,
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

/// A title agy writes into its index as a turn ends, while the agent holds
/// only its presence lock open: the answer names the index and its log,
/// whose change asks again, and the next ask has the title.
#[test]
fn a_title_agy_indexes_later_is_read_from_its_presence_lock() {
    use vendetta_harness::{Harness, served::Served, wire::TitleQuery};
    let data = index::data_dir(None).unwrap();
    let transcript = super::transcript(&data, ID);
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(
        &transcript,
        format!(
            "{}\n",
            json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE"})
        ),
    )
    .unwrap();
    let lock = data.join(format!("presence/{ID}.lock"));
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    std::fs::write(&lock, "").unwrap();
    let writer = index::fixture(&data);
    let workspaces = r#"["file:///tmp/project"]"#;
    index::write(&writer, ID, "", workspaces);
    let served = Served::new(&Agy);
    let query = [TitleQuery {
        session_id: ID.into(),
        path: Some(lock),
    }];
    let untitled = served.titles(&query).unwrap();
    assert!(untitled.titles.is_empty());
    assert_eq!(untitled.watch, index::files(&data));

    index::write(&writer, ID, "Fix the release notes", workspaces);
    let titled = served.titles(&query).unwrap();
    assert_eq!(
        titled.titles.get(ID).map(String::as_str),
        Some("Fix the release notes")
    );
    // Holding no lock, it is found by its id.
    let by_id = [TitleQuery {
        session_id: ID.into(),
        path: None,
    }];
    assert_eq!(served.titles(&by_id).unwrap(), titled);
}

/// History asks for an exited conversation's title by its transcript, not by
/// the presence lock a running agy holds: the index's title answers.
#[test]
fn an_exited_conversations_title_comes_from_the_index() {
    const EXITED: &str = "3f0c2a9e-5b1d-4e7a-9c62-0d8e4f1a7b35";
    let data = index::data_dir(None).unwrap();
    let logs = data.join(format!("brain/{EXITED}/.system_generated/logs"));
    std::fs::create_dir_all(&logs).unwrap();
    let input = json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
        "created_at": "2026-12-13T18:28:30Z", "content": "<USER_REQUEST>\nhi\n</USER_REQUEST>"});
    std::fs::write(logs.join(TRANSCRIPT), format!("{input}\n")).unwrap();
    let writer = index::fixture(&data);
    index::write(
        &writer,
        EXITED,
        "Fix the release notes",
        r#"["file:///home/u/projects/shop"]"#,
    );
    let served = vendetta_harness::served::Served::new(&Agy);
    let titles = vendetta_harness::Harness::titles(
        &served,
        &[vendetta_harness::wire::TitleQuery {
            session_id: EXITED.into(),
            path: Some(super::transcript(&data, EXITED)),
        }],
    )
    .unwrap();
    assert_eq!(
        titles.titles.get(EXITED).map(String::as_str),
        Some("Fix the release notes")
    );
    assert!(titles.watch.contains(&data.join(index::INDEX)));
    let found = vendetta_harness::served::find_session(&Agy, &Agy.session_roots(None), EXITED)
        .unwrap()
        .unwrap();
    assert_eq!(found.1, "/home/u/projects/shop");
}

#[test]
fn planner_responses_carry_thinking_and_interim_commentary_in_history_and_peek() {
    const CONV: &str = "4a1d8b7e-2c3f-4a9b-8e12-5f6a7b8c9d01";
    let path = transcript(&index::data_dir(None).unwrap(), CONV);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let state = vendetta_protocol_rt::state_directory();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join(format!("7-{CONV}.json")), r#"{"cwd": "/w/app"}"#).unwrap();
    let records = [
        json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
            "created_at": "2026-12-14T14:00:00Z", "content": "<USER_REQUEST>\nCheck it\n</USER_REQUEST>"}),
        json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-12-14T14:00:03Z", "model": "gemini-4-hydrogen-high",
            "thinking": " Plan it ", "content": "Let me look",
            "tool_calls": [{"name": "run_command", "args": {"CommandLine": "PRIVATE_CMD"}}]}),
        json!({"step_index": 2, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-12-14T14:00:05Z", "model": "gemini-4-hydrogen-high",
            "thinking": "Only tools here",
            "tool_calls": [{"name": "read_file", "args": {"Path": "/w/app/PRIVATE_PATH"}}]}),
        // One tool step stopped, and the agent goes on.
        json!({"step_index": 2, "source": "MODEL", "type": "GENERIC", "status": "CANCELED",
            "created_at": "2026-12-14T14:00:06Z"}),
        json!({"step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-12-14T14:00:08Z", "model": "gemini-4-hydrogen-high",
            "thinking": "Wrap up", "content": "Done"}),
        json!({"step_index": 4, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "CANCELED",
            "created_at": "2026-12-14T14:00:10Z", "thinking": "Canceled thought",
            "content": "Canceled commentary", "tool_calls": [{"name": "run_command", "args": {"CommandLine": "x"}}]}),
        json!({"step_index": 5, "source": "MODEL", "type": "GENERIC", "status": "CANCELED",
            "created_at": "2026-12-14T14:00:10Z"}),
    ];
    let text: String = records.iter().map(|record| format!("{record}\n")).collect();
    std::fs::write(&path, text).unwrap();

    let harness = vendetta_harness::testing::harness(&Agy);
    let read = |reasoning, hidden| {
        vendetta_harness::testing::history_of(
            harness,
            CONV,
            Some(&path),
            20,
            vendetta_harness::wire::HistoryContent {
                responses: true,
                reasoning,
                hidden,
            },
        )
        .unwrap()
        .unwrap()
    };
    let shown = |entries: &[vendetta_harness::wire::HistoryEntry]| {
        entries
            .iter()
            .map(|entry| (entry.response, entry.thinking, entry.text.clone()))
            .collect::<Vec<_>>()
    };

    let without = read(false, false);
    assert_eq!(
        shown(&without),
        [
            (false, false, "Check it".into()),
            (true, false, "Let me look".into()),
            (false, false, "Done".into()),
        ]
    );

    let with = read(true, false);
    assert_eq!(
        shown(&with),
        [
            (false, false, "Check it".into()),
            (true, true, "Plan it".into()),
            (true, false, "Let me look".into()),
            (true, true, "Only tools here".into()),
            (true, true, "Wrap up".into()),
            (false, false, "Done".into()),
        ]
    );
    assert!(with.iter().all(|entry| !entry.text.contains("PRIVATE_")));
    // Where the owner stopped it, not where one tool step was.
    let hidden = read(false, true);
    let marks: Vec<bool> = hidden.iter().map(|entry| entry.interrupted).collect();
    assert_eq!(marks, [false, false, false, true]);
    assert!(hidden[3].text.is_empty());
    assert!(with[1].key < with[2].key);
    assert!(with[4].key < with[5].key);

    let peeked = harness
        .peek(&vendetta_harness::wire::SessionRef {
            session_id: CONV.into(),
            hint: Some(path),
        })
        .unwrap()
        .unwrap();
    assert!(peeked.messages.iter().all(|entry| !entry.thinking));
}

#[test]
fn live_progress_reads_agy_thinking_commentary_and_tool_calls() {
    use std::io::Write;
    const CONV: &str = "5b2e9c8f-3d4a-4b0c-9f23-6a7b8c9d0e12";
    let path = transcript(&index::data_dir(None).unwrap(), CONV);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let state = vendetta_protocol_rt::state_directory();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join(format!("7-{CONV}.json")), r#"{"cwd": "/w/app"}"#).unwrap();
    let harness = vendetta_harness::testing::harness(&Agy);

    for (commentary, reasoning, separate_responses) in [
        (true, true, true),
        (true, true, false),
        (false, false, true),
    ] {
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(
            file,
            "{}",
            json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
                "created_at": "2026-12-14T14:05:00Z", "content": "<USER_REQUEST>\nInspect\n</USER_REQUEST>"})
        )
        .unwrap();
        let selected = vendetta_protocol::ProgressContent {
            commentary,
            reasoning,
            tool_calls: true,
            separate_responses,
            edits: false,
        };
        let base = vendetta_harness::testing::read_progress(
            harness,
            CONV,
            "c",
            Some(&path),
            None,
            true,
            selected,
        )
        .unwrap();
        assert!(base.text.is_empty());
        assert_eq!(base.turn_id.as_deref(), Some("step-0"));

        writeln!(
            file,
            "{}",
            json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-14T14:05:03Z", "model": "gemini-4-hydrogen-high",
                "thinking": "Checking source files", "content": "Looking at lib.rs now.",
                "tool_calls": [{"name": "read_file", "args": {"Path": "/w/app/src/lib.rs"}}]})
        )
        .unwrap();
        let step1 = vendetta_harness::testing::read_progress(
            harness,
            CONV,
            "c",
            Some(&path),
            Some(&base.cursor),
            false,
            selected,
        )
        .unwrap();
        assert_eq!(
            step1.text.contains("Checking source files"),
            reasoning,
            "reasoning={reasoning}: {}",
            step1.text
        );
        if reasoning && separate_responses {
            assert!(step1.text.contains(vendetta_protocol::THINKING));
        } else if reasoning {
            assert!(step1.text.contains("> Checking source files"));
        }
        assert_eq!(
            step1.text.contains("Looking at lib.rs now."),
            commentary,
            "commentary={commentary}: {}",
            step1.text
        );
        assert!(step1.text.contains("Read_file(/w/app/src/lib.rs)"));

        writeln!(
            file,
            "{}",
            json!({"step_index": 2, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-14T14:05:06Z", "model": "gemini-4-hydrogen-high",
                "thinking": "Ready to answer", "content": "Final answer, not commentary"})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-12-14T14:05:08Z", "thinking": "Stray after close",
                "content": "Stray", "tool_calls": [{"name": "run_command", "args": {"CommandLine": "ls"}}]})
        )
        .unwrap();
        let closed = vendetta_harness::testing::read_progress(
            harness,
            CONV,
            "c",
            Some(&path),
            Some(&step1.cursor),
            false,
            selected,
        )
        .unwrap();
        assert_eq!(closed.text.contains("Ready to answer"), reasoning);
        assert!(!closed.text.contains("Final answer, not commentary"));
        assert!(!closed.text.contains("Stray"));
    }
}

#[test]
fn the_real_edit_and_write_tools_are_edit_calls() {
    let record = json!({"step_index": 5, "type": "PLANNER_RESPONSE", "tool_calls": [
        {"name": "edit_file", "args": {"Path": "/w/a.rs", "Target": "x", "Replacement": "y"}},
        {"name": "edit_file", "args": {"Path": "/w/b.rs", "Edits": [
            {"Target": "1", "Replacement": "2"}]}},
        {"name": "write_file", "args": {"Path": "/w/c.rs", "Content": "hi", "Overwrite": true}},
        {"name": "read_file", "args": {"Path": "/w/d.rs"}}]});
    let calls = Agy.edit_calls(&record);
    assert_eq!(
        calls.iter().map(|call| call.index).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(calls[0].id.as_deref(), Some("agy--5-0"));
    assert!(calls.iter().all(|call| !call.confirmed));
}

#[test]
fn agy_calls_get_made_up_ids_and_record_no_results() {
    let record = json!({"step_index": 7, "created_at": "2026-12-28T01:05:32Z",
        "type": "PLANNER_RESPONSE", "tool_calls": [
        {"name": "run_command", "args": {"CommandLine": "ls"}},
        {"name": "read_file", "args": {"Path": "/w/a.rs"}}]});
    assert_eq!(
        Agy.call_ids(&record),
        [
            Some("agy-2026-12-28T01:05:32Z-7-0".to_owned()),
            Some("agy-2026-12-28T01:05:32Z-7-1".to_owned())
        ]
    );
    assert!(!Agy.records_results());
}

mod jobs;
mod log;

mod tools {
    use super::*;
    use vendetta_harness::{
        Plugin,
        conformance::{ToolsExpect, tools},
        wire::{ImportRequest, Imported, RegisterRequest, Registered},
    };

    /// agy, its links and skill folders in a temporary `.gemini` home.
    struct InTemp {
        gemini: std::path::PathBuf,
    }

    impl InTemp {
        fn plugin(&self) -> std::path::PathBuf {
            self.gemini.join("config/plugins/vendetta")
        }
    }

    impl Plugin for InTemp {
        fn id(&self) -> &'static str {
            "agy"
        }
        fn declaration(&self) -> vendetta_protocol::Declaration {
            Agy.declaration()
        }
        fn tools_register(&self, request: &RegisterRequest) -> anyhow::Result<Registered> {
            let plugin = self.plugin();
            crate::install::register_in(&plugin, &request.dir, request.gone)?;
            Ok(crate::registered(request, plugin, &self.gemini))
        }
        fn tools_import(&self, request: &ImportRequest) -> anyhow::Result<Imported> {
            crate::install::import(&self.gemini, request)
        }
    }

    fn write_skill(root: &std::path::Path, name: &str, body: &str) {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {name} skill\n---\n{body}\n"),
        )
        .unwrap();
    }

    #[test]
    fn it_satisfies_the_tools_calls() {
        let directory = tempfile::tempdir().unwrap();
        let gemini = directory.path().join(".gemini");
        write_skill(&gemini.join("config/skills"), "alpha", "from config");
        write_skill(&gemini.join("skills"), "impeccable", "from gemini skills");
        let folder = directory.path().join("state/tools/host/shared");
        std::fs::create_dir_all(&folder).unwrap();
        tools(
            Box::leak(Box::new(InTemp { gemini })),
            &folder,
            &ToolsExpect {
                skills: &["alpha", "impeccable"],
                ..ToolsExpect::default()
            },
        );
    }

    #[test]
    fn register_reports_skill_clashes_from_both_gemini_folders() {
        let directory = tempfile::tempdir().unwrap();
        let gemini = directory.path().join(".gemini");
        write_skill(&gemini.join("config/skills"), "alpha", "own config");
        write_skill(&gemini.join("skills"), "impeccable", "own gemini");
        write_skill(&gemini.join("config/skills"), "both", "own config");
        write_skill(&gemini.join("skills"), "both", "own gemini");

        let shared = directory.path().join("state/tools/host/shared");
        for name in ["alpha", "impeccable", "both", "clean"] {
            write_skill(&shared.join("skills"), name, "shared");
        }
        let harness = InTemp {
            gemini: gemini.clone(),
        };
        let done = harness
            .tools_register(&RegisterRequest {
                target: "host".into(),
                dir: shared.clone(),
                gone: false,
            })
            .unwrap();
        let names: Vec<&str> = done.clashes.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["alpha", "both", "impeccable"]);

        let removed = harness
            .tools_register(&RegisterRequest {
                target: "host".into(),
                dir: shared,
                gone: true,
            })
            .unwrap();
        assert!(removed.clashes.is_empty());
    }

    #[test]
    fn remove_only_deletes_listed_paths_across_gemini_folders() {
        let directory = tempfile::tempdir().unwrap();
        let gemini = directory.path().join(".gemini");
        write_skill(&gemini.join("config/skills"), "impeccable", "config copy");
        write_skill(&gemini.join("skills"), "impeccable", "gemini copy");

        let listed_path = gemini.join("skills/impeccable");
        let Imported::Done(done) = crate::install::import(
            &gemini,
            &ImportRequest::Remove {
                skills: vec!["impeccable".into()],
                servers: Vec::new(),
                paths: vec![listed_path.clone()],
            },
        )
        .unwrap() else {
            panic!("expected Done");
        };
        assert_eq!(done.removed.skills, ["impeccable"]);
        assert!(!listed_path.exists());
        assert!(gemini.join("config/skills/impeccable").is_dir());
        assert_eq!(done.skipped.len(), 1);
        assert_eq!(done.skipped[0].name, "impeccable");
    }
}

#[test]
fn a_tests_own_home_holds_agys_tools_plugin_and_not_its_hooks() {
    // SAFETY: nextest runs each test in its own process.
    unsafe { std::env::set_var("VENDETTA_TEST_HARNESS_HOME", "/t/home") };
    assert_eq!(
        crate::install::tools_plugin_dir().unwrap(),
        std::path::PathBuf::from("/t/home/.gemini/config/plugins/vendetta")
    );
    assert_ne!(
        crate::install::plugin_dir().unwrap(),
        crate::install::tools_plugin_dir().unwrap()
    );
}

/// The texts of the last `limit` history entries of a conversation with `records`, each a source,
/// type, status and content; a record's place is its step.
fn history_texts(
    conversation: &str,
    records: &[(&str, &str, &str, String)],
    limit: usize,
    hidden: bool,
) -> Vec<String> {
    let entries = history_entries(conversation, records, limit, hidden).into_iter();
    entries.map(|entry| entry.text).collect()
}

fn history_entries(
    conversation: &str,
    records: &[(&str, &str, &str, String)],
    limit: usize,
    hidden: bool,
) -> Vec<vendetta_harness::wire::HistoryEntry> {
    let path = transcript(&index::data_dir(None).unwrap(), conversation);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let state = vendetta_protocol_rt::state_directory();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(
        state.join(format!("7-{conversation}.json")),
        r#"{"cwd": "/w/app"}"#,
    )
    .unwrap();
    let lines = records
        .iter()
        .enumerate()
        .map(|(step, (source, kind, status, content))| {
            let record = json!({"step_index": step, "source": source, "type": kind,
                "status": status, "created_at": "2026-12-14T14:00:00Z", "content": content});
            format!("{record}\n")
        });
    std::fs::write(&path, lines.collect::<String>()).unwrap();
    let harness = vendetta_harness::testing::harness(&Agy);
    let content = vendetta_harness::wire::HistoryContent {
        responses: false,
        reasoning: false,
        hidden,
    };
    vendetta_harness::testing::history_of(harness, conversation, Some(&path), limit, content)
        .unwrap()
        .unwrap()
}

#[test]
fn a_prompt_after_what_agy_goes_on_with_joins_it_and_one_after_a_hooks_note_does_not() {
    const CONV: &str = "4a1d8b7e-2c3f-4a9b-8e12-5f6a7b8c9d79";
    let started = || {
        let text = format!(
            "Created At: 2026-12-14T13:52:14+02:00\nTool is running as a background task with task id: {CONV}/task-1\nLog:"
        );
        ("MODEL", "GENERIC", "RUNNING", text)
    };
    let told = |content: &str| ("SYSTEM", "SYSTEM_MESSAGE", "DONE", content.to_owned());
    let ended = |step: u32| {
        told(&format!(
            "[Message] timestamp=2026-12-14T11:52:55Z sender={CONV}/task-{step} content=Task id \"{CONV}/task-{step}\" finished"
        ))
    };
    let note = "The following system message was injected by a PreInvocation hook:\nPRIVATE";
    for (then, joins) in [
        (ended(1), true),
        (ended(900), true),
        (told("Stop hook blocked termination: go on"), true),
        (
            told("[Message] timestamp=2026-12-14T11:52:55Z sender=another content=PRIVATE_MAIL"),
            true,
        ),
        (told(note), false),
    ] {
        let turn = [
            asks("one"),
            started(),
            replies("Done"),
            then.clone(),
            asks("two"),
        ];
        let entries = history_entries(CONV, &turn, 20, true).into_iter();
        let joined = entries.filter(|entry| entry.joined);
        let joined: Vec<_> = joined.map(|entry| entry.text).collect();
        assert_eq!(joined, if joins { vec!["two"] } else { vec![] }, "{then:?}");
    }
}

fn asks(text: &str) -> (&'static str, &'static str, &'static str, String) {
    let text = format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>");
    ("USER_EXPLICIT", "USER_INPUT", "DONE", text)
}

fn replies(text: &str) -> (&'static str, &'static str, &'static str, String) {
    ("MODEL", "PLANNER_RESPONSE", "DONE", text.into())
}

#[test]
fn history_gives_as_many_entries_as_asked_for_past_stopped_steps() {
    const CONV: &str = "4a1d8b7e-2c3f-4a9b-8e12-5f6a7b8c9d77";
    let mut records = Vec::new();
    for n in 0..10 {
        records.extend([asks(&format!("p{n}")), replies(&format!("r{n}"))]);
    }
    records.push(asks("last"));
    records.extend(std::iter::repeat_n(
        ("MODEL", "GENERIC", "CANCELED", String::new()),
        3,
    ));
    records.push(replies("answer"));
    for hidden in [false, true] {
        assert_eq!(
            history_texts(CONV, &records, 8, hidden),
            ["p7", "r7", "p8", "r8", "p9", "r9", "last", "answer"]
        );
    }
}

#[test]
fn a_system_message_opens_a_turn_unless_it_ends_a_task_of_the_same_one() {
    const CONV: &str = "4a1d8b7e-2c3f-4a9b-8e12-5f6a7b8c9d78";
    let started = |step: u32| {
        let text = format!(
            "Created At: 2026-12-14T13:52:14+02:00\nTool is running as a background task with task id: {CONV}/task-{step}\nLog:"
        );
        ("MODEL", "GENERIC", "RUNNING", text)
    };
    let told = |content: &str| ("SYSTEM", "SYSTEM_MESSAGE", "DONE", content.to_owned());
    let ended = |step: u32| {
        told(&format!(
            "[Message] timestamp=2026-12-14T11:52:55Z sender={CONV}/task-{step} content=Task id \"{CONV}/task-{step}\" finished"
        ))
    };
    let failed = || ("SYSTEM", "ERROR_MESSAGE", "DONE", String::new());
    let canceled = || ("MODEL", "GENERIC", "CANCELED", String::new());
    let records = [
        asks("Run it"),
        started(1),
        replies("Started"),
        ended(1),
        replies("Finished"),
        // One of an earlier turn, and another agent's message.
        ended(900),
        replies("PRIVATE_TASK"),
        told("[Message] timestamp=2026-12-14T11:52:55Z sender=another content=PRIVATE_MAIL"),
        replies("PRIVATE_REPLY"),
        // Another's task, before any work on the prompt.
        asks("And this"),
        ended(901),
        replies("Not yet"),
        told("Stop hook blocked termination: go on"),
        replies("Whole"),
        // A step stopped, one of the turn's own tasks ending with it.
        asks("Stop it"),
        started(2),
        canceled(),
        ended(2),
        replies("Stopped it"),
        // Another agent's message, after a stop that may have been the owner's.
        asks("And that"),
        canceled(),
        told("[Message] timestamp=2026-12-14T11:52:55Z sender=another content=PRIVATE_MAIL"),
        replies("PRIVATE_REPLY"),
        // A request tried again, and one given up.
        asks("Go on"),
        failed(),
        replies("Went on"),
        asks("Once more"),
        failed(),
        told("[Message] timestamp=2026-12-14T11:52:55Z sender=another content=PRIVATE_MAIL"),
        replies("PRIVATE_REPLY"),
    ];
    assert_eq!(
        history_texts(CONV, &records, 30, true),
        [
            "Run it",
            "Started",
            "Finished",
            "",
            "PRIVATE_TASK",
            "",
            "PRIVATE_REPLY",
            "And this",
            "Not yet",
            "Whole",
            "Stop it",
            "Stopped it",
            "And that",
            "",
            "PRIVATE_REPLY",
            "Go on",
            "Went on",
            "Once more",
            "",
            "",
            "PRIVATE_REPLY"
        ]
    );
}
