//! Unit tests for `vendetta agent` CLI help output, progress plans, link
//! formatting, handle stripping, and resume matching.

use super::format::{object, plan, with_denials, with_links, without_handles};
use super::resolve::{in_team, named, resumed_by};
use super::*;
use serde_json::json;
use vendetta_protocol::plan::TodoStatus;

#[test]
fn options_say_each_denial_in_words() {
    let mut options = serde_json::json!({"placement": {"mac": {
        "claude": {"reason": "Claude stays off the Mac"},
        "omp": {"logins": [{"provider": "claude", "source": "own", "reason": "shared"}],
                "default_login": {"provider": "claude", "source": "coordinator"}},
        "opencode": {"logins": [{"provider": "native", "source": "own", "reason": "no"}]}
    }}});
    with_denials(&mut options);
    assert_eq!(
        options["denied"],
        serde_json::json!([
            "mac: claude can't start here: Claude stays off the Mac",
            "mac: omp can't use its own Claude login here: shared",
            "mac: opencode can't use its own login here: no"
        ])
    );
    assert_eq!(
        options["placement_notes"],
        serde_json::json!(["mac: omp starts on its coordinator Claude login when none is named"])
    );
    let mut none = serde_json::json!({"providers": []});
    with_denials(&mut none);
    assert!(none.get("denied").is_none());
}

/// Every `agent` command names the method it prints, one the schema has,
/// and its --help shows that answer's fields.
#[test]
fn every_command_says_what_it_prints() {
    use clap::CommandFactory;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(subcommand)]
        command: Command,
    }
    let methods = vendetta_protocol::schema::methods();
    for (path, method) in OUTPUTS {
        assert!(methods.contains(method), "{path}: {method} is not a method");
    }
    let agent = with_outputs(Cli::command());
    let mut missing = Vec::new();
    for command in agent.get_subcommands() {
        let leaves: Vec<(String, &clap::Command)> = match command.has_subcommands() {
            true => command
                .get_subcommands()
                .map(|inner| {
                    (
                        format!("{} {}", command.get_name(), inner.get_name()),
                        inner,
                    )
                })
                .collect(),
            false => vec![(command.get_name().to_owned(), command)],
        };
        for (path, leaf) in leaves {
            if ["key", "team-defaults"].contains(&path.as_str()) {
                continue;
            }
            if leaf.get_after_long_help().is_none() {
                missing.push(path);
            }
        }
    }
    assert!(missing.is_empty(), "no output in --help: {missing:?}");
    let list = agent.find_subcommand("list").unwrap();
    let help = list.get_after_long_help().unwrap().to_string();
    assert!(
        help.contains("{agents: [{") && help.contains("conversation_key"),
        "{help}"
    );
    assert!(help.contains("`link`"), "{help}");
}

#[test]
fn a_key_only_a_team_holds_names_its_manager_or_member() {
    let teams = json!({"teams": [{"manager": "M", "members": ["A", "B"]}]});
    assert!(in_team(&teams, "M") && in_team(&teams, "B"));
    assert!(!in_team(&teams, "C") && !in_team(&json!({}), "A"));
}

#[test]
fn a_resumed_process_is_matched_as_the_app_matches_it() {
    // A sandbox's receipt names the host's attach pane: matched by sandbox and process.
    let key = &vendetta_protocol::sandbox_key(
        "test",
        "vendetta:conversation:v1/6:claude/36:4b589e36-0000-4000-8000-000000000000",
    )
    .unwrap();
    let receipt = json!({"sandbox": {"name": "test"}, "process_key": "P2",
        "server_key": "/tmp/tmux-1002/default,1,2,3", "target": "$1:@2.%3"});
    let agent = json!({"sandbox": {"name": "test"}, "process_key": "P2",
        "server_key": "sandbox-server", "tmux_session_id": "$9", "window": "@9", "pane": "%9"});
    assert!(resumed_by(&receipt, key, &agent));
    assert!(!resumed_by(
        &receipt,
        key,
        &json!({"sandbox": {"name": "test"}, "process_key": "P3"})
    ));
    assert!(!resumed_by(
        &receipt,
        key,
        &json!({"sandbox": {"name": "other"}, "process_key": "P2"})
    ));
    let lagged = json!({"sandbox": {"name": "test"}, "process_key": null});
    assert!(resumed_by(&lagged, key, &agent));
    // A host one by its exact server and pane.
    let host = json!({"server_key": "S", "target": "$1:@2.%3"});
    let agent = json!({"server_key": "S", "tmux_session_id": "$1", "window": "@2", "pane": "%3"});
    assert!(resumed_by(&host, "vendetta:conversation:v1/x", &agent));
    let moved = json!({"server_key": "S", "tmux_session_id": "$1", "window": "@2", "pane": "%4"});
    assert!(!resumed_by(&host, "vendetta:conversation:v1/x", &moved));
    let in_sandbox = json!({"sandbox": {"name": "test"}, "server_key": "S",
        "tmux_session_id": "$1", "window": "@2", "pane": "%3"});
    assert!(!resumed_by(
        &host,
        "vendetta:conversation:v1/x",
        &in_sandbox
    ));
    // Another worker's by the terminal it has there, as its listing names it.
    let id = "0123456789abcdef";
    let own = "vendetta:conversation:v1/6:claude/36:4b589e36-0000-4000-8000-000000000000";
    let elsewhere = &vendetta_protocol::worker_key(id, own).unwrap();
    let listed = |pane: &str| {
        json!({"server_key": "S", "tmux_session_id": "", "window": "", "pane": "",
            "worker": {"id": id, "session": "$1", "window": "@2", "pane": pane}})
    };
    assert!(resumed_by(&host, elsewhere, &listed("%3")));
    assert!(!resumed_by(&host, elsewhere, &listed("%4")));
    let elsewhere = &vendetta_protocol::worker_key(id, key).unwrap();
    let mut there = json!({"sandbox": {"name": "test"}, "process_key": "P2",
        "worker": {"id": id, "session": "", "window": "", "pane": ""}});
    assert!(resumed_by(&receipt, elsewhere, &there));
    there["process_key"] = json!("P3");
    assert!(!resumed_by(&receipt, elsewhere, &there));
}

/// `fixtures/app/progress-plan.json`'s command sets its snapshot.
#[test]
fn the_progress_fixture_command_sets_its_snapshot() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../fixtures/app/progress-plan.json"
    ))
    .unwrap();
    let fixture = &fixture["plan"];
    let words: Vec<String> = serde_json::from_value(fixture["cli"].clone()).unwrap();
    assert_eq!(
        words[..6],
        ["vendetta", "agent", "plan", "set", "--phase", "Release"]
    );
    let snapshot = plan(&words[6..], "Release").unwrap();
    assert_eq!(
        serde_json::to_value(&snapshot).unwrap(),
        fixture["snapshot"]
    );
}

#[test]
fn plan_items_take_a_status_prefix_or_are_pending() {
    let items = [
        "done:Survey",
        "in_progress: Build it",
        "Test: all of it",
        "blocked:",
    ]
    .map(String::from);
    assert!(plan(&items, "Plan").is_err());
    let chat = format!("vendetta://conversation/{}", "4F1C".repeat(8));
    let reply = format!("{}/reply/{}", chat.to_lowercase(), "9a2e".repeat(4));
    let change = "vendetta://page/diff/change-ab12cd34";
    let linked = plan(
        &[
            format!("done:Fix login {reply}  {change}"),
            format!("in_progress:Review {chat}"),
        ],
        "Plan",
    )
    .unwrap();
    let linked_items = &linked.phases[0].items;
    assert_eq!(linked_items[0].text, "Fix login");
    assert_eq!(linked_items[0].link.as_deref(), Some(reply.as_str()));
    assert_eq!(linked_items[0].change.as_deref(), Some(change));
    assert_eq!(linked_items[1].text, "Review");
    assert_eq!(linked_items[1].link, Some(chat.to_lowercase()));
    assert!(linked.validate().is_ok());
    for bad in [
        format!("done:{change}"),
        format!("done:Twice {change} {change}"),
        "Bad vendetta://page/diff/change-xyz".into(),
        "Bad vendetta://conversation/4f1c".into(),
    ] {
        assert!(plan(std::slice::from_ref(&bad), "Plan").is_err(), "{bad}");
    }
    // A link inside the text stays text.
    let inline = plan(&[format!("See {change} first")], "Plan").unwrap();
    assert_eq!(
        inline.phases[0].items[0].text,
        format!("See {change} first")
    );
    let snapshot = plan(&items[..3], "Release").unwrap();
    assert_eq!(snapshot.phases.len(), 1);
    assert_eq!(snapshot.phases[0].name, "Release");
    let rows: Vec<_> = snapshot.phases[0]
        .items
        .iter()
        .map(|item| (item.text.as_str(), item.status))
        .collect();
    assert_eq!(
        rows,
        [
            ("Survey", TodoStatus::Done),
            ("Build it", TodoStatus::InProgress),
            ("Test: all of it", TodoStatus::Pending),
        ]
    );
}

#[test]
fn handles_never_leave_the_connection() {
    let mut value = json!({"id": "agent-1", "submitted": true,
        "agents": [{"id": "agent-2", "process_key": "p"}],
        "entries": [{"id": "history-3", "conversation_key": "c"}],
        "agent": {"id": "agent-4", "state": "idle"},
        "question": {"id": "0123456789abcdef0123456789abcdef", "questions": []},
        "messages": [{"id": "message-5"}]});
    without_handles(&mut value);
    assert_eq!(
        value,
        json!({"submitted": true, "agents": [{"process_key": "p"}],
            "entries": [{"conversation_key": "c"}], "agent": {"state": "idle"},
            "question": {"id": "0123456789abcdef0123456789abcdef", "questions": []},
            "messages": [{"id": "message-5"}]})
    );
}

#[test]
fn agents_and_final_replies_carry_their_links() {
    let key = "vendetta:conversation:v1/5:codex/12:019a-session";
    let chat = "vendetta://conversation/69c1a6c47d33a90d320fe46e4b2c9105";
    let mut listed = json!({"agents": [{"conversation_key": key}, {"conversation_key": ""}]});
    with_links(&mut listed, None);
    assert_eq!(listed["agents"][0]["link"], chat);
    assert!(listed["agents"][1].get("link").is_none());
    let mut team =
        json!({"manager": {"conversation_key": key}, "members": [{"conversation_key": key}]});
    with_links(&mut team, None);
    assert_eq!(team["manager"]["link"], chat);
    assert_eq!(team["members"][0]["link"], chat);
    let mut assigned = json!({"manager": key, "members": [key]});
    with_links(&mut assigned, None);
    assert_eq!(assigned, json!({"manager": key, "members": [key]}));
    let mut transcript = json!({"messages": [
        {"owner": true, "text": "Fix it"},
        {"owner": false, "response": true, "text": "Looking"},
        {"owner": false, "text": "  hi \n"},
    ]});
    with_links(&mut transcript, Some(key));
    let messages = transcript["messages"].as_array().unwrap();
    assert!(messages[0].get("anchor").is_none() && messages[1].get("anchor").is_none());
    assert_eq!(messages[2]["anchor"], "971c04ef6119d2da");
    assert_eq!(
        messages[2]["link"],
        format!("{chat}/reply/971c04ef6119d2da")
    );
    let mut read = json!({"messages": [{"id": "m", "text": "hi"}]});
    with_links(&mut read, Some(key));
    assert_eq!(read["messages"][0]["anchor"], "971c04ef6119d2da");
}

#[test]
fn absent_options_are_left_out() {
    assert_eq!(
        object([
            ("id", json!("a")),
            ("cursor", Value::Null),
            ("lines", json!(5))
        ]),
        json!({"id": "a", "lines": 5})
    );
}

#[test]
fn a_key_read_elsewhere_names_the_agent_as_its_own_worker_lists_it() {
    use vendetta_protocol::{conversation_key, peer_key, sandbox_key, worker_key};
    let own = &conversation_key("boot", "claude", 1, "2", "s-1");
    let boxed = &sandbox_key("shop", own).unwrap();
    let (here, there) = ("00112233aabbccdd", "ffeeddccbbaa0099");
    let far = |key: &str| worker_key(here, key).unwrap();

    // On a worker: its own agents', and its sandboxes', without its own id.
    let host = |key: &str| named(key, Some(here), None).unwrap().to_owned();
    assert_eq!(&host(&far(own)), own);
    assert_eq!(&host(&far(boxed)), boxed);
    for as_listed in [own, boxed, &worker_key(there, own).unwrap()] {
        assert_eq!(&host(as_listed), as_listed);
    }

    // In a sandbox: what its host, a coordinator, or a person it is shared
    // with names its own agents.
    let inside = |key: &str| named(key, None, Some("shop")).map(str::to_owned);
    for key in [own, boxed, &far(boxed), &peer_key("ana", boxed).unwrap()] {
        assert_eq!(&inside(key).unwrap(), own, "{key}");
    }
    let other = sandbox_key("other", own).unwrap();
    for outside in [far(own), far(&other), other, peer_key("ana", own).unwrap()] {
        let error = inside(&outside).unwrap_err().to_string();
        assert!(error.contains("outside this sandbox"), "{outside}: {error}");
    }
}

/// A client of a worker with project `shop`, whose agents always start, and
/// what it was asked to start.
fn worker() -> (
    vendetta_protocol_rt::Client,
    std::sync::mpsc::Receiver<Value>,
) {
    use vendetta_protocol::{Frame, read_frame, write_frame};
    let (near, far) = std::os::unix::net::UnixStream::pair().unwrap();
    let (asked, creates) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut writer = far.try_clone().unwrap();
        let mut reader = std::io::BufReader::new(far);
        while let Ok(Some(Frame::Request { id, method, params })) = read_frame(&mut reader) {
            let answer = match method.as_str() {
                "hello" => json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": ""}),
                "list_projects" => json!({"projects": [{"id": "git:h.dev/o/shop", "name": "shop",
                    "color": 0, "default_place": "host", "created_ms": 0, "checkouts": [],
                    "agents": 0, "places": []}]}),
                "list_agents" => json!({"agents": [{"id": "1", "process_key": "p",
                    "conversation_key": "claude:live"}]}),
                "create_agent" => {
                    let _ = asked.send(params);
                    json!({"process_key": "p"})
                }
                _ => json!({}),
            };
            let frame = json!({"type": "response", "id": id, "result": answer});
            let frame: Frame = serde_json::from_value(frame).unwrap();
            write_frame(&mut writer, &frame).unwrap();
        }
    });
    let client = vendetta_protocol_rt::Client::over(near, "cli").unwrap();
    (client, creates)
}

/// A sandbox's update resumes agents that may have come back by themselves.
#[test]
fn resuming_a_live_conversation_says_it_is_already_running() {
    use super::resolve::{Scope, resolve_id};
    let (client, _creates) = worker();
    let refused = |key| {
        resolve_id(&client, key, Scope::Exited)
            .unwrap_err()
            .to_string()
    };
    assert_eq!(refused("claude:live"), "Conversation is already running");
    assert!(refused("claude:gone").contains("No exited conversation has that key"));
}

/// Another place knows a project by its id, never by this machine's folder.
#[test]
fn a_projects_agent_elsewhere_is_asked_for_by_its_id() {
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: Command,
    }
    let (client, creates) = worker();
    let create = |more: &[&str]| -> Value {
        let given = ["agent", "create", "--provider", "omp", "--project", "shop"];
        let cli = Cli::parse_from(given.iter().chain(more));
        super::dispatch::run(&client, cli.command).unwrap();
        creates.recv().unwrap()
    };
    let there = create(&["--place", "svc-x"]);
    assert_eq!(there["project_id"], "git:h.dev/o/shop", "{there}");
    assert_eq!(there["place"], "svc-x");
    assert!(
        there["cwd"].is_null() && there["project"].is_null(),
        "{there}"
    );
    // Here it is this folder, under the project's name.
    let here = create(&[]);
    assert!(here["project_id"].is_null(), "{here}");
    assert_eq!(here["project"], "shop");
    assert_eq!(here["cwd"], json!(std::env::current_dir().unwrap()));
}

/// A worker that saves messages, whose exited conversation is `claude:past`: it answers a
/// `send_message` with `sent`, an `error` in it as that, or ends the connection for none. Every
/// message it was sent is noted.
fn saving_worker(
    sent: Option<Value>,
    noted: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
) -> vendetta_protocol_rt::Client {
    use vendetta_protocol::{Frame, read_frame, write_frame};
    let (near, far) = std::os::unix::net::UnixStream::pair().unwrap();
    std::thread::spawn(move || {
        let mut writer = far.try_clone().unwrap();
        let mut reader = std::io::BufReader::new(far);
        while let Ok(Some(Frame::Request { id, method, params })) = read_frame(&mut reader) {
            let answer = match method.as_str() {
                "hello" => json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": ""}),
                "list_agents" => json!({"agents": []}),
                "list_history" => json!({"entries": [{"id": "h", "process_key": "p",
                    "conversation_key": "claude:past", "exited": true, "saves_messages": true}]}),
                "send_message" => {
                    noted.lock().unwrap().push(params);
                    match &sent {
                        Some(sent) => sent.clone(),
                        None => return,
                    }
                }
                method => panic!("{method}: nothing else is asked"),
            };
            let frame = match answer.get("error") {
                Some(error) => json!({"type": "response", "id": id, "error": error}),
                None => json!({"type": "response", "id": id, "result": answer}),
            };
            let frame: Frame = serde_json::from_value(frame).unwrap();
            write_frame(&mut writer, &frame).unwrap();
        }
    });
    vendetta_protocol_rt::Client::over(near, "cli").unwrap()
}

/// The worker ended as it was asked: the message is asked for under its id, and an exited agent's
/// is never resumed by the command itself.
#[test]
fn a_send_whose_answer_was_lost_is_asked_for_under_its_own_id() {
    use super::resolve::{Target, explain_waiting, live_or_exited, send_saved};
    let noted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let waits = json!({"id": "h", "submitted": true, "delivery": "waiting", "reason": "ended"});
    let first = saving_worker(None, noted.clone());
    let Target::Exited(target) = live_or_exited(&first, "claude:past").unwrap() else {
        panic!("it runs");
    };
    let again = || Ok(saving_worker(Some(waits.clone()), noted.clone()));
    let mut sent = send_saved(&first, again, &target, "go on").unwrap();
    let noted = noted.lock().unwrap();
    assert_eq!(noted.len(), 2);
    assert!(noted[0]["request"].is_string());
    assert_eq!(noted[0], noted[1]);
    explain_waiting(&mut sent);
    let message = sent["message"].as_str().unwrap();
    assert!(message.contains("starts the agent"), "{message}");
    // A refusal says why itself.
    let mut refused = json!({"submitted": false, "rejected": true, "reason": "stopped"});
    explain_waiting(&mut refused);
    assert!(refused["message"].is_null());
}

/// From another computer a lost answer comes as an error in words: the coordinator's, or that of the
/// worker's request ledger after a restart. Any other error is the answer.
#[test]
fn a_send_another_computer_lost_is_asked_for_under_its_own_id_too() {
    use super::resolve::{Target, live_or_exited, send_saved};
    let waits = json!({"id": "h", "submitted": true, "delivery": "waiting", "reason": "ended"});
    for (error, asked) in [
        ("worker_uncertain: the link ended; it may have run", 2),
        (
            "Vendetta restarted while send_message ran; its outcome is uncertain, check before trying again",
            2,
        ),
        (
            "send_message is uncertain: timed out; it ran at most once, check before trying again",
            2,
        ),
        ("worker_unreachable: it is off", 1),
    ] {
        let noted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let first = saving_worker(Some(json!({"error": error})), noted.clone());
        let (Target::Live(target) | Target::Exited(target)) =
            live_or_exited(&first, "claude:past").unwrap();
        let again = || Ok(saving_worker(Some(waits.clone()), noted.clone()));
        let sent = send_saved(&first, again, &target, "go on");
        assert_eq!(sent.is_ok(), asked == 2, "{error}");
        let noted = noted.lock().unwrap();
        assert_eq!(noted.len(), asked, "{error}");
        assert!(
            noted
                .iter()
                .all(|sent| sent["request"] == noted[0]["request"])
        );
    }
}

#[test]
fn create_parses_headless_and_regular_and_rejects_conflicts() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct Cli {
        #[command(subcommand)]
        command: Command,
    }
    let parse = |args: &[&str]| Cli::try_parse_from(["agent"].iter().chain(args));
    let Command::Create(args) = parse(&["create", "--headless"]).unwrap().command else {
        unreachable!()
    };
    assert!(args.headless && !args.regular);
    let Command::Create(args) = parse(&["create", "--regular"]).unwrap().command else {
        unreachable!()
    };
    assert!(args.regular && !args.headless);
    assert!(parse(&["create", "--headless", "--regular"]).is_err());
    assert!(parse(&["create", "--regular", "--placement", "tmux"]).is_err());
    let Command::Create(args) = parse(&["create", "--headless", "--manager"])
        .unwrap()
        .command
    else {
        unreachable!()
    };
    assert!(args.headless && args.manager);
}
