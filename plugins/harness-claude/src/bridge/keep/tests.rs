//! The keeper told the lines a real Claude wrote (2.1.358), and what it says back.

use super::super::wire::Pending;
use super::*;
use std::io::Read;
use std::os::unix::net::UnixStream;
use vendetta_harness::native::Delivery;

const MESSAGE: &str = "2b6cf5a6c0e447d4982e1d7e64ad2116";
const UUID: &str = "2b6cf5a6-c0e4-47d4-982e-1d7e64ad2116";
const ASKS: &str = r#"{"type":"control_request","request_id":"279a1c1b-c7d5-4b3b-bb99-02e50447440c","request":{"subtype":"can_use_tool","tool_name":"Bash","display_name":"Bash","input":{"command":"touch made.txt && echo hi","description":"Make"},"description":"Make","permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"}],"tool_use_id":"toolu_52ce9e9c07174ecfb0de"}}"#;

/// A keeper whose Claude answered the first request, and nothing on its way.
fn keeper() -> (Keeper, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: "f1bc30ff-acfd-4994-8c05-43957680a635".into(),
    };
    let mut host = Host::new(identity, folder.path().join("record.json"), &[]);
    host.headless = true;
    let mut keeper = Keeper::new(host, false).unwrap();
    keeper.settle();
    assert_eq!(state(&keeper), State::Unknown);
    let [first] = &keeper.desk.out[..] else {
        panic!("one first request")
    };
    let id = first["request_id"].clone();
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success", "request_id": id,
        "response": {"claude_code_version": "2.1.358",
            "commands": [{"name": "compact", "aliases": []}, {"name": "clear", "aliases": ["reset", "new"]}]}}}),
    );
    keeper.desk.out.clear();
    assert!(keeper.unfit.is_none());
    assert_eq!(state(&keeper), State::Idle);
    (keeper, folder)
}

fn state(keeper: &Keeper) -> State {
    keeper.desk.host.snapshot.as_ref().unwrap().state
}

fn hears(keeper: &mut Keeper, line: &str) {
    keeper.heard(&serde_json::from_str(line).unwrap());
}

fn runs(keeper: &mut Keeper, state: &str) {
    keeper.heard(
        &json!({"type": "system", "subtype": "session_state_changed", "state": state,
        "uuid": "3f59c59b-9bb3-4589-a4cf-20a4a994a5d9"}),
    );
}

fn lifecycle(keeper: &mut Keeper, state: &str) {
    keeper.heard(&json!({"type": "command_lifecycle", "command_uuid": UUID, "state": state}));
}

/// `command` as the worker gives it, and where its answer comes.
fn ask(keeper: &mut Keeper, command: Value) -> UnixStream {
    let (stream, worker) = UnixStream::pair().unwrap();
    let id = command["id"].as_str().unwrap_or("command").to_owned();
    keeper.desk.host.pending = Some(Pending {
        submit: command["op"] == "submit",
        approval: command["approval_id"].as_str().map(str::to_owned),
        session_id: keeper.desk.host.identity.session_id.clone(),
        command: None,
        stream,
        deadline: Instant::now() + Duration::from_secs(60),
        dispatched: true,
        queued: None,
        id,
    });
    keeper.asked(&command);
    worker
}

fn submit(keeper: &mut Keeper, text: &str) -> UnixStream {
    ask(keeper, json!({"op": "submit", "id": MESSAGE, "text": text}))
}

/// The answer the worker has by now.
fn answered(mut worker: UnixStream) -> Option<String> {
    worker.set_nonblocking(true).unwrap();
    let mut said = String::new();
    let _ = worker.read_to_string(&mut said);
    (!said.is_empty()).then_some(said)
}

#[test]
fn a_message_goes_under_its_id_and_is_given_then_read() {
    let (mut keeper, _folder) = keeper();
    let worker = submit(&mut keeper, "hello");
    let [given] = &keeper.desk.out[..] else {
        panic!("one line")
    };
    assert_eq!(given["uuid"], UUID);
    assert_eq!(
        given["message"],
        json!({"role": "user", "content": "hello"})
    );
    // Nothing is said of it before Claude has it.
    assert!(keeper.desk.host.pending.is_some());
    runs(&mut keeper, "running");
    lifecycle(&mut keeper, "queued");
    let said = answered(worker).unwrap();
    assert!(said.contains("\"ok\":true"), "{said}");
    let fate = |keeper: &Keeper| keeper.desk.host.deliveries.back().cloned().unwrap().1;
    assert_eq!(fate(&keeper), Delivery::Waiting);
    lifecycle(&mut keeper, "started");
    assert_eq!(fate(&keeper), Delivery::Read);
    // Claude may say `queued` again of one it began.
    lifecycle(&mut keeper, "queued");
    assert_eq!(fate(&keeper), Delivery::Read);
    hears(
        &mut keeper,
        r#"{"type":"user","message":{"role":"user","content":"hello"},"parent_tool_use_id":null,"uuid":"2b6cf5a6-c0e4-47d4-982e-1d7e64ad2116","isReplay":true}"#,
    );
    let row = keeper.desk.host.rows.back().unwrap();
    assert_eq!((row.id.as_str(), row.row.as_str()), (MESSAGE, UUID));
    assert_eq!(state(&keeper), State::Running);
    runs(&mut keeper, "idle");
    assert_eq!(state(&keeper), State::Idle);
    // The same id again is told how it stands, and nothing goes to Claude.
    keeper.desk.out.clear();
    let again = submit(&mut keeper, "hello");
    assert!(keeper.desk.out.is_empty());
    assert!(answered(again).unwrap().contains("\"ok\":true"));
}

#[test]
fn what_it_cannot_take_is_refused_in_a_sentence() {
    for (text, running, why) in [
        ("!ls", false, "`!`"),
        ("/clear", false, "/clear"),
        ("/new", false, "/new"),
        ("/model opus", false, "/model"),
        ("/memory", false, "no /memory"),
        ("/compact", true, "middle of a turn"),
    ] {
        let (mut keeper, _folder) = keeper();
        if running {
            runs(&mut keeper, "running");
        }
        let said = answered(submit(&mut keeper, text)).unwrap();
        assert!(
            said.contains("\"rejected\":true") && said.contains(why),
            "{said}"
        );
        assert!(keeper.desk.out.is_empty(), "{text}");
    }
    let (mut keeper, _folder) = keeper();
    for command in [
        json!({"op": "answer"}),
        json!({"op": "interrupt", "held": true}),
    ] {
        let said = answered(ask(&mut keeper, command)).unwrap();
        assert!(said.contains("without a terminal"), "{said}");
    }
}

#[test]
fn a_command_goes_as_it_is_and_a_path_as_words() {
    let (mut keeper, _folder) = keeper();
    let _worker = submit(&mut keeper, "/compact");
    assert_eq!(keeper.desk.out[0]["message"]["content"], "/compact");
    let (mut keeper, _folder) = self::keeper();
    let _worker = submit(&mut keeper, "/etc/hosts is wrong");
    assert_eq!(
        keeper.desk.out[0]["message"]["content"],
        "\u{2060}/etc/hosts is wrong"
    );
}

#[test]
fn a_permission_prompt_is_shown_whole_and_answered_once() {
    for allow in [true, false] {
        let (mut keeper, _folder) = keeper();
        runs(&mut keeper, "running");
        hears(&mut keeper, ASKS);
        assert_eq!(state(&keeper), State::Approval);
        let shown = keeper.desk.host.snapshot.as_ref().unwrap().approvals[0].clone();
        assert_eq!(shown.input["command"], "touch made.txt && echo hi");
        assert!(shown.whole && shown.full["description"] == "Make");
        assert!(keeper.desk.out.is_empty());
        let approve = json!({"op": "approve", "approval_id": shown.id, "allow": allow});
        let said = answered(ask(&mut keeper, approve.clone())).unwrap();
        assert!(said.contains("\"ok\":true"), "{said}");
        let response = &keeper.desk.out[0]["response"];
        assert_eq!(
            response["request_id"],
            "279a1c1b-c7d5-4b3b-bb99-02e50447440c"
        );
        let answer = &response["response"];
        assert_eq!(answer["behavior"], if allow { "allow" } else { "deny" });
        // Only this call: nothing of what Claude suggests to allow for good.
        assert!(answer["updatedPermissions"].is_null());
        assert_eq!(
            answer["updatedInput"]["command"] == "touch made.txt && echo hi",
            allow
        );
        assert_eq!(state(&keeper), State::Running);
        let said = answered(ask(&mut keeper, approve)).unwrap();
        assert!(said.contains("no longer open"), "{said}");
        assert_eq!(keeper.desk.out.len(), 1);
    }
}

#[test]
fn a_prompt_claude_takes_back_is_shown_no_more() {
    let (mut keeper, _folder) = keeper();
    hears(&mut keeper, ASKS);
    hears(
        &mut keeper,
        r#"{"type":"control_cancel_request","request_id":"279a1c1b-c7d5-4b3b-bb99-02e50447440c"}"#,
    );
    assert_eq!(state(&keeper), State::Idle);
    assert!(keeper.desk.out.is_empty());
}

#[test]
fn no_turn_waits_for_what_nobody_can_answer() {
    let (mut keeper, _folder) = keeper();
    for (request, says) in [
        (
            json!({"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": {}}),
            "deny",
        ),
        (
            json!({"subtype": "can_use_tool", "tool_name": "ExitPlanMode", "input": {}}),
            "deny",
        ),
        (json!({"subtype": "elicitation"}), "decline"),
        (json!({"subtype": "unheard_of"}), "does not answer"),
    ] {
        keeper
            .heard(&json!({"type": "control_request", "request_id": "asked", "request": request}));
        let reply = keeper.desk.out.pop().unwrap();
        assert_eq!(reply["response"]["request_id"], "asked");
        assert!(reply.to_string().contains(says), "{reply}");
        assert_eq!(state(&keeper), State::Idle);
    }
}

#[test]
fn an_interrupt_is_settled_by_claudes_answer() {
    let (mut keeper, _folder) = keeper();
    let worker = ask(&mut keeper, json!({"op": "interrupt"}));
    let asked = keeper.desk.out.pop().unwrap();
    assert_eq!(asked["request"]["subtype"], "interrupt");
    assert!(keeper.desk.host.pending.is_some());
    keeper.heard(&json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": asked["request_id"]}}));
    let said = answered(worker).unwrap();
    assert!(said.contains("\"ok\":true"), "{said}");
}

#[test]
fn an_old_claude_is_not_kept() {
    for (version, fits) in [
        ("2.1.357", false),
        ("2.1.358", true),
        ("2.2.0", true),
        ("?", false),
    ] {
        let said = start::fits(&json!({"claude_code_version": version}));
        assert_eq!(said.is_ok(), fits, "{version}: {said:?}");
    }
}

#[test]
fn one_claude_has_a_conversation() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, said: &str| std::fs::write(folder.path().join(name), said).unwrap();
    write("7.json", r#"{"pid":7,"sessionId":"one"}"#);
    write("8.json", r#"{"pid":8,"sessionId":"two"}"#);
    write("9.json", "half");
    let holder = |session, runs: fn(u32) -> bool| adopt::holder(folder.path(), session, runs);
    assert_eq!(holder("one", |_| true), Some(7));
    // A file its Claude left behind holds nothing.
    assert_eq!(holder("one", |_| false), None);
    assert_eq!(holder("three", |_| true), None);
}

#[test]
fn a_launch_names_its_conversation() {
    let launch = |words: &[&str]| {
        start::Launch::read(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>())
    };
    let new = launch(&["--", "env", "--", "claude", "--model", "opus"]).unwrap();
    assert!(!new.resumed && new.session.len() == 36);
    let old = launch(&["claude", "--resume", UUID]).unwrap();
    assert!(old.resumed && old.session == UUID);
    let file = format!("/home/me/.claude/projects/-home-me/{UUID}.jsonl");
    let old = launch(&["claude", "--resume", &file]).unwrap();
    assert!(old.resumed && old.session == UUID);
    assert!(launch(&["claude", "--settings", "{}"]).is_err());
    assert!(launch(&["env"]).is_err());
}
