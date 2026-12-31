//! Tests for harness plugin RPC round trips and contract checks.

use super::*;
use crate::native::{Blocker, DialogOption, Holds, MAX_DIALOG_PICKS, Run};
use std::sync::atomic::{AtomicU32, Ordering};

/// A harness whose every answer is made from its request, so a round trip
/// shows each field arrived.
struct Echo {
    contract: AtomicU32,
}

fn echo() -> Arc<Echo> {
    Arc::new(Echo {
        contract: AtomicU32::new(CONTRACT),
    })
}

fn id() -> ProviderId {
    ProviderId::new("echo").unwrap()
}

fn cursor(read: &MessagesRead) -> Cursor {
    Cursor(format!(
        "{}@{}",
        read.conversation,
        read.cursor.as_ref().map_or("start", |cursor| &cursor.0)
    ))
}

fn entry(text: &str) -> HistoryEntry {
    HistoryEntry {
        owner: true,
        text: text.into(),
        ts_ms: 1,
        key: 2,
        response: false,
        thinking: true,
        anchor: Some("a".into()),
        hidden: false,
        interrupted: false,
        error: true,
        record: Some("r".into()),
        source: Some("s/0".into()),
        joined: true,
    }
}

impl Harness for Echo {
    fn hello(&self) -> Result<Hello> {
        Ok(Hello {
            id: id(),
            contract: self.contract.load(Ordering::Relaxed),
            pid: std::process::id(),
        })
    }
    fn locate(&self, session: &SessionRef) -> Result<Option<Located>> {
        Ok(session.hint.clone().map(|path| Located {
            path,
            cwd: format!("/{}", session.session_id),
        }))
    }
    fn messages(&self, read: &MessagesRead) -> Result<Messages> {
        Ok(Messages {
            local_root: None,
            cursor: cursor(read),
            messages: vec![Message {
                id: read.session.session_id.clone(),
                text: "done".into(),
                images: vec![vendetta_protocol::MessageImage {
                    mime_type: "image/png".into(),
                    data: "iVBORw0KGgo".into(),
                }],
                image_refs: vec!["ref".into()],
                final_reference: None,
                schedule_run: Some("run".into()),
                error: true,
                record: None,
            }],
            has_more: true,
            reset: false,
            path: read.session.hint.clone(),
            held_until_ms: Some(6),
        })
    }
    fn prepare_input(&self, read: &MessagesRead) -> Result<Cursor> {
        Ok(cursor(read))
    }
    fn progress(&self, read: &ProgressRead) -> Result<Progress> {
        Ok(Progress {
            pieces: Vec::new(),
            cursor: cursor(&read.read),
            text: format!("tools: {}", read.content.tool_calls),
            tools: vec![ToolCall {
                name: "Bash".into(),
                detail: Some("cargo test".into()),
                done: read.from_turn_start,
            }],
            subagents: Vec::new(),
            edits: Vec::new(),
            turn_id: Some("turn".into()),
            schedule_run: None,
            reset: true,
            path: None,
        })
    }
    fn live(&self, read: &LiveRead) -> Result<Option<crate::live::Answer>> {
        Ok(read.after.clone().map(|cursor| crate::live::Answer {
            cursor,
            reset: true,
            blocks: vec![crate::live::LiveBlock {
                block: read.session_id.clone(),
                at: read.wait_ms,
                text: "so far".into(),
                source: Some("r/1".into()),
                gone: false,
            }],
        }))
    }
    fn history(&self, read: &HistoryRead) -> Result<Option<Vec<HistoryEntry>>> {
        if read.session.session_id == "huge" {
            return Ok(Some(vec![entry(&"x".repeat(2 * MIB))]));
        }
        Ok(Some(vec![entry(&read.limit.to_string()); read.limit]))
    }
    fn session_files(&self, session: &SessionRef) -> Result<Option<SessionFiles>> {
        Ok(Some(SessionFiles {
            state: None,
            state_path: None,
            files: vec![SessionFile {
                name: session.session_id.clone(),
                path: "/session".into(),
                size: 1,
                modified: -2,
            }],
            left_out: 3,
        }))
    }
    fn project_files(&self, project: &ProjectRef) -> Result<Option<ProjectFiles>> {
        Ok(Some(ProjectFiles {
            folder: project.project.clone(),
            files: SessionFiles::default(),
        }))
    }
    fn turn_over(&self, read: &TurnOverRead) -> Result<Option<i64>> {
        Ok(read.work.is_empty().then_some(8))
    }
    fn said_since(&self, since: &SaidSince) -> Result<bool> {
        Ok(since.at_ms == 7)
    }
    fn log_part(&self, read: &LogRead) -> Result<Option<LogPart>> {
        let record = |said| LogRecord {
            source: read.session.session_id.clone(),
            part: 1,
            ts_ms: 2,
            said,
        };
        Ok(Some(LogPart {
            path: read.session.hint.clone().unwrap_or_default(),
            from: read.offset,
            to: read.offset + 1,
            mark: read.mark,
            more: true,
            records: vec![
                record(LogSaid::Prompt {
                    text: "do it".into(),
                    images: Vec::new(),
                    command: false,
                    unshown: true,
                    given: false,
                    name: None,
                }),
                record(LogSaid::Call {
                    asked: Some("Which?".into()),
                    name: "Ask".into(),
                    asks: Some(Asks::Question),
                    input: serde_json::json!({"a": 1}),
                    line: "⏺ Ask".into(),
                }),
                record(LogSaid::Result {
                    decided: Some(Decided {
                        allowed: false,
                        by: DecidedBy::Rule,
                    }),
                    call: "c".into(),
                    failed: true,
                    answer: Some("yes".into()),
                }),
                record(LogSaid::Notice {
                    what: Noted::Told,
                    text: "told".into(),
                }),
            ],
        }))
    }
    fn peek(&self, session: &SessionRef) -> Result<Option<Peek>> {
        Ok(Some(Peek {
            path: session.hint.clone().unwrap_or_default(),
            len: 3,
            modified_ms: Some(4),
            messages: vec![entry("peek")],
        }))
    }
    fn final_text(&self, reference: &FinalReference) -> Result<String> {
        bail!("not_found: no reply {}", reference.record_id)
    }
    fn user_input_since(&self, watch: &InputWatch) -> Result<InputSeen> {
        if watch.digest == 0 {
            // sleep-ok: the stand-in harness never answers within the call's 2 s deadline.
            std::thread::sleep(Duration::from_secs(3));
        }
        Ok(InputSeen {
            found: true,
            stopped: false,
            offset: watch.offset + 1,
        })
    }
    fn usage(&self, session: &SessionRef) -> Result<Usage> {
        Ok(Usage {
            info: Info {
                provider: "echo".into(),
                supported: true,
                as_of_ms: Some(5),
                model: Some(Model {
                    id: "m".into(),
                    name: "M".into(),
                    provider: None,
                    provider_name: None,
                    effort: Some("high".into()),
                    detail: None,
                }),
                context: Some(ContextUse {
                    used: 10,
                    window: Some(100),
                }),
                session: Some(Session {
                    input: 1,
                    output: 2,
                    cache_read: 3,
                    cache_write: 4,
                    reasoning: None,
                    cost_usd: Some(0.5),
                    responses: 6,
                }),
                limits: vec![Limit {
                    name: "weekly".into(),
                    scope: None,
                    used_percent: 12.5,
                    window_minutes: Some(10080),
                    resets_at_ms: Some(7),
                    as_of_ms: None,
                }],
                plan: Some("pro".into()),
                credits: Some(Credits {
                    balance: None,
                    unlimited: true,
                }),
            },
            path: session.hint.clone(),
        })
    }
    fn titles(&self, sessions: &[TitleQuery]) -> Result<Titles> {
        Ok(Titles {
            titles: sessions
                .iter()
                .map(|query| {
                    let path = query.path.as_ref().unwrap();
                    (query.session_id.clone(), path.display().to_string())
                })
                .collect(),
            watch: vec!["/index.jsonl".into()],
        })
    }
    fn watch(&self, _agents: &[Watched]) -> Result<()> {
        Ok(())
    }
    fn clients(&self, query: &crate::wire::ClientsQuery) -> Result<crate::wire::Clients> {
        let clients = query.clients.iter().map(|client| crate::wire::Client {
            process: client.process.clone(),
            shows: client.title.as_ref().map(|title| crate::wire::Shown {
                session_id: title.clone(),
                transcript: Some("/t/s1.jsonl".into()),
            }),
            look: client.title.is_none(),
        });
        Ok(crate::wire::Clients {
            clients: clients.collect(),
            starting: vec![query.server.clone()],
            silent: false,
            watch: Some("/t/locks".into()),
        })
    }
    fn end_turn(&self, turn: &crate::wire::SharedTurn) -> Result<()> {
        ensure!(turn.session_id == "s1" && turn.all, "It does not run it");
        Ok(())
    }
    fn prompt(&self, prompt: &crate::wire::SharedPrompt) -> Result<crate::wire::Took> {
        Ok(match prompt.text.as_str() {
            "/new" => crate::wire::Took::Typed { switches: true },
            "lost" => return Err(vendetta_protocol_rt::Uncertain("It ended".into()).into()),
            _ if prompt.session_id == "s1" => crate::wire::Took::Taken,
            _ => crate::wire::Took::Refused("It does not run it".into()),
        })
    }
    fn launch(&self, launch: &LaunchRequest) -> Result<Arguments> {
        Ok(Arguments {
            arguments: launch
                .choice
                .model
                .iter()
                .map(|m| format!("--model={m}"))
                .collect(),
            environment: vec![format!("UNATTENDED={}", launch.unattended)],
        })
    }
    fn verify_resume(&self, target: &ResumeTarget) -> Result<()> {
        ensure!(!target.cwd.is_empty(), "invalid: no working directory");
        Ok(())
    }
    fn resume(&self, target: &ResumeTarget) -> Result<Vec<String>> {
        Ok(vec!["--resume".into(), target.session_id.clone()])
    }
    fn live_commands(&self, choice: &Choice) -> Result<Vec<String>> {
        Ok(choice
            .effort
            .iter()
            .map(|e| format!("/effort {e}"))
            .collect())
    }
    fn models(
        &self,
        request: &crate::wire::ModelsRequest,
    ) -> Result<Vec<crate::wire::OfferedModel>> {
        Ok(request
            .environment
            .iter()
            .map(|id| crate::wire::OfferedModel {
                id: id.clone(),
                name: id.to_uppercase(),
                login: None,
                source: None,
                efforts: Some(vec!["low".into()]),
            })
            .collect())
    }
    fn check_profile(&self, profile: &Profile) -> Result<()> {
        ensure!(profile.name != "bad", "invalid: bad profile");
        Ok(())
    }
    fn prepare(&self, cwd: &Path) -> Result<()> {
        ensure!(cwd.is_absolute(), "invalid: relative");
        Ok(())
    }
    fn tools_register(&self, request: &RegisterRequest) -> Result<Registered> {
        Ok(Registered {
            registered: !request.gone,
            removed: request.gone,
            how: format!("echo {}", request.dir.display()),
            clashes: Vec::new(),
            paths: Vec::new(),
        })
    }
    fn tools_import(&self, request: &ImportRequest) -> Result<Imported> {
        Ok(match request {
            ImportRequest::List => Imported::List(ImportList {
                harness: "echo".into(),
                skills: Vec::new(),
                servers: vec![ImportServer {
                    name: "brave".into(),
                    state: ImportState::Importable,
                    url: Some("https://b.example/mcp".into()),
                    headers: [("X".to_string(), "y".to_string())].into(),
                    hint: String::new(),
                }],
            }),
            ImportRequest::Remove {
                skills, servers, ..
            } => Imported::Done(ImportDone {
                removed: ImportRemoved {
                    skills: skills.clone(),
                    servers: servers.clone(),
                },
                skipped: Vec::new(),
            }),
        })
    }
    fn account(&self, transcript: &Path) -> Result<Option<PathBuf>> {
        Ok(transcript.parent().map(Path::to_path_buf))
    }
    fn live_limits(&self, live: &LiveLimits) -> Result<AccountLimits> {
        Ok(AccountLimits {
            plan: live
                .config
                .as_ref()
                .map(|config| config.display().to_string()),
            limits: live.current.limits.clone(),
            email: live.current.email.clone(),
        })
    }
    fn composer(&self, screen: &str) -> Result<Option<bool>> {
        Ok((!screen.is_empty()).then(|| screen.contains('x')))
    }
    /// A screen with no cursor is a view of all it says, each run an option.
    fn holds(&self, screen: &Drawn, text: &str) -> Result<Option<Holds>> {
        let Some((column, row)) = screen.cursor else {
            let options = screen.rows.iter().flatten().map(|run| DialogOption {
                label: run.text.clone(),
                description: Some(text.to_owned()),
            });
            return Ok(Some(Holds::View(Blocker::Choice {
                question: Some(text.repeat(4)),
                options: options.collect(),
                cursor: None,
                words: None,
            })));
        };
        let run = &screen.rows[usize::from(row)][0];
        let holds = column == 2 && run.dim && run.background.is_some() && run.text == text;
        Ok(holds.then_some(Holds::Text))
    }
    fn commands(&self, request: &CommandsRequest) -> Result<CommandList> {
        Ok(CommandList {
            from_agent: request.reported.is_some(),
            commands: request
                .reported
                .iter()
                .flatten()
                .map(|reported| Command {
                    name: reported.name.clone(),
                    description: reported.description.clone(),
                    hint: None,
                    source: reported.source.clone(),
                })
                .collect(),
        })
    }
    fn talk_command(&self, request: &TalkRequest) -> Result<TalkCommand> {
        Ok(TalkCommand {
            argv: vec!["talk".into(), request.system.clone()],
            env: vec!["QUIET=1".into()],
        })
    }
    fn complete_command(&self, request: &CompleteRequest) -> Result<CompleteCommand> {
        Ok(CompleteCommand {
            argv: vec!["rewrite".into()]
                .into_iter()
                .chain(request.model.clone())
                .chain(request.effort.clone())
                .collect(),
            env: vec!["QUIET=1".into()],
            stdin: Some(request.prompt.clone()),
        })
    }
}

fn own_start() -> String {
    vendetta_protocol_rt::process::process_start(std::process::id())
}

/// The echo harness served on a fresh socket, and a `Remote` to it.
fn served(harness: Arc<Echo>) -> (tempfile::TempDir, PathBuf, Remote) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("harnesses/echo.sock");
    serve_at(&path, harness, std::process::id()).unwrap();
    let remote = Remote::connect(&path, id(), std::process::id(), own_start()).unwrap();
    (directory, path, remote)
}

/// One raw request line and the raw answer.
fn raw(path: &Path, line: &[u8]) -> Value {
    let mut stream = UnixStream::connect(path).unwrap();
    stream.write_all(line).unwrap();
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer).unwrap();
    serde_json::from_str(&answer).unwrap()
}

fn error_text(error: anyhow::Error) -> String {
    format!("{error:#}")
}

fn session(id: &str) -> SessionRef {
    SessionRef {
        session_id: id.into(),
        hint: Some("/t/rollout.jsonl".into()),
    }
}

fn read() -> MessagesRead {
    MessagesRead {
        session: session("s1"),
        conversation: "k".into(),
        cursor: Some(Cursor("c0".into())),
        since_ms: None,
        ended: true,
    }
}

#[test]
fn every_call_answers_over_the_socket_as_in_process() {
    let local = echo();
    let (_directory, _path, remote) = served(local.clone());
    let remote: &dyn Harness = &remote;
    let local: &dyn Harness = local.as_ref();
    let progress = ProgressRead {
        read: read(),
        from_turn_start: true,
        content: vendetta_protocol::ProgressContent {
            tool_calls: true,
            ..Default::default()
        },
    };
    let history = HistoryRead {
        before_ms: None,
        session: session("s1"),
        limit: 3,
        content: HistoryContent {
            responses: true,
            reasoning: false,
            hidden: false,
        },
        started_ms: Some(1),
    };
    let titles = [TitleQuery {
        session_id: "s1".into(),
        path: Some("/t/a.jsonl".into()),
    }];
    let watched = [Watched {
        shared: false,
        pid: 7,
        start: "8".into(),
        path: "/t/a.jsonl".into(),
    }];
    let launch = LaunchRequest {
        session: None,
        choice: Choice {
            model: Some("m".into()),
            effort: Some("high".into()),
        },
        profile: Some(Profile {
            name: "p".into(),
            description: String::new(),
            provider: id(),
            skills: None,
            tools: None,
            model: None,
        }),
        unattended: true,
        name: Some("Fix it".into()),
        instructions: Some("Review first.\n".into()),
    };
    let target = ResumeTarget {
        session_id: "s1".into(),
        session_file: "/t/a.jsonl".into(),
        cwd: "/w".into(),
    };
    let commands = CommandsRequest {
        reported: Some(vec![Reported {
            name: "review".into(),
            description: "Review".into(),
            source: "skill".into(),
        }]),
        terminal: false,
        cwd: "/w".into(),
    };
    let watch = InputWatch {
        path: "/t/a.jsonl".into(),
        offset: 9,
        digest: 1,
        lines: 1,
    };
    let environment = ["A=1".to_owned()];
    for harness in [local, remote] {
        assert_eq!(harness.hello().unwrap().id, id());
        assert_eq!(
            harness.locate(&session("s1")).unwrap(),
            local.locate(&session("s1")).unwrap()
        );
        assert_eq!(
            harness.messages(&read()).unwrap(),
            local.messages(&read()).unwrap()
        );
        assert_eq!(
            harness.prepare_input(&read()).unwrap(),
            Cursor("k@c0".into())
        );
        assert_eq!(
            harness.progress(&progress).unwrap(),
            local.progress(&progress).unwrap()
        );
        for after in [None, Some("c1".to_owned())] {
            let read = LiveRead {
                session_id: "s1".into(),
                after,
                wait_ms: 3,
            };
            assert_eq!(harness.live(&read).unwrap(), local.live(&read).unwrap());
        }
        assert_eq!(
            harness.history(&history).unwrap(),
            local.history(&history).unwrap()
        );
        for (work, over) in [(vec![], Some(8)), (vec!["w".to_owned()], None)] {
            let session = session("s1");
            let read = TurnOverRead {
                session,
                work,
                started_ms: Some(7),
            };
            assert_eq!(harness.turn_over(&read).unwrap(), over);
        }
        let log = LogRead {
            session: session("s1"),
            offset: 7,
            mark: u64::MAX,
        };
        // It says nothing of what differs: these have words in them.
        assert!(harness.log_part(&log).unwrap() == local.log_part(&log).unwrap());
        for at_ms in [7, 8] {
            let since = SaidSince {
                session_id: "s1".into(),
                path: "/t".into(),
                at_ms,
            };
            assert_eq!(harness.said_since(&since).unwrap(), at_ms == 7);
        }
        assert_eq!(
            harness.session_files(&session("s1")).unwrap(),
            local.session_files(&session("s1")).unwrap()
        );
        let project = ProjectRef {
            transcript: "/t".into(),
            project: "/p".into(),
        };
        assert_eq!(
            harness.project_files(&project).unwrap(),
            local.project_files(&project).unwrap()
        );
        assert_eq!(
            harness.peek(&session("s1")).unwrap(),
            local.peek(&session("s1")).unwrap()
        );
        assert_eq!(
            harness.user_input_since(&watch).unwrap(),
            InputSeen {
                found: true,
                stopped: false,
                offset: 10
            }
        );
        assert_eq!(
            harness.usage(&session("s1")).unwrap(),
            local.usage(&session("s1")).unwrap()
        );
        assert_eq!(
            harness.titles(&titles).unwrap(),
            local.titles(&titles).unwrap()
        );
        harness.watch(&watched).unwrap();
        let process = |pid: u32| crate::wire::Process {
            pid,
            start: format!("{pid}00"),
        };
        let run = crate::native::Run {
            text: "› s1".into(),
            background: Some("#203040".into()),
            dim: true,
        };
        let screen = crate::native::Drawn {
            rows: vec![Vec::new(), vec![run]],
            cursor: Some((2, 1)),
        };
        for (text, holds) in [("› s1", Some(Holds::Text)), ("s2", None)] {
            assert_eq!(harness.holds(&screen, text).unwrap(), holds);
        }
        let viewer = |pid, title: Option<&str>| crate::wire::Viewer {
            process: process(pid),
            title: title.map(str::to_owned),
            known: title.map(str::to_owned),
            screen: Some(screen.clone()),
        };
        let clients = crate::wire::ClientsQuery {
            server: process(1),
            clients: vec![viewer(2, Some("s1")), viewer(3, None)],
        };
        let shown = harness.clients(&clients).unwrap();
        assert_eq!(shown, local.clients(&clients).unwrap());
        assert!(shown.clients[0].shows.is_some() && shown.clients[1].shows.is_none());
        let turn = |id: &str| crate::wire::SharedTurn {
            server: process(1),
            session_id: id.into(),
            all: true,
        };
        harness.end_turn(&turn("s1")).unwrap();
        let error = harness.end_turn(&turn("s2")).unwrap_err();
        for (id, text) in [("s1", "hi"), ("s2", "hi"), ("s1", "/new")] {
            let prompt = crate::wire::SharedPrompt {
                server: process(1),
                session_id: id.into(),
                text: text.into(),
                name: Some("name".into()),
            };
            let took = harness.prompt(&prompt).unwrap();
            assert_eq!(took, local.prompt(&prompt).unwrap());
        }
        assert_eq!(error_text(error), "It does not run it");
        assert_eq!(
            harness.launch(&launch).unwrap(),
            local.launch(&launch).unwrap()
        );
        harness.verify_resume(&target).unwrap();
        assert_eq!(harness.resume(&target).unwrap(), ["--resume", "s1"]);
        assert_eq!(
            harness.live_commands(&launch.choice).unwrap(),
            ["/effort high"]
        );
        let models = harness
            .models(&crate::wire::ModelsRequest {
                environment: environment.to_vec(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            models.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
            environment
        );
        assert_eq!(models[0].name, environment[0].to_uppercase());
        harness
            .check_profile(launch.profile.as_ref().unwrap())
            .unwrap();
        harness.prepare(Path::new("/w")).unwrap();
        let register = RegisterRequest {
            target: "host".into(),
            dir: "/t/host/shared".into(),
            gone: false,
        };
        assert_eq!(
            harness.tools_register(&register).unwrap(),
            local.tools_register(&register).unwrap()
        );
        let gone = RegisterRequest {
            gone: true,
            ..register
        };
        assert!(harness.tools_register(&gone).unwrap().removed);
        assert_eq!(
            harness.tools_import(&ImportRequest::List).unwrap(),
            local.tools_import(&ImportRequest::List).unwrap()
        );
        let remove = ImportRequest::Remove {
            skills: vec!["s".into()],
            servers: vec!["brave".into()],
            paths: Vec::new(),
        };
        assert_eq!(
            harness.tools_import(&remove).unwrap(),
            local.tools_import(&remove).unwrap()
        );
        assert_eq!(
            harness.account(Path::new("/c/projects/p/s.jsonl")).unwrap(),
            Some(PathBuf::from("/c/projects/p"))
        );
        let live = LiveLimits {
            current: AccountLimits::default(),
            config: Some("/c".into()),
            readings: vec![crate::native::Usage {
                limits: Vec::new(),
                cost_usd: Some(1.5),
                context: None,
            }],
        };
        assert_eq!(
            harness.live_limits(&live).unwrap(),
            local.live_limits(&live).unwrap()
        );
        assert_eq!(harness.composer("x").unwrap(), Some(true));
        assert_eq!(harness.composer("").unwrap(), None);
        assert_eq!(
            harness.commands(&commands).unwrap(),
            local.commands(&commands).unwrap()
        );
        let complete = CompleteRequest {
            prompt: "Rewrite this.\nReply:\nIt works.".into(),
            effort: Some("low".into()),
            model: Some("small".into()),
            program: Vec::new(),
        };
        assert_eq!(
            harness.complete_command(&complete).unwrap(),
            CompleteCommand {
                argv: vec!["rewrite".into(), "small".into(), "low".into()],
                env: vec!["QUIET=1".into()],
                stdin: Some(complete.prompt.clone()),
            }
        );
        let talk = TalkRequest {
            system: "Speak briefly.".into(),
            ..TalkRequest::default()
        };
        assert_eq!(
            harness.talk_command(&talk).unwrap(),
            TalkCommand {
                argv: vec!["talk".into(), "Speak briefly.".into()],
                env: vec!["QUIET=1".into()],
            }
        );
    }
}

#[test]
fn a_harness_error_arrives_with_its_code_and_is_not_unavailable() {
    let (_directory, _path, remote) = served(echo());
    let error = remote
        .check_profile(&Profile {
            name: "bad".into(),
            description: String::new(),
            provider: id(),
            skills: None,
            tools: None,
            model: None,
        })
        .unwrap_err();
    assert!(!unavailable(&error));
    assert_eq!(error_text(error), "invalid: bad profile");
    let error = remote.prepare(Path::new("relative")).unwrap_err();
    assert_eq!(error_text(error), "invalid: relative");
}

#[test]
fn requests_past_their_caps_are_refused_on_both_sides() {
    let (_directory, path, remote) = served(echo());
    let many = vec![
        TitleQuery {
            session_id: "s".into(),
            path: Some("/t".into()),
        };
        MAX_TITLES + 1
    ];
    let error = remote.titles(&many).unwrap_err();
    assert!(error_text(error).starts_with("invalid: more than 512 titles"));

    let process = crate::wire::Process {
        pid: 1,
        start: "100".into(),
    };
    let error = remote
        .clients(&crate::wire::ClientsQuery {
            server: process.clone(),
            clients: vec![
                crate::wire::Viewer {
                    process,
                    title: None,
                    known: None,
                    screen: None,
                };
                MAX_WATCHED + 1
            ],
        })
        .unwrap_err();
    assert!(error_text(error).starts_with("invalid: more than 256 terminals"));

    let long_hint = format!(
        "{{\"method\":\"locate\",\"params\":{{\"session_id\":\"s\",\"hint\":\"/{}\"}}}}\n",
        "h".repeat(9 * KIB)
    );
    let answer = raw(&path, long_hint.as_bytes());
    assert_eq!(answer["error"], "invalid: locate takes at most 8192 bytes");

    let mut huge = vec![b'x'; MAX_REQUEST + 10];
    huge.push(b'\n');
    let answer = raw(&path, &huge);
    assert_eq!(answer["error"], "invalid: request exceeds 1048576 bytes");
}

#[test]
fn the_longest_view_a_chat_shows_fits_its_answer() {
    let (_directory, _path, remote) = served(echo());
    let label = Run {
        text: "\u{8a9e}".repeat(200),
        ..Default::default()
    };
    let screen = Drawn {
        rows: vec![vec![label]; MAX_DIALOG_PICKS],
        ..Default::default()
    };
    let words = "\u{8a9e}".repeat(500);
    let held = remote.holds(&screen, &words).unwrap();
    assert_eq!(held, echo().holds(&screen, &words).unwrap());
}

#[test]
fn answers_past_their_caps_are_refused_on_both_sides() {
    let (_directory, _path, remote) = served(echo());
    let read = HistoryRead {
        before_ms: None,
        session: session("huge"),
        limit: 1,
        content: HistoryContent::default(),
        started_ms: None,
    };
    let error = error_text(remote.history(&read).unwrap_err());
    assert!(error.starts_with("invalid: history's answer of"), "{error}");

    let (ours, theirs) = UnixStream::pair().unwrap();
    vendetta_instance::spawn(move || {
        let mut line = vec![b'y'; 300];
        line.push(b'\n');
        (&theirs).write_all(&line).unwrap();
    });
    let read = read_answer(
        Within::new(&ours, Instant::now() + Duration::from_secs(2)),
        200,
    );
    assert_eq!(read, Err("answered past its cap"));
}

#[test]
fn a_call_past_its_deadline_is_unavailable() {
    let (_directory, _path, remote) = served(echo());
    let started = Instant::now();
    let error = remote
        .user_input_since(&InputWatch {
            path: "/t".into(),
            offset: 0,
            digest: 0,
            lines: 1,
        })
        .unwrap_err();
    assert!(unavailable(&error));
    assert_eq!(
        error_text(error),
        "harness_unavailable: echo did not answer in time"
    );
    assert!(started.elapsed() < Duration::from_millis(2900));
    // Its connection is not kept: a late answer would answer the next call.
    assert!(remote.idle.is_empty());
    assert_eq!(remote.hello().unwrap().id, id());
}

#[test]
fn calls_one_after_another_share_one_kept_connection() {
    let (_directory, _path, remote) = served(echo());
    for _ in 0..5 {
        assert_eq!(remote.hello().unwrap().id, id());
    }
    assert_eq!(remote.idle.len(), 1);
}

/// A `Remote` to a stand-in server at a fresh socket, which `serve` runs
/// for each connection: this process, as the worker expects its harness.
fn stand_in(serve: impl Fn(UnixStream) + Send + 'static) -> (tempfile::TempDir, Remote) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("echo.sock");
    let listener = UnixListener::bind(&path).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            serve(stream);
        }
    });
    let remote = Remote {
        path,
        id: id(),
        pid: std::process::id(),
        start: own_start(),
        idle: vendetta_protocol_rt::idle::Idle::new(KEPT_MOST, KEPT),
    };
    (directory, remote)
}

fn watch() -> InputWatch {
    InputWatch {
        path: "/t".into(),
        offset: 0,
        digest: 1,
        lines: 1,
    }
}

#[test]
fn a_harness_that_trickles_its_answer_is_cut_off_at_the_deadline() {
    let (_directory, remote) = stand_in(|stream| {
        let mut line = String::new();
        let _ = BufReader::new(&stream).read_line(&mut line);
        // A byte each 50 ms keeps any per-read timeout from firing, and never ends the line.
        // sleep-ok: the stand-in's pace is what is under test.
        while (&stream).write_all(b" ").is_ok() {
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let started = Instant::now();
    let error = remote.user_input_since(&watch()).unwrap_err();
    assert_eq!(
        error_text(error),
        "harness_unavailable: echo did not answer in time"
    );
    // The call's deadline is 2 s, however long the trickle goes on.
    assert!(started.elapsed() < Duration::from_millis(4500));
}

/// Once the harness has a prompt, no answer means that it may have arrived; its own error says
/// which it is, and a read did nothing.
#[test]
fn only_a_prompt_the_harness_had_is_uncertain_without_its_answer() {
    use vendetta_protocol_rt::uncertain;
    let prompt = crate::wire::SharedPrompt {
        server: crate::wire::Process {
            pid: 1,
            start: "1".into(),
        },
        session_id: "s1".into(),
        text: "hi".into(),
        name: None,
    };
    let answers = |answer: &'static str| {
        stand_in(move |stream| {
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let _ = (&stream).write_all(answer.as_bytes());
        })
    };
    let (_directory, ends) = answers("");
    let error = ends.prompt(&prompt).unwrap_err();
    assert!(uncertain(&error) && unavailable(&error), "{error:#}");
    let error = ends.user_input_since(&watch()).unwrap_err();
    assert!(!uncertain(&error) && unavailable(&error), "{error:#}");
    let (_directory, garbled) = answers("no answer\n");
    assert!(uncertain(&garbled.prompt(&prompt).unwrap_err()));
    let (_directory, _path, says) = served(echo());
    let lost = crate::wire::SharedPrompt {
        text: "lost".into(),
        ..prompt.clone()
    };
    let error = says.prompt(&lost).unwrap_err();
    assert!(uncertain(&error) && !unavailable(&error), "{error:#}");
    let (_directory, refuses) = answers("{\"error\":\"invalid: uncertain\"}\n");
    assert!(!uncertain(&refuses.prompt(&prompt).unwrap_err()));
}

#[test]
fn a_harness_that_stops_reading_is_cut_off_at_the_deadline() {
    let (_directory, remote) = stand_in(|stream| {
        // Holds the connection and reads nothing: the request fills the socket.
        let _held = stream;
        std::thread::park();
    });
    let started = Instant::now();
    let error = remote
        .titles(&vec![
            TitleQuery {
                session_id: "s".repeat(1700),
                path: Some("/t".into()),
            };
            MAX_TITLES
        ])
        .unwrap_err();
    assert_eq!(
        error_text(error),
        "harness_unavailable: echo did not take the call in time"
    );
    assert!(started.elapsed() < Duration::from_millis(4500));
}

/// Linux alone bounds a connect to a full backlog ([`vendetta_protocol_rt::bounded::connect`]).
#[cfg(target_os = "linux")]
#[test]
fn a_harness_whose_backlog_is_full_did_not_take_the_call() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("echo.sock");
    let listener = UnixListener::bind(&path).unwrap();
    // The smallest backlog, never accepted from, filled.
    rustix::net::listen(&listener, 0).unwrap();
    let mut queued = Vec::new();
    while let Ok(stream) =
        vendetta_protocol_rt::bounded::connect(&path, Instant::now() + Duration::from_millis(100))
    {
        queued.push(stream);
        assert!(queued.len() < 16, "the backlog never filled");
    }
    let remote = Remote {
        path,
        id: id(),
        pid: std::process::id(),
        start: own_start(),
        idle: vendetta_protocol_rt::idle::Idle::new(KEPT_MOST, KEPT),
    };
    let error = remote.user_input_since(&watch()).unwrap_err();
    assert_eq!(
        error_text(error),
        "harness_unavailable: echo did not take the call in time"
    );
}

/// A kept connection whose write fails as one to a restarted plugin's does
/// (nothing to read, then a broken pipe) is dropped, and the call answered on
/// a new one.
#[test]
fn a_kept_connection_that_broke_is_dropped_and_the_call_goes_once_more() {
    let (_directory, _path, remote) = served(echo());
    remote.hello().unwrap();
    let kept = remote.idle.take().unwrap();
    kept.shutdown(std::net::Shutdown::Write).unwrap();
    remote.idle.give(kept);
    assert_eq!(remote.hello().unwrap().id, id());
    assert_eq!(remote.idle.len(), 1);
}

#[test]
fn each_side_answers_only_the_process_it_expects() {
    let (_directory, path, _remote) = served(echo());
    let error = Remote::connect(&path, id(), std::process::id() + 1, own_start()).unwrap_err();
    assert_eq!(
        error_text(error),
        "harness_unavailable: echo is served by another process"
    );
    let error = Remote::connect(&path, id(), std::process::id(), "0".into()).unwrap_err();
    assert!(unavailable(&error));

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("echo.sock");
    serve_at(&path, echo(), std::process::id() + 1).unwrap();
    let error = Remote::connect(&path, id(), std::process::id(), own_start()).unwrap_err();
    assert_eq!(
        error_text(error),
        "harness_unavailable: echo ended before answering"
    );
}

#[test]
fn hello_names_the_harness_and_its_contract() {
    let harness = echo();
    let (_directory, path, _remote) = served(harness.clone());
    let other = ProviderId::new("other").unwrap();
    let error = Remote::connect(&path, other, std::process::id(), own_start()).unwrap_err();
    assert_eq!(error_text(error), "other answers as echo");
    harness.contract.store(CONTRACT + 1, Ordering::Relaxed);
    let error = Remote::connect(&path, id(), std::process::id(), own_start()).unwrap_err();
    assert!(unavailable(&error));
    assert_eq!(
        error_text(error),
        format!(
            "harness_unavailable: echo speaks contract {}, this worker {CONTRACT}",
            CONTRACT + 1
        )
    );
}

#[test]
fn a_running_server_keeps_its_socket_and_a_stale_one_is_replaced() {
    let (_directory, path, _remote) = served(echo());
    let error = serve_at(&path, echo(), std::process::id()).unwrap_err();
    assert!(error_text(error).starts_with("Another harness is serving"));

    let directory = tempfile::tempdir().unwrap();
    let stale = directory.path().join("echo.sock");
    drop(UnixListener::bind(&stale).unwrap());
    assert!(stale.exists());
    serve_at(&stale, echo(), std::process::id()).unwrap();
    Remote::connect(&stale, id(), std::process::id(), own_start()).unwrap();
    let mode = fs::metadata(&stale).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn unknown_methods_and_fields_are_refused() {
    let (_directory, path, _remote) = served(echo());
    let answer = raw(
        &path,
        b"{\"method\":\"locate\",\"params\":{\"session_id\":\"s\",\"extra\":1}}\n",
    );
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .starts_with("invalid: unknown field `extra`"),
        "{answer}"
    );
    let answer = raw(&path, b"{\"method\":\"pane_title\",\"params\":{}}\n");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .starts_with("invalid: unknown variant `pane_title`"),
        "{answer}"
    );
    let answer = raw(&path, b"{\"method\":\"hello\",\"extra\":1}\n");
    assert!(
        answer["error"].as_str().unwrap().starts_with("invalid:"),
        "{answer}"
    );
}

#[test]
fn the_wire_names_methods_and_omits_what_is_absent() {
    let request = Request::Locate(SessionRef {
        session_id: "s".into(),
        hint: None,
    });
    assert_eq!(
        serde_json::to_string(&request).unwrap(),
        r#"{"method":"locate","params":{"session_id":"s"}}"#
    );
    assert_eq!(
        serde_json::to_string(&Request::Hello).unwrap(),
        r#"{"method":"hello"}"#
    );
    assert_eq!(
        serde_json::to_string(&Request::Prepare { cwd: "/w".into() }).unwrap(),
        r#"{"method":"prepare","params":{"cwd":"/w"}}"#
    );
    assert_eq!(
        serde_json::to_string(&Request::Composer { screen: "x".into() }).unwrap(),
        r#"{"method":"composer","params":{"screen":"x"}}"#
    );
    assert_eq!(
        serde_json::to_string(&Request::Account {
            transcript: "/t".into()
        })
        .unwrap(),
        r#"{"method":"account","params":{"transcript":"/t"}}"#
    );
    assert_eq!(request.method(), "locate");
    assert_eq!(
        serde_json::to_string(&Request::ToolsRegister(RegisterRequest {
            target: "host".into(),
            dir: "/d".into(),
            gone: false,
        }))
        .unwrap(),
        r#"{"method":"tools_register","params":{"target":"host","dir":"/d"}}"#
    );
    assert_eq!(
        serde_json::to_string(&Request::ToolsImport(ImportRequest::Remove {
            skills: vec!["a".into()],
            servers: Vec::new(),
            paths: Vec::new(),
        }))
        .unwrap(),
        r#"{"method":"tools_import","params":{"op":"remove","skills":["a"],"servers":[]}}"#
    );
}

#[test]
fn harness_sockets_sit_beside_the_control_socket_named_after_it() {
    let control = Path::new("/run/user/1000/vendetta/control/3f2a.sock");
    assert_eq!(
        socket_path_in(control, &id()).unwrap(),
        Path::new("/run/user/1000/vendetta/harnesses/3f2a-echo.sock")
    );
}

/// Carries each request to a harness in this process as JSON, as the
/// worker's `harness_call` does for a process that is not the worker.
struct Relay(Arc<Echo>);

impl Exchange for Relay {
    fn exchange(&self, request: &Request) -> Result<Value> {
        let request: Request = serde_json::from_value(serde_json::to_value(request)?)?;
        answer(self.0.as_ref(), request)
    }
}

#[test]
fn a_relayed_harness_answers_as_the_harness_does() {
    let local = echo();
    let relayed = Through(Relay(local.clone()));
    assert_eq!(relayed.hello().unwrap(), local.hello().unwrap());
    assert_eq!(
        relayed.messages(&read()).unwrap(),
        local.messages(&read()).unwrap()
    );
    assert_eq!(
        relayed.locate(&session("s1")).unwrap(),
        local.locate(&session("s1")).unwrap()
    );
    let target = ResumeTarget {
        session_id: "s1".into(),
        session_file: "/t/a.jsonl".into(),
        cwd: "/t".into(),
    };
    assert_eq!(
        relayed.resume(&target).unwrap(),
        local.resume(&target).unwrap()
    );
}
