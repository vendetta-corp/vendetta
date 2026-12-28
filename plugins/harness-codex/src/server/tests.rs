//! Which conversation each terminal shows, against a stand-in for Codex
//! 0.179's shared server that answers its control socket in its format.
//! It and the terminals are this test binary, run again as [`stand_in`].

use super::*;
use crate::composer::tests::{Form, drawn};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    process::{Child, Stdio},
};
use vendetta_harness::wire::{Process, Shown};

/// What a stand-in process is: `server`, `terminal`, or `quiet`.
const ROLE: &str = "VENDETTA_TEST_CODEX";
/// The file the stand-in server reads its loaded conversations from, for
/// each request.
const THREADS: &str = "threads.json";
/// What the stand-in server was told to end, a line each.
const ENDED: &str = "ended";
/// The prompts it took, a line each.
const TAKEN: &str = "taken";

/// Not a test: a stand-in Codex process, until its standard input ends.
#[test]
#[ignore]
fn stand_in() {
    let Some(role) = std::env::var_os(ROLE) else {
        return;
    };
    let _port = match role.to_str().unwrap() {
        "server" => {
            let home = PathBuf::from(std::env::var_os("CODEX_HOME").unwrap());
            let listener = UnixListener::bind(home.join(SOCKET)).unwrap();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let _ = serve(stream.unwrap(), &home);
                }
            });
            None
        }
        "terminal" => {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            println!("port {}", listener.local_addr().unwrap().port());
            Some(listener)
        }
        _ => None,
    };
    println!("ready");
    std::io::stdout().flush().unwrap();
    let _ = std::io::stdin().read_line(&mut String::new());
}

/// Answers one connection as 0.179 does, from the conversations under `home`.
fn serve(stream: UnixStream, home: &Path) -> Result<()> {
    let mut socket = tungstenite::accept(stream).map_err(|_| anyhow::anyhow!("no handshake"))?;
    // It says this unasked.
    let unasked =
        json!({"method": "remoteControl/status/changed", "params": {"status": "disabled"}});
    socket_send(&mut socket, &unasked)?;
    let mut experimental = false;
    loop {
        let Message::Text(text) = socket.read()? else {
            continue;
        };
        let request: Value = serde_json::from_str(&text)?;
        if request.get("id").is_none() {
            continue;
        }
        let mut known: Vec<Value> = serde_json::from_slice(&fs::read(home.join(THREADS))?)?;
        let asked = request["params"]["threadId"].clone();
        let method = request["method"].as_str().unwrap();
        // It ends with the call taken, unanswered.
        let cuts = |thread: &Value| thread["id"] == asked && thread["cuts"] == method;
        if known.iter().any(cuts) {
            return Ok(());
        }
        if matches!(
            method,
            "turn/interrupt" | "thread/backgroundTerminals/clean"
        ) {
            let mut ended = fs::File::options()
                .append(true)
                .create(true)
                .open(home.join(ENDED))?;
            writeln!(ended, "{method} {}", asked.as_str().unwrap())?;
            for thread in &mut known {
                if thread["id"] == asked && thread["endless"] != true && method == "turn/interrupt"
                {
                    thread["runs"] = false.into();
                }
            }
            load(home, &known);
        }
        let thread = known.iter().find(|thread| thread["id"] == asked);
        let result = match method {
            "initialize" => {
                experimental = request["params"]["capabilities"]["experimentalApi"] == true;
                Some(json!({"userAgent": "codex-tui/0.179.0"}))
            }
            "turn/interrupt" => thread.map(|_| json!({})),
            "turn/start" if thread.is_some_and(|thread| thread["compacts"] == true) => {
                let why = "failed to submit turn input: ActiveTurnNotSteerable { turn_kind: Compact }";
                let error = json!({"code": -32603, "message": why});
                socket_send(&mut socket, &json!({"id": request["id"], "error": error}))?;
                continue;
            }
            "turn/start"
            | "thread/compact/start"
            | "thread/shellCommand"
            | "thread/name/set"
            | "review/start" => {
                if thread.is_some() {
                    let mut taken = fs::File::options()
                        .append(true)
                        .create(true)
                        .open(home.join(TAKEN))?;
                    writeln!(taken, "{method} {}", request["params"])?;
                }
                thread.map(|_| json!({"turn": {"id": "t", "status": "inProgress"}}))
            }
            "thread/backgroundTerminals/clean" => {
                thread.filter(|_| experimental).map(|_| json!({}))
            }
            "config/read" => Some(json!({
                "config": {"model": "m", "tui": {"terminal_title": null}}, "origins": {}, "layers": null,
            })),
            "thread/loaded/list" => Some(json!({
                "data": known.iter().map(|thread| &thread["id"]).collect::<Vec<_>>(),
                "nextCursor": null,
            })),
            "thread/read" => thread
                .filter(|thread| thread["refused"] != true)
                .map(|thread| {
                    json!({"thread": {
                        "id": thread["id"], "sessionId": thread["id"], "name": thread["name"],
                        "preview": thread["preview"].as_str().unwrap_or_default(),
                        "ephemeral": thread["ephemeral"] == true,
                        "parentThreadId": thread["parent"], "forkedFromId": thread["of"],
                        "source": "vscode",
                        "threadSource": if thread["of"].is_null() { "user" } else { "tui_side_chat" },
                        "status": if thread["runs"] == true {
                            json!({"type": "active", "activeFlags": []})
                        } else {
                            json!({"type": "idle"})
                        },
                        "cwd": "/src/app", "path": thread["path"], "turns": [],
                    }})
                }),
            "mcpServerStatus/list" => thread.map(|thread| {
                let entry = json!({
                    "name": "codex_tui", "tools": {}, "resources": [], "authStatus": "unsupported",
                    "runtimeStatus": "connected",
                    "httpUrl": format!("http://127.0.0.1:{}/mcp", thread["port"]),
                });
                let listed = !thread["port"].is_null();
                json!({"data": listed.then_some(entry).into_iter().collect::<Vec<_>>(), "nextCursor": null})
            }),
            other => panic!("not a method of 0.179's asked for: {other}"),
        };
        socket_send(
            &mut socket,
            &match result {
                Some(result) => json!({"id": request["id"], "result": result}),
                None => {
                    json!({"id": request["id"], "error": {"code": -32600, "message": "thread not loaded"}})
                }
            },
        )?;
    }
}

fn socket_send(socket: &mut WebSocket<UnixStream>, value: &Value) -> Result<()> {
    Ok(socket.send(Message::text(value.to_string()))?)
}

/// Has the server under `home` hold `threads` from now on.
fn load(home: &Path, threads: &[Value]) {
    let next = home.join("next.json");
    fs::write(&next, serde_json::to_vec(threads).unwrap()).unwrap();
    fs::rename(next, home.join(THREADS)).unwrap();
}

/// A stand-in process, ended when dropped.
struct Standing {
    child: Child,
    process: Process,
    port: Option<u16>,
}

impl Drop for Standing {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A `CODEX_HOME` with its shared server.
struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        // A socket's path is short, macOS's own temporary folder is not.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        std::fs::create_dir_all(dir.path().join(SOCKET).parent().unwrap()).unwrap();
        let home = Self { dir };
        home.load(&[]);
        home
    }

    /// The conversations the server has loaded from now on.
    fn load(&self, threads: &[Value]) {
        load(self.dir.path(), threads);
    }

    fn ended(&self) -> String {
        fs::read_to_string(self.dir.path().join(ENDED)).unwrap_or_default()
    }

    fn start(&self, role: &str) -> Standing {
        self.start_holding(role, None)
    }

    /// A stand-in `role` that holds `open` open.
    fn start_holding(&self, role: &str, open: Option<&Path>) -> Standing {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "server::tests::stand_in",
                "--ignored",
                "--nocapture",
            ])
            .env(ROLE, role)
            .env("CODEX_HOME", self.dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(match open {
                Some(path) => std::fs::File::options()
                    .append(true)
                    .create(true)
                    .open(path)
                    .unwrap()
                    .into(),
                None => Stdio::null(),
            });
        let mut child = command.spawn().unwrap();
        let mut port = None;
        for line in BufReader::new(child.stdout.take().unwrap()).lines() {
            let line = line.unwrap();
            if let Some((_, said)) = line.split_once("port ") {
                port = said.trim().parse().ok();
            }
            if line.ends_with("ready") {
                break;
            }
        }
        let pid = child.id();
        Standing {
            child,
            process: Process {
                pid,
                start: process::process_start(pid),
            },
            port,
        }
    }

    /// The rollout of conversation `id`, written as its first prompt does.
    fn rollout(&self, id: &str) -> PathBuf {
        let path = self
            .dir
            .path()
            .join(format!("rollout-2026-12-22T01-19-04-{id}.jsonl"));
        std::fs::write(&path, "{}\n").unwrap();
        path
    }
}

/// Conversation `id`, named so too.
fn thread(id: &str, port: Option<u16>, path: &Path) -> Value {
    json!({"id": id, "name": id, "port": port, "path": path})
}

/// What each of `terminals`, by its title, shows, its screen naming the same.
fn ask(server: &Standing, terminals: &[(&Standing, &str)]) -> Clients {
    let screen = |title: &str| {
        let (name, _) = title.rsplit_once(" | ")?;
        let screen = format!("≡\n≡\u{203a} \0\n≡\n  gpt-6 · /src/app · {name}");
        Some(drawn(Form::Shaded, &screen))
    };
    let viewer = |(one, title): &(&Standing, &str)| Viewer {
        process: one.process.clone(),
        title: Some((*title).to_owned()),
        known: None,
        screen: screen(title),
    };
    clients(&ClientsQuery {
        server: server.process.clone(),
        clients: terminals.iter().map(viewer).collect(),
    })
    .unwrap()
}

fn shows(terminal: &Standing, id: &str, path: Option<&Path>) -> Client {
    Client {
        process: terminal.process.clone(),
        shows: Some(Shown {
            session_id: id.into(),
            transcript: path.map(Path::to_owned),
        }),
        look: false,
    }
}

fn unknown(terminal: &Standing) -> Client {
    Client {
        process: terminal.process.clone(),
        shows: None,
        look: false,
    }
}

#[test]
fn two_terminals_on_one_server_each_show_their_own_conversation() {
    let home = Home::new();
    let (server, first, second) = (
        home.start("server"),
        home.start("terminal"),
        home.start("terminal"),
    );
    let written = home.rollout("a");
    let unwritten = home.dir.path().join("rollout-b.jsonl");
    home.load(&[
        json!({"id": "b", "port": second.port, "path": unwritten}),
        thread("a", first.port, &written),
        // A sub-agent of the first's, and the conversation that titles it.
        json!({"id": "c", "port": first.port, "parent": "a", "path": null}),
        json!({"id": "d", "port": first.port, "ephemeral": true, "path": null}),
        // Another client's, opened from no terminal.
        thread("e", None, &written),
    ]);
    let answer = ask(&server, &[(&first, "a | app"), (&second, "app")]);
    assert_eq!(
        answer.clients,
        [
            shows(&first, "a", Some(&written)),
            // Before its first prompt.
            shows(&second, "b", None),
        ]
    );
    assert!(!answer.silent);
    let watched = home.dir.path().canonicalize().unwrap().join(LOCKS);
    assert_eq!(answer.watch, Some(watched));
}

/// `/resume` in the first of a conversation the second opened: the server
/// keeps saying it is the second's, and the first's own stays loaded.
#[test]
fn a_terminal_that_switched_shows_what_its_title_says_not_what_it_opened() {
    let home = Home::new();
    let (server, first, second) = (
        home.start("server"),
        home.start("terminal"),
        home.start("terminal"),
    );
    let (a, b) = (home.rollout("a"), home.rollout("b"));
    home.load(&[thread("a", first.port, &a), thread("b", second.port, &b)]);
    let both = ask(&server, &[(&first, "b | app"), (&second, "b | app")]);
    assert_eq!(
        both.clients,
        [shows(&first, "b", Some(&b)), shows(&second, "b", Some(&b))]
    );
    // Opened by a terminal that has quit since.
    home.load(&[thread("b", Some(1), &b)]);
    let resumed = ask(&server, &[(&first, "b | app")]);
    assert_eq!(resumed.clients, [shows(&first, "b", Some(&b))]);
    // Its title alone, which any program there can write, asks for more.
    let unread = clients(&ClientsQuery {
        server: server.process.clone(),
        clients: vec![Viewer {
            process: first.process.clone(),
            title: Some("b | app".into()),
            known: None,
            screen: None,
        }],
    });
    let look = Client {
        look: true,
        ..unknown(&first)
    };
    assert_eq!(unread.unwrap().clients, [look]);
}

/// `--no-daemon`, and a Codex from before the server.
#[test]
fn a_terminal_that_runs_its_own_conversation_is_left_out() {
    let home = Home::new();
    let server = home.start("server");
    let rollout = home.rollout("own");
    let own = home.start_holding("terminal", Some(&rollout));
    let locks = home.dir.path().join(LOCKS);
    fs::create_dir(&locks).unwrap();
    let starting = home.start_holding("terminal", Some(&locks.join("own.lock")));
    let older = home.start("quiet");
    home.load(&[thread("a", None, &rollout)]);
    let asked = [
        (&own, "a | app"),
        (&starting, "a | app"),
        (&older, "a | app"),
    ];
    // Hosting nothing, the last may be one that has just started.
    let answer = Clients {
        starting: vec![older.process.clone()],
        ..Clients::default()
    };
    assert_eq!(ask(&server, &asked), answer);
}

#[test]
fn a_pid_used_again_a_server_that_ended_and_another_homes_have_no_clients() {
    let home = Home::new();
    let (mut server, terminal) = (home.start("server"), home.start("terminal"));
    let rollout = home.rollout("a");
    home.load(&[thread("a", terminal.port, &rollout)]);
    // An editor's own server under the same home answers on no socket.
    let editors = home.start("quiet");
    assert_eq!(ask(&editors, &[(&terminal, "a | app")]), Clients::default());
    let other = Home::new();
    let others = other.start("server");
    other.load(&[thread("a", terminal.port, &rollout)]);
    assert_eq!(ask(&others, &[(&terminal, "a | app")]), Clients::default());

    let mut reused = home.start("terminal");
    reused.process.start.push('0');
    assert_eq!(ask(&server, &[(&reused, "a | app")]), Clients::default());
    server.process.start.push('0');
    assert_eq!(ask(&server, &[(&terminal, "a | app")]), Clients::default());
}

/// A conversation the server has but will not describe may be any terminal's.
#[test]
fn a_server_that_does_not_say_all_it_runs_leaves_its_terminals_unknown() {
    let home = Home::new();
    let (server, terminal) = (home.start("server"), home.start("terminal"));
    let rollout = home.rollout("a");
    home.load(&[
        thread("a", terminal.port, &rollout),
        json!({"id": "b", "refused": true, "path": null}),
    ]);
    let answer = ask(&server, &[(&terminal, "a | app")]);
    assert!(answer.silent);
    assert_eq!(answer.clients, [unknown(&terminal)]);
}

fn end(server: &Standing, id: &str, all: bool) -> Result<()> {
    end_turn(&SharedTurn {
        server: server.process.clone(),
        session_id: id.into(),
        all,
    })
}

#[test]
fn ending_a_turn_waits_until_it_ended_and_leaves_the_others_running() {
    let home = Home::new();
    let server = home.start("server");
    let rollout = home.rollout("a");
    let running = |id: &str, parent: Value| json!({"id": id, "name": id, "runs": true, "parent": parent, "path": rollout});
    let threads = [
        running("a", Value::Null),
        running("sub", "a".into()),
        running("subsub", "sub".into()),
        running("b", Value::Null),
    ];
    home.load(&threads);
    end(&server, "a", false).unwrap();
    assert_eq!(home.ended(), "turn/interrupt a\n");
    end(&server, "a", true).unwrap();
    let ended = home.ended();
    let ended: Vec<&str> = ended.lines().skip(1).collect();
    assert_eq!(
        ended,
        [
            "thread/backgroundTerminals/clean a",
            "thread/backgroundTerminals/clean sub",
            "thread/backgroundTerminals/clean subsub",
            "turn/interrupt a",
            "turn/interrupt sub",
            "turn/interrupt subsub",
        ]
    );
}

#[test]
fn a_turn_that_does_not_end_is_an_error() {
    // SAFETY: nextest runs each test in its own process.
    unsafe { std::env::set_var("VENDETTA_TEST_TURN_ENDS_MS", "1200") };
    let home = Home::new();
    let mut server = home.start("server");
    home.load(&[json!({"id": "a", "runs": true, "endless": true, "path": null})]);
    let error = end(&server, "a", true).unwrap_err();
    assert!(error.to_string().contains("did not end"), "{error}");
    server.process.start.push('0');
    assert!(end(&server, "a", true).is_err());
}

/// A server that ends once it has a prompt may have taken it; one that is gone before has not.
#[test]
fn a_prompt_the_server_had_when_it_ended_is_uncertain() {
    let home = Home::new();
    let mut server = home.start("server");
    let mut one = thread("a", None, &home.rollout("a"));
    one["cuts"] = "turn/start".into();
    home.load(&[one]);
    let asked = |server: &Process| {
        prompt(&SharedPrompt {
            server: server.clone(),
            session_id: "a".into(),
            text: "Fix it".into(),
            name: None,
        })
    };
    let error = asked(&server.process).unwrap_err();
    assert!(vendetta_protocol_rt::uncertain(&error), "{error:#}");
    server.process.start.push('0');
    assert!(matches!(asked(&server.process), Ok(Took::Refused(_))));
}

const NAMED: &str = "Fix it again";

/// A prompt goes to its conversation alone, naming nothing of its settings, and
/// a command that is one request as that; what only a terminal runs is left to
/// be typed, as is a message for a turn that takes none.
#[test]
fn a_prompt_goes_to_the_conversation_named_and_a_command_to_its_terminal() {
    let home = Home::new();
    let mut server = home.start("server");
    home.load(&[thread("a", None, &home.rollout("a"))]);
    let give = |server: &Standing, id: &str, text: &str| {
        prompt(&SharedPrompt {
            server: server.process.clone(),
            session_id: id.into(),
            text: text.into(),
            name: (text == NAMED || text == "/compact").then(|| "name".into()),
        })
        .unwrap()
    };
    let path = "/etc/hosts\u{20}reads wrong";
    for text in ["Fix it", path, NAMED] {
        assert_eq!(give(&server, "a", text), Took::Taken);
    }
    let refused = give(&server, "b", "Fix it");
    assert!(matches!(&refused, Took::Refused(why) if why.contains("thread not loaded")));
    for (text, switches) in [
        ("/status", false),
        ("/compact now", false),
        ("/review", false),
        ("/rename", false),
        (" ! ", false),
        ("/new", true),
        ("/resume a", true),
    ] {
        assert_eq!(give(&server, "a", text), Took::Typed { switches });
    }
    let taken = || {
        let taken = fs::read_to_string(home.dir.path().join(TAKEN)).unwrap();
        fs::remove_file(home.dir.path().join(TAKEN)).unwrap();
        let line = |line: &str| {
            let (method, params) = line.split_once(' ').unwrap();
            let params: Value = serde_json::from_str(params).unwrap();
            assert_eq!(params["threadId"], "a", "{line}");
            (method.to_owned(), params)
        };
        taken.lines().map(line).collect::<Vec<_>>()
    };
    let one = |method: &str, mut params: Value| {
        params["threadId"] = "a".into();
        (method.to_owned(), params)
    };
    let whole = |text: &str| {
        let input = json!([{"type": "text", "text": text}]);
        one("turn/start", json!({"input": input}))
    };
    // Codex keeps the name in its record of the message; a command has none.
    let mut named = whole(NAMED);
    named.1["clientUserMessageId"] = "name".into();
    assert_eq!(taken(), [whole("Fix it"), whole(path), named]);

    let calls = [
        ("/compact", one("thread/compact/start", json!({}))),
        (
            "/review  the parser\nand its tests ",
            one(
                "review/start",
                json!({"delivery": "inline", "target": {
                    "type": "custom", "instructions": "the parser\nand its tests"}}),
            ),
        ),
        (
            "/rename New name",
            one("thread/name/set", json!({"name": "New name"})),
        ),
        (
            "  !ls -l ",
            one("thread/shellCommand", json!({"command": "ls -l"})),
        ),
    ];
    for (text, call) in &calls {
        assert_eq!(give(&server, "a", text), Took::Taken, "{text}");
        assert_eq!(taken(), std::slice::from_ref(call), "{text}");
    }
    assert_eq!(give(&server, "a", "/stop"), Took::Taken);
    assert_eq!(home.ended(), "thread/backgroundTerminals/clean a\n");

    // The first two would end the turn that runs.
    let mut busy = thread("a", None, &home.rollout("a"));
    busy["runs"] = true.into();
    home.load(std::slice::from_ref(&busy));
    for (index, (text, _)) in calls.iter().enumerate() {
        let took = give(&server, "a", text);
        if index < 2 {
            assert!(matches!(took, Took::Refused(_)), "{text}");
        } else {
            assert_eq!(took, Took::Taken, "{text}");
        }
    }
    let taken: Vec<String> = taken().into_iter().map(|(method, _)| method).collect();
    assert_eq!(taken, ["thread/name/set", "thread/shellCommand"]);
    busy["compacts"] = true.into();
    home.load(&[busy]);
    assert_eq!(
        give(&server, "a", "Fix it"),
        Took::Typed { switches: false }
    );
    server.process.start.push('0');
    assert!(matches!(give(&server, "a", "Fix it"), Took::Refused(_)));
}

#[test]
fn only_a_loopback_url_names_a_terminals_port() {
    assert_eq!(loopback_port("http://127.0.0.1:44393/mcp"), Some(44393));
    for other in [
        "http://10.0.0.1:80/mcp",
        "https://127.0.0.1:1/mcp",
        "http://127.0.0.1/mcp",
        "",
    ] {
        assert_eq!(loopback_port(other), None, "{other}");
    }
}
