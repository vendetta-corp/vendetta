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
    let mut keeper = Keeper::new(host, Default::default()).unwrap();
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
fn background_tasks_and_servers_set_background_and_goes_on() {
    let (mut keeper, folder) = keeper();
    // Recorded line from t6.jsonl, plus an ambient entry which must be ignored.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bbtxauqeg","run_id":"0my81fotq-761346ce","task_type":"local_bash","description":"x","start_time":1798508350574},{"task_id":"amb1","task_type":"local_bash","description":"housekeeping","ambient":true}],"uuid":"2b0c8dd8-2cbb-4054-a0a4-97058b14dc59","session_id":"10b59270-44a8-4c5d-a5a0-d1cd1909caa8"}"#,
    );
    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    assert_eq!(snap.background.len(), 1);
    assert_eq!(snap.background[0].id, "bbtxauqeg");
    assert_eq!(
        snap.background[0].kind,
        vendetta_harness::status::BackgroundKind::Shell
    );
    assert!(snap.goes_on);

    // Written record shows the agent working on background work while idle.
    keeper.desk.host.healthy = Some(Instant::now());
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    let shown = record.hook.background_shown();
    assert_eq!(shown.state, State::Running);
    assert_eq!(shown.background_jobs(), 1);

    // Once judged a steady server (listening for 5 s), it no longer keeps the agent working.
    let start = Instant::now();
    let judge = keeper
        .desk
        .host
        .serving
        .entry("bbtxauqeg".into())
        .or_default();
    let listeners = HashSet::from([8080]);
    judge.read(&listeners, start);
    judge.read(&listeners, start + Duration::from_secs(6));
    assert!(judge.serving());
    keeper.settle();
    assert!(!keeper.desk.host.snapshot.as_ref().unwrap().goes_on);
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    let shown = record.hook.background_shown();
    assert_eq!(shown.state, State::Idle);
    assert_eq!(shown.background_jobs(), 0);
    assert!(shown.background[0].serving);

    // Recorded empty list clears background tasks.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#,
    );
    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    assert!(snap.background.is_empty());
    assert!(!snap.goes_on);
}

#[test]
fn subagents_track_description_kind_model_activity_tools_and_waiting() {
    let (mut keeper, _folder) = keeper();
    // Recorded lines from t6.jsonl: a sub-agent starts, runs Bash, reports progress, then finishes.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"a103508e8d853a604","run_id":"0my81fr2b-be8806ed","task_type":"local_agent","subagent_type":"general-purpose","description":"sub","start_time":1798508353475}]}"#,
    );
    hears(
        &mut keeper,
        r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_10d6f20b62b14db4987c","type":"tool_result","content":[]}]},"parent_tool_use_id":null,"tool_use_result":{"isAsync":true,"status":"async_launched","agentId":"a103508e8d853a604","description":"sub","resolvedModel":"claude-sonnet-5-6"}}"#,
    );
    hears(
        &mut keeper,
        r#"{"type":"assistant","message":{"id":"msg_stand_in_6","role":"assistant","model":"claude-sonnet-4-5","content":[{"type":"tool_use","id":"toolu_a08313467ab64fdd98f7","name":"Bash","input":{"command":"sleep 1","description":"y"}}]},"parent_tool_use_id":"toolu_10d6f20b62b14db4987c","agent_id":"a103508e8d853a604","subagent_type":"general-purpose","task_description":"sub"}"#,
    );
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"task_progress","task_id":"a103508e8d853a604","description":"Running y","subagent_type":"general-purpose","last_tool_name":"Bash"}"#,
    );
    // Sub-agent asks for permission -> Waiting.
    hears(
        &mut keeper,
        r#"{"type":"control_request","request_id":"11111111-2222-3333-4444-555555555555","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"touch sub"},"tool_use_id":"toolu_sub_ask","agent_id":"a103508e8d853a604"}}"#,
    );
    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    assert_eq!(snap.subagents.len(), 1);
    let sub = &snap.subagents[0];
    assert_eq!(sub.id, "a103508e8d853a604");
    assert_eq!(sub.description, "sub");
    assert_eq!(sub.kind.as_deref(), Some("general-purpose"));
    assert_eq!(sub.model.as_deref(), Some("Sonnet 5.6"));
    assert_eq!(sub.activity.as_deref(), Some("Running y"));
    assert_eq!(sub.status, native::SubagentStatus::Waiting);
    assert_eq!(sub.tools.len(), 1);
    assert_eq!(sub.tools[0].name, "Bash");
    assert!(!sub.tools[0].done);
    assert_eq!(snap.shown.len(), 1);

    // Answering the approval returns the sub-agent to Running.
    let approval_id = snap.approvals[0].id.clone();
    let _ = ask(
        &mut keeper,
        json!({"op": "approve", "approval_id": approval_id, "allow": true}),
    );
    assert_eq!(
        keeper.desk.host.snapshot.as_ref().unwrap().subagents[0].status,
        native::SubagentStatus::Running
    );

    // Tool finishes -> done: true.
    hears(
        &mut keeper,
        r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_a08313467ab64fdd98f7","type":"tool_result","content":"ok","is_error":false}]},"parent_tool_use_id":"toolu_10d6f20b62b14db4987c","agent_id":"a103508e8d853a604"}"#,
    );
    assert!(keeper.desk.host.snapshot.as_ref().unwrap().subagents[0].tools[0].done);

    // Sub-agent finishes -> removed from subagents.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"task_notification","task_id":"a103508e8d853a604","status":"completed"}"#,
    );
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#,
    );
    assert!(
        keeper
            .desk
            .host
            .snapshot
            .as_ref()
            .unwrap()
            .subagents
            .is_empty()
    );
}

#[test]
fn wakeups_come_from_stop_hook_session_crons_and_rejoin() {
    let (mut was, _folder) = keeper();
    // Root Stop hook_callback with one scheduled session cron (StopHookInput).
    was.work.heard(
        &mut was.desk,
        &json!({
            "type": "control_request",
            "request_id": "hook-1",
            "request": {
                "subtype": "hook_callback",
                "callback_id": "stop",
                "input": {
                    "hook_event_name": "Stop",
                    "stop_hook_active": false,
                    "session_crons": [{
                        "id": "cron-1",
                        "schedule": "*/5 * * * *",
                        "recurring": false,
                        "prompt": "SECRET_WAKEUP_PROMPT"
                    }]
                }
            }
        }),
    );
    was.settle();
    assert!(was.desk.host.snapshot.as_ref().unwrap().goes_on);
    // Work answers nothing for hook_callback (4b answers it).
    assert!(was.desk.out.is_empty());
    // Nothing of the prompt goes into noted().
    let noted = was.noted().to_string();
    assert!(!noted.contains("SECRET_WAKEUP_PROMPT"), "{noted}");
    assert_eq!(was.noted()["work"]["wakeups"], 1);

    // A subagent Stop hook (with agent_id) does not overwrite root wakeups.
    was.work.heard(
        &mut was.desk,
        &json!({
            "type": "control_request",
            "request_id": "hook-sub",
            "request": {
                "subtype": "hook_callback",
                "callback_id": "stop",
                "input": {
                    "hook_event_name": "Stop",
                    "agent_id": "sub-1",
                    "stop_hook_active": false,
                    "session_crons": []
                }
            }
        }),
    );
    was.settle();
    assert!(was.desk.host.snapshot.as_ref().unwrap().goes_on);

    // New keeper rejoins with work_in_flight.session_crons == 1 -> stays goes_on.
    let folder = tempfile::tempdir().unwrap();
    let was_of = &was.desk.host.identity;
    let identity = Identity {
        provider: ID.to_string(),
        pid: was_of.pid,
        process_start: was_of.process_start.clone(),
        session_id: was_of.session_id.clone(),
    };
    let host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    let mut rejoined = Keeper::over(host, Default::default(), &was.noted()).unwrap();
    let id = rejoined.desk.out[0]["request_id"].clone();
    rejoined.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": id,
            "response": {
                "claude_code_version": "2.1.358",
                "commands": [],
                "session_state": "idle",
                "work_in_flight": {"background_tasks": 0, "session_crons": 1}
            }
        }
    }));
    assert!(rejoined.desk.host.snapshot.as_ref().unwrap().goes_on);

    // Next Stop hook reports empty session_crons -> wake-up is over.
    rejoined.work.heard(
        &mut rejoined.desk,
        &json!({
            "type": "control_request",
            "request_id": "hook-2",
            "request": {
                "subtype": "hook_callback",
                "callback_id": "stop",
                "input": {
                    "hook_event_name": "Stop",
                    "stop_hook_active": false,
                    "session_crons": []
                }
            }
        }),
    );
    rejoined.settle();
    assert!(!rejoined.desk.host.snapshot.as_ref().unwrap().goes_on);
}

#[test]
fn context_cost_model_and_effort_refresh_on_change_not_timer() {
    let folder = tempfile::tempdir().unwrap();
    let identity = Identity {
        provider: ID.to_string(),
        pid: 999_999_999,
        process_start: "1".into(),
        session_id: "f1bc30ff-acfd-4994-8c05-43957680a635".into(),
    };
    let mut host = Host::new(identity, folder.path().join("record.json"), &[]).unwrap();
    host.headless = true;
    let mut keeper = Keeper::new(host, Default::default()).unwrap();
    let init_id = keeper.desk.out[0]["request_id"].clone();
    keeper.desk.out.clear();
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": init_id,
            "response": {"claude_code_version": "2.1.358", "commands": []}
        }
    }));

    // After initialize, keeper asks get_settings, get_usage, get_context_usage once.
    let find_req = |out: &[Value], subtype: &str| {
        out.iter()
            .find(|m| m["request"]["subtype"] == subtype)
            .map(|m| m["request_id"].as_str().unwrap().to_owned())
    };
    let settings_id = find_req(&keeper.desk.out, "get_settings").unwrap();
    let usage_id = find_req(&keeper.desk.out, "get_usage").unwrap();
    let context_id = find_req(&keeper.desk.out, "get_context_usage").unwrap();
    keeper.desk.out.clear();

    // Feed recorded/documented responses (SDKControlGetUsageResponse: percentage 0-100, 4 windows).
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": context_id,
            "response": {"totalTokens": 17994, "maxTokens": 400000, "rawMaxTokens": 400000, "percentage": 4}
        }
    }));
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": usage_id,
            "response": {
                "session": {"total_cost_usd": 0.0105},
                "rate_limits": {
                    "five_hour": {"utilization": 0.5, "resets_at": "2026-12-30T10:00:00Z"},
                    "seven_day": {"utilization": 12.0, "resets_at": "2027-01-05T00:00:00Z"},
                    "seven_day_oauth_apps": {"utilization": 50.0, "resets_at": "2027-01-05T00:00:00Z"},
                    "extra_usage": {"is_enabled": true, "utilization": 80.0},
                    "model_scoped": [{"display_name": "Fable", "utilization": 20.0, "resets_at": null}]
                }
            }
        }
    }));
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": settings_id,
            "response": {"applied": {"model": "claude-sonnet-5-6", "effort": "medium"}}
        }
    }));

    let snap = keeper.desk.host.snapshot.as_ref().unwrap();
    let usage = snap.usage.as_ref().unwrap();
    assert_eq!(usage.cost_usd, Some(0.0105));
    // 0.5% stays 0.5% (not 50%); only the four named windows are kept.
    assert_eq!(usage.limits.len(), 2);
    assert_eq!(usage.limits[0].kind, "five_hour");
    assert_eq!(usage.limits[0].used_percent, 0.5);
    assert_eq!(usage.limits[1].kind, "seven_day");
    assert_eq!(usage.limits[1].used_percent, 12.0);
    let ctx = usage.context.as_ref().unwrap();
    assert_eq!((ctx.used, ctx.window), (17994, Some(400000)));
    let running = snap.effort.as_ref().unwrap().running(None);
    assert_eq!(running.model, "Sonnet 5.6");
    assert_eq!(running.effort.as_deref(), Some("medium"));
    assert!(keeper.desk.host.choice_ms.is_none());

    // A result updates cost immediately and asks for fresh context & usage.
    hears(
        &mut keeper,
        r#"{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.021,"modelUsage":{"claude-sonnet-5-6":{"contextWindow":1000000}}}"#,
    );
    assert_eq!(
        keeper
            .desk
            .host
            .snapshot
            .as_ref()
            .unwrap()
            .usage
            .as_ref()
            .unwrap()
            .cost_usd,
        Some(0.021)
    );
    assert!(find_req(&keeper.desk.out, "get_context_usage").is_some());
    assert!(find_req(&keeper.desk.out, "get_usage").is_some());
    keeper.desk.out.clear();

    // Model switch triggers get_settings and bumps choice_ms when applied model changes.
    hears(
        &mut keeper,
        r#"{"type":"user","message":{"role":"user","content":"<local-command-stdout>Set model to `opus (claude-opus-5-6)`</local-command-stdout>"},"parent_tool_use_id":null}"#,
    );
    let next_settings = find_req(&keeper.desk.out, "get_settings").unwrap();
    keeper.heard(&json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": next_settings,
            "response": {"applied": {"model": "claude-opus-5-6", "effort": "high"}}
        }
    }));
    let running = keeper
        .desk
        .host
        .snapshot
        .as_ref()
        .unwrap()
        .effort
        .as_ref()
        .unwrap()
        .running(None);
    assert_eq!(running.model, "Opus 5.6");
    assert_eq!(running.effort.as_deref(), Some("high"));
    assert!(keeper.desk.host.choice_ms.is_some());
}

#[test]
fn rate_limits_and_auth_failure_set_record_and_clear_on_next_turn() {
    let (mut keeper, folder) = keeper();
    let future = chrono::Utc::now() + chrono::Duration::hours(2);
    let future_secs = future.timestamp();
    let future_ms = future_secs * 1000;

    // SDKRateLimitEvent: utilization is a fraction (0.87 -> 87%), resetsAt is unix seconds.
    keeper.heard(&json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "status": "allowed_warning",
            "rateLimitType": "five_hour",
            "resetsAt": future_secs,
            "utilization": 0.87
        }
    }));
    let limits = &keeper
        .desk
        .host
        .snapshot
        .as_ref()
        .unwrap()
        .usage
        .as_ref()
        .unwrap()
        .limits;
    assert_eq!(limits[0].used_percent, 87.0);
    assert!(keeper.desk.host.snapshot.as_ref().unwrap().limit.is_none());

    // Rejected rate_limit_event sets snapshot.limit and Host::write records State::Limited + limit_resets_ms.
    keeper.heard(&json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "status": "rejected",
            "rateLimitType": "five_hour",
            "resetsAt": future_secs,
            "utilization": 1.0
        }
    }));
    keeper.desk.host.healthy = Some(Instant::now());
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    assert_eq!(record.hook.state, State::Limited);
    assert_eq!(record.hook.limit_resets_ms, Some(future_ms));

    // Starting a new turn clears the limit.
    runs(&mut keeper, "running");
    assert!(keeper.desk.host.snapshot.as_ref().unwrap().limit.is_none());

    // SDKAPIRetryMessage with usage_limit sets limit_resets_ms too.
    keeper.heard(&json!({
        "type": "system",
        "subtype": "api_retry",
        "attempt": 1,
        "max_retries": 3,
        "retry_delay_ms": 1000,
        "error_status": 429,
        "error": "rate_limit",
        "usage_limit": {
            "rate_limit_type": "seven_day",
            "resets_at": future_secs
        }
    }));
    runs(&mut keeper, "idle");
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    assert_eq!(record.hook.state, State::Limited);
    assert_eq!(record.hook.limit_resets_ms, Some(future_ms));

    // New turn clears it, then authentication_failed sets auth_failed.
    runs(&mut keeper, "running");
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":3,"retry_delay_ms":1000,"error":"authentication_failed","error_status":401}"#,
    );
    runs(&mut keeper, "idle");
    keeper.desk.host.persist().unwrap();
    let record = native::NativeRecord::read(&folder.path().join("record.json")).unwrap();
    assert!(record.hook.auth_failed.is_some());

    // Preserved across keeper restart via noted().
    let (mut rejoined, _folder2) = next(&keeper, Default::default(), "idle", json!([]));
    assert!(rejoined.desk.host.snapshot.as_ref().unwrap().auth_failed);

    // Cleared on next turn.
    runs(&mut rejoined, "running");
    assert!(!rejoined.desk.host.snapshot.as_ref().unwrap().auth_failed);

    // Unknown line is skipped silently.
    hears(
        &mut rejoined,
        r#"{"type":"future_event","subtype":"unheard_of","payload":{"x":1}}"#,
    );
    assert_eq!(state(&rejoined), State::Running);
}
