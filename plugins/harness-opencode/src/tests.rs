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
                // OpenCode 1's plugin reports from the server the owner runs.
                ("opencode", b"opencode\0serve\0"),
                ("opencode", b"opencode\0serve\0--port\x004096\0"),
                ("opencode", b"opencode\0--prompt\0serve --service\0"),
            ],
            not_agents: &[
                // OpenCode 2's own servers, as 2.6.6 starts them.
                (
                    "opencode",
                    b"/home/me/.opencode/bin/opencode\0serve\0--service\0",
                ),
                ("opencode", b"opencode\0serve\0--stdio\0--port\x00\0"),
                ("node", b"node\0opencode\0"),
                ("bash", b"bash\0-c\0opencode\0"),
            ],
            pane_titles: &[
                ("  OpenCode  ", Some("Named"), "app", "/w/app", "OpenCode"),
                ("OC | A task", Some("Named"), "app", "/w/app", "A task"),
            ],
            ..Default::default()
        },
    );
}

/// The background server runs every terminal's conversations, so its tools are
/// told apart by the conversation they run for.
#[test]
fn opencode_2s_background_server_is_shared() {
    let detect = OpenCode.declaration().detect;
    let shared =
        |line: &[u8]| vendetta_harness::detect::is_shared_server(&detect, "opencode", line);
    assert!(shared(b"opencode\0serve\0--service\0"));
    assert!(!shared(b"opencode\0"));
    assert!(!shared(b"opencode\0serve\0"));
    let server = detect.shared_server.unwrap();
    assert_eq!(server.session_variable, "OPENCODE_SESSION_ID");
    assert!(server.recorded, "each terminal's plugin records its own");
}

/// By what the version behind it offers now: 1.17 prints its help as an error,
/// and lists no `--auto`; 2.6 does. The program is a wrapper, which stays the
/// same file through an upgrade and back.
#[test]
fn an_unattended_launch_takes_auto_where_the_version_behind_its_program_offers_it() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("opencode");
    let behind = dir.path().join("behind");
    let runs = dir.path().join("runs");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\n[ \"$*\" = '--log --help' ] || exit 1\n\
             echo \"$XDG_DATA_HOME\" >> '{}'\n. '{}'\n",
            runs.display(),
            behind.display()
        ),
    )
    .unwrap();
    fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let launch = |help: &str| {
        fs::write(&behind, help).unwrap();
        let program = [program.to_str().unwrap().to_owned(), "--log".to_owned()];
        let unattended = OpenCode.unattended(&program);
        assert_eq!(unattended.environment, ["OPENCODE_PERMISSION=\"allow\""]);
        unattended.arguments
    };
    let older = "echo '      --autoupdate  no such thing' >&2";
    assert!(launch(older).is_empty());
    assert_eq!(
        launch("echo '  --auto       Auto-approve permissions'"),
        ["--auto"]
    );
    assert!(launch(older).is_empty());
    assert!(launch("exit 3").is_empty());
    for folder in fs::read_to_string(&runs).unwrap().lines() {
        assert!(!Path::new(folder).exists(), "its folders are gone");
    }
    assert!(OpenCode.unattended(&[]).arguments.is_empty());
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

/// An install over what OpenCode 1's plugin was leaves one plugin, which both
/// versions load, and the owner's own files.
#[test]
fn install_writes_each_version_its_plugin_beside_what_it_loads() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    fs::create_dir_all(plugins.join("mine")).unwrap();
    fs::write(plugins.join("mine/tui.ts"), "the owner's").unwrap();
    fs::write(plugins.join("mine.ts"), "the owner's").unwrap();
    fs::write(plugins.join("vendetta.ts"), "an older one").unwrap();
    let read = |path: &str| fs::read_to_string(plugins.join(path)).unwrap();
    for _ in 0..2 {
        vendetta_harness::install::install(
            "OpenCode",
            None,
            Some(extension_in(&plugins)),
            Path::new("/unused/vendetta-harness-opencode"),
        )
        .unwrap();
        for (path, contents) in [
            ("mine.ts", "the owner's"),
            ("mine/tui.ts", "the owner's"),
            ("vendetta.ts", include_str!("../integrations/opencode.ts")),
            (
                "vendetta/tui.ts",
                include_str!("../integrations/vendetta/tui.ts"),
            ),
            (
                ".vendetta/opencode.ts",
                include_str!("../integrations/.vendetta/opencode.ts"),
            ),
            (
                ".vendetta/opencode-server.ts",
                include_str!("../integrations/.vendetta/opencode-server.ts"),
            ),
            (
                ".vendetta/interactive.ts",
                include_str!("../../../crates/harness/integrations/interactive.ts"),
            ),
        ] {
            assert_eq!(read(path), contents, "{path}");
        }
        let count = |folder: &Path| fs::read_dir(folder).unwrap().count();
        assert_eq!(count(&plugins), 5);
        assert_eq!(count(&plugins.join(".vendetta")), 3);
        assert_eq!(count(&plugins.join("vendetta")), 1);
    }
}

#[test]
fn a_sandbox_launch_allows_everything_and_a_model_is_its_flag() {
    use vendetta_harness::{
        Harness,
        wire::{Choice, LaunchRequest},
    };
    let served = vendetta_harness::served::Served::new(&OpenCode);
    let unattended = served
        .launch(&LaunchRequest {
            unattended: true,
            ..LaunchRequest::default()
        })
        .unwrap();
    assert!(unattended.arguments.is_empty());
    assert_eq!(unattended.environment, ["OPENCODE_PERMISSION=\"allow\""]);
    let chosen = served
        .launch(&LaunchRequest {
            choice: Choice {
                model: Some("anthropic/claude".into()),
                effort: None,
            },
            ..LaunchRequest::default()
        })
        .unwrap();
    assert_eq!(chosen.arguments, ["--model=anthropic/claude"]);
    assert!(chosen.environment.is_empty());
}

/// By what its `--help` lists, as 1.17.7 and 2.6.6 print it: only OpenCode 1's
/// terminal has the flag, which 2's would end at once for.
#[test]
fn a_model_reaches_opencode_1_as_its_flag_and_2_as_its_plugins_variable() {
    use vendetta_harness::{Harness, wire::LaunchRequest};
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("opencode");
    let behind = |help: &str| {
        fs::write(&program, format!("#!/bin/sh\n{help}\n")).unwrap();
        fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
    };
    let served = vendetta_harness::served::Served::new(&OpenCode);
    let launch = |given: &[&str], repeats: bool| {
        served
            .launch(&LaunchRequest {
                program: vec![program.to_str().unwrap().to_owned()],
                given: vendetta_harness::owned(given),
                repeats,
                ..LaunchRequest::default()
            })
            .map(|launch| (launch.arguments, launch.environment))
    };
    let same = |given: &[&str]| (vendetta_harness::owned(given), Vec::new());
    let given = ["--print-logs", "--model=a/b"];

    behind("echo '  -m, --model        model to use in the format of provider/model' >&2");
    assert_eq!(launch(&given, false).unwrap(), same(&given));
    assert_eq!(launch(&given, true).unwrap(), same(&given));
    // One that does not say is taken for it.
    behind("exit 1");
    assert_eq!(launch(&given, false).unwrap(), same(&given));

    behind(
        "echo '  --continue, -c          Continue the last session'\n\
         echo '  models             List all available models'",
    );
    let mut ids = std::collections::HashSet::new();
    for form in [
        &["--model=a/b/c#high"][..],
        &["--model", "a/b/c#high"],
        &["-m", "a/b/c#high"],
        &["-ma/b/c#high"],
        &["-m=x/y", "--model=a/b/c#high"],
    ] {
        let given = [form, &["--print-logs"]].concat();
        let (arguments, environment) = launch(&given, false).unwrap();
        assert_eq!(arguments, ["--print-logs"], "{form:?}");
        let [told] = &environment[..] else {
            panic!("{form:?}: {environment:?}");
        };
        let told = told.strip_prefix("VENDETTA_OPENCODE_MODEL=").unwrap();
        let (id, model) = told.split_once(':').unwrap();
        assert_eq!(model, "a/b/c#high", "{form:?}");
        // One launch's alone, for the plugin takes it once.
        assert!(id.len() == 19 && ids.insert(id.to_owned()), "{id}");
        // A session keeps its own, which its owner may have changed since.
        assert_eq!(launch(&given, true).unwrap(), same(&["--print-logs"]));
    }
    // Refused before anything starts, not by a terminal that ends.
    for wrong in ["b", "/b", "a/", "a/b#", "a/#high"] {
        let said = launch(&["--model", wrong], false).unwrap_err().to_string();
        assert!(said.contains("provider/model"), "{wrong}: {said}");
    }
    // Asked only of a launch with a model.
    behind(&format!("touch '{}'", dir.path().join("asked").display()));
    assert_eq!(launch(&["--auto"], false).unwrap(), same(&["--auto"]));
    assert!(!dir.path().join("asked").exists());
}

#[test]
fn settings_schema_is_current() {
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("harness-opencode");
}

mod tools {
    use super::*;
    use crate::tools::{import, register};
    use vendetta_harness::{
        conformance::{ToolsExpect, tools},
        wire::{ImportRequest, ImportState, Imported, RegisterRequest, Registered},
    };

    #[test]
    fn every_running_opencode_session_is_told_to_restart_and_no_other() {
        let listed = serde_json::json!({"agents": [
            {"provider": "opencode", "conversation_key": "a"},
            {"provider": "claude", "conversation_key": "b"},
            {"provider": "opencode", "conversation_key": "c", "shared": {"by": "ana"}}]});
        let said = crate::tools::restarting(&listed, |_, _| false);
        assert!(said.needed);
        assert_eq!(said.sessions.len(), 1);
        assert_eq!(said.sessions[0].conversation_key, "a");
        assert_eq!(said.sessions[0].state, "restart");
        assert!(!crate::tools::restarting(&serde_json::json!({"agents": []}), |_, _| false).needed);
    }

    /// OpenCode 2 reads the tools again by itself: its terminals' records are
    /// named for the process and its session, OpenCode 1's for the process.
    #[test]
    fn a_session_of_opencode_2_is_not_told_to_restart() {
        let state = tempfile::tempdir().unwrap();
        fs::write(state.path().join("7-ses_two.json"), "{}").unwrap();
        fs::write(state.path().join("opencode-8.json"), "{}").unwrap();
        let listed = serde_json::json!({"agents": [
            {"provider": "opencode", "conversation_key": "two", "pid": 7, "session_id": "ses_two"},
            {"provider": "opencode", "conversation_key": "one", "pid": 8, "session_id": "ses_one"}]});
        let said = crate::tools::restarting(&listed, |pid, session| {
            crate::tools::recorded_by_terminal(state.path(), pid, session)
        });
        let named: Vec<_> = said.sessions.iter().map(|s| &s.conversation_key).collect();
        assert_eq!(named, ["one"]);
    }

    #[test]
    fn a_revision_that_changed_neither_skills_nor_gateway_names_nobody() {
        use vendetta_harness::wire::ReloadRequest;
        let folder = tempfile::tempdir().unwrap();
        let kept = folder.path().join("harness-opencode/applied.json");
        let request = |skills: &str, gateway| ReloadRequest {
            target: "host".into(),
            dir: "/x".into(),
            revision: 1,
            skills: skills.into(),
            gateway,
        };
        let first = crate::tools::changed(&kept, &request("sha256:1", true)).unwrap();
        crate::tools::remember(&kept, &first).unwrap();
        assert!(crate::tools::changed(&kept, &request("sha256:1", true)).is_none());
        assert!(crate::tools::changed(&kept, &request("sha256:2", true)).is_some());
        assert!(crate::tools::changed(&kept, &request("sha256:1", false)).is_some());
    }

    #[test]
    fn sessions_of_a_sandbox_or_another_worker_are_left_alone() {
        use vendetta_protocol::{process_key, sandbox_key, worker_key};
        let own = process_key("boot", "opencode", 7, "1");
        let listed = serde_json::json!({"agents": [
            {"provider": "opencode", "conversation_key": "a", "process_key": own},
            {"provider": "opencode", "conversation_key": "b", "process_key": sandbox_key("box", &own).unwrap()},
            {"provider": "opencode", "conversation_key": "c", "process_key": worker_key("0123456789abcdef", &own).unwrap()}]});
        let said = crate::tools::restarting(&listed, |_, _| false);
        assert_eq!(said.sessions.len(), 1);
        assert_eq!(said.sessions[0].conversation_key, "a");
    }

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

/// OpenCode 2's own form keeps the servers in `mcp.servers`.
#[test]
fn servers_are_imported_from_opencode_2s_config_too() {
    use vendetta_harness::wire::{ImportRequest, Imported};
    let config = tempfile::tempdir().unwrap();
    let file = config.path().join("opencode.json");
    let held = r#"{"mcp": {"timeout": {"startup": 5000}, "servers": {
        "brave": {"type": "remote", "url": "https://b.example/mcp"},
        "plane": {"type": "remote", "url": "https://p.example/mcp"}}}}"#;
    fs::write(&file, held).unwrap();
    let Imported::List(list) = crate::tools::import(config.path(), &ImportRequest::List).unwrap()
    else {
        panic!("a list")
    };
    let names: Vec<_> = list.servers.iter().map(|server| &server.name).collect();
    assert_eq!(names, ["brave", "plane"]);
    crate::tools::import(
        config.path(),
        &ImportRequest::Remove {
            skills: Vec::new(),
            servers: vec!["brave".into()],
            paths: Vec::new(),
        },
    )
    .unwrap();
    let left: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        left,
        serde_json::json!({"mcp": {"timeout": {"startup": 5000}, "servers": {
            "plane": {"type": "remote", "url": "https://p.example/mcp"}}}})
    );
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
