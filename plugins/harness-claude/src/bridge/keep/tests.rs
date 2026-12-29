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
    // It has a name, so that none is asked for.
    hears(
        &mut keeper,
        r#"{"type":"system","subtype":"session_title_changed","title":"Given"}"#,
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
    // At rest it begins at once, and is told as read.
    assert!(keeper.desk.host.pending.is_some());
    let fate = |keeper: &Keeper| keeper.desk.host.deliveries.back().cloned().unwrap().1;
    assert_eq!(fate(&keeper), Delivery::Waiting);
    assert!(keeper.desk.snapshot().goes_on, "it begins at any moment");
    lifecycle(&mut keeper, "started");
    assert!(!keeper.desk.snapshot().goes_on);
    assert_eq!(fate(&keeper), Delivery::Read);
    let said = answered(worker).unwrap();
    assert!(
        said.contains("\"ok\":true") && said.contains("read"),
        "{said}"
    );
    // Claude may say `queued` again of one it began.
    lifecycle(&mut keeper, "queued");
    assert_eq!(fate(&keeper), Delivery::Read);
    in_a_turn(&mut keeper);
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
    for (text, why) in [
        ("!ls", "`!`"),
        ("/clear", "another conversation"),
        ("/new", "another conversation"),
        ("/memory", "no /memory"),
    ] {
        let (mut keeper, _folder) = keeper();
        let said = answered(submit(&mut keeper, text)).unwrap();
        assert!(
            said.contains("\"rejected\":true") && said.contains(why),
            "{said}"
        );
        assert!(keeper.desk.out.is_empty(), "{text}");
    }
    let (mut keeper, _folder) = keeper();
    let said = answered(ask(&mut keeper, json!({"op": "answer"}))).unwrap();
    assert!(said.contains("without a terminal"), "{said}");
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
    for text in ["/etc is full", "/ memory", "/\nhello", "/nosuch"] {
        let (mut keeper, _folder) = self::keeper();
        let _worker = submit(&mut keeper, text);
        let given = keeper.desk.out[0]["message"]["content"].as_str().unwrap();
        assert_eq!(given.strip_prefix('\u{2060}'), Some(text));
    }
}

#[test]
fn what_comes_behind_a_command_waits_for_it() {
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let given = |keeper: &mut Keeper, id: &str| {
        let _worker = ask(keeper, json!({"op": "submit", "id": id, "text": "words"}));
        keeper.desk.out.pop().unwrap()["priority"].clone()
    };
    assert_eq!(given(&mut keeper, &"3".repeat(32)), Value::Null);
    let _worker = submit(&mut keeper, "/compact");
    assert_eq!(given(&mut keeper, &"4".repeat(32)), "later");
    lifecycle(&mut keeper, "started");
    assert_eq!(given(&mut keeper, &"5".repeat(32)), "later");
    lifecycle(&mut keeper, "completed");
    assert_eq!(given(&mut keeper, &"6".repeat(32)), Value::Null);
}

/// Those that waited begin a turn together, as one row: the last one's.
#[test]
fn messages_that_begin_a_turn_together_are_parts_of_one_row() {
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let first = "3".repeat(32);
    for id in [&first, MESSAGE] {
        let _worker = ask(
            &mut keeper,
            json!({"op": "submit", "id": id, "text": "words"}),
        );
    }
    keeper.heard(&json!({"type": "result", "num_turns": 1, "result": ""}));
    let replay = |id: &str| json!({"type": "user", "uuid": turns::dashed(id), "isReplay": true});
    keeper.heard(&replay(&first));
    in_a_turn(&mut keeper);
    keeper.heard(&replay(MESSAGE));
    let rows = keeper.desk.host.rows.iter();
    let rows: Vec<_> = rows.map(|row| (&*row.id, &*row.row, row.part)).collect();
    assert_eq!(rows, [(&*first, UUID, 0), (MESSAGE, UUID, 1)]);
}

#[test]
fn only_a_state_that_is_known_says_what_became_of_a_message() {
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let first = submit(&mut keeper, "words");
    lifecycle(&mut keeper, "mislaid");
    assert!(answered(first).is_none());
    // Claude has not said it has it: no try is told that it waits, also once its time is up.
    let again = submit(&mut keeper, "words");
    assert!(!keeper.turns.overdue(&mut keeper.desk));
    assert!(answered(again).is_none());
    lifecycle(&mut keeper, "queued");
    let again = submit(&mut keeper, "words");
    assert!(answered(again).unwrap().contains("waiting"));
    // `started` was not heard.
    lifecycle(&mut keeper, "completed");
    assert_eq!(fate(&keeper), Delivery::Read);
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
        lifecycle(&mut keeper, "started");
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
    // But for that, and what Claude was asked since.
    keeper.desk.out.remove(0);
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

/// The keeper before this one ended before it heard that Claude has the message.
#[test]
fn a_message_claude_took_from_an_earlier_keeper_is_not_given_again() {
    let replay = json!({"type": "user", "uuid": UUID, "isReplay": true,
        "message": {"role": "user", "content": "hello"}});
    let lost = || {
        let (mut was, folder) = keeper();
        runs(&mut was, "running");
        let _worker = submit(&mut was, "hello");
        let (keeper, _folder) = next(&was, Default::default(), "running", json!([]));
        drop(folder);
        keeper
    };
    let started = json!({"type": "command_lifecycle", "command_uuid": UUID, "state": "started"});
    for lines in [vec![&started, &replay], vec![&started], vec![&replay]] {
        let mut keeper = lost();
        lines.iter().for_each(|line| keeper.heard(line));
        let again = submit(&mut keeper, "hello");
        assert!(answered(again).unwrap().contains("\"read\""));
        assert!(keeper.desk.out.is_empty(), "{lines:?}");
    }
    let mut keeper = lost();
    lifecycle(&mut keeper, "queued");
    let again = submit(&mut keeper, "hello");
    assert!(answered(again).unwrap().contains("waiting") && keeper.desk.out.is_empty());
    // One keeper more, and Claude still said nothing: it is not forgotten.
    let (mut keeper, _folder) = next(&lost(), Default::default(), "running", json!([]));
    keeper.heard(&started);
    let again = submit(&mut keeper, "hello");
    assert!(answered(again).unwrap().contains("\"read\"") && keeper.desk.out.is_empty());
    // One nobody knows.
    let (mut keeper, _folder) = self::keeper();
    keeper.heard(&replay);
    let again = submit(&mut keeper, "hello");
    assert!(answered(again).unwrap().contains("\"read\"") && keeper.desk.out.is_empty());
}

/// A turn began, whose tool still runs.
fn in_a_turn(keeper: &mut Keeper) {
    runs(keeper, "running");
    keeper.heard(&json!({"type": "system", "subtype": "init", "model": "claude-sonnet-5-6"}));
}

/// Claude's answer to the last thing it was asked.
fn answers(keeper: &mut Keeper, subtype: &str, response: Value) {
    let asked = keeper.desk.out.pop().unwrap();
    assert_eq!(asked["request"]["subtype"], subtype);
    keeper.heard(&json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": asked["request_id"], "response": response}}));
}

fn fate(keeper: &Keeper) -> Delivery {
    keeper.desk.host.deliveries.back().unwrap().1
}

#[test]
fn a_message_waits_in_a_turn_and_is_taken_back_only_until_it_is_read() {
    let withdraw = || json!({"op": "withdraw", "prompt": MESSAGE});
    let waits = || {
        let (mut keeper, folder) = keeper();
        in_a_turn(&mut keeper);
        let worker = submit(&mut keeper, "wait");
        lifecycle(&mut keeper, "queued");
        assert!(answered(worker).unwrap().contains("waiting"));
        (keeper, folder)
    };
    let (mut keeper, _folder) = waits();
    let worker = ask(&mut keeper, withdraw());
    assert_eq!(
        keeper.desk.out.last().unwrap()["request"]["message_uuid"],
        UUID
    );
    answers(
        &mut keeper,
        "cancel_async_message",
        json!({"cancelled": true}),
    );
    assert!(answered(worker).unwrap().contains("\"ok\":true"));
    assert_eq!(fate(&keeper), Delivery::Cancelled);
    // Claude took it meanwhile.
    let (mut keeper, _folder) = waits();
    let worker = ask(&mut keeper, withdraw());
    lifecycle(&mut keeper, "started");
    answers(
        &mut keeper,
        "cancel_async_message",
        json!({"cancelled": false}),
    );
    assert!(answered(worker).unwrap().contains("\"rejected\":true"));
    assert_eq!(fate(&keeper), Delivery::Read);
    // Read, it is not asked for.
    keeper.desk.out.clear();
    let worker = ask(&mut keeper, withdraw());
    assert!(answered(worker).unwrap().contains("\"rejected\":true"));
    assert!(keeper.desk.out.is_empty());
    // The keeper went before the answer: the next one asks again.
    let (mut was, _folder) = waits();
    let _worker = ask(&mut was, withdraw());
    for state in ["running", "idle"] {
        let (mut keeper, _folder) = next(&was, Default::default(), state, json!([]));
        assert_eq!(keeper.turns.noted()["messages"][0]["back"], true, "{state}");
        answers(
            &mut keeper,
            "cancel_async_message",
            json!({"cancelled": false}),
        );
        assert_eq!(fate(&keeper), Delivery::Cancelled, "{state}");
    }
}

#[test]
fn send_now_ends_a_turn_only_for_a_message_that_waits_and_that_took_no_other() {
    let now = || json!({"op": "interrupt", "held": true, "prompt": MESSAGE});
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let worker = submit(&mut keeper, "wait");
    lifecycle(&mut keeper, "queued");
    assert!(answered(worker).is_some());
    let worker = ask(&mut keeper, now());
    answers(&mut keeper, "interrupt", json!({"still_queued": [UUID]}));
    assert!(answered(worker).unwrap().contains("\"ok\":true"));
    // The turn took it before it ended: it is over, and does not go on with it.
    let worker = ask(&mut keeper, now());
    answers(&mut keeper, "interrupt", json!({"still_queued": []}));
    assert!(answered(worker).unwrap().contains("read_and_stopped"));
    keeper.desk.out.clear();
    lifecycle(&mut keeper, "started");
    let worker = ask(&mut keeper, now());
    assert!(answered(worker).unwrap().contains("taken"));
    // One that comes after it waits for that turn's end.
    let other = "3".repeat(32);
    let _worker = ask(
        &mut keeper,
        json!({"op": "submit", "id": other, "text": "later"}),
    );
    keeper.desk.out.clear();
    let worker = ask(
        &mut keeper,
        json!({"op": "interrupt", "held": true, "prompt": other}),
    );
    assert!(answered(worker).unwrap().contains("after_turn"));
    assert!(keeper.desk.out.is_empty());
    // A plain interrupt always goes, and the next turn has taken none.
    let _worker = ask(&mut keeper, json!({"op": "interrupt"}));
    answers(&mut keeper, "interrupt", json!({"still_queued": []}));
    keeper.heard(&json!({"type": "result", "num_turns": 1, "result": ""}));
    in_a_turn(&mut keeper);
    let _worker = ask(
        &mut keeper,
        json!({"op": "interrupt", "held": true, "prompt": other}),
    );
    assert_eq!(keeper.desk.out[0]["request"]["subtype"], "interrupt");
}

/// A command that Claude carries out by itself, given at rest, and what it answers.
fn command(keeper: &mut Keeper, text: &str, said: &str) -> String {
    let worker = submit(keeper, text);
    runs(keeper, "running");
    lifecycle(keeper, "queued");
    lifecycle(keeper, "started");
    keeper.heard(&json!({"type": "system", "subtype": "init", "model": "claude-sonnet-5-6"}));
    assert!(keeper.desk.host.pending.is_some(), "its answer is awaited");
    keeper.heard(&json!({"type": "result", "num_turns": 0, "result": said}));
    lifecycle(keeper, "completed");
    runs(keeper, "idle");
    answered(worker).unwrap()
}

#[test]
fn a_command_tells_its_answer_and_a_switch_the_model_and_effort() {
    let list = json!({"type": "system", "subtype": "commands_changed", "commands": [
        {"name": "model", "builtin": true}, {"name": "effort", "builtin": true},
        {"name": "compact", "builtin": true}, {"name": "login", "builtin": true},
        {"name": "bad name"},
        {"name": "fresh", "description": "fresh one (user)", "descriptionEnding": " (user)", "source": "user"}]});
    let runs_on = |keeper: &Keeper| {
        let snapshot = keeper.desk.host.snapshot.as_ref().unwrap();
        let now = snapshot.effort.as_ref().unwrap().running(None);
        (now.model, now.effort)
    };
    for (text, said, shows) in [
        (
            "/model opus",
            "Set model to `Opus 5.6` for this session only",
            ("Opus 5.6", None),
        ),
        (
            "/effort high",
            "Set effort level to high (this session only): much",
            ("Sonnet 5.6", Some("high")),
        ),
        ("/compact", "", ("Sonnet 5.6", None)),
    ] {
        let (mut keeper, _folder) = keeper();
        keeper.heard(&list);
        let told = command(&mut keeper, text, said);
        assert!(
            told.contains("\"ok\":true") && told.contains(said),
            "{told}"
        );
        let shows = (shows.0.to_owned(), shows.1.map(str::to_owned));
        assert_eq!(runs_on(&keeper), shows, "{text}");
        // The next turn runs on it: nothing is new.
        if shows.0 == "Sonnet 5.6" {
            in_a_turn(&mut keeper);
            assert_eq!(runs_on(&keeper), shows, "{text}");
        }
    }
    let (mut keeper, _folder) = keeper();
    keeper.heard(&list);
    let listed = keeper.desk.host.commands.as_ref().unwrap();
    assert_eq!(listed.len(), 5);
    assert_eq!(listed[4].description, "fresh one");
    // What changes nothing is refused, in Claude's words, and leaves the model that took.
    for (text, said, ok) in [
        (
            "/model opus",
            "Set model to `Opus 5.6` for this session only",
            true,
        ),
        ("/model nonsuch", "Model 'nonsuch' not found", false),
        ("/effort silly", "Unknown option: silly", false),
        (
            "/effort ultracode",
            "Ultracode on (this session only)",
            true,
        ),
        ("/effort", "Usage: /effort <low|high>", true),
    ] {
        let told = command(&mut keeper, text, said);
        assert_eq!(told.contains("\"rejected\":true"), !ok, "{told}");
        assert!(told.contains(said), "{told}");
        let switch = keeper.desk.host.snapshot.as_ref().unwrap().switch.clone();
        let switch = switch.unwrap();
        assert!(!switch.running && switch.took.as_deref() == Some("opus"));
        keeper.turns = turns::Turns::default();
        keeper.heard(&list);
    }
    let said = command(
        &mut keeper,
        "/login",
        "/login isn't available in this environment.",
    );
    assert!(
        said.contains("\"rejected\":true") && said.contains("isn't available"),
        "{said}"
    );
}

#[test]
fn a_command_waits_for_its_turn_and_compacting_is_shown() {
    let (mut keeper, _folder) = keeper();
    in_a_turn(&mut keeper);
    let worker = submit(&mut keeper, "/compact");
    lifecycle(&mut keeper, "queued");
    assert!(answered(worker).unwrap().contains("waiting"));
    let compacts = |keeper: &Keeper| keeper.desk.host.snapshot.as_ref().unwrap().compacting;
    let status = |keeper: &mut Keeper, now: Value| {
        keeper.heard(&json!({"type": "system", "subtype": "status", "status": now}))
    };
    lifecycle(&mut keeper, "started");
    assert_eq!(fate(&keeper), Delivery::Read);
    status(&mut keeper, json!("compacting"));
    assert!(compacts(&keeper));
    status(&mut keeper, Value::Null);
    assert!(!compacts(&keeper));
}

#[test]
fn a_message_claude_has_is_never_told_as_uncertain() {
    let (mut keeper, _folder) = keeper();
    let worker = submit(&mut keeper, "hello");
    assert!(!keeper.turns.overdue(&mut keeper.desk), "Claude never said");
    lifecycle(&mut keeper, "queued");
    assert!(keeper.turns.overdue(&mut keeper.desk));
    assert!(answered(worker).unwrap().contains("waiting"));
}

#[test]
fn a_conversation_is_named_once_from_what_its_owner_asked() {
    let give = |keeper: &mut Keeper, id: &str, naming: Value| {
        let _worker = ask(
            keeper,
            json!({"op": "submit", "id": id.repeat(32), "text": "Fix it. Now!", "naming": naming}),
        );
        let asks = |line: &Value| line["request"]["subtype"] == "generate_session_title";
        let at = keeper.desk.out.iter().position(asks);
        at.map(|at| keeper.desk.out.remove(at))
    };
    let (mut keeper, _folder) = self::keeper();
    keeper.turns = Default::default();
    // A brief names nobody, and what comes after the first only when it is the owner's request.
    assert!(give(&mut keeper, "1", json!("none")).is_none());
    assert!(give(&mut keeper, "2", Value::Null).is_none());
    let asked = give(&mut keeper, "3", json!({"from": "Mend the shop. Soon."})).unwrap();
    assert_eq!(asked["request"]["description"], "Mend the shop. Soon.");
    keeper.heard(
        &json!({"type": "control_response", "response": {"subtype": "success",
        "request_id": asked["request_id"], "response": {"title": null}}}),
    );
    let named = keeper.desk.out.last().unwrap();
    assert_eq!(
        named["request"],
        json!({"subtype": "rename_session", "title": "Mend the shop."})
    );
    assert!(give(&mut keeper, "4", json!({"from": "Other"})).is_none());
    // One that has a name keeps it.
    let (mut keeper, _folder) = self::keeper();
    assert!(give(&mut keeper, "1", Value::Null).is_none());
}

#[test]
fn a_line_longer_than_the_pipe_arrives_whole_and_in_order() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().canonicalize().unwrap();
    let mut pipes = Pipes::make(&folder.join("keep"), "long").unwrap();
    let (mut input, _output) = pipes.ends().unwrap();
    let long = json!({"text": "x".repeat(300_000)});
    pipes.say(&long).unwrap();
    pipes.say(&json!({"text": "after"})).unwrap();
    let mut read = Vec::new();
    let mut chunk = [0; 32 * 1024];
    while read.iter().filter(|byte| **byte == b'\n').count() < 2 {
        pipes.flush().unwrap();
        let more = input.read(&mut chunk).unwrap();
        read.extend_from_slice(&chunk[..more]);
    }
    let lines: Vec<Value> = read
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(lines, [long, json!({"text": "after"})]);
}
