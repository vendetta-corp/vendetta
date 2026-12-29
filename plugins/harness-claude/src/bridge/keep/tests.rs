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
    let mut host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    let mut keeper = Keeper::new(host, Default::default(), Some("")).unwrap();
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
    assert!(keeper.desk.snapshot().goes_on, "it begins at any moment");
    lifecycle(&mut keeper, "started");
    assert!(!keeper.desk.snapshot().goes_on);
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
    let holder = |session, runs: fn(u32, i64) -> bool| adopt::holder(folder.path(), session, runs);
    assert_eq!(holder("one", |_, _| true), Some(7));
    // A file its Claude left behind holds nothing.
    assert_eq!(holder("one", |_, _| false), None);
    assert_eq!(holder("three", |_, _| true), None);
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

#[test]
fn a_late_answer_settles_no_other_command() {
    for subtype in ["success", "error"] {
        let (mut keeper, _folder) = keeper();
        let first = ask(&mut keeper, json!({"op": "interrupt"}));
        let asked = keeper.desk.out.pop().unwrap();
        keeper.desk.host.expire();
        assert!(answered(first).is_some());
        let second = submit(&mut keeper, "hello");
        keeper.heard(&json!({"type": "control_response", "response": {
            "subtype": subtype, "request_id": asked["request_id"], "error": "too late"}}));
        assert!(keeper.desk.host.pending.is_some(), "{subtype}");
        lifecycle(&mut keeper, "queued");
        assert!(answered(second).unwrap().contains(MESSAGE), "{subtype}");
    }
}

#[test]
fn open_prompts_never_outgrow_an_answer() {
    let (mut keeper, _folder) = keeper();
    for at in 0..12 {
        keeper.heard(&json!({"type": "control_request", "request_id": format!("{at:032x}"),
            "request": {"subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": format!("t{at}"),
                "input": {"command": "\"".repeat(16_000)}}}));
    }
    let shown = |keeper: &Keeper| {
        keeper
            .desk
            .host
            .snapshot
            .as_ref()
            .unwrap()
            .approvals
            .clone()
    };
    let mut left = 12;
    // Each is shown and answered in its turn.
    while let Some(first) = shown(&keeper).first().cloned() {
        let bytes = serde_json::to_vec(&shown(&keeper)).unwrap().len();
        assert!(bytes <= super::super::MAX_APPROVALS_BYTES + 2, "{bytes}");
        let approve = json!({"op": "approve", "approval_id": first.id, "allow": true});
        ask(&mut keeper, approve);
        left -= 1;
    }
    assert_eq!(left, 0);
}

/// A process with pipes of its own, held as a started Claude is.
fn held(folder: &std::path::Path, seconds: &str) -> Held {
    use std::os::unix::process::CommandExt;
    let claude = std::process::Command::new("sleep")
        .arg(seconds)
        .process_group(0)
        .spawn()
        .unwrap();
    let pipes = Pipes::make(folder, &nonce().unwrap()).unwrap();
    Held::started(claude, pipes)
}

#[test]
fn a_claude_nobody_was_told_of_ends_and_a_known_one_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(folder.path()).unwrap().join("keep");
    let pipes = || std::fs::read_dir(&folder).unwrap().count();
    // SAFETY: signal 0 only asks.
    let runs = |pid: u32| unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    let untold = held(&folder, "60");
    let pid = untold.pid;
    assert_eq!(pipes(), 3);
    drop(untold);
    assert!(!runs(pid) && pipes() == 0);

    let mut known = held(&folder, "60");
    let pid = known.pid;
    known.told = true;
    drop(known);
    assert!(runs(pid) && pipes() == 3);
    // SAFETY: the process this test started, which nothing else reaps.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
        libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), 0);
    }

    let mut ended = held(&folder, "0");
    ended.told = true;
    ended.child.as_mut().unwrap().wait().unwrap();
    drop(ended);
    assert_eq!(
        pipes(),
        6,
        "the worker reads what is noted of both, and clears them away"
    );
}

#[test]
fn a_flood_is_read_in_parts_and_a_line_too_long_is_passed_over() {
    let folder = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(folder.path()).unwrap().join("keep");
    let mut pipes = Pipes::make(&folder, "flood").unwrap();
    let (_input, mut output) = pipes.ends().unwrap();
    let writes = std::thread::spawn(move || {
        let line = format!("{}\n", json!({"text": "x".repeat(1000)}));
        for _ in 0..4000 {
            output.write_all(line.as_bytes()).unwrap();
        }
        let long = vec![b'x'; 1024 * 1024];
        for _ in 0..65 {
            output.write_all(&long).unwrap();
        }
        output.write_all(b"\n{\"last\":true}\n").unwrap();
        output
    });
    let (mut lines, mut last) = (0, false);
    while !last {
        let read = pipes.read().unwrap();
        assert!(read.len() <= 1100, "{} lines at once", read.len());
        last = read.last().is_some_and(|line| line["last"] == true);
        lines += read.len();
        std::thread::yield_now();
    }
    assert_eq!(lines, 4001);
    writes.join().unwrap();
}

#[test]
fn a_message_of_an_earlier_process_is_not_given_again() {
    let mut ids = Default::default();
    // One lies across what is read at once.
    let text = format!(
        "{}{{\"uuid\":\"{UUID}\"}}\n{{\"x\":\"no-id\"}}",
        "y".repeat(256 * 1024 - 20)
    );
    turns::quoted_ids(text.as_bytes(), &mut ids).unwrap();
    assert_eq!(ids.len(), 1);
    let (mut keeper, _folder) = keeper();
    keeper.turns = turns::Turns::new(ids);
    let worker = submit(&mut keeper, "hello");
    assert!(keeper.desk.out.is_empty());
    assert!(answered(worker).unwrap().contains("\"read\""));
}

/// The keeper after `was`, which ended with nothing said: Claude answered it with `state` and `open`.
fn next(
    was: &Keeper,
    before: HashSet<u128>,
    state: &str,
    open: Value,
) -> (Keeper, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let was_of = &was.desk.host.identity;
    let identity = Identity {
        provider: ID.to_string(),
        pid: was_of.pid,
        process_start: was_of.process_start.clone(),
        session_id: was_of.session_id.clone(),
    };
    let host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    let mut keeper = Keeper::over(host, before, &was.noted()).unwrap();
    let id = keeper.desk.out[0]["request_id"].clone();
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": id, "pending_permission_requests": open,
        "response": {"claude_code_version": "2.1.358", "commands": [], "session_state": state}}}),
    );
    keeper.desk.out.clear();
    (keeper, folder)
}

#[test]
fn the_next_keeper_shows_an_open_prompt_again_and_answers_it() {
    let (mut was, _folder) = keeper();
    runs(&mut was, "running");
    hears(&mut was, ASKS);
    let asks: Value = serde_json::from_str(ASKS).unwrap();
    let (mut keeper, _folder) = next(&was, Default::default(), "requires_action", json!([asks]));
    assert_eq!(state(&keeper), State::Approval);
    let approval = |keeper: &Keeper| {
        let snapshot = keeper.desk.host.snapshot.as_ref().unwrap();
        let [open] = &snapshot.approvals[..] else {
            panic!("one prompt")
        };
        open.id.clone()
    };
    assert_eq!(approval(&keeper), approval(&was));
    // Said twice, it is one.
    keeper.heard(&asks);
    let id = approval(&keeper);
    let _worker = ask(
        &mut keeper,
        json!({"op": "approve", "approval_id": id, "allow": true}),
    );
    let [answer] = &keeper.desk.out[..] else {
        panic!("one answer")
    };
    assert_eq!(answer["response"]["request_id"], asks["request_id"]);
    assert_eq!(state(&keeper), State::Running);
}

#[test]
fn the_next_keeper_knows_what_became_of_a_message() {
    let fate = |keeper: &mut Keeper| {
        let again = submit(keeper, "hello");
        (answered(again), keeper.desk.out.len())
    };
    let given = |sure: bool| {
        let (mut was, folder) = keeper();
        runs(&mut was, "running");
        let worker = submit(&mut was, "hello");
        if sure {
            lifecycle(&mut was, "queued");
        }
        drop((worker, folder));
        was
    };
    // It has it, and has not read it.
    let (mut keeper, _folder) = next(&given(true), Default::default(), "running", json!([]));
    let (said, sent) = fate(&mut keeper);
    assert!(said.unwrap().contains("waiting") && sent == 0);
    lifecycle(&mut keeper, "started");
    assert!(fate(&mut keeper).0.unwrap().contains("read"));
    // At rest, it read it.
    let (mut keeper, _folder) = next(&given(true), Default::default(), "idle", json!([]));
    assert!(fate(&mut keeper).0.unwrap().contains("read"));
    // Claude never said it has it: given again, under the same id.
    let (mut keeper, _folder) = next(&given(false), Default::default(), "running", json!([]));
    let (said, sent) = fate(&mut keeper);
    assert!(said.is_none() && sent == 1);
    assert_eq!(keeper.desk.out[0]["uuid"], UUID);
    // It had it after all, and reads it now.
    lifecycle(&mut keeper, "started");
    let (said, _) = fate(&mut keeper);
    assert!(said.unwrap().contains("read"));
    // Unless its transcript has it.
    let before = HashSet::from([u128::from_str_radix(MESSAGE, 16).unwrap()]);
    let (mut keeper, _folder) = next(&given(false), before, "running", json!([]));
    let (said, sent) = fate(&mut keeper);
    assert!(said.unwrap().contains("read") && sent == 0);
}

#[test]
fn initialize_registers_hooks_and_appends_owner_note_and_workflows() {
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: "f1bc30ff-acfd-4994-8c05-43957680a635".into(),
    };
    let mut host = Host::new(identity.clone(), folder.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    let keeper = Keeper::new(host, Default::default(), Some("Custom workflow rule.")).unwrap();
    let [first] = &keeper.desk.out[..] else {
        panic!("one initialize request")
    };
    let req = &first["request"];
    assert_eq!(req["subtype"], "initialize");
    assert_eq!(req["hooks"]["Stop"][0]["hookCallbackIds"], json!(["stop"]));
    assert_eq!(req["hooks"]["Stop"][0]["timeout"], 10);
    assert_eq!(
        req["hooks"]["PostToolUse"][0]["matcher"],
        "Write|Edit|MultiEdit"
    );
    assert_eq!(req["hooks"]["PostToolUse"][0]["timeout"], 10);
    assert_eq!(
        req["hooks"]["PostToolUse"][0]["hookCallbackIds"],
        json!(["post"])
    );
    let prompt = req["appendSystemPrompt"].as_str().unwrap();
    assert!(prompt.starts_with(native::OWNER_NOTE), "{prompt}");
    assert!(prompt.ends_with("Custom workflow rule."), "{prompt}");

    // A rejoin registers hooks again and does not resend appendSystemPrompt.
    let mut host2 = Host::new(identity, folder.path().join("record2.json"), &[]).unwrap();
    host2.headless = true;
    let rejoined = Keeper::over(host2, Default::default(), &keeper.noted()).unwrap();
    let req2 = &rejoined.desk.out[0]["request"];
    assert_eq!(req2["hooks"]["Stop"][0]["hookCallbackIds"], json!(["stop"]));
    assert!(req2["appendSystemPrompt"].is_null());

    // One source of truth: the Mod's register.js carries the exact same OWNER_NOTE.
    let register_js = include_str!("../../../integrations/hooks/register.js");
    assert!(
        register_js.contains(native::OWNER_NOTE),
        "register.js OWNER_NOTE drifted from vendetta_harness::native::OWNER_NOTE"
    );
}

#[test]
fn stop_hook_sends_back_broken_links_once_per_turn() {
    fn bad_links(_reply: &str) -> Vec<(String, String)> {
        vec![("vendetta://conversation/00".into(), "not found".into())]
    }
    fn no_links(_reply: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    fn no_project(_path: &str) -> Option<String> {
        None
    }

    let (mut keeper, _folder) = keeper();
    keeper.hooks = hooks::Hooks::with_checks(bad_links, no_project);

    // Recorded Stop hook_callback shape from Claude 2.1.358 (t5skills-dir.jsonl).
    let stop_line = |req_id: &str, active: bool, prompt_id: &str, msg: &str| {
        json!({
            "type": "control_request",
            "request_id": req_id,
            "request": {
                "subtype": "hook_callback",
                "callback_id": "stop",
                "input": {
                    "session_id": "fd086173-9a5f-4c0b-b29a-86d0e4d86737",
                    "cwd": "/tmp/p",
                    "prompt_id": prompt_id,
                    "hook_event_name": "Stop",
                    "stop_hook_active": active,
                    "last_assistant_message": msg,
                    "background_tasks": [],
                    "session_crons": []
                },
                "tool_use_id": "42c8b63d-b335-4f50-97da-50fa2adddacb"
            }
        })
    };

    // First Stop with a broken vendetta:// link blocks with the standard notice.
    let first = stop_line("r1", false, "p1", "See [it](vendetta://conversation/00).");
    assert!(
        keeper
            .hooks
            .callback(&mut keeper.desk, "r1", &first["request"])
    );
    let reply = keeper.desk.out.pop().unwrap();
    assert_eq!(reply["response"]["request_id"], "r1");
    assert_eq!(reply["response"]["response"]["decision"], "block");
    let reason = reply["response"]["response"]["reason"].as_str().unwrap();
    assert!(reason.starts_with(native::LINKS_NOTICE), "{reason}");
    assert!(reason.contains("vendetta://conversation/00: not found"));

    // Second Stop in the same turn (stop_hook_active: true) lets the reply through.
    let second = stop_line("r2", true, "p1", "Still vendetta://conversation/00.");
    assert!(
        !keeper
            .hooks
            .callback(&mut keeper.desk, "r2", &second["request"])
    );
    let reply = keeper.desk.out.pop().unwrap();
    assert_eq!(reply["response"]["response"], json!({}));

    // Even across a keeper restart, the same prompt_id is not blocked twice.
    let (mut next_keeper, _folder2) = next(&keeper, Default::default(), "running", json!([]));
    next_keeper.hooks = hooks::Hooks::with_checks(bad_links, no_project);
    next_keeper
        .hooks
        .restore(&mut next_keeper.desk, &keeper.noted()["hooks"]);
    next_keeper.heard(&stop_line(
        "r3",
        false,
        "p1",
        "See vendetta://conversation/00.",
    ));
    assert_eq!(
        next_keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // A new turn with no vendetta:// link passes without calling the check.
    keeper.heard(&stop_line("r4", false, "p2", "Plain reply with no links."));
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // A subagent Stop hook is never blocked.
    let mut sub = stop_line("r5", false, "p3", "See vendetta://conversation/00.");
    sub["request"]["input"]["agent_id"] = json!("agent_1");
    keeper.heard(&sub);
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // A failing/empty check passes the reply through.
    keeper.hooks = hooks::Hooks::with_checks(no_links, no_project);
    keeper.heard(&stop_line(
        "r6",
        false,
        "p4",
        "See vendetta://conversation/00.",
    ));
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );
}

#[test]
fn post_tool_use_checks_written_vendetta_toml_and_stays_silent_otherwise() {
    fn no_links(_reply: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    fn bad_project(_path: &str) -> Option<String> {
        Some("unknown field `foo`".into())
    }
    fn ok_project(_path: &str) -> Option<String> {
        None
    }

    let post_line = |req_id: &str, tool: &str, path: &str| {
        json!({
            "type": "control_request",
            "request_id": req_id,
            "request": {
                "subtype": "hook_callback",
                "callback_id": "post",
                "input": {
                    "session_id": "fd086173-9a5f-4c0b-b29a-86d0e4d86737",
                    "cwd": "/tmp/p",
                    "hook_event_name": "PostToolUse",
                    "tool_name": tool,
                    "tool_input": {"file_path": path, "content": "x"},
                    "tool_use_id": "toolu_adc536ae273947d1aab0"
                },
                "tool_use_id": "toolu_adc536ae273947d1aab0"
            }
        })
    };

    let (mut keeper, _folder) = keeper();
    keeper.hooks = hooks::Hooks::with_checks(no_links, bad_project);

    // Write of vendetta.toml returns PostToolUse additionalContext with the error.
    keeper.heard(&post_line("p1", "Write", "/tmp/p/vendetta.toml"));
    let reply = keeper.desk.out.pop().unwrap();
    let out = &reply["response"]["response"]["hookSpecificOutput"];
    assert_eq!(out["hookEventName"], "PostToolUse");
    let ctx = out["additionalContext"].as_str().unwrap();
    assert!(
        ctx.contains("/tmp/p/vendetta.toml does not check: unknown field `foo`"),
        "{ctx}"
    );

    // Non-vendetta.toml files stay silent.
    keeper.heard(&post_line("p2", "Edit", "/tmp/p/Cargo.toml"));
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // Valid or failed check stays silent.
    keeper.hooks = hooks::Hooks::with_checks(no_links, ok_project);
    keeper.heard(&post_line("p3", "Edit", "/tmp/p/vendetta.toml"));
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );

    // Unknown callback_id answers {} without error.
    keeper.heard(&json!({
        "type": "control_request",
        "request_id": "u1",
        "request": {"subtype": "hook_callback", "callback_id": "unknown", "input": {}}
    }));
    assert_eq!(
        keeper.desk.out.pop().unwrap()["response"]["response"],
        json!({})
    );
}
