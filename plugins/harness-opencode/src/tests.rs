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
