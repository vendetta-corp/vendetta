//! Conformance and transcript tests for the OpenCode harness plugin.

use super::*;
use std::fs;

#[test]
fn it_conforms() {
    use vendetta_harness::conformance::{Fixtures, run};
    run(
        &OpenCode,
        &Fixtures {
            agents: &[
                ("opencode", b"opencode\0"),
                ("opencode", b"opencode\0--session\0ses_1\0"),
            ],
            not_agents: &[
                ("node", b"node\0opencode\0"),
                ("bash", b"bash\0-c\0opencode\0"),
                // The background server its terminals share.
                ("opencode", b"opencode\0serve\0--service\0"),
            ],
            pane_titles: &[(
                "  OC | OpenCode session  ",
                Some("Named"),
                "app",
                "/w/app",
                "OpenCode session",
            )],
            ..Default::default()
        },
    );
}

#[test]
fn its_status_comes_from_its_plugin() {
    assert_eq!(OpenCode.declaration().status_source, "plugin");
}

#[test]
fn resumes_by_session() {
    let target = ResumeTarget {
        session_id: "ses_1",
        session_file: "",
        cwd: "/",
    };
    assert_eq!(
        OpenCode.resume_arguments(&target).unwrap(),
        ["--session", "ses_1"]
    );
}

#[test]
fn install_writes_both_parts_beside_what_they_load() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    let install = || {
        vendetta_harness::install::install(
            "OpenCode",
            None,
            Some(extension_in(&plugins)),
            Path::new("/unused/vendetta-harness-opencode"),
        )
        .unwrap()
    };
    install();
    for (name, contents) in [
        ("vendetta.ts", include_str!("../integrations/opencode.ts")),
        (
            "vendetta/tui.ts",
            include_str!("../integrations/vendetta/tui.ts"),
        ),
        (
            ".vendetta/reporter.ts",
            include_str!("../integrations/.vendetta/reporter.ts"),
        ),
        (
            ".vendetta/transcript.ts",
            include_str!("../integrations/.vendetta/transcript.ts"),
        ),
        (
            ".vendetta/interactive.ts",
            include_str!("../../../crates/harness/integrations/interactive.ts"),
        ),
    ] {
        assert_eq!(
            fs::read_to_string(plugins.join(name)).unwrap(),
            contents,
            "{name}"
        );
    }
    install();
    assert_eq!(fs::read_dir(&plugins).unwrap().count(), 3);
}

#[test]
fn a_sandbox_launch_allows_everything() {
    use vendetta_harness::{Harness, wire::LaunchRequest};
    let served = vendetta_harness::served::Served::new(&OpenCode);
    let unattended = served
        .launch(&LaunchRequest {
            unattended: true,
            ..LaunchRequest::default()
        })
        .unwrap();
    assert_eq!(unattended.arguments, ["--auto"]);
    assert!(unattended.environment.is_empty());
}

#[test]
fn settings_schema_is_current() {
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("harness-opencode");
}

mod transcripts {
    use super::*;
    use serde_json::json;
    use vendetta_harness::Harness;
    use vendetta_harness::{
        served::Served,
        testing,
        wire::{
            Asks, Decided, DecidedBy, HistoryContent, LogRecord, LogSaid, SaidSince, SessionRef,
        },
    };

    /// What the plugin wrote of a conversation with each kind of message (`tests/opencode.test.ts`).
    const WRITTEN: &str = include_str!("../../../tests/fixtures/opencode_transcript.jsonl");

    /// A state folder of its own with that conversation in it; its transcript.
    fn written(instance: &std::sync::Arc<vendetta_instance::Instance>) -> PathBuf {
        let _entered = instance.enter();
        let path = transcript::root().join("ses_a.jsonl");
        fs::create_dir_all(path.with_extension("")).unwrap();
        fs::write(&path, WRITTEN).unwrap();
        path
    }

    fn said(records: &[LogRecord]) -> Vec<(&str, u32, String)> {
        let said = records.iter().map(|record| {
            let words = match &record.said {
                LogSaid::Prompt { text, command, .. } if *command => format!("command {text}"),
                LogSaid::Prompt { text, .. } => format!("prompt {text}"),
                LogSaid::Reply {
                    text,
                    interim,
                    error,
                    ..
                } => match (interim, error) {
                    (true, _) => format!("interim {text}"),
                    (_, true) => format!("error {text}"),
                    _ => format!("reply {text}"),
                },
                LogSaid::Thinking { text } => format!("thinking {text}"),
                LogSaid::Call { name, .. } => format!("call {name}"),
                LogSaid::Result {
                    call,
                    failed,
                    answer,
                    decided,
                } => {
                    let answer = answer.as_deref().unwrap_or("-");
                    format!("result {call} {failed} {answer} {}", decided.is_some())
                }
                LogSaid::Notice { what, .. } => format!("{what:?}"),
            };
            (record.source.as_str(), record.part, words)
        });
        said.collect()
    }

    #[test]
    fn the_log_gets_each_kind_of_message_once_and_in_order() {
        let instance = vendetta_instance::Instance::new("opencode-log");
        let path = written(&instance);
        let _entered = instance.enter();
        let part = testing::log_of(&OpenCode, "ses_a", &path).unwrap();
        let expected = [
            ("msg_1", 0, "prompt <b>go</b>"),
            ("msg_2", 0, "thinking hm"),
            ("msg_2", 1, "interim Looking."),
            ("msg_2:call_1", 0, "call shell"),
            ("msg_2:call_1:end", 0, "result msg_2:call_1 false - false"),
            ("msg_3", 0, "command !pwd"),
            ("msg_4:call_1", 0, "call question"),
            ("msg_4:call_2", 0, "call edit"),
            (
                "msg_4:call_1:end",
                0,
                "result msg_4:call_1 false Blue false",
            ),
            ("msg_4:call_2:end", 0, "result msg_4:call_2 true - true"),
            ("msg_5", 0, "interim half"),
            ("msg_6", 0, "Interrupted"),
            ("msg_7", 0, "command /demo"),
            ("msg_8", 0, "FollowUp"),
            ("msg_10", 0, "error "),
            ("msg_11", 0, "reply All done."),
        ];
        let expected = expected.map(|(source, part, words)| (source, part, words.to_owned()));
        assert_eq!(said(&part.records), expected);
        // Each has the time it was said at.
        let day = 1_767_312_000_000;
        assert!(
            part.records
                .iter()
                .all(|record| (day..day + 10_000).contains(&record.ts_ms))
        );
        let prompt = &part.records[0].said;
        // Its picture is not there: the words come all the same.
        let LogSaid::Prompt {
            images,
            given,
            name,
            ..
        } = prompt
        else {
            panic!("no prompt");
        };
        assert!(images.is_empty() && *given && name.as_deref() == Some(&*"a".repeat(32)));
        let question = part.records.iter().find_map(|record| match &record.said {
            LogSaid::Call { asks, asked, .. } if asks.is_some() => Some((*asks, asked.clone())),
            _ => None,
        });
        let asked = "**Which colour?**\n\n- Red: warm\n- Blue".to_owned();
        assert_eq!(question, Some((Some(Asks::Question), Some(asked))));
        let declined = part.records.iter().find_map(|record| match record.said {
            LogSaid::Result { decided, .. } => decided,
            _ => None,
        });
        let by = DecidedBy::Owner;
        assert_eq!(declined, Some(Decided { allowed: false, by }));
    }

    #[test]
    fn a_prompts_pictures_are_read_beside_the_transcript_and_from_nowhere_else() {
        let instance = vendetta_instance::Instance::new("opencode-pictures");
        let path = written(&instance);
        let _entered = instance.enter();
        let name = |value: &Value| {
            value["message"]["content"][1]["data"]
                .as_str()
                .map(str::to_owned)
        };
        let lines = WRITTEN
            .lines()
            .map(|line| serde_json::from_str(line).unwrap());
        let name = lines
            .map(|value: Value| name(&value))
            .nth(1)
            .flatten()
            .unwrap();
        fs::write(path.with_extension("").join(&name), b"picture").unwrap();
        let part = testing::log_of(&OpenCode, "ses_a", &path).unwrap();
        let LogSaid::Prompt { images, .. } = &part.records[0].said else {
            panic!("no prompt");
        };
        assert_eq!((images.len(), &*images[0].mime_type), (1, "image/png"));
        fs::write(path.with_file_name("other.png"), b"other").unwrap();
        for outside in ["../other.png", "other.png", "/etc/hosts"] {
            let content = json!([{"type": "image", "mimeType": "image/png", "data": outside}]);
            let record =
                json!({"type": "message", "message": {"role": "user", "content": content}});
            let folder = path.with_extension("");
            assert!(transcript::pictures(&record, Some(&folder)).is_empty());
        }
    }

    /// The whole history of an old conversation comes at once when its terminal first shows it.
    #[test]
    fn an_old_conversation_written_now_is_no_news_and_what_is_said_after_it_is() {
        let instance = vendetta_instance::Instance::new("opencode-old");
        let _entered = instance.enter();
        let harness = testing::harness(&OpenCode);
        let read =
            |cursor: Option<&str>| testing::read(harness, "ses_a", "c", None, cursor).unwrap();
        let since = chrono_ms() - 1000;
        // Before it is written: as an agent first seen is read, and as one from its process's start.
        let begun = [
            read(None).cursor,
            testing::prepare_input(harness, "ses_a", "c", None).unwrap(),
            testing::read_since(harness, "ses_a", "c", None, since),
        ];
        let path = written(&instance);
        let next = begun.map(|cursor| {
            let read = read(Some(&cursor));
            assert!(
                read.messages.is_empty() && !read.has_more,
                "an old reply came as new"
            );
            read.cursor
        });
        let now = chrono::DateTime::from_timestamp_millis(chrono_ms() + 1000)
            .unwrap()
            .to_rfc3339();
        let say = |id: &str, role: &str, text: &str| {
            json!({"type": "message", "id": id, "timestamp": now, "message": {"role": role,
                "content": [{"type": "text", "text": text}], "stopReason": "stop"}})
        };
        let reply = say("msg_21", "assistant", "new");
        // Two terminals that show it may both write the reply.
        let more = format!("{}\n{reply}\n{reply}\n", say("msg_20", "user", "next"));
        fs::write(&path, format!("{WRITTEN}{more}")).unwrap();
        for cursor in next {
            let read = read(Some(&cursor));
            let ids: Vec<_> = read.messages.iter().map(|message| &*message.id).collect();
            assert_eq!(ids, ["msg_21"]);
        }
    }

    fn chrono_ms() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    #[test]
    fn a_line_cut_short_hides_nothing_after_it() {
        let instance = vendetta_instance::Instance::new("opencode-cut");
        let path = written(&instance);
        let _entered = instance.enter();
        let cut = WRITTEN.replacen(
            "\n{",
            "\n{\"type\":\"message\",\"id\":\"msg_1\",\"tim\n{",
            1,
        );
        let whole = testing::log_of(&OpenCode, "ses_a", &path).unwrap();
        fs::write(&path, cut).unwrap();
        let read = testing::log_of(&OpenCode, "ses_a", &path).unwrap();
        assert_eq!(said(&read.records), said(&whole.records));
    }

    /// The log takes an interrupt for the end of what no bridge tells of, and OpenCode keeps that.
    #[test]
    fn its_bridge_tells_of_its_messages() {
        let has = OpenCode.declaration().capabilities;
        assert!(
            has.contains(&Capability::NativeInteraction)
                && has.contains(&Capability::NamesMessages)
        );
    }

    #[test]
    fn history_and_what_was_said_since_are_read_from_it() {
        let instance = vendetta_instance::Instance::new("opencode-history");
        let path = written(&instance);
        let _entered = instance.enter();
        let harness = testing::harness(&OpenCode);
        let content = HistoryContent {
            responses: true,
            reasoning: false,
            hidden: false,
        };
        let shown = testing::history_of(harness, "ses_a", None, 50, content)
            .unwrap()
            .unwrap();
        let shown: Vec<_> = shown.iter().map(|entry| &*entry.text).collect();
        assert_eq!(shown.first(), Some(&"<b>go</b>"));
        assert_eq!(shown.last(), Some(&"All done."));
        let served = Served::unguarded(&OpenCode);
        let session = SessionRef {
            session_id: "ses_a".into(),
            hint: None,
        };
        // No copy of it goes anywhere.
        assert!(served.session_files(&session).unwrap().is_none());
        let since = |at_ms| {
            let session_id = "ses_a".into();
            served
                .said_since(&SaidSince {
                    session_id,
                    path: path.clone(),
                    at_ms,
                })
                .unwrap()
        };
        assert!(since(0) && !since(chrono_ms()));
        let call = vendetta_harness::edits::key_of("msg_2:call_1");
        let detail = testing::tool_detail(harness, "ses_a", None, &call)
            .unwrap()
            .unwrap();
        assert!(detail.output_truncated && detail.output.unwrap().ends_with("line 4999"));
    }
}

mod tools {
    use super::*;
    use crate::tools::{import, register};
    use vendetta_harness::{
        conformance::{ToolsExpect, tools},
        wire::{ImportRequest, ImportState, Imported, RegisterRequest, Registered},
    };

    /// OpenCode, its tools calls answered in a temporary config folder.
    struct InTemp(PathBuf);

    impl Plugin for InTemp {
        fn id(&self) -> &'static str {
            "opencode"
        }
        fn declaration(&self) -> Declaration {
            OpenCode.declaration()
        }
        fn tools_register(&self, request: &RegisterRequest) -> Result<Registered> {
            register(&self.0, request)
        }
        fn tools_import(&self, request: &ImportRequest) -> Result<Imported> {
            import(&self.0, request)
        }
    }

    const CONFIG: &str = "{\n\t// the owner's\n\t\"$schema\": \"https://opencode.ai/config.json\",\n\t\"mcp\": {\n\t\t\"brave\": {\"type\": \"remote\", \"url\": \"https://b.example/mcp\"},\n\t\t\"plane\": {\"type\": \"remote\", \"url\": \"https://p.example/mcp\", \"headers\": {\"Authorization\": \"Bearer ${PLANE}\"}},\n\t\t\"fs\": {\"type\": \"local\", \"command\": [\"node\", \"fs.js\"]},\n\t\t\"wrapped\": {\"type\": \"local\", \"command\": [\"npx\", \"-y\", \"mcp-remote\", \"https://w.example/mcp\"]}\n\t},\n\t\"theme\": \"dark\"\n}\n";

    fn seed(config: &Path) {
        fs::create_dir_all(config.join("skills/proton-pass")).unwrap();
        fs::write(
            config.join("skills/proton-pass/SKILL.md"),
            "---\nname: proton-pass\ndescription: Passwords\n---\n",
        )
        .unwrap();
        fs::write(config.join("opencode.json"), CONFIG).unwrap();
    }

    #[test]
    fn it_satisfies_the_tools_calls() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("opencode");
        seed(&config);
        let folder = directory.path().join("state/tools/host/shared");
        fs::create_dir_all(&folder).unwrap();
        tools(
            Box::leak(Box::new(InTemp(config))),
            &folder,
            &ToolsExpect {
                skills: &["proton-pass"],
                importable: &["brave", "wrapped"],
                blocked: &["plane"],
                not_importable: &["fs"],
            },
        );
    }

    #[test]
    fn registration_lists_folders_for_the_plugin_and_drops_a_gone_one() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("opencode");
        let folder = directory.path().join("state/tools/host/shared");
        fs::create_dir_all(&folder).unwrap();
        let request = |gone| RegisterRequest {
            target: "host".into(),
            dir: folder.clone(),
            gone,
        };
        register(&config, &request(false)).unwrap();
        let file = config.join("plugins/.vendetta/tools.json");
        let listed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            listed["dirs"],
            serde_json::json!([folder.display().to_string()])
        );
        register(&config, &request(true)).unwrap();
        let listed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(listed["dirs"], serde_json::json!([]));
    }

    #[test]
    fn an_import_keeps_the_owners_other_entries_and_their_formatting() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("opencode");
        seed(&config);
        import(
            &config,
            &ImportRequest::Remove {
                skills: vec!["proton-pass".into()],
                servers: vec!["brave".into(), "wrapped".into()],
                paths: vec![config.join("skills/proton-pass")],
            },
        )
        .unwrap();
        let text = fs::read_to_string(config.join("opencode.json")).unwrap();
        assert!(text.starts_with("{\n\t// the owner's\n\t\"$schema\""));
        assert!(
            text.contains("\"plane\"")
                && text.contains("\"fs\"")
                && text.contains("\"theme\": \"dark\"")
        );
        assert!(!text.contains("brave") && !text.contains("wrapped"));
        let Imported::List(list) = import(&config, &ImportRequest::List).unwrap() else {
            panic!("a list")
        };
        assert!(
            list.servers
                .iter()
                .any(|s| s.name == "plane" && s.state == ImportState::Blocked)
        );
    }
}

#[test]
fn a_tests_own_home_holds_opencodes_tools_folder_whatever_else_names_it() {
    // SAFETY: nextest runs each test in its own process.
    unsafe {
        std::env::set_var("VENDETTA_TEST_HARNESS_HOME", "/t/home");
        std::env::set_var("OPENCODE_CONFIG_DIR", "/elsewhere");
    }
    assert_eq!(
        crate::tools::tools_folder().unwrap(),
        std::path::PathBuf::from("/t/home/.config/opencode")
    );
    // The extension installs where OpenCode reads, not under the test's home.
    assert_eq!(
        crate::plugins_folder().unwrap(),
        std::path::PathBuf::from("/elsewhere/plugins")
    );
}

/// A database as OpenCode `table`'s version lays its sessions out (1.17.7's
/// `session`, 2.6.6's `session_v2`, less the columns no title needs), its log
/// kept open by the writer as OpenCode keeps it.
fn sessions(table: &str) -> rusqlite::Connection {
    let database = titles::database().unwrap();
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    let writer = rusqlite::Connection::open(database).unwrap();
    let required = if table == "session" { "NOT NULL" } else { "" };
    writer
        .execute_batch(&format!(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE `{table}` (`id` text PRIMARY KEY, `project_id` text NOT NULL,
               `parent_id` text, `slug` text NOT NULL, `directory` text NOT NULL,
               `title` text {required}, `version` text NOT NULL,
               `time_created` integer NOT NULL, `time_updated` integer NOT NULL);"
        ))
        .unwrap();
    writer
}

fn titled(writer: &rusqlite::Connection, table: &str, id: &str, title: Option<&str>) {
    writer
        .execute(
            &format!(
                "INSERT INTO {table} VALUES (?1, 'global', NULL, 'swift-star', '/w', ?2, '1', 1, 1)
                 ON CONFLICT (id) DO UPDATE SET title = ?2"
            ),
            rusqlite::params![id, title],
        )
        .unwrap();
}

/// What the worker's title query about `id` answers.
fn asked(id: &str) -> vendetta_harness::wire::Titles {
    use vendetta_harness::{Harness, served::Served, wire::TitleQuery};
    Served::new(&OpenCode)
        .titles(&[TitleQuery {
            session_id: id.into(),
            path: None,
        }])
        .unwrap()
}

#[test]
fn a_title_is_read_from_opencodes_database_once_it_has_one() {
    let id = "ses_d65777cefffeXXcrtCS3Il2bG3";
    assert!(asked(id).titles.is_empty(), "no database yet");
    let writer = sessions("session");
    titled(
        &writer,
        "session",
        id,
        Some("New session - 2026-12-21T21:36:07.451Z"),
    );
    let untitled = asked(id);
    assert!(untitled.titles.is_empty(), "{untitled:?}");
    let database = titles::database().unwrap();
    assert_eq!(
        untitled.watch,
        [database.clone(), database.with_extension("db-wal")]
    );
    titled(&writer, "session", id, Some("Fix the invoice totals"));
    assert_eq!(asked(id).titles[id], "Fix the invoice totals");
    assert!(asked("ses_other").titles.is_empty());
}

/// OpenCode 2 keeps sessions in `session_v2`, untitled ones without a title,
/// beside the `session` table of a database it took over.
#[test]
fn a_title_is_read_from_opencode_2s_database() {
    let id = "ses_d6577883cffegEc9ftUejZz9dc";
    let old = sessions("session");
    titled(&old, "session", id, Some("Before the upgrade"));
    let writer = sessions("session_v2");
    titled(&writer, "session_v2", id, None);
    assert!(asked(id).titles.is_empty());
    titled(&writer, "session_v2", id, Some("After the upgrade"));
    assert_eq!(asked(id).titles[id], "After the upgrade");
}
