use super::*;
use serde_json::json;
use std::cell::RefCell;

const CONFIG: &str = "\
# The owner's config.
[master]
# Which project the Master is in.
project = \"vendetta-master\"
kept = [
  \"a\",
]

[master.start]
cwd = \"/somewhere\"  # its folder
harness = \"claude\"
# arguments = [\"--model\", \"opus\"]
arguments = []

[auto_delete]
enabled = false
";

const PROMPT: &str = "\
# Master

Conversations is the default project for anything that is not a project task.
Each new conversation gets its own directory under ~/projects/conversations.
Continue an existing conversation when it fits.
";

struct Fake {
    worker: bool,
    live: Vec<String>,
    asked: RefCell<Vec<PathBuf>>,
}

impl Fake {
    fn idle() -> Self {
        Self {
            worker: false,
            live: Vec::new(),
            asked: RefCell::default(),
        }
    }
}

impl Checks for Fake {
    fn worker_answers(&self) -> bool {
        self.worker
    }

    fn live_in(&self, folders: &[&Path]) -> Vec<String> {
        self.asked
            .borrow_mut()
            .extend(folders.iter().map(|folder| folder.to_path_buf()));
        self.live.clone()
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    paths: Paths,
}

fn write(path: &Path, contents: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn write_json(path: &Path, value: &Value) {
    write(path, &serde_json::to_string_pretty(value).unwrap());
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn entry(project: &str, session: &str, cwd: &Path, transcript: &Path) -> Value {
    json!({
        "boot": "b", "server": "/tmp/tmux", "managed": true, "pane": "%1",
        "tmux_session": project, "provider": "claude", "pid": 7,
        "process_start": "9", "session_id": session,
        "cwd": cwd, "session_file": transcript,
        "state": "idle", "detail": "", "updated_ms": 1, "title": "t",
        "project": project, "tab": "Agents",
    })
}

impl Fixture {
    fn new() -> Self {
        let dir = crate::test_support::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let home = root.join("home");
        let data = root.join("data/vendetta");
        let paths = Paths {
            state: root.join("state/vendetta"),
            chats: data.join("chats"),
            master: data.join("master"),
            conversations: home.join("projects/conversations"),
            claude: home.join(".claude/projects"),
            config: root.join("config/vendetta/config.toml"),
            prompt: root.join("config/vendetta/master-prompt.md"),
        };
        let fixture = Self {
            _dir: dir,
            root,
            paths,
        };
        fixture.populate();
        fixture
    }

    fn chat(&self, name: &str) -> PathBuf {
        self.paths.conversations.join(name)
    }

    fn transcripts(&self, cwd: &Path) -> PathBuf {
        self.paths.claude.join(escape(cwd))
    }

    fn populate(&self) {
        let p = &self.paths;
        write(&p.conversations.join(".git/HEAD"), "ref: refs/heads/main\n");
        write(&p.conversations.join("CLAUDE.md"), "Chats.\n");
        write(&self.chat("2026-10-26-alpha").join("notes.md"), "a\n");
        write(&self.chat("2026-10-27-beta").join("notes.md"), "b\n");
        fs::create_dir_all(&p.master).unwrap();

        let alpha = self.chat("2026-10-26-alpha");
        let alpha_log = self.transcripts(&alpha).join("s-alpha.jsonl");
        write(
            &alpha_log,
            &format!(
                "{}\n{}\n{}\n",
                json!({"type":"user","cwd": alpha,"sessionId":"s-alpha","message":{"text":"hi \"cwd\":\"x\""}}),
                json!({"type":"assistant","cwd": alpha.join("sub"),"sessionId":"s-alpha"}),
                json!({"type":"summary","summary":"no cwd"}),
            ),
        );
        write(
            &self
                .transcripts(&alpha)
                .join("s-alpha/subagents/agent-1.jsonl"),
            &format!("{}\n", json!({"cwd": alpha, "isSidechain": true})),
        );
        let beta = self.chat("2026-10-27-beta");
        write(
            &self.transcripts(&beta).join("s-beta.jsonl"),
            &format!("{}\n", json!({"cwd": beta, "sessionId":"s-beta"})),
        );
        // A sibling folder whose escape starts the same way never moves.
        let sibling = p.conversations.with_file_name("conversations-old");
        write(
            &self.transcripts(&sibling).join("s-old.jsonl"),
            &format!("{}\n", json!({"cwd": sibling})),
        );
        let master_log = self.transcripts(&p.master).join("s-master.jsonl");
        write(
            &master_log,
            &format!("{}\n", json!({"cwd": p.master, "sessionId":"s-master"})),
        );
        // An old mtime to check it survives.
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        fs::File::options()
            .write(true)
            .open(&alpha_log)
            .unwrap()
            .set_modified(old)
            .unwrap();

        write(&p.config, CONFIG);
        write(&p.prompt, PROMPT);

        let s = &p.state;
        write_json(
            &s.join("history/idle-claude-7-9.json"),
            &json!([
                entry("conversations", "s-alpha", &alpha, &alpha_log),
                entry("vendetta-master", "s-master", &p.master, &master_log),
                entry("web", "s-web", Path::new("/w"), Path::new("/w.jsonl")),
            ]),
        );
        write_json(
            &s.join("history/observed-claude-8-9.json"),
            &json!([entry(
                "conversations",
                "s-beta",
                &beta,
                &self.transcripts(&beta).join("s-beta.jsonl")
            )]),
        );
        write_json(
            &s.join("history/deleted.json"),
            &json!([{"agent":["claude","x"],"session_id":"x","deleted_ms":1}]),
        );
        write_json(
            &s.join("conversation-launches/abc.json"),
            &json!({"provider":"claude","cwd": alpha,"command":["claude","--resume"],"session":"s-alpha"}),
        );
        write_json(
            &s.join("conversation-launches/def.json"),
            &json!({"provider":"claude","cwd":"/w","command":["claude"],"session":"s-web"}),
        );
        write_json(
            &s.join("schedules/state.json"),
            &json!({"records":[
                {"id":"r1","schedule":{"id":"r1","tmux_session":"conversations","cwd": alpha,"prompt":"p"},
                 "conversation":{"provider":"claude","session_id":"s-alpha","session_file": alpha_log}},
                {"id":"r2","schedule":{"id":"r2","tmux_session":"web","cwd":"/w","prompt":"p"}},
            ],"history":[{"id":"r1","receipt":{"requested_tmux_session":"vendetta-master","launch":{"project":"vendetta-master"}}}]}),
        );
        write_json(
            &s.join("schedules/hub-binding.json"),
            &json!({"project":"vendetta-master","vault":"/v","target":{"tmux_session":"vendetta-master","cwd": p.master}}),
        );
        write_json(
            &s.join("personal-hub/state.json"),
            &json!({"binding":{"project":"vendetta-master","cwd": p.master,"provider":"claude"},"intents":{"i":{"project":"conversations"}}}),
        );
        write_json(
            &s.join("canvas.json"),
            &json!({"projects":{
                "conversations":{"color":3,"at_ms":1,"folder": beta},
                "vendetta-master":{"color":9,"at_ms":2,"folder": p.master},
                "web":{"color":1,"at_ms":3,"folder":"/w"},
            }}),
        );
        write_json(
            &s.join("notifications/media/index.json"),
            &json!({"blobs":{},"exports":[{"path": alpha.join("out.mp4")},{"path":"/w/x.mp4"}]}),
        );
        for name in [
            "names.json",
            "kept.json",
            "mutes.json",
            "teams.json",
            "prompt-origins.json",
        ] {
            write(&s.join(name), "{\"conversations\":\"vendetta-master\"}");
        }
        self.messaging(&alpha, &alpha_log);
    }

    fn messaging(&self, alpha: &Path, alpha_log: &Path) {
        let n = self.paths.state.join("notifications");
        let destination =
            |thread: &str, group: &str| json!({"channel":"c","thread":thread,"group":group});
        write_json(
            &n.join("app-topics.json"),
            &json!({
                "groups":{"g1":"vendetta-master","g2":"conversations","g3":"web"},
                "topics":{
                    "t1":{"id":"t1","name":"Alpha","group":"g2","created_ms":1,
                          "launch":{"provider":"claude","project":"conversations"}},
                    "t2":{"id":"t2","name":"Master","group":"g1","created_ms":1},
                    "t3":{"id":"t3","name":"Web","group":"g3","created_ms":1},
                },
                "root_read":0,"last_id":3,
            }),
        );
        write_json(
            &n.join("messaging-app-native-owner.json"),
            &json!({
                "version":1,"platform":"app","account":"native","owner":"owner","offset":null,
                "projects":[{"project":"web","id":"g3"},{"project":"vendetta-master","id":"g1"},{"project":"conversations","id":"g2"}],
                "topics":[
                    {"conversation_key":"k1","destination":destination("t1","g2"),"project":"conversations",
                     "final_reference":{"path": alpha_log}},
                    {"conversation_key":"k2","destination":destination("t2","g1"),"project":"vendetta-master"},
                    {"conversation_key":"k3","destination":destination("t3","g3"),"project":"web"},
                ],
                "albums":[{"group":"g2","destination":destination("t1","g2")}],
                "update":null,"notices":[{"destination":destination("t1","g2")}],
            }),
        );
        write_json(
            &n.join("messaging-discord-guild:1-9.json"),
            &json!({
                "version":1,"platform":"discord","account":"guild:1","owner":"9","offset":null,
                "projects":[{"project":"vendetta-master","id":"555"},{"project":"web","id":"666"}],
                "topics":[{"destination":destination("701","555"),"project":"vendetta-master"}],
                "update":null,"notices":[],
            }),
        );
        write_json(
            &n.join("messaging-telegram-8-9.json"),
            &json!({
                "version":1,"platform":"telegram","account":"8","owner":"9","offset":null,"projects":[],
                "topics":[{"destination":{"channel":"9","thread":"44"},"project":"conversations",
                           "final_reference":{"path": alpha_log}}],
                "update":null,"notices":[],
            }),
        );
        write_json(
            &n.join("lifecycle/7-1-0.json"),
            &json!({
                "id":"d1","conversation_key":"k1","process_key":"p1","topics":[],"state":"deleted",
                "entry": entry("conversations", "s-alpha", alpha, alpha_log),
            }),
        );
    }

    fn run(&self, mode: RepoMode, dry_run: bool) -> (Result<usize>, String) {
        self.run_with(mode, dry_run, &Fake::idle())
    }

    fn run_with(&self, mode: RepoMode, dry_run: bool, checks: &Fake) -> (Result<usize>, String) {
        let mut out = Vec::new();
        let result = run(&self.paths, mode, dry_run, "T1", checks, &mut out);
        (result, String::from_utf8(out).unwrap())
    }

    /// Every file under the fixture with its contents and mtime.
    fn snapshot(&self) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
        let mut files = BTreeMap::new();
        let mut pending = vec![self.root.clone()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir).unwrap().flatten() {
                if entry.file_type().unwrap().is_dir() {
                    pending.push(entry.path());
                } else {
                    let meta = entry.metadata().unwrap();
                    files.insert(
                        entry.path(),
                        (fs::read(entry.path()).unwrap(), meta.modified().unwrap()),
                    );
                }
            }
        }
        files
    }
}

#[test]
fn claude_escapes_every_non_alphanumeric_character() {
    assert_eq!(
        escape(Path::new("/home/u/.local/share/vendetta/master")),
        "-home-u--local-share-vendetta-master"
    );
    assert_eq!(
        escape(Path::new("/home/u/projects/conversations/2026-10-26-a_b")),
        "-home-u-projects-conversations-2026-10-26-a-b"
    );
}

#[test]
fn move_mode_moves_the_repository_transcripts_and_state() {
    let f = Fixture::new();
    let p = &f.paths;
    let (result, out) = f.run(RepoMode::Move, false);
    result.unwrap();
    assert!(out.contains("Backup kept in"), "{out}");

    // The repository, .git included, is the chats folder.
    assert!(!p.conversations.exists());
    assert!(p.chats.join(".git/HEAD").is_file());
    assert!(p.chats.join("2026-10-26-alpha/notes.md").is_file());

    // Transcripts renamed, cwds rewritten, other bytes and mtime kept.
    let alpha = p.chats.join("2026-10-26-alpha");
    let old_alpha = f.chat("2026-10-26-alpha");
    assert!(!f.transcripts(&old_alpha).exists());
    let log = f.transcripts(&alpha).join("s-alpha.jsonl");
    let text = fs::read_to_string(&log).unwrap();
    let records: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(records[0]["cwd"], json!(alpha));
    assert_eq!(records[0]["message"]["text"], "hi \"cwd\":\"x\"");
    assert_eq!(records[1]["cwd"], json!(alpha.join("sub")));
    assert_eq!(records[2], json!({"type":"summary","summary":"no cwd"}));
    assert_eq!(
        fs::metadata(&log).unwrap().modified().unwrap(),
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)
    );
    let sub = read_json(
        &f.transcripts(&alpha)
            .join("s-alpha/subagents/agent-1.jsonl"),
    );
    assert_eq!(sub["cwd"], json!(alpha));
    assert!(
        f.transcripts(&p.chats.join("2026-10-27-beta"))
            .join("s-beta.jsonl")
            .is_file()
    );
    // The sibling and the Master's transcripts stay.
    let sibling = p.conversations.with_file_name("conversations-old");
    assert!(f.transcripts(&sibling).join("s-old.jsonl").is_file());
    assert!(f.transcripts(&p.master).join("s-master.jsonl").is_file());

    // Every history entry, not just the newest.
    let history = read_json(&p.state.join("history/idle-claude-7-9.json"));
    assert_eq!(history[0]["project"], CHATS);
    assert_eq!(history[0]["tmux_session"], CHATS);
    assert_eq!(history[0]["cwd"], json!(alpha));
    assert_eq!(history[0]["session_file"], json!(log));
    assert_eq!(history[1]["project"], CHATS);
    assert_eq!(history[1]["cwd"], json!(p.master));
    assert_eq!(history[2]["project"], "web");
    let entries: Vec<vendetta_protocol::history::Entry> = serde_json::from_value(history).unwrap();
    assert_eq!(entries.len(), 3);
    let beta = read_json(&p.state.join("history/observed-claude-8-9.json"));
    assert_eq!(beta[0]["cwd"], json!(p.chats.join("2026-10-27-beta")));

    // Launch records follow, so a resume's cwd check still holds.
    let launch = read_json(&p.state.join("conversation-launches/abc.json"));
    assert_eq!(launch["cwd"], json!(alpha));
    assert_eq!(launch["cwd"], entries[0].cwd.as_str());

    let schedules = read_json(&p.state.join("schedules/state.json"));
    assert_eq!(schedules["records"][0]["schedule"]["tmux_session"], CHATS);
    assert_eq!(schedules["records"][0]["schedule"]["cwd"], json!(alpha));
    assert_eq!(
        schedules["records"][0]["conversation"]["session_file"],
        json!(log)
    );
    assert_eq!(schedules["records"][1]["schedule"]["tmux_session"], "web");
    assert_eq!(
        schedules["history"][0]["receipt"]["requested_tmux_session"],
        CHATS
    );
    assert_eq!(
        schedules["history"][0]["receipt"]["launch"]["project"],
        CHATS
    );
    let binding = read_json(&p.state.join("schedules/hub-binding.json"));
    assert_eq!(binding["project"], CHATS);
    assert_eq!(binding["target"]["tmux_session"], CHATS);
    let hub = read_json(&p.state.join("personal-hub/state.json"));
    assert_eq!(hub["binding"]["project"], CHATS);

    let canvas = read_json(&p.state.join("canvas.json"));
    let projects = canvas["projects"].as_object().unwrap();
    assert!(!projects.contains_key("conversations"));
    assert!(!projects.contains_key("vendetta-master"));
    assert_eq!(projects[CHATS]["color"], 9);
    assert_eq!(projects["web"]["folder"], "/w");

    let media = read_json(&p.state.join("notifications/media/index.json"));
    assert_eq!(media["exports"][0]["path"], json!(alpha.join("out.mp4")));
    assert_eq!(media["exports"][1]["path"], "/w/x.mp4");

    // Keyed by conversation: untouched.
    for name in [
        "names.json",
        "kept.json",
        "mutes.json",
        "teams.json",
        "prompt-origins.json",
    ] {
        assert_eq!(
            fs::read_to_string(p.state.join(name)).unwrap(),
            "{\"conversations\":\"vendetta-master\"}"
        );
    }

    // The backup mirrors each changed file's path.
    let backup = p.state.join("recovery/chats-migration-T1");
    let original = backup.join(
        f.transcripts(&old_alpha)
            .join("s-alpha.jsonl")
            .strip_prefix("/")
            .unwrap(),
    );
    assert!(
        fs::read_to_string(original)
            .unwrap()
            .contains(old_alpha.to_str().unwrap())
    );
    let saved = backup.join(p.config.strip_prefix("/").unwrap());
    assert_eq!(fs::read_to_string(saved).unwrap(), CONFIG);
    assert!(
        fs::read_to_string(backup.join("moves.tsv"))
            .unwrap()
            .contains("conversations")
    );
}

#[test]
fn folders_mode_moves_only_the_dated_folders() {
    let f = Fixture::new();
    let p = &f.paths;
    f.run(RepoMode::Folders, false).0.unwrap();
    assert!(p.conversations.join(".git/HEAD").is_file());
    assert!(p.conversations.join("CLAUDE.md").is_file());
    assert!(!f.chat("2026-10-26-alpha").exists());
    assert!(p.chats.join("2026-10-26-alpha/notes.md").is_file());
    assert!(!p.chats.join(".git").exists());
    let alpha = p.chats.join("2026-10-26-alpha");
    let records = read_json(
        &f.transcripts(&alpha)
            .join("s-alpha/subagents/agent-1.jsonl"),
    );
    assert_eq!(records["cwd"], json!(alpha));
    let history = read_json(&p.state.join("history/idle-claude-7-9.json"));
    assert_eq!(history[0]["cwd"], json!(alpha));
    assert_eq!(history[0]["project"], CHATS);
    assert_eq!(f.run(RepoMode::Folders, false).0.unwrap(), 0);
}

#[test]
fn keep_mode_only_relabels() {
    let f = Fixture::new();
    let p = &f.paths;
    f.run(RepoMode::Keep, false).0.unwrap();
    let alpha = f.chat("2026-10-26-alpha");
    assert!(alpha.join("notes.md").is_file());
    assert!(!p.chats.exists());
    assert!(f.transcripts(&alpha).join("s-alpha.jsonl").is_file());
    let history = read_json(&p.state.join("history/idle-claude-7-9.json"));
    assert_eq!(history[0]["cwd"], json!(alpha));
    assert_eq!(history[0]["project"], CHATS);
    assert_eq!(history[1]["project"], CHATS);
    let canvas = read_json(&p.state.join("canvas.json"));
    assert_eq!(canvas["projects"][CHATS]["color"], 9);
    assert_eq!(f.run(RepoMode::Keep, false).0.unwrap(), 0);
}

#[test]
fn move_refuses_a_chats_folder_with_files() {
    let f = Fixture::new();
    write(&f.paths.chats.join("2026-11-25-new/x"), "x");
    let before = f.snapshot();
    let error = f.run(RepoMode::Move, false).0.unwrap_err();
    assert!(error.to_string().contains("not empty"), "{error}");
    assert_eq!(f.snapshot(), before);
}

#[test]
fn the_config_loses_the_old_master_settings_and_keeps_its_comments() {
    let (edited, removed) = edit_config(CONFIG);
    assert_eq!(removed, 3);
    assert_eq!(
        edited,
        "\
# The owner's config.
[master]
# Which project the Master is in.

[master.start]
harness = \"claude\"
# arguments = [\"--model\", \"opus\"]
arguments = []

[auto_delete]
enabled = false
"
    );
    crate::config::Config::parse(&edited, Path::new("config.toml")).unwrap();
    assert_eq!(edit_config(&edited), (edited.clone(), 0));

    let f = Fixture::new();
    f.run(RepoMode::Move, false).0.unwrap();
    assert_eq!(fs::read_to_string(&f.paths.config).unwrap(), edited);
}

#[test]
fn a_config_that_still_would_not_parse_stops_everything() {
    let f = Fixture::new();
    write(&f.paths.config, "[master]\nproject = \"x\"\nunknown = 1\n");
    let before = f.snapshot();
    let error = f.run(RepoMode::Move, false).0.unwrap_err();
    assert!(format!("{error:#}").contains("does not parse"), "{error:#}");
    assert_eq!(f.snapshot(), before);
}

#[test]
fn the_prompt_gets_the_shipped_wording() {
    let Prompt::Edited(edited) = edit_prompt(PROMPT) else {
        panic!("not edited");
    };
    let lines: Vec<&str> = edited.lines().collect();
    assert_eq!(lines[2], NEW_PROMPT[0]);
    assert_eq!(lines[3], NEW_PROMPT[1]);
    assert_eq!(lines[4], "Continue an existing conversation when it fits.");
    assert_eq!(lines.len(), 5);
    assert!(matches!(edit_prompt(&edited), Prompt::Done));
    assert!(matches!(edit_prompt("# Other prompt\n"), Prompt::Missing));

    let f = Fixture::new();
    write(&f.paths.prompt, "# Rewritten by the owner\n");
    let (result, out) = f.run(RepoMode::Keep, false);
    result.unwrap();
    assert!(out.contains("were not found; left as it is"), "{out}");
    assert_eq!(
        fs::read_to_string(&f.paths.prompt).unwrap(),
        "# Rewritten by the owner\n"
    );
}

#[test]
fn a_dry_run_writes_nothing() {
    let f = Fixture::new();
    let before = f.snapshot();
    let (result, out) = f.run(RepoMode::Move, true);
    assert!(result.unwrap() > 0);
    println!("{out}");
    assert!(out.contains("Would move"), "{out}");
    assert!(out.contains("Dry run: nothing written."), "{out}");
    assert_eq!(f.snapshot(), before);
    assert!(!f.paths.state.join("recovery").exists());
}

#[test]
fn a_second_run_changes_nothing() {
    for mode in [RepoMode::Move, RepoMode::Folders, RepoMode::Keep] {
        let f = Fixture::new();
        f.run(mode, false).0.unwrap();
        let after = f.snapshot();
        let (result, out) = f.run(mode, false);
        assert_eq!(result.unwrap(), 0, "{mode:?}: {out}");
        assert!(out.contains("already migrated"), "{out}");
        assert_eq!(f.snapshot(), after, "{mode:?}");
    }
}

#[test]
fn it_refuses_while_the_worker_or_an_agent_runs() {
    let f = Fixture::new();
    let before = f.snapshot();
    let worker = Fake {
        worker: true,
        ..Fake::idle()
    };
    let error = f.run_with(RepoMode::Move, true, &worker).0.unwrap_err();
    assert!(error.to_string().contains("worker is running"), "{error}");

    let live = Fake {
        live: vec!["42 claude in /x".into()],
        ..Fake::idle()
    };
    let error = f.run_with(RepoMode::Move, false, &live).0.unwrap_err();
    assert!(error.to_string().contains("42 claude"), "{error}");
    assert_eq!(
        *live.asked.borrow(),
        vec![f.paths.conversations.clone(), f.paths.master.clone()]
    );
    assert_eq!(f.snapshot(), before);
}

#[test]
fn the_app_groups_merge_into_the_masters_in_both_files() {
    let f = Fixture::new();
    let n = f.paths.state.join("notifications");
    f.run(RepoMode::Move, false).0.unwrap();
    let alpha_log = f
        .transcripts(&f.paths.chats.join("2026-10-26-alpha"))
        .join("s-alpha.jsonl");

    let topics = read_json(&n.join("app-topics.json"));
    assert_eq!(topics["groups"], json!({"g1": CHATS, "g3": "web"}));
    assert_eq!(topics["topics"]["t1"]["group"], "g1");
    assert_eq!(topics["topics"]["t1"]["launch"]["project"], CHATS);
    assert_eq!(topics["topics"]["t2"]["group"], "g1");
    assert_eq!(topics["topics"]["t3"]["group"], "g3");

    let router = read_json(&n.join("messaging-app-native-owner.json"));
    assert_eq!(
        router["projects"],
        json!([{"project":"web","id":"g3"},{"project": CHATS,"id":"g1"}])
    );
    // Every threaded destination's group is a listed id, as the router checks.
    let listed: BTreeSet<&str> = router["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| group["id"].as_str().unwrap())
        .collect();
    for topic in router["topics"].as_array().unwrap() {
        assert!(listed.contains(topic["destination"]["group"].as_str().unwrap()));
        assert_ne!(topic["project"], "conversations");
        assert_ne!(topic["project"], "vendetta-master");
    }
    assert_eq!(router["topics"][0]["project"], CHATS);
    assert_eq!(
        router["topics"][0]["final_reference"]["path"],
        json!(alpha_log)
    );
    assert_eq!(router["topics"][2]["destination"]["group"], "g3");
    assert_eq!(router["notices"][0]["destination"]["group"], "g1");
    // An album's own group is the platform's, never a project's.
    assert_eq!(router["albums"][0]["group"], "g2");
    assert_eq!(router["albums"][0]["destination"]["group"], "g1");
    // Each group the app lists is the router's too.
    for (id, project) in topics["groups"].as_object().unwrap() {
        assert!(
            router["projects"]
                .as_array()
                .unwrap()
                .contains(&json!({"project": project, "id": id}))
        );
    }

    let discord = read_json(&n.join("messaging-discord-guild:1-9.json"));
    assert_eq!(
        discord["projects"],
        json!([{"project": CHATS,"id":"555"},{"project":"web","id":"666"}])
    );
    assert_eq!(discord["topics"][0]["destination"]["group"], "555");
    assert_eq!(discord["topics"][0]["project"], CHATS);

    let telegram = read_json(&n.join("messaging-telegram-8-9.json"));
    assert_eq!(telegram["projects"], json!([]));
    assert_eq!(telegram["topics"][0]["project"], CHATS);
    assert_eq!(
        telegram["topics"][0]["final_reference"]["path"],
        json!(alpha_log)
    );
    assert!(telegram["topics"][0]["destination"].get("group").is_none());

    let request: crate::agents::lifecycle::Request =
        serde_json::from_value(read_json(&n.join("lifecycle/7-1-0.json"))).unwrap();
    assert_eq!(request.entry.project, CHATS);
    assert_eq!(
        Path::new(&request.entry.cwd),
        f.paths.chats.join("2026-10-26-alpha")
    );
}
