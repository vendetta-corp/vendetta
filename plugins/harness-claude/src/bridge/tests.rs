//! Tests for the Claude harness bridge binary and session tracking.

use super::*;
use std::collections::VecDeque;

fn executable_fixture(path: &Path) -> Executable {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    fs::write(path, b"test executable").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    let metadata = fs::metadata(path).unwrap();
    Executable {
        path: path.into(),
        dev: metadata.dev(),
        ino: metadata.ino(),
    }
}

#[test]
fn upgrade_ignores_missing_empty_nonexecutable_and_directory_replacements() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let executable = executable_fixture(&directory.path().join("vendetta"));
    assert!(!executable.replaced());
    let _old = fs::File::open(&executable.path).unwrap();
    fs::remove_file(&executable.path).unwrap();
    assert!(!executable.replaced());
    fs::create_dir(&executable.path).unwrap();
    assert!(!executable.replaced());
    fs::remove_dir(&executable.path).unwrap();
    fs::write(&executable.path, b"").unwrap();
    fs::set_permissions(&executable.path, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!executable.replaced());
    fs::write(&executable.path, b"not executable").unwrap();
    fs::set_permissions(&executable.path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!executable.replaced());
    let replacement = executable.path.with_extension("new");
    executable_fixture(&replacement);
    fs::rename(replacement, &executable.path).unwrap();
    assert!(executable.replaced());
}

/// The pid of [`host`]'s Claude, one no process has: the helper reads what runs
/// under it, and under pid 1 on macOS run other sessions' orphaned shells.
const CLAUDE: u32 = 999_999_999;

fn host() -> Host {
    Host {
        first_session: "session".into(),
        identity: Identity {
            provider: "claude".to_string(),
            pid: CLAUDE,
            process_start: "1".into(),
            session_id: "session".into(),
        },
        headless: false,
        seq: 0,
        snapshot: Some(Snapshot {
            question_call: None,
            v: 1,
            seq: 1,
            session_id: "session".into(),
            cwd: "/tmp".into(),
            state: State::Idle,
            can_submit: true,
            goes_on: false,
            keeps_ids: false,
            live: true,
            question: None,
            todos: None,
            todos_supported: false,
            tools: Vec::new(),
            shown: Vec::new(),
            subagents: Vec::new(),
            usage: None,
            effort: None,
            approvals: Vec::new(),
            dialog: None,
            unseen: None,
            switch: None,
            background: Vec::new(),
            limit: None,
            auth_failed: false,
            turn_error: false,
            permission_mode: None,
            turn: None,
            compacting: false,
            title: None,
        }),
        healthy: Some(Instant::now()),
        pending: None,
        settled: None,
        hook: PathBuf::from("/unusable"),
        hook_inode: None,
        written: None,
        unwritten: false,
        observed: None,
        working: Default::default(),
        commands: None,
        deliveries: VecDeque::new(),
        rows: VecDeque::new(),
        dialog_ends: VecDeque::new(),
        serving: Default::default(),
        shells: Vec::new(),
        jobs: Default::default(),
        background: Vec::new(),
        policy_wait: None,
        held: None,
        out: Vec::new(),
        header: None,
        switching: None,
        compacted: None,
        switches: Default::default(),
        choice_ms: None,
        limit_resets: None,
        reads: super::reads::Reads::new("k".into()),
        reads_along: false,
        reads_told: false,
    }
}
#[test]
fn the_mods_command_list_is_read_only_and_follows_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let list = |session: &str| {
        json!({"v":1,"session_id":session,"commands":[
            {"name":"compact","description":"Free up context","source":"builtin"}
        ]})
        .to_string()
    };
    let read = |host: &Host| {
        let mut response = host.response();
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Commands,
        };
        assert!(host.operation(request, &mut response).unwrap().is_none());
        response
    };
    let response = read(&host);
    assert_eq!(response["supported"], false);
    assert!(response["commands"].is_null());
    assert!(host.control("/commands", list("other").as_bytes()).is_err());
    assert!(
        host.control(
            "/commands",
            br#"{"v":1,"session_id":"session","commands":[{"name":"two words","source":"user"}]}"#
        )
        .is_err()
    );
    host.control("/commands", list("session").as_bytes())
        .unwrap();
    let response = read(&host);
    assert_eq!(response["supported"], true);
    assert_eq!(response["commands"][0]["name"], "compact");
    assert!(host.pending.is_none());
    // A stale Mod's list is not given out.
    host.healthy = Some(Instant::now() - FRESH);
    assert_eq!(read(&host)["supported"], false);
    // A new session drops the old one's list.
    host.healthy = Some(Instant::now());
    host.control("/state", br#"{"v":1,"seq":2,"session_id":"replacement","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).unwrap();
    assert_eq!(read(&host)["supported"], false);
    host.control("/commands", list("replacement").as_bytes())
        .unwrap();
    assert_eq!(read(&host)["supported"], true);
}
#[test]
fn heartbeats_keep_the_activity_time_until_the_state_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let read = |host: &Host| -> HookRecord {
        serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
    };
    host.persist().unwrap();
    let first = read(&host);
    let inode = host.hook_inode;
    // A poll that changes nothing but the heartbeat leaves the file alone...
    next_ms();
    host.persist().unwrap();
    assert_eq!(host.hook_inode, inode);
    assert_eq!(read(&host).heartbeat_ms, first.heartbeat_ms);
    // ...until the last write is a beat old, which leaves the worker's 5 s
    // freshness a margin over the Mod's polls.
    assert!(BEAT * 2 <= FRESH);
    // ...until the last write is a beat old.
    if let Some((_, at)) = host.written.as_mut() {
        *at -= BEAT;
    }
    host.persist().unwrap();
    let beat = read(&host);
    assert_eq!(beat.updated_ms, first.updated_ms);
    assert!(beat.heartbeat_ms > first.heartbeat_ms);
    // A changed state is written at once.
    next_ms();
    host.snapshot.as_mut().unwrap().state = State::Running;
    host.persist().unwrap();
    let changed = read(&host);
    assert_eq!(changed.state, State::Running);
    assert!(changed.updated_ms > first.updated_ms);
}
#[test]
fn background_work_keeps_a_finished_turn_running() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let read = |host: &Host| -> HookRecord {
        serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
    };
    let snapshot = |host: &mut Host, background: &str| {
        let seq = host.seq + 1;
        let body = format!(
            r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"background":{background}}}"#
        );
        host.control("/state", body.as_bytes()).unwrap();
    };
    // A shell it started in the background, a dev server included, keeps the
    // ended turn running: the record says the turn ended, with its work, and
    // the worker shows it running from then.
    snapshot(&mut host, r#"[{"id":"b1","kind":"shell"}]"#);
    let ended = read(&host);
    assert_eq!(ended.state, State::Idle);
    let shown = ended.clone().background_shown();
    assert_eq!(shown.state, State::Running);
    assert_eq!(shown.background_since_ms, Some(ended.updated_ms));
    // A sub-agent too, and the record names both; the session still takes
    // prompts as its idle main loop does. The turn's end keeps its time.
    snapshot(
        &mut host,
        r#"[{"id":"b1","kind":"shell"},{"id":"a1","kind":"subagent"}]"#,
    );
    let record = read(&host);
    assert_eq!(record.updated_ms, ended.updated_ms);
    assert_eq!(record.background.len(), 2);
    let shown = record.background_shown();
    assert_eq!(shown.state, State::Running);
    assert_eq!(shown.detail, "claude-native-running");
    assert!(host.ready());
    // Their end, the turn it woke ended too: idle.
    snapshot(&mut host, "[]");
    assert_eq!(read(&host).background_shown().state, State::Idle);
    // A kind this build does not know counts as a task.
    snapshot(&mut host, r#"[{"id":"w1","kind":"later_kind"}]"#);
    assert_eq!(read(&host).background_shown().state, State::Running);
    // The helper alone judges a server: the Mod saying so counts for nothing.
    snapshot(&mut host, r#"[{"id":"b1","kind":"shell","serving":true}]"#);
    assert_eq!(read(&host).background_shown().state, State::Running);
    // A stale record's last known state is the shown one.
    let record: NativeRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
    assert_eq!(record.known.map(|known| known.state), Some(State::Running));
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_background_shell_that_listens_steadily_serves_and_a_plain_one_works() {
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().unwrap();
    let tasks = dir.path().join("tasks");
    fs::create_dir(&tasks).unwrap();
    // Claude's background shells: children of its process, their output in
    // `tasks/<id>.output`. This test process stands in for Claude.
    let shell = |id: &str, script: &str| {
        let output = fs::File::create(tasks.join(format!("{id}.output"))).unwrap();
        Command::new("sh")
            .arg("-c")
            .arg(format!("python3 -c '{script}'; true"))
            .stdout(Stdio::from(output))
            .spawn()
            .unwrap()
    };
    let ready = dir.path().join("ready");
    let mut server = shell(
        "bserve",
        &format!(
            "import socket, time; s = socket.socket(); s.bind((\"127.0.0.1\", 0)); s.listen(); \
             open(\"{}\", \"w\").close(); time.sleep(30)",
            ready.display()
        ),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut host = host();
    host.identity.pid = std::process::id();
    host.hook = dir.path().join("claude-native.json");
    let body = |seq: u64, background: &str| {
        format!(
            r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"background":{background}}}"#
        )
    };
    let read = |host: &Host| -> HookRecord {
        serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
    };
    // A server new to the helper still works until its listener held a while.
    let seq = host.seq + 1;
    host.control(
        "/state",
        body(seq, r#"[{"id":"bserve","kind":"shell"}]"#).as_bytes(),
    )
    .unwrap();
    let fresh = read(&host);
    // Once it has, the server alone leaves the ended turn idle, marked as serving.
    assert!(host.judge_servers(Instant::now() + vendetta_harness::serving::SETTLE));
    host.persist().unwrap();
    let served = read(&host);
    // A plain long command beside it keeps it working.
    let mut plain = shell("bplain", "import time; time.sleep(30)");
    let deadline = Instant::now() + Duration::from_secs(10);
    while background_shells(std::process::id()).len() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let seq = host.seq + 1;
    host.control(
        "/state",
        body(
            seq,
            r#"[{"id":"bserve","kind":"shell"},{"id":"bplain","kind":"shell"}]"#,
        )
        .as_bytes(),
    )
    .unwrap();
    let working = read(&host);
    for child in [&mut plain, &mut server] {
        for pid in vendetta_harness::serving::children(child.id()) {
            let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    assert!(ready.exists(), "the fixture server never listened");
    // As the worker shows each record.
    let (fresh, served, working) = (
        fresh.background_shown(),
        served.background_shown(),
        working.background_shown(),
    );
    assert_eq!(fresh.state, State::Running, "{fresh:?}");
    assert_eq!(served.state, State::Idle, "{served:?}");
    assert!(served.background[0].serving, "{served:?}");
    assert_eq!(working.state, State::Running, "{working:?}");
    assert!(!working.background[1].serving, "{working:?}");
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_background_shell_the_mod_no_longer_names_still_keeps_the_turn_running() {
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    let tasks = dir.path().join("tasks");
    fs::create_dir(&tasks).unwrap();
    // A Claude stand-in whose background shell outputs to `tasks/<id>.output`.
    let mut claude = Command::new("sh")
        .arg("-c")
        .arg("sleep 30 > \"$0/bjob.output\" & wait")
        .arg(&tasks)
        .spawn()
        .unwrap();
    let mut host = host();
    host.identity.pid = claude.id();
    host.hook = dir.path().join("claude-native.json");
    let read = |host: &Host| -> HookRecord {
        serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while background_shells(claude.id()).is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let snapshot = |host: &mut Host, background: &str| {
        let seq = host.seq + 1;
        let body = format!(
            r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"background":{background}}}"#
        );
        host.control("/state", body.as_bytes()).unwrap();
    };
    // While a subagent works, the Mod's list stands: a subagent's own commands
    // run under Claude too.
    snapshot(&mut host, r#"[{"id":"a1","kind":"subagent"}]"#);
    let subagent = read(&host);
    // A Mod reloaded by a deploy restores the idle loop and knows nothing of the
    // turn that started the job: the helper finds it under Claude.
    snapshot(&mut host, "[]");
    let kept = read(&host);
    // While a turn runs, what the Mod says it started counts as long as it runs:
    // the Mod hears of no command's end then.
    let seq = host.seq + 1;
    let running = format!(
        r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"background":[{{"id":"bjob","kind":"shell"}},{{"id":"bover","kind":"shell"}},{{"id":"m1","kind":"monitor"}}]}}"#
    );
    host.control("/state", running.as_bytes()).unwrap();
    let running = read(&host);
    let named: Vec<_> = running.background.iter().map(|work| &work.id).collect();
    assert_eq!(named, ["bjob", "m1"], "{running:?}");
    assert_eq!(running.background_shown().background_since_ms, None);
    snapshot(&mut host, "[]");
    // Its end leaves the ended turn idle.
    for pid in vendetta_harness::serving::children(claude.id()) {
        let _ = Command::new("kill").arg(pid.to_string()).status();
    }
    let _ = claude.wait();
    assert!(host.judge_servers(Instant::now()));
    host.persist().unwrap();
    let ended = read(&host);
    assert_eq!(subagent.background.len(), 1, "{subagent:?}");
    assert_eq!(
        kept.background,
        vec![Background {
            id: "bjob".into(),
            kind: BackgroundKind::Shell,
            serving: false,
            commands: Vec::new(),
        }]
    );
    assert_eq!(kept.background_shown().state, State::Running);
    assert!(ended.background.is_empty(), "{ended:?}");
    assert_eq!(ended.background_shown().state, State::Idle);
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_mod_that_forgot_the_turn_has_its_jobs_listed_and_not_its_other_commands() {
    use super::jobs::tests::{ENDED, queued, result};
    use std::{io::Write as _, process::Command};
    let dir = tempfile::tempdir().unwrap();
    let tasks = dir.path().join("tasks");
    fs::create_dir(&tasks).unwrap();
    // A command in the background and one the turn waits on: both print to a file.
    let mut claude = Command::new("sh")
        .arg("-c")
        .arg("sleep 30 > \"$0/bback.output\" & sleep 30 > \"$0/bfore.output\" & wait")
        .arg(&tasks)
        .spawn()
        .unwrap();
    let mut transcript = tempfile::NamedTempFile::new().unwrap();
    let mut host = host();
    host.identity.pid = claude.id();
    host.hook = dir.path().join("claude-native.json");
    host.judge_servers(Instant::now());
    host.jobs.path = Some(transcript.path().into());
    let deadline = Instant::now() + Duration::from_secs(10);
    while background_shells(claude.id()).len() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let now = chrono::Utc::now().timestamp_millis();
    let mut wrote = |record: Value| writeln!(transcript, "{record}").unwrap();
    let watcher = |id: &str| {
        result(
            now,
            json!({"taskId": id, "timeoutMs": 60_000, "persistent": false}),
        )
    };
    wrote(result(now, json!({"backgroundTaskId": "bback"})));
    wrote(watcher("m1"));
    let state = |host: &mut Host, state: &str| {
        let seq = host.seq + 1;
        let body = format!(
            r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"{state}","can_submit":true,"background":[]}}"#
        );
        host.control("/state", body.as_bytes()).unwrap();
    };
    let named = |host: &Host| -> Vec<String> {
        let record: HookRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
        record.background.into_iter().map(|work| work.id).collect()
    };
    state(&mut host, "running");
    let running = named(&host);
    // The watcher ends within the turn, and another outlives the turn's abort.
    wrote(queued(now, "m1", ENDED));
    wrote(watcher("m2"));
    let told = host.judge_servers(Instant::now());
    host.persist().unwrap();
    let ended = named(&host);
    state(&mut host, "idle");
    let aborted = named(&host);
    for pid in vendetta_harness::serving::children(claude.id()) {
        let _ = Command::new("kill").arg(pid.to_string()).status();
    }
    let _ = claude.wait();
    assert_eq!(running, ["bback", "m1"]);
    assert!(told);
    assert_eq!(ended, ["bback", "m2"]);
    assert_eq!(aborted, ["bback", "m2"]);
}
#[test]
fn a_turn_ended_on_the_usage_limit_is_recorded_limited_until_another_starts() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let read = |host: &Host| -> HookRecord {
        serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
    };
    let resets = chrono::Utc::now() + chrono::Duration::hours(2);
    let snapshot = |host: &mut Host, state: &str, rest: &str| {
        let seq = host.seq + 1;
        let body = format!(
            r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"{state}","can_submit":true{rest}}}"#
        );
        host.control("/state", body.as_bytes()).unwrap();
    };
    let limit = format!(
        r#","limit":{{"message":"You've hit your 5-hour limit · resets 5:50pm (Europe/Athens)"}},"usage":{{"limits":[{{"kind":"five_hour","used_percent":100.0,"resets_at":"{}","at_ms":null}}],"cost_usd":null}}"#,
        resets.to_rfc3339()
    );
    // Still running when the error was heard: running.
    snapshot(&mut host, "running", &limit);
    assert_eq!(read(&host).state, State::Running);
    // Its turn ended: limited, until the window's reset.
    snapshot(&mut host, "idle", &limit);
    let record = read(&host);
    assert_eq!(record.state, State::Limited);
    assert_eq!(record.detail, "claude-native-limited");
    assert_eq!(record.limit_resets_ms, Some(resets.timestamp_millis()));
    assert!(host.ready());
    // Another turn started: the Mod drops the limit.
    snapshot(&mut host, "idle", "");
    let record = read(&host);
    assert_eq!((record.state, record.limit_resets_ms), (State::Idle, None));
    // A limit read wrongly is left out.
    snapshot(&mut host, "idle", r#","limit":{"message":7}"#);
    assert_eq!(read(&host).state, State::Idle);
}
#[test]
fn a_quiet_mod_is_recorded_unknown_with_the_state_it_last_knew() {
    let dir = tempfile::tempdir().unwrap();
    let mut idle = host();
    idle.hook = dir.path().join("claude-native-999999999-1-4000000-1.json");
    idle.persist().unwrap();
    // The Mod went quiet: the helper writes unknown, keeping what it knew.
    idle.healthy = None;
    idle.persist().unwrap();
    let record: NativeRecord = serde_json::from_slice(&fs::read(&idle.hook).unwrap()).unwrap();
    assert_eq!(record.hook.state, State::Unknown);
    assert_eq!(record.hook.detail, "claude-native-unknown");
    let known = record.known.unwrap();
    assert_eq!((known.state, known.question), (State::Idle, false));

    // Running when it went quiet: never idle.
    let mut running = host();
    running.hook = dir.path().join("claude-native-999999999-1-4000001-1.json");
    running.snapshot.as_mut().unwrap().state = State::Running;
    running.persist().unwrap();
    running.healthy = None;
    next_ms();
    running.persist().unwrap();
    let record: NativeRecord = serde_json::from_slice(&fs::read(&running.hook).unwrap()).unwrap();
    assert_eq!(record.known.unwrap().state, State::Running);

    // Unknown from its start, it knew nothing.
    let mut never = host();
    never.hook = dir.path().join("claude-native-999999999-1-4000002-1.json");
    never.healthy = None;
    never.persist().unwrap();
    let record: NativeRecord = serde_json::from_slice(&fs::read(&never.hook).unwrap()).unwrap();
    assert!(record.known.is_none());
}
#[test]
fn stale_state_never_allows_submission() {
    let mut host = host();
    assert!(host.ready());
    host.healthy = Some(Instant::now() - FRESH);
    assert!(!host.ready());
    host.invalidate();
    host.healthy = Some(Instant::now());
    assert!(!host.ready());
}
#[test]
fn launch_names_are_read_from_options_only() {
    assert!(named(b"/bin/claude\0--name\0Gym refund\0"));
    assert!(named(b"claude\0-n\0x\0"));
    assert!(named(b"claude\0--name=x\0"));
    assert!(!named(b"claude\0--dangerously-skip-permissions\0"));
    assert!(!named(b"claude\0--\0--name\0"));
    assert!(!named(b"claude\0--named\0"));
}
#[test]
fn unknown_state_and_idle_guard_fail_closed() {
    let mut host = host();
    host.snapshot.as_mut().unwrap().state = State::Unknown;
    assert!(!host.ready());
    host.snapshot.as_mut().unwrap().state = State::Running;
    let request = External {
        v: 1,
        identity: host.identity.clone(),
        op: Operation::Submit {
            text: "synthetic".into(),
            require_idle: true,
            naming: None,
            request: None,
        },
    };
    assert!(host.operation(request, &mut host.response()).is_err());
    assert!(host.pending.is_none());
}
#[test]
fn only_a_mod_that_says_so_keeps_the_ids_it_was_given() {
    let mut host = host();
    let mut seq = 1;
    for (said, keeps) in [("", false), (r#","keeps_ids":true"#, true), ("", false)] {
        seq += 1;
        let state = format!(
            r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true{said}}}"#
        );
        host.control("/state", state.as_bytes()).unwrap();
        let request = json!({"v":1,"identity":host.identity,"op":"inspect"});
        let mut response = host.response();
        host.operation(serde_json::from_value(request).unwrap(), &mut response)
            .unwrap();
        assert_eq!(response["keeps_ids"], keeps);
    }
}
#[test]
fn a_message_is_typed_only_into_an_idle_session() {
    let mut host = host();
    let typed = |host: &Host, text: &str| {
        let request = json!({"v":1,"identity":host.identity,"op":"type","text":text});
        host.operation(
            serde_json::from_value(request).unwrap(),
            &mut host.response(),
        )
    };
    assert_eq!(
        typed(&host, "go on").unwrap().unwrap(),
        json!({"op":"type","text":"go on"})
    );
    assert!(typed(&host, " ").is_err());
    let alone = |prompt: &str| {
        let request = json!({"v":1,"identity":host.identity,"op":"alone","prompt":prompt});
        let mut response = host.response();
        host.operation(serde_json::from_value(request).unwrap(), &mut response)
    };
    let id = "1".repeat(32);
    assert_eq!(
        alone(&id).unwrap().unwrap(),
        json!({"op":"alone","prompt":id})
    );
    assert!(alone("another").is_err());
    host.snapshot.as_mut().unwrap().state = State::Running;
    assert!(typed(&host, "go on").is_err());
}
#[test]
fn a_prompt_tells_the_mod_how_it_names_the_session() {
    let host = host();
    let submit = |naming: Value| {
        let mut request = json!({"v":1,"identity":host.identity,"op":"submit",
                "text":"synthetic","require_idle":false});
        if !naming.is_null() {
            request["naming"] = naming;
        }
        serde_json::from_value::<External>(request)
            .map_err(anyhow::Error::from)
            .and_then(|request| host.operation(request, &mut host.response()))
    };
    assert_eq!(
        submit(Value::Null).unwrap().unwrap(),
        json!({"op":"submit","text":"synthetic","require_idle":false})
    );
    assert_eq!(submit(json!("none")).unwrap().unwrap()["naming"], "none");
    assert_eq!(
        submit(json!({"from":"Fix the login"})).unwrap().unwrap()["naming"],
        json!({"from":"Fix the login"})
    );
    assert!(submit(json!({"from":"  "})).is_err());
    assert!(submit(json!("other")).is_err());
    // A shared conversation's sender line names nothing.
    let shared = |naming: Value| {
        let mut request = json!({"v":1,"identity":host.identity,"op":"submit",
                "text":"Vendetta: from \"Ana\".\nBuy milk","require_idle":false});
        if !naming.is_null() {
            request["naming"] = naming;
        }
        let request: External = serde_json::from_value(request).unwrap();
        host.operation(request, &mut host.response())
            .unwrap()
            .unwrap()["naming"]
            .clone()
    };
    assert_eq!(shared(Value::Null), json!({"from":"Buy milk"}));
    assert_eq!(
        shared(json!({"from":"Vendetta: from \"Ana\".\nOat milk"})),
        json!({"from":"Oat milk"})
    );
    assert_eq!(shared(json!("none")), "none");
}
#[test]
fn an_interrupt_outlasts_the_mods_turn_end_wait() {
    // The Mod waits 2000 ms for a refused tool's turn to end before settling.
    let mod_wait = Duration::from_millis(2000);
    assert!(command_time(&json!({"op":"interrupt"}), false) >= mod_wait + Duration::from_secs(2));
    assert!(command_time(&json!({"op":"interrupt"}), false) < Duration::from_secs(10));
    assert_eq!(command_time(&json!({"op":"submit"}), false), COMMAND_TIME);
    assert_eq!(command_time(&json!({"op":"submit"}), true), SLASH_TIME);
}
#[test]
fn interrupt_needs_a_running_turn_without_a_question() {
    let mut host = host();
    let interrupt_as = |host: &Host, held: bool| {
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Interrupt { held, prompt: None },
        };
        host.operation(request, &mut host.response())
    };
    let interrupt = |host: &Host| interrupt_as(host, false);
    assert!(interrupt(&host).is_err(), "idle");
    host.snapshot.as_mut().unwrap().state = State::Running;
    assert_eq!(interrupt(&host).unwrap(), Some(json!({"op":"interrupt"})));
    // Send now's asks the Mod to check its held prompts first.
    assert_eq!(
        interrupt_as(&host, true).unwrap(),
        Some(json!({"op":"interrupt","held":true}))
    );
    let parsed: External = serde_json::from_value(
        json!({"v":1,"identity":host.identity,"op":"interrupt","held":true}),
    )
    .unwrap();
    assert!(matches!(
        parsed.op,
        Operation::Interrupt {
            held: true,
            prompt: None
        }
    ));
    // Send now names its prompt, so the Mod tells it from one the turn took.
    let prompt = "0123456789abcdef0123456789abcdef";
    let named = External {
        v: 1,
        identity: host.identity.clone(),
        op: Operation::Interrupt {
            held: true,
            prompt: Some(prompt.into()),
        },
    };
    assert_eq!(
        host.operation(named, &mut host.response()).unwrap(),
        Some(json!({"op":"interrupt","held":true,"prompt":prompt}))
    );
    host.snapshot.as_mut().unwrap().state = State::Input;
    assert!(interrupt(&host).is_err(), "a question is open");
    host.snapshot.as_mut().unwrap().state = State::Approval;
    assert!(interrupt(&host).is_err(), "a permission dialog is open");
    host.snapshot.as_mut().unwrap().state = State::Running;
    host.healthy = None;
    assert!(interrupt(&host).is_err(), "stale");
}
#[test]
fn the_owner_answers_each_open_dialog_the_mod_named() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let id = "c".repeat(32);
    let state = |seq: usize, approvals: Value| {
        serde_json::to_vec(&json!({"v":1,"seq":seq,"session_id":"session","cwd":"/tmp",
                "state":"approval","can_submit":false,"question":null,"todos":null,
                "todos_supported":false,"tools":[],"approvals":approvals}))
        .unwrap()
    };
    // The main loop's and a subagent's, each answered on its own.
    let subagents = "e".repeat(32);
    let open = json!([
        {"id":id,"tool":"Bash","input":{"command":"rm -f x"},"reason":null,"call":"toolu_1"},
        {"id":subagents,"tool":"Bash","input":{"command":"rm -f y"},"reason":null,"agent":"Review"},
    ]);
    host.control("/state", &state(2, open)).unwrap();
    let mut inspected = host.response();
    host.operation(
        External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Inspect,
        },
        &mut inspected,
    )
    .unwrap();
    assert_eq!(inspected["approvals"][0]["id"], id);
    assert_eq!(inspected["approvals"][1]["agent"], "Review");
    // The key its tool line and its row in the message log have.
    let key = vendetta_harness::edits::key_of("toolu_1");
    assert_eq!(inspected["approvals"][0]["call"], key);
    assert!(inspected["approvals"][1].get("call").is_none());
    let answer = |host: &Host, approval_id: &str, allow: bool, words: Option<&str>| {
        host.operation(
            External {
                v: 1,
                identity: host.identity.clone(),
                op: Operation::Approve {
                    approval_id: approval_id.into(),
                    allow,
                    words: words.map(Into::into),
                    always: false,
                },
            },
            &mut host.response(),
        )
    };
    let approve = |host: &Host, approval_id: &str| answer(host, approval_id, true, None);
    assert!(approve(&host, &"d".repeat(32)).is_err(), "a stale dialog");
    for id in [&id, &subagents] {
        assert_eq!(
            approve(&host, id).unwrap(),
            Some(json!({"op":"approve","approval_id":id,"allow":true}))
        );
    }
    assert!(answer(&host, &id, false, Some("Why")).is_err(), "no plan");
    // A plan is told whole, and rejected with the owner's words.
    let plan =
        json!([{"id":id,"tool":"ExitPlanMode","input":{},"plan":"# Ship it\n","reason":null}]);
    host.control("/state", &state(3, plan)).unwrap();
    assert_eq!(
        answer(&host, &id, false, Some("Smaller")).unwrap(),
        Some(json!({"op":"approve","approval_id":id,"allow":false,"words":"Smaller"}))
    );
    assert!(answer(&host, &id, true, Some("Smaller")).is_err());
    // One only the terminal answers is told, never answered from here.
    let told = json!([{"id":id,"tool":"Bash","input":{"command":"rm -f x"},"reason":null,
        "agent":"Review","terminal":true}]);
    host.control("/state", &state(4, told)).unwrap();
    assert!(approve(&host, &id).is_err(), "the terminal's");
    host.healthy = None;
    assert!(approve(&host, &id).is_err(), "stale state");
    // The Mod names only dialogs it holds, and while it reads as one. One that
    // can't be shown is the terminal's to answer; its state still counts, and
    // the others are still told.
    host.healthy = Some(Instant::now());
    for (seq, invalid) in [
        json!({"id":"short","tool":"Bash","input":{},"reason":null}),
        json!({"id":id,"tool":"","input":{},"reason":null}),
        json!({"id":id,"tool":"Bash","input":{"command":"a\u{7}b"},"reason":null}),
        json!({"id":id,"tool":"Bash","input":{},"full":{"a\nb":"c"},"whole":true,"reason":null}),
    ]
    .into_iter()
    .enumerate()
    {
        let beside = json!({"id":subagents,"tool":"Bash","input":{},"reason":null});
        host.control("/state", &state(seq + 5, json!([invalid, beside])))
            .unwrap();
        let snapshot = host.snapshot.as_ref().unwrap();
        assert!(snapshot.state == State::Approval);
        assert_eq!(snapshot.approvals.len(), 1);
        assert_eq!(snapshot.approvals[0].id, subagents);
        assert!(approve(&host, &id).is_err(), "nothing to answer");
    }
    // As many as an inspection's answer holds.
    let long = "é".repeat(8 * 1000);
    let many: Vec<Value> = (0..12)
        .map(|n| {
            json!({"id":format!("{n:032x}"),"tool":"Bash","input":{},"full":{"command":long},
                "whole":true,"reason":null})
        })
        .collect();
    host.control("/state", &state(9, json!(many))).unwrap();
    let held = &host.snapshot.as_ref().unwrap().approvals;
    assert!(held.len() > 1 && json!(held).to_string().len() <= MAX_APPROVALS_BYTES);
    assert_eq!(held[0].id, format!("{:032x}", 0));
    let idle = br#"{"v":1,"seq":10,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[],"approvals":[{"id":"cccccccccccccccccccccccccccccccc","tool":"Bash","input":{},"reason":null}]}"#;
    assert!(host.control("/state", idle).is_err());
}
#[test]
fn an_approval_that_opens_or_closes_beside_another_moves_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let mut seq = 1;
    let mut open = |ids: &[&str]| {
        seq += 1;
        let approvals: Vec<Value> = ids
            .iter()
            .map(|id| json!({"id":id.repeat(32),"tool":"Bash","input":{},"reason":null}))
            .collect();
        let state = json!({"v":1,"seq":seq,"session_id":"session","cwd":"/tmp",
            "state":"approval","can_submit":false,"question":null,"todos":null,
            "todos_supported":false,"tools":[],"approvals":approvals});
        // As if a while ago: the next change is told apart by its time.
        if let Some(observed) = &mut host.observed {
            observed.at = 1000;
            observed.approval_ms = observed.approval_ms.map(|_| 1000);
        }
        host.control("/state", &serde_json::to_vec(&state).unwrap())
            .unwrap();
        let record: HookRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
        (record.updated_ms > 1000, record.approval_ms > Some(1000))
    };
    assert_eq!(open(&["a"]), (true, true));
    assert_eq!(open(&["a"]), (false, false), "the same one");
    assert_eq!(open(&["a", "b"]), (true, true), "another beside it");
    assert_eq!(open(&["b"]), (true, false), "the first closed");
    assert_eq!(open(&["c"]), (true, true), "another in its place");
}
#[test]
fn an_open_permission_dialog_reads_as_an_approval_that_takes_no_input() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    host.control("/state", br#"{"v":1,"seq":2,"session_id":"session","cwd":"/tmp","state":"approval","can_submit":false,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).unwrap();
    assert!(!host.ready());
    let record: HookRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
    assert_eq!(record.state, State::Approval);
    assert_eq!(record.detail, "claude-native-approval");
}
#[test]
fn working_subagents_are_served_with_their_calls_shown_whatever_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let subagents = |host: &Host| {
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Tools,
        };
        let mut response = host.response();
        assert_eq!(host.operation(request, &mut response).unwrap(), None);
        response["subagents"].clone()
    };
    let state = |seq: u64, subagents: Value| {
        serde_json::to_vec(&json!({"v":1,"seq":seq,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[],"subagents":subagents})).unwrap()
    };
    host.control("/state", &state(2, json!([
        {"id":"child","description":"Review the diff","status":"running","kind":"Explore","model":"claude-sonnet-5-5","started_ms":1700000000000_i64,"activity":"Reading","future":1,
         "tools":[{"tool":"Bash","input":{"command":"cargo test","description":"Run"},"done":false}]},
        {"id":"parked","description":"Wait","status":"waiting","tools":[]},
        // Unreadable rows are left out, never the state.
        {"id":"","description":"No id","status":"running","tools":[]},
        {"id":"bad","description":"Bad call","status":"running","tools":[{"tool":"Bash","input":{"timeout":5},"done":false}]},
    ]))).unwrap();
    assert_eq!(
        subagents(&host),
        json!([
            {"id":"child","description":"Review the diff","status":"running","kind":"Explore","model":"Sonnet 5.5","started_ms":1700000000000_i64,"activity":"Reading","tools":[{"name":"Bash","detail":"cargo test"}]},
            {"id":"parked","description":"Wait","status":"waiting"},
        ])
    );
    // An unknown status leaves the list out; the state still counts.
    host.control(
        "/state",
        &state(3, json!([{"id":"x","description":"x","status":"later"}])),
    )
    .unwrap();
    assert_eq!(subagents(&host), json!([]));
    assert_eq!(host.seq, 3);
    let many = (0..20)
        .map(|n| json!({"id":format!("a{n}"),"description":"task","status":"running"}))
        .collect::<Vec<_>>();
    host.control("/state", &state(4, json!(many))).unwrap();
    assert_eq!(
        subagents(&host).as_array().unwrap().len(),
        native::MAX_SUBAGENTS
    );
    host.healthy = None;
    assert_eq!(subagents(&host), json!([]), "stale");
}
#[test]
fn subagent_calls_are_served_as_shown_lines_without_their_input() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let tools = |host: &Host| {
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Tools,
        };
        let mut response = host.response();
        assert_eq!(host.operation(request, &mut response).unwrap(), None);
        response["tools"].clone()
    };
    host.control("/state", br#"{"v":1,"seq":2,"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[{"tool":"Bash","input":{"command":"cargo test","description":"Run the tests"},"done":false},{"tool":"Read","input":{"file_path":"/tmp/notes.md"},"done":false}]}"#).unwrap();
    assert_eq!(
        tools(&host),
        json!([{"name":"Bash","detail":"cargo test"},{"name":"Read","detail":"/tmp/notes.md"}])
    );
    assert!(
        host.snapshot.as_ref().unwrap().tools.is_empty(),
        "inputs are dropped"
    );
    host.control("/state", br#"{"v":1,"seq":3,"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[{"tool":"Bash","input":{"command":"cargo test"},"done":true}]}"#).unwrap();
    assert_eq!(
        tools(&host),
        json!([{"name":"Bash","detail":"cargo test","done":true}])
    );
    // Only strings, bounded, at most four calls.
    assert!(host.control("/state", br#"{"v":1,"seq":4,"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[{"tool":"Bash","input":{"timeout":5},"done":false}]}"#).is_err());
    let five = (0..5)
        .map(|_| json!({"tool":"Read","input":{},"done":false}))
        .collect::<Vec<_>>();
    let state = json!({"v":1,"seq":5,"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":five});
    assert!(
        host.control("/state", &serde_json::to_vec(&state).unwrap())
            .is_err()
    );
    assert_eq!(
        tools(&host),
        json!([{"name":"Bash","detail":"cargo test","done":true}])
    );
    host.healthy = None;
    assert_eq!(tools(&host), json!([]), "stale");
}
#[test]
fn usage_is_served_with_the_claude_configuration_it_counts_for() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let usage = |host: &Host| {
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Usage,
        };
        let mut response = host.response();
        assert_eq!(host.operation(request, &mut response).unwrap(), None);
        assert!(
            response["config"].is_null()
                || response["config"]
                    .as_str()
                    .is_some_and(|config| config.starts_with('/'))
        );
        response["usage"].clone()
    };
    let state = |seq: u64, usage: Value| {
        serde_json::to_vec(&json!({"v":1,"seq":seq,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[],"usage":usage})).unwrap()
    };
    // Before the Mod's first reading there is none.
    host.control("/state", &state(2, Value::Null)).unwrap();
    assert_eq!(usage(&host), Value::Null);
    let read = json!({"limits":[{"kind":"five_hour","used_percent":12.5,"resets_at":"2026-11-01T22:00:00Z","at_ms":1793556969290_i64},{"kind":"seven_day","used_percent":60.0,"resets_at":null,"at_ms":null}],"cost_usd":4.25});
    host.control("/state", &state(3, read.clone())).unwrap();
    assert_eq!(usage(&host), read);
    // Bounded and finite; a refused update keeps the last reading.
    for bad in [
        json!({"limits":[{"kind":"","used_percent":1.0,"resets_at":null,"at_ms":null}],"cost_usd":null}),
        json!({"limits":[{"kind":"five_hour","used_percent":1001.0,"resets_at":null,"at_ms":null}],"cost_usd":null}),
        json!({"limits":[{"kind":"five_hour","used_percent":1.0,"resets_at":null,"at_ms":-1}],"cost_usd":null}),
        json!({"limits":[],"cost_usd":-0.5}),
        json!({"limits":(0..9).map(|_| json!({"kind":"five_hour","used_percent":1.0,"resets_at":null,"at_ms":null})).collect::<Vec<_>>(),"cost_usd":null}),
    ] {
        assert!(host.control("/state", &state(4, bad)).is_err());
    }
    assert_eq!(usage(&host), read);
    host.healthy = None;
    assert_eq!(usage(&host), Value::Null, "stale");
}
#[test]
fn a_switched_models_effort_is_what_claudes_header_says_or_its_default() {
    let dir = tempfile::tempdir().unwrap();
    let catalogs = dir.path().join("cache/model-catalog");
    fs::create_dir_all(&catalogs).unwrap();
    fs::write(
        catalogs.join("cc.json"),
        json!({"fetchedAt":1,"catalog":{"config":{"models":[
            {"id":"claude-fable-5-1","name":"Fable 5.1","runtime":{"default_effort":"high","effort_levels":["low","medium","high","xhigh","max"]}},
            {"id":"claude-haiku-4-5","name":"Haiku 4.5","runtime":{}}]}}})
        .to_string(),
    )
    .unwrap();
    // As Claude publishes it, for a session with no account's own.
    fs::write(
        catalogs.join("published.json"),
        json!({"fetchedAt":2,"document":{"surfaces":{"cc":{"model_selector_config":[{"id":"cc","models":[
            {"id":"claude-sonnet-4-6","name":"Sonnet 4.6","runtime":{"default_effort":"high","effort_levels":["low","medium","high","max"]}}]}]}}}})
        .to_string(),
    )
    .unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let mut seq = 1;
    let mut say = |host: &mut Host, effort: Value| {
        seq += 1;
        let state = json!({"v":1,"seq":seq,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"effort":effort});
        host.control("/state", &serde_json::to_vec(&state).unwrap())
            .unwrap();
    };
    let mut runs = |header: Value| {
        say(&mut host, header);
        let running = host
            .snapshot
            .as_ref()?
            .effort
            .as_ref()?
            .running(Some(dir.path()));
        Some((running.model, running.effort))
    };
    let on = |model: &str, effort: Option<&str>| Some((model.into(), effort.map(Into::into)));
    assert_eq!(
        runs(json!({"model":"Fable 5.1","level":"max"})),
        on("Fable 5.1", Some("max"))
    );
    assert_eq!(
        runs(json!({"model":"Fable 5.1"})),
        on("Fable 5.1", Some("high"))
    );
    assert_eq!(
        runs(json!({"model":"Fable 5.1 (1M context)"})),
        on("Fable 5.1 (1M context)", Some("high"))
    );
    assert_eq!(
        runs(json!({"model":"Fable 5.1","cap":"medium"})),
        on("Fable 5.1", Some("medium"))
    );
    assert_eq!(
        runs(json!({"model":"Fable 5.1","cap":"max"})),
        on("Fable 5.1", Some("high"))
    );
    assert_eq!(
        runs(json!({"model":"Sonnet 4.6"})),
        on("Sonnet 4.6", Some("high"))
    );
    // Asked for by the environment, it is lowered to one the model takes.
    assert_eq!(
        runs(json!({"model":"Fable 5.1","wanted":"xhigh"})),
        on("Fable 5.1", Some("xhigh"))
    );
    assert_eq!(
        runs(json!({"model":"Sonnet 4.6","wanted":"xhigh"})),
        on("Sonnet 4.6", Some("high"))
    );
    assert_eq!(
        runs(json!({"model":"Sonnet 4.6","wanted":"max","cap":"xhigh"})),
        on("Sonnet 4.6", Some("high"))
    );
    assert_eq!(
        runs(json!({"model":"Haiku 4.5","wanted":"xhigh"})),
        on("Haiku 4.5", None)
    );
    assert_eq!(
        runs(json!({"model":"Opus 9","wanted":"xhigh"})),
        on("Opus 9", None)
    );
    // Without effort, or in no catalog: none is made up.
    assert_eq!(runs(json!({"model":"Haiku 4.5"})), on("Haiku 4.5", None));
    assert_eq!(
        runs(json!({"model":"Opus 9","cap":"low"})),
        on("Opus 9", None)
    );
    // What this build cannot read is left out, and the state holds.
    assert_eq!(runs(json!({"model":"Fable 5.1","level":"extreme"})), None);
    assert_eq!(runs(json!({"model":""})), None);

    say(&mut host, json!({"model":"Fable 5.1","level":"low"}));
    let running = |host: &Host| {
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Usage,
        };
        let mut response = host.response();
        host.operation(request, &mut response).unwrap();
        response["running"].clone()
    };
    assert_eq!(running(&host), json!({"model":"Fable 5.1","effort":"low"}));
    host.healthy = None;
    assert_eq!(running(&host), Value::Null, "stale");
}
/// A helper of the session `session`, and the transcript its switches are read from.
struct Switched {
    dir: tempfile::TempDir,
    host: Host,
    seq: u64,
}
impl Switched {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("session.jsonl"), "").unwrap();
        let mut host = host();
        host.hook = dir.path().join("claude-native.json");
        Self { dir, host, seq: 1 }
    }
    /// As Claude records a command's output, `ago` milliseconds before now.
    fn output(&self, text: &str, ago: i64) {
        let at = chrono::Utc::now() - chrono::Duration::milliseconds(ago);
        let line = json!({"type":"user","isSidechain":false,"sessionId":"session","timestamp":at.to_rfc3339(),
            "message":{"role":"user","content":format!("<local-command-stdout>{text}</local-command-stdout>")}});
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(self.dir.path().join("session.jsonl"))
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }
    fn header(&mut self, effort: Value) {
        self.seq += 1;
        let state = json!({"v":1,"seq":self.seq,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"effort":effort});
        self.host
            .control("/state", &serde_json::to_vec(&state).unwrap())
            .unwrap();
        self.host.switches.transcript = Some(self.dir.path().join("session.jsonl"));
    }
    fn told(&self) -> Option<i64> {
        serde_json::from_slice::<HookRecord>(&fs::read(&self.host.hook).unwrap())
            .unwrap()
            .choice_ms
    }
    /// What the record tells after the next look.
    fn look(&mut self) -> Option<i64> {
        if let Some(switching) = &mut self.host.switching {
            switching.look = Instant::now();
        }
        self.host.settle_switch().unwrap();
        self.told()
    }
    /// The same once it waits no longer.
    fn wait_out(&mut self) -> Option<i64> {
        self.host.switching.as_mut().unwrap().until = Instant::now();
        self.look()
    }
}
/// The record tells of a switch only once the transcript does: an app that then
/// reads `agent_info` never gets the model or effort from before.
#[test]
fn a_switch_is_told_once_the_transcript_names_it() {
    let mut s = Switched::new();
    // What a helper first reads is no switch.
    s.header(json!({"model":"Opus 5.6","level":"low"}));
    assert_eq!(s.look(), None);
    s.header(json!({"model":"Opus 5.6","level":"low"}));
    assert_eq!(s.look(), None);

    s.header(json!({"model":"Sonnet 5.6","level":"low"}));
    assert_eq!(s.look(), None, "not in the transcript yet");
    s.output("Set model to `Sonnet 5.6`", 0);
    let first = s.look().unwrap();
    assert!(s.host.switching.is_none());

    // An earlier line of the same kind is not this one.
    s.output("Set effort level to high (this session only)", 0);
    s.header(json!({"model":"Sonnet 5.6","level":"max"}));
    assert_eq!(s.look(), Some(first));
    s.output("Set effort level to max (this session only)", 0);
    let second = s.look().unwrap();
    assert!(second > first);

    // Any other state keeps it.
    s.host.healthy = None;
    s.host.persist().unwrap();
    assert_eq!(s.told(), Some(second));
}
#[test]
fn a_line_already_counted_is_not_the_next_switchs() {
    let mut s = Switched::new();
    // Recorded before the agent restarted on another model.
    s.output("Set model to `Opus 5.6`", 60_000);
    s.header(json!({"model":"Sonnet 5.6","level":"low"}));
    s.look();
    let before = s.told();
    s.header(json!({"model":"Opus 5.6","level":"low"}));
    assert_eq!(s.look(), before, "the line is the earlier process's");
    s.output("Set model to `Opus 5.6`", 0);
    let first = s.look();
    assert!(first > before);

    // The header may move with no line, as a level the environment sets does.
    s.output("Set effort level to max", 0);
    s.header(json!({"model":"Opus 5.6","level":"max"}));
    let second = s.look();
    assert!(second > first);
    s.header(json!({"model":"Opus 5.6","level":"low"}));
    let third = s.wait_out();
    assert!(third > second);
    s.header(json!({"model":"Opus 5.6","level":"max"}));
    assert_eq!(s.look(), third, "the line was the switch's before");
    s.output("Set effort level to max", 0);
    assert!(s.look() > third);
}
#[test]
fn a_line_that_comes_late_is_told_again() {
    let mut s = Switched::new();
    s.header(json!({"model":"Opus 5.6","level":"low"}));
    s.look();
    let before = s.told();
    s.header(json!({"model":"Sonnet 5.6","level":"low"}));
    let first = s.wait_out();
    assert!(first > before, "told all the same");
    assert_eq!(s.look(), first);
    s.output("Set model to `Sonnet 5.6`", 0);
    let second = s.look();
    assert!(second > first, "agent_info has it only now");
    assert!(s.host.switching.is_none());

    // One that never comes is looked for no longer than that.
    s.header(json!({"model":"Haiku 4.5","unknown":true}));
    let third = s.wait_out();
    assert!(third > second);
    assert_eq!(s.wait_out(), third);
    assert!(s.host.switching.is_none());
}
#[test]
fn a_model_and_effort_switched_together_are_told_at_once() {
    let mut s = Switched::new();
    s.header(json!({"model":"Opus 5.6","level":"low"}));
    s.look();
    let before = s.told();
    s.output("Set model to `Sonnet 5.6`", 0);
    s.output("Set effort level to max", 0);
    s.header(json!({"model":"Sonnet 5.6","level":"max"}));
    let first = s.look();
    assert!(first > before);
    assert!(s.host.switching.is_none());

    // The header names each in turn, before either line is there: one change.
    s.header(json!({"model":"Opus 5.6","level":"max"}));
    s.header(json!({"model":"Opus 5.6","level":"low"}));
    s.output("Set effort level to low", 0);
    assert_eq!(
        s.look(),
        first,
        "agent_info still has the model from before"
    );
    s.output("Set model to `Opus 5.6`", 0);
    assert!(s.look() > first);
}
#[test]
fn a_new_helper_tells_only_of_a_switch_the_last_one_did_not() {
    let mut s = Switched::new();
    s.header(json!({"model":"Opus 5.6","level":"low"}));
    s.look();
    s.header(json!({"model":"Sonnet 5.6","level":"low"}));
    s.output("Set model to `Sonnet 5.6`", 0);
    let told = s.look();
    assert!(told.is_some());
    // A deploy replaces the helper.
    let replace = |s: &mut Switched| {
        let mut next = host();
        next.hook = s.host.hook.with_extension("next.json");
        next.observed = carried(&[(s.host.hook.clone(), true)], CLAUDE, "1");
        next.choice_ms = next.observed.as_ref().and_then(|was| was.choice_ms);
        s.host = next;
        next_ms();
    };
    replace(&mut s);
    s.header(json!({"model":"Sonnet 5.6","level":"low"}));
    assert_eq!(s.look(), told);
    assert_eq!(s.wait_out(), told, "nothing changed");
    assert!(s.host.switching.is_none());

    // Switched as no helper ran.
    replace(&mut s);
    s.output("Set effort level to max", 0);
    s.header(json!({"model":"Sonnet 5.6","level":"max"}));
    assert!(s.look() > told);
}
/// A compaction is told from its start until the Mod no longer reports it, by the next helper too.
#[test]
fn a_compaction_is_told_from_its_start_to_its_end() {
    let mut s = Switched::new();
    let report = |s: &mut Switched, session: &str, compacting: bool| {
        s.seq += 1;
        let mut state = json!({"v":1,"seq":s.seq,"session_id":session,"cwd":"/tmp","state":"idle","can_submit":true});
        if compacting {
            state["compacting"] = json!(true);
        }
        s.host
            .control("/state", &serde_json::to_vec(&state).unwrap())
            .unwrap();
        next_ms();
        let read = fs::read(&s.host.hook).unwrap();
        let record: HookRecord = serde_json::from_slice(&read).unwrap();
        assert_eq!(record.state, State::Idle);
        record.compacting_ms
    };
    assert_eq!(report(&mut s, "session", false), None);
    let since = report(&mut s, "session", true);
    assert!(since.is_some());
    assert_eq!(report(&mut s, "session", true), since);
    // While its state is unknown none is told, and its start is kept.
    s.host.snapshot.as_mut().unwrap().state = State::Unknown;
    s.host.write(false).unwrap();
    let read = fs::read(&s.host.hook).unwrap();
    let unknown: HookRecord = serde_json::from_slice(&read).unwrap();
    assert_eq!(
        (unknown.state, unknown.compacting_ms),
        (State::Unknown, None)
    );
    assert_eq!(report(&mut s, "session", true), since);
    // A deploy replaces the helper.
    let mut next = host();
    next.hook = s.host.hook.with_extension("next.json");
    next.observed = carried(&[(s.host.hook.clone(), true)], CLAUDE, "1");
    s.host = next;
    assert_eq!(report(&mut s, "session", true), since);
    assert_eq!(report(&mut s, "session", false), None);
}
/// A compaction's end is told once the transcript has it: an app that then reads
/// `agent_info` never gets how full the context was before.
#[test]
fn a_compactions_end_is_told_once_the_transcript_has_it() {
    let mut s = Switched::new();
    let say = |s: &mut Switched, compacting: bool| {
        s.seq += 1;
        let state = json!({"v":1,"seq":s.seq,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,
            "compacting":compacting});
        s.host
            .control("/state", &serde_json::to_vec(&state).unwrap())
            .unwrap();
        s.host.switches.transcript = Some(s.dir.path().join("session.jsonl"));
    };
    let look = |s: &mut Switched| {
        s.host.compacted.as_mut().unwrap().look = Instant::now();
        s.look()
    };
    let boundary = |s: &Switched, ago: i64| {
        let at = chrono::Utc::now() - chrono::Duration::milliseconds(ago);
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(s.dir.path().join("session.jsonl"))
            .unwrap();
        let line = json!({"type":"system","subtype":"compact_boundary","isSidechain":false,
            "sessionId":"session","timestamp":at.to_rfc3339()});
        writeln!(file, "{line}").unwrap();
    };
    boundary(&s, 60_000);
    say(&mut s, false);
    assert!(s.host.compacted.is_none());
    say(&mut s, true);
    say(&mut s, false);
    assert_eq!(look(&mut s), None, "only an earlier one's line is there");
    boundary(&s, 0);
    let first = look(&mut s);
    assert!(first.is_some());
    assert!(s.host.compacted.is_none());

    // One that failed writes nothing: told all the same, once.
    next_ms();
    say(&mut s, true);
    say(&mut s, false);
    assert_eq!(look(&mut s), first);
    s.host.compacted.as_mut().unwrap().until = Instant::now();
    assert!(look(&mut s) > first);
    assert!(s.host.compacted.is_none());
}
/// Without `CLAUDE_CONFIG_DIR`, Claude keeps its transcripts in the home folder.
#[test]
fn a_transcript_is_found_in_the_home_folder_and_where_the_config_is_set() {
    let home = tempfile::tempdir().unwrap();
    let id = "0f0e0d0c-0b0a-4908-8706-050403020100";
    let place = |root: &Path| {
        let project = root.join("projects/-work");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join(format!("{id}.jsonl")),
            format!(
                "{}\n",
                json!({"type":"user","sessionId":id,"isSidechain":false,"cwd":root,"uuid":"message",
                    "parentUuid":null,"message":{"role":"user","content":"synthetic"}})
            ),
        )
        .unwrap();
        fs::canonicalize(project.join(format!("{id}.jsonl"))).unwrap()
    };
    let (usual, set) = (
        place(&home.path().join(".claude")),
        place(&home.path().join("set")),
    );
    // SAFETY: each test runs in its own process, before any thread of it reads these.
    unsafe {
        std::env::set_var("HOME", home.path());
        std::env::remove_var("CLAUDE_CONFIG_DIR");
    }
    let found = |path: Option<PathBuf>| path.map(|path| fs::canonicalize(path).unwrap());
    assert_eq!(found(super::wire::transcript(id)), Some(usual.clone()));
    // So a prompt sent mid-turn is looked for in Claude's queue there too.
    assert_eq!(
        found(Queued::new(id).map(|queued| queued.path)),
        Some(usual)
    );
    // SAFETY: as above.
    unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", home.path().join("set")) };
    assert_eq!(found(super::wire::transcript(id)), Some(set));
}
#[test]
fn a_mod_from_another_release_keeps_its_session_linked() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    // The Mod before limits were dated one by one, still running mid-turn
    // after an upgrade replaced its helper.
    host.control("/state", br#"{"v":1,"seq":2,"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"question":null,"todos":null,"todos_supported":true,"tools":[],"usage":{"limits":[{"kind":"five_hour","used_percent":12.5,"resets_at":null}],"limits_at_ms":1793556969290,"cost_usd":4.25},"stopped":false}"#).unwrap();
    let snapshot = host.snapshot.as_ref().unwrap();
    assert_eq!(snapshot.state, State::Running);
    let usage = snapshot.usage.as_ref().unwrap();
    assert_eq!(usage.limits[0].at_ms, None);
    assert_eq!(usage.cost_usd, Some(4.25));
    let record: HookRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
    assert_eq!(record.detail, "claude-native-running");
    // A later Mod: fields this build does not know, and parts it cannot read,
    // which are left out while the state holds.
    host.control("/state", br#"{"v":1,"seq":3,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":{"lists":[]},"todos_supported":true,"tools":"later","usage":{"windows":{}},"stopped":false,"focus":"terminal"}"#).unwrap();
    let snapshot = host.snapshot.as_ref().unwrap();
    assert_eq!(snapshot.state, State::Idle);
    assert!(snapshot.usage.is_none() && snapshot.todos.is_none() && snapshot.shown.is_empty());
    assert!(host.ready());
    // What it does read is checked as ever, and the session itself must be read.
    assert!(host.control("/state", br#"{"v":1,"seq":4,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"usage":{"limits":[],"cost_usd":-1.0}}"#).is_err());
    assert!(host.control("/state", br#"{"v":1,"seq":5,"session_id":"session","cwd":"/tmp","state":"resting","can_submit":true}"#).is_err());
    assert_eq!(host.seq, 3);
}
#[test]
fn malformed_state_is_atomic() {
    let mut host = host();
    assert!(host.control("/state", br#"{"v":1,"seq":2,"session_id":"replacement","cwd":"relative","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).is_err());
    assert_eq!(host.identity.session_id, "session");
    assert_eq!(host.seq, 0);
    assert!(host.ready());
}
#[test]
fn bounded_lines_reject_truncation_and_overflow() {
    assert!(read_line(&mut &b"1234\n"[..], 4).is_err());
    assert!(read_line(&mut &b"123"[..], 4).is_err());
    assert_eq!(read_line(&mut &b"123\n"[..], 4).unwrap(), b"123");
}
#[test]
fn http_rejects_ambiguous_framing() {
    for header in [
        "Content-Length: 2\r\nContent-Length: 2",
        "Transfer-Encoding: chunked\r\nContent-Length: 2",
        "Content-Length: 262145",
    ] {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        write!(client, "POST /state HTTP/1.1\r\n{header}\r\n\r\n{{}}").unwrap();
        assert!(http(&mut server).is_err());
    }
}
#[test]
fn what_was_left_unsent_is_refused_with_why() {
    for (status, error) in [
        ("taken", "taken"),
        ("after_turn", "after_turn"),
        ("stopped", "stopped"),
        ("busy", "typing"),
    ] {
        let mut host = host();
        let (stream, client) = UnixStream::pair().unwrap();
        host.pending = Some(Pending {
            id: "0123456789abcdef0123456789abcdef".into(),
            session_id: "session".into(),
            command: None,
            stream,
            deadline: Instant::now() + COMMAND_TIME,
            dispatched: true,
            queued: None,
            submit: false,
            approval: None,
        });
        let settle = format!(
            r#"{{"v":1,"id":"0123456789abcdef0123456789abcdef","session_id":"session","status":"{status}"}}"#
        );
        host.control("/settle", settle.as_bytes()).unwrap();
        assert!(host.pending.is_none());
        let mut reply = String::new();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(client), &mut reply).unwrap();
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["ok"], false);
        assert_eq!(reply["rejected"], true, "nothing was sent");
        assert_eq!(reply["error"], error);
    }
}
#[test]
fn a_command_waiting_on_a_terminal_dialog_is_told_and_inspected_as_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let (stream, client) = UnixStream::pair().unwrap();
    host.pending = Some(Pending {
        id: "0123456789abcdef0123456789abcdef".into(),
        session_id: "session".into(),
        command: None,
        stream,
        deadline: Instant::now() + SLASH_TIME,
        dispatched: true,
        queued: None,
        submit: true,
        approval: None,
    });
    host.control("/settle", br#"{"v":1,"id":"0123456789abcdef0123456789abcdef","session_id":"session","status":"terminal"}"#).unwrap();
    assert!(host.pending.is_none());
    let mut reply = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(client), &mut reply).unwrap();
    let reply: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["rejected"], false);
    assert_eq!(reply["error"], "terminal_prompt");
    let inspect = |host: &Host| {
        let mut response = host.response();
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Inspect,
        };
        assert!(host.operation(request, &mut response).unwrap().is_none());
        response
    };
    // One it may open unseen is named to the worker, on the record too, and is none itself.
    let unseen = |seq: u64, question: &str| {
        format!(
            r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"switch":{{"id":"mine","running":true,"took":"opus"}},"unseen":{{"id":"{}","asks":true,"header":"/model","question":{question},"options":[]}}}}"#,
            "c".repeat(32)
        )
    };
    host.control("/state", unseen(8, r#""Switch model?""#).as_bytes())
        .unwrap();
    let response = inspect(&host);
    assert_eq!(response["unseen"]["question"], "Switch model?");
    assert_eq!(
        response["switch"],
        json!({"id": "mine", "running": true, "took": "opus"})
    );
    assert_eq!(response["can_submit"], true);
    assert!(response.get("dialog").is_none());
    let record: HookRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
    assert_eq!(record.state, State::Idle);
    assert_eq!(record.unseen.unwrap().id, "c".repeat(32));
    host.control("/state", unseen(9, "null").as_bytes())
        .unwrap();
    assert!(inspect(&host).get("unseen").is_none());
    // A dialog the Mod cannot answer is served as it read it; a malformed one is not.
    let dialog = |seq: u64, id: &str| {
        format!(
            r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"input","can_submit":false,"question":null,"todos":null,"todos_supported":false,"tools":[],"dialog":{{"id":"{id}","header":"Model switch","question":"Switch?","options":[{{"label":"Switch automatically"}}]}}}}"#
        )
    };
    host.control("/state", dialog(10, &"d".repeat(32)).as_bytes())
        .unwrap();
    let response = inspect(&host);
    assert_eq!(response["can_submit"], false);
    assert_eq!(response["dialog"]["header"], "Model switch");
    assert_eq!(
        response["dialog"]["options"][0]["label"],
        "Switch automatically"
    );
    host.control("/state", dialog(11, "not-an-id").as_bytes())
        .unwrap();
    assert!(inspect(&host).get("dialog").is_none());
    // Answered: gone with the next state; a stale one is never served.
    host.control("/state", br#"{"v":1,"seq":12,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).unwrap();
    assert!(inspect(&host).get("dialog").is_none());
    host.control("/state", dialog(13, &"d".repeat(32)).as_bytes())
        .unwrap();
    host.healthy = None;
    assert!(inspect(&host).get("dialog").is_none());
}
#[test]
fn settlement_requires_dispatch_and_never_replays() {
    let mut host = host();
    let (stream, _client) = UnixStream::pair().unwrap();
    host.pending = Some(Pending {
        id: "0123456789abcdef0123456789abcdef".into(),
        session_id: "session".into(),
        command: Some(json!({"op":"submit","text":"synthetic"})),
        stream,
        deadline: Instant::now() + COMMAND_TIME,
        dispatched: false,
        queued: None,
        submit: false,
        approval: None,
    });
    let accepted = br#"{"v":1,"id":"0123456789abcdef0123456789abcdef","session_id":"session","status":"accepted"}"#;
    assert!(host.control("/settle", accepted).is_err());
    host.pending.as_mut().unwrap().dispatched = true;
    host.pending.as_mut().unwrap().command = None;
    assert!(host.control("/settle", accepted).is_ok());
    assert!(host.pending.is_none());
    assert!(host.control("/settle", accepted).is_ok());
    assert!(host.pending.is_none());
    assert!(
        host.control(
            "/settle",
            br#"{"v":1,"id":"other","session_id":"session","status":"accepted"}"#
        )
        .is_err()
    );
}
#[test]
fn an_answer_the_mod_refuses_is_invalid_and_rejected() {
    use std::io::BufRead;
    let mut host = host();
    let (stream, client) = UnixStream::pair().unwrap();
    host.pending = Some(Pending {
        id: "0123456789abcdef0123456789abcdef".into(),
        session_id: "session".into(),
        command: None,
        stream,
        deadline: Instant::now() + COMMAND_TIME,
        dispatched: true,
        queued: None,
        submit: false,
        approval: None,
    });
    host.control(
        "/settle",
        br#"{"v":1,"id":"0123456789abcdef0123456789abcdef","session_id":"session","status":"invalid"}"#,
    )
    .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(client)
        .read_line(&mut line)
        .unwrap();
    let receipt: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        (&receipt["ok"], &receipt["error"], &receipt["rejected"]),
        (&json!(false), &json!("invalid_answer"), &json!(true))
    );
}
#[test]
fn an_accepted_prompt_names_its_fate_which_the_mod_reports_later() {
    use std::io::BufRead;
    let id = "0123456789abcdef0123456789abcdef";
    let mut host = host();
    let receipt = |host: &mut Host, id: &str, submit: bool| {
        let (stream, client) = UnixStream::pair().unwrap();
        host.pending = Some(Pending {
            id: id.into(),
            session_id: "session".into(),
            command: None,
            stream,
            deadline: Instant::now() + COMMAND_TIME,
            dispatched: true,
            queued: None,
            submit,
            approval: None,
        });
        let settle = format!(
            r#"{{"v":1,"id":"{id}","session_id":"session","status":"accepted","delivery":"waiting"}}"#
        );
        host.control("/settle", settle.as_bytes()).unwrap();
        let mut line = String::new();
        std::io::BufReader::new(client)
            .read_line(&mut line)
            .unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let sent = receipt(&mut host, id, true);
    assert_eq!(
        (&sent["submitted"], &sent["prompt"], &sent["delivery"]),
        (&json!(true), &json!(id), &json!("waiting"))
    );
    // Only a text submission has a fate.
    let answered = receipt(&mut host, &"f".repeat(32), false);
    assert_eq!(
        (&answered["prompt"], &answered["delivery"]),
        (&Value::Null, &Value::Null)
    );
    let fates = |host: &Host| {
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Inspect,
        };
        let mut response = host.response();
        host.operation(request, &mut response).unwrap();
        response["deliveries"].clone()
    };
    assert_eq!(fates(&host), json!([]));
    let fate =
        |state: &str| format!(r#"{{"v":1,"session_id":"session","id":"{id}","state":"{state}"}}"#);
    host.control("/delivery", fate("read").as_bytes()).unwrap();
    host.control("/delivery", fate("dropped").as_bytes())
        .unwrap();
    assert_eq!(fates(&host), json!([{"id": id, "state": "dropped"}]));
    // Waiting is no fate; another session's or a malformed id is refused.
    assert!(
        host.control("/delivery", fate("waiting").as_bytes())
            .is_err()
    );
    assert!(
        host.control(
            "/delivery",
            fate("read").replace("\"session\"", "\"other\"").as_bytes()
        )
        .is_err()
    );
    assert!(
        host.control("/delivery", fate("read").replace(id, "ABC").as_bytes())
            .is_err()
    );
    for n in 0..MAX_FATES + 3 {
        let other = format!("{n:032x}");
        host.control("/delivery", fate("read").replace(id, &other).as_bytes())
            .unwrap();
    }
    assert_eq!(fates(&host).as_array().unwrap().len(), MAX_FATES);
    assert_eq!(
        fates(&host)[MAX_FATES - 1]["id"],
        format!("{:032x}", MAX_FATES + 2)
    );
}
#[test]
fn the_worker_names_a_prompt_and_reads_which_row_it_is() {
    let mut host = host();
    let id = "0123456789abcdef0123456789abcdef";
    let submit = |request: &str| {
        let request = json!({"v":1,"identity":host.identity,"op":"submit","text":"synthetic",
            "require_idle":false,"request":request});
        let request = serde_json::from_value(request).unwrap();
        host.operation(request, &mut host.response())
    };
    assert_eq!(submit(id).unwrap().unwrap()["id"], id);
    assert!(submit("ABC").is_err());

    let stored = |id: &str, row: &str| {
        json!({"v":1,"session_id":"session","row":row,"prompts":[{"id":id,"part":1}]}).to_string()
    };
    let (mut mod_side, mut server) = UnixStream::pair().unwrap();
    let body = stored(id, "row");
    write!(
        mod_side,
        "POST /row HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let (path, body) = http(&mut server).unwrap();
    host.control(&path, &body).unwrap();
    // Told again, as after a reload.
    host.control(&path, &body).unwrap();
    let other = stored(id, "row").replace("\"session\"", "\"other\"");
    for refused in [stored("ABC", "row"), stored(id, ""), other] {
        assert!(host.control("/row", refused.as_bytes()).is_err());
    }
    let rows = |host: &Host| {
        let request = json!({"v":1,"identity":host.identity,"op":"inspect"});
        let mut response = host.response();
        host.operation(serde_json::from_value(request).unwrap(), &mut response)
            .unwrap();
        response["rows"].clone()
    };
    assert_eq!(rows(&host), json!([{"id": id, "row": "row", "part": 1}]));
    for n in 0..MAX_FATES {
        let new = stored(&format!("{n:032x}"), "row");
        host.control("/row", new.as_bytes()).unwrap();
    }
    assert_eq!(rows(&host).as_array().unwrap().len(), MAX_FATES);
    assert_eq!(rows(&host)[0]["id"], format!("{:032x}", 0));
}
#[test]
fn a_dialog_the_mod_saw_answered_is_told_once_and_the_oldest_go() {
    let mut host = host();
    let ended = |call: &str, session: &str| {
        json!({"v": 1, "session_id": session, "call": call, "tool": "Bash", "allowed": true, "subagent": false, "owner": true})
            .to_string()
    };
    for refused in [
        ended("a", "other"),
        ended("", "session"),
        ended(&"a".repeat(129), "session"),
    ] {
        assert!(host.control("/decision", refused.as_bytes()).is_err());
    }
    for _ in 0..2 {
        host.control("/decision", ended("a", "session").as_bytes())
            .unwrap();
    }
    let told = |host: &Host| {
        let request = json!({"v":1,"identity":host.identity,"op":"inspect"});
        let mut response = host.response();
        host.operation(serde_json::from_value(request).unwrap(), &mut response)
            .unwrap();
        response["dialog_ends"].as_array().unwrap().clone()
    };
    assert_eq!(
        (told(&host).len(), &told(&host)[0]["call"]),
        (1, &json!("a"))
    );
    for n in 0..MAX_FATES {
        host.control("/decision", ended(&n.to_string(), "session").as_bytes())
            .unwrap();
    }
    assert_eq!(
        (told(&host).len(), &told(&host)[0]["call"]),
        (MAX_FATES, &json!("0"))
    );
}
#[test]
fn expired_dispatch_cannot_be_accepted() {
    let mut host = host();
    let (stream, _client) = UnixStream::pair().unwrap();
    host.pending = Some(Pending {
        id: "0123456789abcdef0123456789abcdef".into(),
        session_id: "session".into(),
        command: None,
        stream,
        deadline: Instant::now() - Duration::from_secs(1),
        dispatched: true,
        queued: None,
        submit: false,
        approval: None,
    });
    assert!(host.control("/settle", br#"{"v":1,"id":"0123456789abcdef0123456789abcdef","session_id":"session","status":"accepted"}"#).is_err());
    host.finish(Settlement::Uncertain, None, None);
    assert!(host.pending.is_none());
    assert!(matches!(host.settled, Some((_, _, Settlement::Uncertain))));
}
#[test]
fn stale_identity_and_sequence_do_not_mutate() {
    let mut host = host();
    host.seq = 2;
    let mut identity = host.identity.clone();
    identity.session_id = "other".into();
    let request = External {
        v: 1,
        identity,
        op: Operation::Submit {
            text: "synthetic".into(),
            require_idle: false,
            naming: None,
            request: None,
        },
    };
    assert!(host.operation(request, &mut host.response()).is_err());
    assert!(host.control("/state", br#"{"v":1,"seq":2,"session_id":"replacement","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).is_err());
    assert_eq!(host.identity.session_id, "session");
    assert!(host.pending.is_none());
    assert!(host.ready());
}
#[test]
fn deadline_reader_bounds_silent_peer() {
    let (_client, mut server) = UnixStream::pair().unwrap();
    let mut reader = DeadlineReader {
        reader: &mut server,
        deadline: Instant::now() - Duration::from_millis(1),
    };
    assert_eq!(
        reader.read(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::TimedOut
    );
}
struct SocketFixture {
    directory: PathBuf,
    path: PathBuf,
    owner: SocketOwner,
    listener: Option<UnixListener>,
}
impl SocketFixture {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("vendetta-bridge-test-{}", nonce().unwrap()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let path = directory.join("test.sock");
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let meta = fs::symlink_metadata(&path).unwrap();
        Self {
            directory,
            path,
            owner: SocketOwner {
                root: 42,
                root_start: "77".into(),
                helper: u32::MAX,
                helper_start: "1".into(),
                uid: uid(),
                dev: meta.dev(),
                ino: meta.ino(),
            },
            listener: Some(listener),
        }
    }
    fn provenance(&self) {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.path.with_extension("owner"))
            .unwrap();
        serde_json::to_writer(&mut file, &self.owner).unwrap();
    }
}
impl Drop for SocketFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}
#[test]
fn recovery_requires_dead_lifetime_and_refused_socket() {
    let mut fixture = SocketFixture::new();
    fixture.provenance();
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    assert!(fixture.path.exists());
    fixture.listener.take();
    // A fork elsewhere in the test binary can hold the listener until it execs.
    let deadline = Instant::now() + Duration::from_secs(2);
    while reclaim_socket(&fixture.path, 42, "77").is_err() {
        assert!(
            Instant::now() < deadline,
            "The closed socket was never reclaimed"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!fixture.path.exists());
    assert!(!fixture.path.with_extension("owner").exists());
}
#[test]
fn recovery_rejects_live_helpers_and_replaced_inodes() {
    let mut fixture = SocketFixture::new();
    fixture.owner.helper = std::process::id();
    fixture.owner.helper_start = vendetta_protocol_rt::process::process_start(std::process::id());
    fixture.provenance();
    fixture.listener.take();
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    assert!(fixture.path.exists());
    let mut replacement = SocketFixture::new();
    replacement.owner.ino = replacement.owner.ino.wrapping_add(1);
    replacement.provenance();
    replacement.listener.take();
    assert!(reclaim_socket(&replacement.path, 42, "77").is_err());
    assert!(replacement.path.exists());
}
#[test]
fn a_new_helper_retires_the_live_one_a_reloaded_mod_left() {
    // This test process stands for the Claude root; its child for the helper
    // the Mod before the reload started, still running.
    let root = std::process::id();
    let root_start = vendetta_protocol_rt::process::process_start(root);
    let mut earlier = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let mut fixture = SocketFixture::new();
    fixture.owner.root = root;
    fixture.owner.root_start = root_start.clone();
    fixture.owner.helper = earlier.id();
    fixture.owner.helper_start = vendetta_protocol_rt::process::process_start(earlier.id());
    fixture.provenance();
    fixture.listener.take();
    let reclaimed = reclaim_socket(&fixture.path, root, &root_start);
    let status = earlier.wait().unwrap();
    reclaimed.unwrap();
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&status),
        Some(libc::SIGTERM)
    );
    assert!(!fixture.path.exists());
    assert!(!fixture.path.with_extension("owner").exists());
}
#[test]
fn a_live_owner_that_is_not_the_roots_child_is_left_running() {
    let mut other = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let mut fixture = SocketFixture::new();
    // Root 42 is not this test's child's parent.
    fixture.owner.helper = other.id();
    fixture.owner.helper_start = vendetta_protocol_rt::process::process_start(other.id());
    fixture.provenance();
    fixture.listener.take();
    let reclaimed = reclaim_socket(&fixture.path, 42, "77");
    let running = other.try_wait().unwrap().is_none();
    other.kill().unwrap();
    other.wait().unwrap();
    assert!(reclaimed.is_err());
    assert!(running);
    assert!(fixture.path.exists());
}
#[test]
fn recovery_rejects_wrong_root_unknown_owner_and_symlinks() {
    let mut fixture = SocketFixture::new();
    fixture.listener.take();
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    fixture.provenance();
    assert!(reclaim_socket(&fixture.path, 43, "77").is_err());
    assert!(reclaim_socket(&fixture.path, 42, "78").is_err());
    fs::remove_file(fixture.path.with_extension("owner")).unwrap();
    std::os::unix::fs::symlink("/dev/null", fixture.path.with_extension("owner")).unwrap();
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    assert!(fixture.path.exists());
}
#[test]
fn helper_lifetime_distinguishes_pid_reuse_without_assuming_death() {
    let pid = std::process::id();
    let start = vendetta_protocol_rt::process::process_start(pid);
    assert!(!lifetime_gone(pid, &start).unwrap());
    assert!(lifetime_gone(pid, "0").unwrap());
    assert!(lifetime_gone(pid, "").is_err());
}
#[test]
fn poll_never_dispatches_an_expired_queued_command() {
    let fixture = SocketFixture::new();
    let mut host = host();
    host.hook = fixture.directory.join("native.json");
    let (stream, mut client) = UnixStream::pair().unwrap();
    // macOS refuses socket options once the peer has closed.
    client.set_read_timeout(Some(IO_TIME)).unwrap();
    host.pending = Some(Pending {
        id: "0123456789abcdef0123456789abcdef".into(),
        session_id: "session".into(),
        command: Some(json!({"op":"submit","text":"synthetic"})),
        stream,
        deadline: Instant::now() - Duration::from_millis(1),
        dispatched: false,
        queued: None,
        submit: false,
        approval: None,
    });
    let response = host
        .control("/poll", br#"{"v":1,"session_id":"session"}"#)
        .unwrap();
    assert!(response["command"].is_null());
    assert!(host.pending.is_none());
    assert!(matches!(host.settled, Some((_, _, Settlement::Rejected))));
    let receipt: Value =
        serde_json::from_slice(&read_line(&mut client, EXTERNAL_LIMIT).unwrap()).unwrap();
    assert_eq!(receipt["rejected"], true);
    assert_ne!(receipt["submitted"], true);
}
fn waiting() -> Pending {
    let (stream, _client) = UnixStream::pair().unwrap();
    Pending {
        id: "0123456789abcdef0123456789abcdef".into(),
        session_id: "session".into(),
        command: Some(json!({"op":"submit","text":"synthetic"})),
        stream,
        deadline: Instant::now() + Duration::from_secs(5),
        dispatched: false,
        queued: None,
        submit: true,
        approval: None,
    }
}
/// What the helper answered on a held poll, `None` while it is still open.
fn answered(mod_end: &mut UnixStream) -> Option<Value> {
    if !readable(mod_end) {
        return None;
    }
    let mut reply = String::new();
    // A held poll's answer closes its connection.
    mod_end.read_to_string(&mut reply).unwrap();
    let (_, body) = reply.split_once("\r\n\r\n").unwrap();
    Some(serde_json::from_str(body).unwrap())
}
fn polls(long: bool, turn: bool) -> Poll {
    let poll = json!({"v": 1, "session_id": "session", "wait": true, "long": long, "turn": turn});
    serde_json::from_value(poll).unwrap()
}
#[test]
fn a_poll_is_held_only_as_asked_with_a_known_state_and_no_command() {
    let fixture = SocketFixture::new();
    let mut host = host();
    host.hook = fixture.directory.join("native.json");
    let wait = br#"{"v":1,"session_id":"session","wait":true}"#;
    let at_once = br#"{"v":1,"session_id":"session"}"#;
    let reply = host.control("/poll", wait).unwrap();
    assert!(host.holds("/poll", wait, &reply).is_some());
    assert!(host.holds("/poll", at_once, &reply).is_none());
    host.pending = Some(waiting());
    let reply = host.control("/poll", wait).unwrap();
    assert_eq!(reply["command"]["op"], "submit");
    assert!(host.holds("/poll", wait, &reply).is_none());
    // With no state known it is answered at once, and the Mod sends it.
    host.pending = None;
    host.snapshot = None;
    let reply = host.control("/poll", wait).unwrap();
    assert!(reply["again"].is_null());
    assert!(host.holds("/poll", wait, &reply).is_none());
}
#[test]
fn a_held_poll_keeps_the_mod_fresh_and_ends_as_a_command_comes_without_it() {
    let mut host = host();
    let (stream, mut mod_end) = UnixStream::pair().unwrap();
    host.healthy = Some(Instant::now() - FRESH * 2);
    assert!(!host.fresh());
    host.hold(Asked::Http(stream), &polls(false, false));
    host.release();
    assert!(host.fresh() && host.held.is_some());
    assert!(answered(&mut mod_end).is_none());
    host.pending = Some(waiting());
    host.release();
    let reply = answered(&mut mod_end).unwrap();
    assert!(reply["command"].is_null() && reply["again"] == true);
    // A Mod that never asks again took nothing: the command settles rejected.
    assert!(!host.pending.as_ref().unwrap().dispatched && host.held.is_none());
    // It was there until now: its next poll has the usual time to come.
    assert!(host.fresh());
    host.healthy = Some(Instant::now() - FRESH);
    assert!(!host.fresh());
}
#[test]
fn a_held_poll_ends_with_its_time_its_session_its_connection_or_a_suspended_claude() {
    let mut host = host();
    let (stream, mut mod_end) = UnixStream::pair().unwrap();
    host.hold(Asked::Http(stream), &polls(false, false));
    host.held.as_mut().unwrap().since = Instant::now() - HOLD;
    host.release();
    let reply = answered(&mut mod_end).unwrap();
    assert!(reply["command"].is_null() && reply["again"] == true);

    let (stream, mut mod_end) = UnixStream::pair().unwrap();
    host.hold(Asked::Http(stream), &polls(false, false));
    host.invalidate();
    assert_eq!(answered(&mut mod_end).unwrap()["again"], true);
    assert!(!host.fresh());

    let (stream, mut mod_end) = UnixStream::pair().unwrap();
    host.hold(Asked::Http(stream), &polls(false, false));
    host.suspended();
    assert!(host.held.is_none() && host.fresh());
    assert_eq!(mod_end.read(&mut [0]).unwrap(), 0);
    // One already gone moves nothing: the time since runs on.
    host.healthy = Some(Instant::now() - FRESH);
    host.suspended();
    assert!(!host.fresh());

    // Closed by Claude, its command waits for the next poll.
    let (stream, mod_end) = UnixStream::pair().unwrap();
    host.hold(Asked::Http(stream), &polls(false, false));
    drop(mod_end);
    host.pending = Some(waiting());
    host.release();
    assert!(host.held.is_none() && host.fresh());
    assert!(!host.pending.as_ref().unwrap().dispatched);
}
#[test]
fn an_idle_sessions_poll_is_held_longer_if_its_mod_says_it_may_be_and_no_longer_once_it_runs() {
    let mut host = host();
    let open_after = |host: &mut Host, long, time| {
        let (stream, mut mod_end) = UnixStream::pair().unwrap();
        host.hold(Asked::Http(stream), &polls(long, false));
        host.held.as_mut().unwrap().since = Instant::now() - time;
        host.release();
        answered(&mut mod_end).is_none()
    };
    host.snapshot.as_mut().unwrap().state = State::Idle;
    assert!(open_after(&mut host, true, HOLD));
    assert!(!open_after(&mut host, true, QUIET_HOLD));
    assert!(!open_after(&mut host, false, HOLD));
    host.snapshot.as_mut().unwrap().state = State::Running;
    assert!(!open_after(&mut host, true, HOLD));
}
#[test]
fn a_poll_for_the_turn_alone_ends_with_it_and_is_not_held_before_the_next() {
    let fixture = SocketFixture::new();
    let mut host = host();
    host.hook = fixture.directory.join("native.json");
    let poll = br#"{"v":1,"session_id":"session","wait":true,"long":true,"turn":true}"#;
    host.snapshot.as_mut().unwrap().state = State::Running;
    let reply = host.control("/poll", poll).unwrap();
    let held = host.holds("/poll", poll, &reply).unwrap();
    let (stream, mut mod_end) = UnixStream::pair().unwrap();
    host.hold(Asked::Http(stream), &held);
    host.release();
    assert!(answered(&mut mod_end).is_none());
    for state in [State::Idle, State::Limited, State::Unknown] {
        host.snapshot.as_mut().unwrap().state = state;
        assert!(host.holds("/poll", poll, &reply).is_none());
    }
    host.release();
    let reply = answered(&mut mod_end).unwrap();
    assert!(reply["command"].is_null() && reply["again"].is_null());
    assert!(host.fresh() && host.held.is_none());
}
/// A turn may be over in the Mod while this helper still reads it running: the
/// command then runs at once there, and outlasts what a prompt is given.
#[test]
fn a_slash_command_has_its_time_in_a_running_turn_too_and_says_how_long() {
    for (state, text, time) in [
        (State::Idle, "/compact", SLASH_TIME),
        (State::Running, "/compact", SLASH_TIME),
        (State::Running, "synthetic", COMMAND_TIME),
    ] {
        let fixture = SocketFixture::new();
        let mut host = host();
        host.hook = fixture.directory.join("native.json");
        host.snapshot.as_mut().unwrap().state = state;
        let (stream, mut client) = UnixStream::pair().unwrap();
        let request = json!({"v": 1, "op": "submit", "identity": host.identity, "text": text, "require_idle": false});
        writeln!(client, "{request}").unwrap();
        host.external(stream).unwrap();
        let poll = host
            .control("/poll", br#"{"v":1,"session_id":"session"}"#)
            .unwrap();
        assert_eq!(poll["command"]["text"], text);
        let left = poll["command"]["left_ms"].as_u64().unwrap();
        let whole = time.as_millis() as u64;
        assert!(
            left <= whole && left > whole / 2,
            "{state:?} {text}: {left}"
        );
    }
}
#[test]
fn expired_busy_submit_is_accepted_only_by_one_new_native_enqueue_row() {
    let fixture = SocketFixture::new();
    let path = fixture.directory.join("transcript.jsonl");
    let row = |session: &str, operation: &str| {
        format!(
            "{}\n",
            json!({"type":"queue-operation","operation":operation,"sessionId":session})
        )
    };
    let before = row("session", "enqueue");
    let cases = [
        (row("session", "enqueue"), Settlement::Accepted),
        (
            format!("{}{}", row("session", "enqueue"), row("session", "dequeue")),
            Settlement::Accepted,
        ),
        // A concurrent local prompt makes attribution ambiguous.
        (
            format!("{}{}", row("session", "enqueue"), row("session", "enqueue")),
            Settlement::Uncertain,
        ),
        (row("session", "dequeue"), Settlement::Uncertain),
        (row("foreign", "enqueue"), Settlement::Uncertain),
        (String::new(), Settlement::Uncertain),
    ];
    for (appended, expected) in cases {
        // An enqueue row that predates the dispatch never proves acceptance.
        fs::write(&path, &before).unwrap();
        let queued = Queued {
            path: path.clone(),
            offset: before.len() as u64,
        };
        fs::write(&path, format!("{before}{appended}")).unwrap();
        let mut host = host();
        let (stream, mut client) = UnixStream::pair().unwrap();
        // macOS refuses socket options once the peer has closed.
        client.set_read_timeout(Some(IO_TIME)).unwrap();
        host.pending = Some(Pending {
            id: "0123456789abcdef0123456789abcdef".into(),
            session_id: "session".into(),
            command: None,
            stream,
            deadline: Instant::now() - Duration::from_millis(1),
            dispatched: true,
            queued: Some(queued),
            submit: false,
            approval: None,
        });
        host.expire();
        assert!(host.pending.is_none());
        assert!(matches!(&host.settled, Some((_, _, status)) if *status == expected));
        let receipt: Value =
            serde_json::from_slice(&read_line(&mut client, EXTERNAL_LIMIT).unwrap()).unwrap();
        assert_eq!(
            receipt["submitted"] == true,
            expected == Settlement::Accepted
        );
    }
}
#[test]
fn recovery_removes_proven_stale_orphan_and_allows_rebind() {
    let mut fixture = SocketFixture::new();
    fixture.provenance();
    fixture.listener.take();
    fs::remove_file(&fixture.path).unwrap();
    let socket = Socket::bind(
        fixture.path.clone(),
        42,
        "77",
        &vendetta_protocol_rt::process::process_start(std::process::id()),
    )
    .unwrap();
    assert!(socket.path.exists());
    assert!(socket.path.with_extension("owner").exists());
    drop(socket);
    assert!(!fixture.path.exists());
    assert!(!fixture.path.with_extension("owner").exists());
}
#[test]
fn orphan_recovery_preserves_live_unknown_and_wrong_root_provenance() {
    let mut live = SocketFixture::new();
    live.owner.helper = std::process::id();
    live.owner.helper_start = vendetta_protocol_rt::process::process_start(std::process::id());
    live.provenance();
    live.listener.take();
    fs::remove_file(&live.path).unwrap();
    assert!(reclaim_socket(&live.path, 42, "77").is_err());
    assert!(live.path.with_extension("owner").exists());
    let mut stale = SocketFixture::new();
    stale.provenance();
    stale.listener.take();
    fs::remove_file(&stale.path).unwrap();
    assert!(reclaim_socket(&stale.path, 43, "77").is_err());
    assert!(stale.path.with_extension("owner").exists());
    fs::remove_file(stale.path.with_extension("owner")).unwrap();
    std::os::unix::fs::symlink(
        stale.directory.join("missing"),
        stale.path.with_extension("owner"),
    )
    .unwrap();
    assert!(reclaim_socket(&stale.path, 42, "77").is_err());
    assert!(
        fs::symlink_metadata(stale.path.with_extension("owner"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}
/// Claude kills a helper with the Mod it unloads, at any moment: what it had begun to bind once
/// kept every later one of that Claude from starting.
#[test]
fn what_a_helper_killed_as_it_binds_leaves_stops_no_later_one() {
    let whole = br#"{"root":42,"root_start":"77","helper":15543,"helper_start":"17985"#;
    for note in [None, Some(&whole[..0]), Some(&whole[..])] {
        for socket in [true, false] {
            if note.is_none() && !socket {
                continue;
            }
            let mut fixture = SocketFixture::new();
            let owner = fixture.path.with_extension("owner");
            if let Some(note) = note {
                fs::write(&owner, note).unwrap();
                fs::set_permissions(&owner, fs::Permissions::from_mode(0o600)).unwrap();
            }
            if !socket {
                fs::remove_file(&fixture.path).unwrap();
            }
            let bind = || Socket::bind(fixture.path.clone(), 42, "77", "9");
            // Just made, it may be another's that still starts; so may one that takes connections.
            assert!(bind().is_err());
            for path in [&owner, &fixture.path] {
                if path.exists() {
                    let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
                    let old = [libc::timeval {
                        tv_sec: 1_000_000_000,
                        tv_usec: 0,
                    }; 2];
                    // SAFETY: a path that ends in a zero, and two times.
                    assert_eq!(unsafe { libc::utimes(path.as_ptr(), old.as_ptr()) }, 0);
                }
            }
            if socket {
                assert!(bind().is_err() && fixture.path.exists());
            }
            drop(fixture.listener.take());
            // Closed, macOS takes a moment to refuse its connections.
            let deadline = Instant::now() + Duration::from_secs(5);
            let bound = loop {
                match Socket::bind(fixture.path.clone(), 42, "77", "9") {
                    Ok(bound) => break bound,
                    Err(error) => assert!(Instant::now() < deadline, "{error}"),
                }
                std::thread::yield_now();
            };
            let note: SocketOwner = serde_json::from_slice(&fs::read(&owner).unwrap()).unwrap();
            assert_eq!((note.root, note.ino), (42, bound.ino));
            // Nothing else stays beside them.
            assert_eq!(fs::read_dir(&fixture.directory).unwrap().count(), 2);
            drop(bound);
            assert_eq!(fs::read_dir(&fixture.directory).unwrap().count(), 0);
        }
    }
}
#[test]
fn listener_wait_wakes_for_either_endpoint() {
    let control = SocketFixture::new();
    let external = SocketFixture::new();
    for path in [&control.path, &external.path] {
        let _connection = UnixStream::connect(path).unwrap();
        wait_listeners(
            control.listener.as_ref().unwrap(),
            external.listener.as_ref().unwrap(),
            None,
            None,
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        if path == &control.path {
            control.listener.as_ref().unwrap().accept().unwrap();
        } else {
            external.listener.as_ref().unwrap().accept().unwrap();
        }
    }
}
#[test]
fn listener_deadline_tracks_pending_and_freshness_before_health() {
    let mut host = host();
    let health = Instant::now() + Duration::from_secs(20);
    assert_eq!(wake_deadline(&host, health), host.healthy.unwrap() + FRESH);
    let (stream, _client) = UnixStream::pair().unwrap();
    let expiry = Instant::now() + Duration::from_secs(1);
    host.pending = Some(Pending {
        id: "id".into(),
        session_id: "session".into(),
        command: None,
        stream,
        deadline: expiry,
        dispatched: true,
        queued: None,
        submit: false,
        approval: None,
    });
    assert_eq!(wake_deadline(&host, health), expiry);
    let sooner = Instant::now();
    assert_eq!(wake_deadline(&host, sooner), sooner);
    // A held poll is freshness itself: its own end counts instead.
    host.pending = None;
    host.healthy = Some(Instant::now() - FRESH);
    host.hold(
        Asked::Http(UnixStream::pair().unwrap().0),
        &polls(false, false),
    );
    assert_eq!(wake_deadline(&host, health), health);
    let end = host.held.as_ref().unwrap().since + HOLD;
    assert_eq!(wake_deadline(&host, end + FRESH), end);
}
#[test]
fn helper_shutdown_preserves_uncertain_effects_and_rejects_queued_work() {
    for dispatched in [false, true] {
        let mut host = host();
        let fixture = SocketFixture::new();
        host.hook = fixture.directory.join("native.json");
        let (stream, mut client) = UnixStream::pair().unwrap();
        host.pending = Some(Pending {
            id: "id".into(),
            session_id: "session".into(),
            command: None,
            stream,
            deadline: Instant::now() + COMMAND_TIME,
            dispatched,
            queued: None,
            submit: false,
            approval: None,
        });
        host.invalidate();
        host.persist().unwrap();
        let marker: HookRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
        assert_eq!(marker.state, State::Unknown);
        assert!(!host.ready());
        assert!(host.pending.is_none());
        let receipt: Value =
            serde_json::from_slice(&read_line(&mut client, EXTERNAL_LIMIT).unwrap()).unwrap();
        assert_eq!(receipt["rejected"], !dispatched);
        assert_ne!(receipt["submitted"], true);
    }
}
/// Waits until a closed socket refuses connections: a fork elsewhere in
/// the test binary can hold its listener until it execs.
fn closed(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let refused = std::os::unix::net::UnixStream::connect(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused);
        if refused {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "The closed socket kept accepting"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Until the millisecond clock the records carry moves on, so two writes
/// fall in different milliseconds.
fn next_ms() {
    let start = chrono::Utc::now().timestamp_millis();
    while chrono::Utc::now().timestamp_millis() == start {
        std::thread::sleep(Duration::from_micros(100));
    }
}

fn companion_fixture(helper_matches: bool) -> (SocketFixture, PathBuf) {
    let mut fixture = SocketFixture::new();
    let external = fixture.directory.join("claude-42-77.sock");
    fs::rename(&fixture.path, &external).unwrap();
    fixture.path = external;
    fixture.provenance();
    fixture.listener.take();
    closed(&fixture.path);
    let control = fixture.directory.join(format!(
        "claude-control-{}-{}.sock",
        fixture.owner.helper, fixture.owner.helper_start
    ));
    let listener = UnixListener::bind(&control).unwrap();
    fs::set_permissions(&control, fs::Permissions::from_mode(0o600)).unwrap();
    let metadata = fs::symlink_metadata(&control).unwrap();
    let owner = SocketOwner {
        root: 42,
        root_start: "77".into(),
        helper: if helper_matches {
            fixture.owner.helper
        } else {
            std::process::id()
        },
        helper_start: fixture.owner.helper_start.clone(),
        uid: uid(),
        dev: metadata.dev(),
        ino: metadata.ino(),
    };
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(control.with_extension("owner"))
        .unwrap();
    serde_json::to_writer(&mut file, &owner).unwrap();
    drop(listener);
    closed(&control);
    (fixture, control)
}
#[test]
fn external_recovery_reclaims_exact_dead_control_companion() {
    let (fixture, control) = companion_fixture(true);
    reclaim_socket(&fixture.path, 42, "77").unwrap();
    assert!(!fixture.path.exists());
    assert!(!fixture.path.with_extension("owner").exists());
    assert!(!control.exists());
    assert!(!control.with_extension("owner").exists());
}
#[test]
fn companion_replacement_is_preserved_with_external_provenance() {
    let (fixture, control) = companion_fixture(false);
    assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
    assert!(fixture.path.exists());
    assert!(fixture.path.with_extension("owner").exists());
    assert!(control.exists());
    assert!(control.with_extension("owner").exists());
}
/// A Claude's one record names its first session after `/clear` too, over a
/// helper restart: a link made before it had a session is never the second's.
#[test]
fn a_record_keeps_the_first_session_past_a_clear_and_the_next_helper() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    let prefix = native::record_prefix(ID, CLAUDE, "1");
    host.hook = dir.path().join(format!("{prefix}4000001-1.json"));
    host.control("/state", br#"{"v":1,"seq":2,"session_id":"replacement","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).unwrap();
    assert_eq!(host.identity.session_id, "replacement");
    let sessions = native::sessions_of(dir.path(), ID, CLAUDE, "1");
    assert_eq!(Vec::from_iter(sessions), ["replacement", "session"]);
    assert!(native::sessions_of(dir.path(), ID, CLAUDE, "2").is_empty());
    let next = dir.path().join(format!("{prefix}4000002-1.json"));
    let prior = earlier(dir.path(), CLAUDE, "1", &next);
    let first = first_session(&prior, CLAUDE, "1");
    assert_eq!(first.as_deref(), Some("session"));
}
#[test]
fn unknown_keeps_the_last_known_time_and_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let read = |host: &Host| -> NativeRecord {
        serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
    };
    host.persist().unwrap();
    let idle = read(&host);
    next_ms();
    host.invalidate();
    host.persist().unwrap();
    let unknown = read(&host);
    assert_eq!(unknown.hook.state, State::Unknown);
    assert_eq!(unknown.hook.updated_ms, idle.hook.updated_ms);
    let known = unknown.known.unwrap();
    assert_eq!((known.state, known.question), (State::Idle, false));
    // The Mod back with the same state is no activity.
    next_ms();
    host.healthy = Some(Instant::now());
    host.snapshot = host_snapshot();
    host.persist().unwrap();
    assert_eq!(read(&host).hook.updated_ms, idle.hook.updated_ms);
}

#[test]
fn work_a_silent_mod_last_named_is_kept_for_its_session_and_by_the_next_helper() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native-999999999-1-4000004-1.json");
    let read = |host: &Host| -> NativeRecord {
        serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
    };
    let named = |record: &NativeRecord| -> Vec<String> {
        let work = record.hook.background.iter();
        work.map(|work| work.id.clone()).collect()
    };
    let work = |id: &str, kind| Background {
        id: id.into(),
        kind,
        serving: false,
        commands: Vec::new(),
    };
    host.snapshot.as_mut().unwrap().background = vec![
        work("sub", BackgroundKind::Subagent),
        work("shell", BackgroundKind::Shell),
    ];
    host.persist().unwrap();
    // The shell is the helper's to find: none runs here.
    host.healthy = Some(Instant::now() - 2 * FRESH);
    host.persist().unwrap();
    assert_eq!(read(&host).hook.state, State::Unknown);
    assert_eq!(named(&read(&host)), ["sub"]);
    host.invalidate();
    host.persist().unwrap();
    assert_eq!(named(&read(&host)), ["sub"]);

    // The next helper, whose Mod never reports.
    let prior = [(host.hook.clone(), true)];
    let mut next = self::host();
    next.hook = dir.path().join("claude-native-999999999-1-4000005-1.json");
    next.invalidate();
    next.working = working(&prior, CLAUDE, "1");
    next.persist().unwrap();
    assert_eq!(named(&read(&next)), ["sub"]);

    // Another session has none of it.
    next.identity.session_id = "other".into();
    next.persist().unwrap();
    assert!(read(&next).hook.background.is_empty());

    // Reported again, the Mod's own word stands.
    host.snapshot = host_snapshot();
    host.healthy = Some(Instant::now());
    host.persist().unwrap();
    host.invalidate();
    host.persist().unwrap();
    assert!(read(&host).hook.background.is_empty());
}

fn host_snapshot() -> Option<Snapshot> {
    host().snapshot
}

#[test]
fn a_new_helper_carries_its_roots_last_known_time_and_prunes_gone_helpers() {
    let dir = tempfile::tempdir().unwrap();
    let own = std::process::id();
    let own_start = vendetta_protocol_rt::process::process_start(own);
    // An earlier helper of root 1 (started "1"), gone, last wrote unknown over idle.
    let gone = dir
        .path()
        .join("claude-native-999999999-1-999999999-5.json");
    let mut earlier = host();
    earlier.hook = gone.clone();
    earlier.persist().unwrap();
    let at = earlier.observed.as_ref().unwrap().at;
    next_ms();
    earlier.invalidate();
    earlier.hook_inode = None;
    fs::remove_file(&gone).unwrap();
    earlier.persist().unwrap();
    // A live helper's record and another root's are never touched.
    let live = dir
        .path()
        .join(format!("claude-native-999999999-1-{own}-{own_start}.json"));
    fs::write(&live, b"{}").unwrap();
    let other = dir.path().join("claude-native-2-1-999999999-5.json");
    fs::write(&other, b"{}").unwrap();

    let mut host = host();
    host.hook = dir.path().join("claude-native-999999999-1-1-1.json");
    let records = earlier_records(dir.path(), ID, CLAUDE, "1", &host.hook);
    assert_eq!(records.len(), 2);
    host.observed = carried(&records, CLAUDE, "1");
    next_ms();
    host.persist().unwrap();
    let record: NativeRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
    assert_eq!(record.hook.state, State::Idle);
    assert_eq!(record.hook.updated_ms, at);
    prune(&records);
    assert!(!gone.exists());
    assert!(live.exists());
    assert!(other.exists());
    // Another session is activity.
    host.identity.session_id = "replacement".into();
    host.snapshot.as_mut().unwrap().session_id = "replacement".into();
    host.persist().unwrap();
    let record: NativeRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
    assert!(record.hook.updated_ms > at);
}

#[test]
fn a_login_written_after_the_process_started_is_renewed() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = dir.path().join(".credentials.json");
    assert!(!renewed_after(&credentials, 0));
    fs::write(&credentials, b"{}").unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    assert!(renewed_after(&credentials, now - 60_000));
    assert!(!renewed_after(&credentials, now + 60_000));
}

#[test]
fn a_snapshot_reads_a_refused_login_and_an_older_mod_without_one() {
    let base = r#"{"v":1,"seq":1,"session_id":"s","cwd":"/","state":"idle","can_submit":true}"#;
    assert!(!Snapshot::read(base.as_bytes()).unwrap().auth_failed);
    let failed = base.replace("\"v\":1", "\"auth_failed\":true,\"v\":1");
    assert!(Snapshot::read(failed.as_bytes()).unwrap().auth_failed);
}

#[test]
fn a_background_shells_task_id_comes_from_its_output_file() {
    let id = |path: &str| task_id(Path::new(path));
    assert_eq!(
        id("/tmp/claude/x/tasks/b9oldjzet.output").as_deref(),
        Some("b9oldjzet")
    );
    assert_eq!(id("/tmp/claude/x/other/b9oldjzet.output"), None);
    assert_eq!(id("/tmp/claude/x/tasks/.output"), None);
    assert_eq!(id("/tmp/claude/x/tasks/b9oldjzet.log"), None);
    assert_eq!(id("/dev/ttys003"), None);
}

#[test]
fn a_dialog_claude_opens_in_place_of_another_is_activity_and_the_same_one_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let dialog = |seq: u64, id: char| {
        format!(
            r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"input","can_submit":false,"question":null,"todos":null,"todos_supported":false,"tools":[],"dialog":{{"id":"{}","header":"Mods","question":"Turn on?","options":[{{"label":"How does this work?"}}]}}}}"#,
            id.to_string().repeat(32)
        )
    };
    let updated = |host: &Host| -> i64 {
        serde_json::from_slice::<NativeRecord>(&fs::read(&host.hook).unwrap())
            .unwrap()
            .hook
            .updated_ms
    };
    host.control("/state", dialog(2, 'a').as_bytes()).unwrap();
    let first = updated(&host);
    next_ms();
    host.control("/state", dialog(3, 'a').as_bytes()).unwrap();
    assert_eq!(
        updated(&host),
        first,
        "the same dialog again moved the time"
    );
    // Claude asks again: the agent's listing changes, so the worker reads it.
    next_ms();
    host.control("/state", dialog(4, 'b').as_bytes()).unwrap();
    let second = updated(&host);
    assert!(second > first);

    // A new helper does not know which dialog its record was written over.
    let mut next = self::host();
    next.hook = dir.path().join("claude-native-next.json");
    next.observed = host.observed.clone().map(|observed| Observed {
        dialog: None,
        ..observed
    });
    next_ms();
    next.control("/state", dialog(2, 'b').as_bytes()).unwrap();
    assert_eq!(
        updated(&next),
        second,
        "a helper restart counted as activity"
    );
}
#[test]
fn a_command_the_mod_answered_or_refused_carries_its_output() {
    use std::io::BufRead;
    let mut host = host();
    let mut sent = 0;
    let mut settle = |status: &str, output: &str| {
        // Each its own command: a repeated acceptance is already settled.
        sent += 1;
        let id = format!("{sent:032x}");
        let (stream, client) = UnixStream::pair().unwrap();
        host.pending = Some(Pending {
            id: id.clone(),
            session_id: "session".into(),
            command: None,
            stream,
            deadline: Instant::now() + COMMAND_TIME,
            dispatched: true,
            queued: None,
            submit: true,
            approval: None,
        });
        let body = json!({"v":1,"id":id,"session_id":"session",
            "status":status,"output":output});
        host.control("/settle", body.to_string().as_bytes())
            .unwrap();
        let mut line = String::new();
        std::io::BufReader::new(client)
            .read_line(&mut line)
            .unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let answered = settle("accepted", "MCP servers (1):\n• github (user): connected");
    assert_eq!(answered["submitted"], true);
    assert_eq!(
        answered["output"],
        "MCP servers (1):\n• github (user): connected"
    );
    let refused = settle(
        "rejected",
        "/config opens a panel in Claude's terminal; run it there.",
    );
    assert_eq!(
        (&refused["rejected"], &refused["error"]),
        (&json!(true), &json!("unavailable"))
    );
    assert_eq!(
        refused["output"],
        "/config opens a panel in Claude's terminal; run it there."
    );
    // Control characters or too much, and nothing is passed on.
    assert_eq!(settle("accepted", "a\u{1b}[31mb")["output"], Value::Null);
    assert_eq!(
        settle("accepted", &"x".repeat(MAX_OUTPUT_CHARS + 1))["output"],
        Value::Null
    );
}
#[test]
fn an_agent_whose_mod_waits_on_the_policy_says_so_until_the_mod_reports() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native-999999999-1-4000003-1.json");
    // This test process stands in for the note: the helper's Claude is its parent.
    host.identity.pid = parent(std::process::id()).unwrap();
    host.healthy = None;
    host.persist().unwrap();
    let record = |host: &Host| -> NativeRecord {
        serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
    };
    assert!(!record(&host).hook.policy_wait);
    let note = |host: &mut Host, identity: &Identity| {
        let (stream, mut client) = UnixStream::pair().unwrap();
        let request = json!({"v": 1, "op": "policy_wait", "identity": identity});
        writeln!(client, "{request}").unwrap();
        let result = host.external(stream);
        let mut reply = String::new();
        let _ = std::io::BufRead::read_line(&mut std::io::BufReader::new(client), &mut reply);
        result.map(|_| reply)
    };

    // Another Claude's identity is refused, and changes nothing.
    let mut other = host.identity.clone();
    other.pid = 1;
    assert!(note(&mut host, &other).is_err());
    assert!(host.policy_wait.is_none());

    let identity = host.identity.clone();
    let reply: Value = serde_json::from_str(&note(&mut host, &identity).unwrap()).unwrap();
    assert_eq!(reply["ok"], true);
    let shown = record(&host).hook;
    assert_eq!((shown.state, shown.policy_wait), (State::Unknown, true));
    assert_eq!(shown.detail, "claude-native-unknown");

    // A wait told long ago is no longer shown.
    host.policy_wait = Some(Instant::now() - POLICY_WAIT_FOR);
    host.persist().unwrap();
    assert!(!record(&host).hook.policy_wait);

    // The Mod's next state: its posts reach the helper, the wait is over.
    host.policy_wait = Some(Instant::now());
    let seq = host.seq + 1;
    let body = format!(
        r#"{{"v":1,"seq":{seq},"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true}}"#
    );
    host.control("/state", body.as_bytes()).unwrap();
    assert!(host.policy_wait.is_none());
    let shown = record(&host).hook;
    assert_eq!((shown.state, shown.policy_wait), (State::Idle, false));
}

/// Makes the record folder unwritable even to root (nightly's tests run as root in a container,
/// where a folder's mode keeps nothing out): a file takes its place, and the folder waits beside it.
fn unwritable(records: &Path) {
    fs::rename(records, records.with_extension("held")).unwrap();
    fs::write(records, b"").unwrap();
}

fn writable(records: &Path) {
    fs::remove_file(records).unwrap();
    fs::rename(records.with_extension("held"), records).unwrap();
}

#[test]
fn an_unwritable_or_missing_record_folder_does_not_exit_the_helper_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let records = dir.path().join("native");
    private_dir(&records).unwrap();
    let mut host = host();
    host.hook = records.join("claude-native-999999999-1-2-2.json");
    host.persist().unwrap();
    assert!(host.hook.exists());

    // A missing folder is remade when writable.
    fs::remove_dir_all(&records).unwrap();
    next_ms();
    host.persist().unwrap();
    assert!(host.hook.exists());
    assert!(!host.unwritten);

    // An unwritable folder records failure once without failing persist(), beat after beat.
    unwritable(&records);
    for _ in 0..2 {
        *host.written.as_mut().unwrap() = (
            host.written.as_ref().unwrap().0.clone(),
            Instant::now() - BEAT,
        );
        host.persist().unwrap();
        assert!(host.unwritten);
    }
    writable(&records);

    // Once writable again, the helper writes its record and clears unwritten.
    *host.written.as_mut().unwrap() = (
        host.written.as_ref().unwrap().0.clone(),
        Instant::now() - BEAT,
    );
    host.persist().unwrap();
    assert!(!host.unwritten);

    // Replacing the marker behind the helper's back still fails ownership checks.
    let inode = host.hook_inode.unwrap();
    fs::remove_file(&host.hook).unwrap();
    std::os::unix::fs::symlink("/dev/null", &host.hook).unwrap();
    host.hook_inode = Some(inode);
    *host.written.as_mut().unwrap() = (
        host.written.as_ref().unwrap().0.clone(),
        Instant::now() - BEAT,
    );
    assert!(host.persist().is_err());
}

#[test]
fn a_failed_write_is_retried_within_beat_even_when_state_reverts() {
    let dir = tempfile::tempdir().unwrap();
    let records = dir.path().join("native");
    private_dir(&records).unwrap();
    let mut host = host();
    host.hook = records.join("claude-native-999999999-1-2-2.json");

    host.persist().unwrap();
    assert!(!host.unwritten);
    let initial: NativeRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();

    // A transition write fails on an unwritable folder.
    unwritable(&records);
    host.snapshot.as_mut().unwrap().state = State::Running;
    host.persist().unwrap();
    assert!(host.unwritten);

    // Reverting to the previously persisted state within BEAT still retries now
    // that the folder is writable again.
    writable(&records);
    next_ms();
    host.snapshot.as_mut().unwrap().state = State::Idle;
    host.persist().unwrap();
    assert!(!host.unwritten);
    let updated: NativeRecord = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
    assert!(updated.hook.heartbeat_ms > initial.hook.heartbeat_ms);
}

#[test]
fn the_permission_mode_and_a_new_turn_reach_the_record() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = host();
    host.hook = dir.path().join("claude-native.json");
    let read = |host: &Host| -> HookRecord {
        serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
    };
    {
        let s = host.snapshot.as_mut().unwrap();
        s.state = State::Running;
        s.permission_mode = Some("acceptEdits".into());
        s.turn = Some("turn-1".into());
    }
    host.persist().unwrap();
    let first = read(&host);
    assert_eq!(first.permission_mode.as_deref(), Some("acceptEdits"));
    assert_eq!(first.turn.as_deref(), Some("turn-1"));
    // Another turn while still running is activity: the record's time moves.
    next_ms();
    host.snapshot.as_mut().unwrap().turn = Some("turn-2".into());
    host.persist().unwrap();
    let second = read(&host);
    assert_eq!(second.turn.as_deref(), Some("turn-2"));
    assert!(second.updated_ms > first.updated_ms);
    // A snapshot that omits the mode keeps the one last said.
    {
        let s = host.snapshot.as_mut().unwrap();
        s.permission_mode = None;
        s.state = State::Idle;
    }
    next_ms();
    host.persist().unwrap();
    assert_eq!(read(&host).permission_mode.as_deref(), Some("acceptEdits"));
    // A mode that is not a short token is dropped on arrival.
    let wire = br#"{"v":1,"seq":2,"session_id":"s","cwd":"/","state":"idle","can_submit":true,"permission_mode":"not a token"}"#;
    assert_eq!(Snapshot::read(wire).unwrap().permission_mode, None);
}
/// The two ends of a pipe as [`pipe::Pipe`] has them, and the Mod's: where it writes, what it reads.
fn piped() -> (pipe::Pipe, fs::File, std::io::BufReader<fs::File>) {
    let (theirs, input) = UnixStream::pair().unwrap();
    let (reads, output) = UnixStream::pair().unwrap();
    let file = |stream: UnixStream| fs::File::from(std::os::fd::OwnedFd::from(stream));
    let pipe = pipe::Pipe::new(file(input), file(output)).unwrap();
    (pipe, file(theirs), std::io::BufReader::new(file(reads)))
}
#[test]
fn events_come_whole_off_the_pipe_and_what_has_a_number_is_answered_under_it() {
    let fixture = SocketFixture::new();
    let mut host = host();
    host.hook = fixture.directory.join("native.json");
    let (mut pipe, mut mod_end, _) = piped();
    assert!(pipe.lines().unwrap().is_empty());
    let row = r#"{"v":1,"n":1,"event":"row","session_id":"session","row":"r1","prompts":[]}"#;
    let (one, two) = row.split_at(30);
    mod_end.write_all(one.as_bytes()).unwrap();
    assert!(pipe.lines().unwrap().is_empty());
    // One no helper knows yet, without a number; one refused; one that is no event.
    let rest = concat!(
        "\n{\"v\":1,\"event\":\"text\",\"text\":\"hello\"}\n",
        "{\"v\":1,\"n\":2,\"event\":\"row\",\"session_id\":\"another\",\"row\":\"r1\",\"prompts\":[]}\n",
        "nothing\n"
    );
    mod_end
        .write_all(format!("{two}{rest}").as_bytes())
        .unwrap();
    let lines = pipe.lines().unwrap();
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[0], row.as_bytes());
    let heard: Vec<bool> = lines.iter().map(|line| host.heard(line).is_ok()).collect();
    assert_eq!(heard, [true, true, true, false]);
    assert_eq!(
        host.out,
        [
            json!({"v":1,"ok":true,"re":1}),
            json!({"v":1,"ok":false,"failed":true,"re":2})
        ]
    );
    // An event over the limit is refused by its number; the pipe goes on.
    host.out.clear();
    let long = format!(
        r#"{{"v":1,"n":3,"event":"row","session_id":"session","row":"r2","prompts":[],"pad":"{}"}}"#,
        "x".repeat(BODY_LIMIT)
    );
    host.heard(long.as_bytes()).unwrap();
    assert_eq!(host.out[0]["failed"], true);
    drop(mod_end);
    assert!(pipe.lines().unwrap().is_empty());
    assert!(pipe.waits_on().is_none());
}
#[test]
fn a_poll_on_the_pipe_is_left_open_and_asks_for_the_mod_to_take_the_command() {
    let fixture = SocketFixture::new();
    let mut host = host();
    host.hook = fixture.directory.join("native.json");
    let poll = |n: u64| {
        format!(
            r#"{{"v":1,"n":{n},"event":"poll","session_id":"session","wait":true,"long":true}}"#
        )
    };
    host.heard(poll(7).as_bytes()).unwrap();
    host.release();
    assert!(host.held.is_some() && host.out.is_empty() && host.fresh());
    // The command itself never goes to a poll left open: a Claude that hangs would run it late.
    host.pending = Some(waiting());
    host.release();
    assert_eq!(
        std::mem::take(&mut host.out),
        [json!({"v":1,"command":null,"again":true,"re":7})]
    );
    assert!(!host.pending.as_ref().unwrap().dispatched);
    // Nor does it go to a poll that takes no answer.
    let numberless = br#"{"v":1,"event":"poll","session_id":"session","wait":true}"#;
    assert!(host.heard(numberless).is_err() && host.out.is_empty());
    assert!(!host.pending.as_ref().unwrap().dispatched);
    host.heard(poll(8).as_bytes()).unwrap();
    let out = std::mem::take(&mut host.out);
    assert_eq!(
        (&out[0]["re"], &out[0]["command"]["op"]),
        (&json!(8), &json!("submit"))
    );
    assert!(host.pending.as_ref().unwrap().dispatched);
    host.pending = None;
    // A suspended Claude reads the answer as it goes on, and asks again.
    host.heard(poll(9).as_bytes()).unwrap();
    host.suspended();
    assert!(host.held.is_none());
    assert_eq!(std::mem::take(&mut host.out)[0]["again"], true);
    // Gone with the pipe.
    host.heard(poll(10).as_bytes()).unwrap();
    host.closed();
    assert!(host.held.is_none() && host.out.is_empty());
}
#[test]
fn a_line_to_a_mod_that_reads_nothing_ends_the_pipe_and_never_waits_long() {
    let (mut pipe, _mod_end, mut reads) = piped();
    pipe.send(&json!({"v":1,"re":1})).unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(&mut reads, &mut line).unwrap();
    assert_eq!(line, "{\"re\":1,\"v\":1}\n");
    let since = Instant::now();
    let big = json!({"v":1,"pad":"x".repeat(4 * 1024 * 1024)});
    assert!(pipe.send(&big).is_err());
    assert!(since.elapsed() >= IO_TIME && since.elapsed() < IO_TIME * 8);
}
/// A live read of `host`'s reply: the reader's end.
fn reads_along(
    host: &mut Host,
    after: Option<&str>,
    wait_ms: u64,
) -> std::io::BufReader<UnixStream> {
    let (ours, theirs) = UnixStream::pair().unwrap();
    // Set while both ends are open: macOS refuses it after.
    ours.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut asked = json!({"v":1,"identity":host.identity,"op":"live","wait_ms":wait_ms});
    if let Some(after) = after {
        asked["after"] = json!(after);
    }
    (&ours).write_all(format!("{asked}\n").as_bytes()).unwrap();
    host.external(theirs).unwrap();
    std::io::BufReader::new(ours)
}
fn told_live(mut reader: std::io::BufReader<UnixStream>) -> Value {
    let mut line = String::new();
    std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}
#[test]
fn the_mod_hears_that_someone_reads_along_and_that_nobody_does_and_its_text_answers_them() {
    let fixture = SocketFixture::new();
    let mut host = host();
    host.hook = fixture.directory.join("native.json");
    let turn = |host: &mut Host, now: Instant| {
        host.serve_reads(now);
        host.release();
        std::mem::take(&mut host.out)
    };
    let poll = |host: &mut Host, n: u64| {
        let line =
            json!({"v":1,"n":n,"event":"poll","session_id":"session","wait":true,"long":true});
        host.heard(line.to_string().as_bytes()).unwrap();
    };
    let text = |host: &mut Host, session: &str, pieces: Value| {
        let line = json!({"v":1,"event":"text","session_id":session,"pieces":pieces});
        host.heard(line.to_string().as_bytes()).unwrap();
    };
    let now = Instant::now();
    poll(&mut host, 1);
    assert!(turn(&mut host, now).is_empty());
    let first = reads_along(&mut host, None, 10_000);
    let told = json!({"v":1,"command":null,"again":true,"live":true});
    let with = |n: u64, mut value: Value| {
        value["re"] = json!(n);
        value
    };
    assert_eq!(turn(&mut host, now), [with(1, told.clone())]);
    // Told once: the next poll stays open, though a read goes on.
    poll(&mut host, 2);
    assert!(turn(&mut host, now).is_empty() && host.held.is_some());
    text(
        &mut host,
        "another",
        json!([{"block":1,"whole":true,"text":"Hers"}]),
    );
    assert!(turn(&mut host, now).is_empty() && host.reads.due().is_some());
    text(
        &mut host,
        "session",
        json!([{"block":1,"whole":true,"text":"Hel"}]),
    );
    turn(&mut host, now);
    let answer = told_live(first);
    assert_eq!(
        (&answer["ok"], &answer["supported"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(
        answer["blocks"],
        json!([{"block":"k.1","at":0,"text":"Hel"}])
    );
    // The next read waits, until there is more or its time is over.
    let cursor = answer["cursor"].as_str().unwrap().to_owned();
    let (more, empty) = (
        reads_along(&mut host, Some(&cursor), 10_000),
        reads_along(&mut host, None, 0),
    );
    turn(&mut host, Instant::now());
    assert_eq!(told_live(empty)["blocks"][0]["text"], "Hel");
    text(
        &mut host,
        "session",
        json!([{"block":1,"text":"lo","source":"row"}]),
    );
    turn(&mut host, Instant::now());
    let answer = told_live(more);
    assert_eq!(
        answer["blocks"],
        json!([{"block":"k.1","at":3,"text":"lo","source":"row/0"}])
    );
    let last = reads_along(&mut host, answer["cursor"].as_str(), 10_000);
    turn(&mut host, Instant::now() + Duration::from_secs(10));
    assert_eq!(told_live(last)["blocks"], json!([]));
    // Nobody any more: the Mod hears it, and no text stays.
    let gone = Instant::now() + Duration::from_secs(16);
    assert_eq!(
        turn(&mut host, gone),
        [json!({"v":1,"command":null,"again":true,"re":2})]
    );
    assert!(host.reads.due().is_none());
    // One who comes as no poll is open has the next one say it.
    let _reader = reads_along(&mut host, answer["cursor"].as_str(), 10_000);
    host.serve_reads(Instant::now());
    poll(&mut host, 3);
    assert_eq!(std::mem::take(&mut host.out), [with(3, told)]);
}
#[test]
fn who_waits_as_another_conversation_begins_hears_nothing_of_it() {
    let fixture = SocketFixture::new();
    let mut host = host();
    host.hook = fixture.directory.join("native.json");
    let state = |host: &mut Host, seq: u64, session: &str| {
        let state = json!({"v":1,"seq":seq,"session_id":session,"cwd":"/tmp","state":"running",
            "can_submit":true,"live":true,"question":null,"todos":null,"todos_supported":false,"tools":[]});
        host.control("/state", state.to_string().as_bytes())
            .unwrap();
    };
    let text = |host: &mut Host, session: &str, block: u64, text: &str| {
        let line = json!({"v":1,"event":"text","session_id":session,
            "pieces":[{"block":block,"whole":true,"text":text}]});
        host.heard(line.to_string().as_bytes()).unwrap();
        host.serve_reads(Instant::now());
    };
    let first = reads_along(&mut host, None, 10_000);
    text(&mut host, "session", 1, "Before");
    let answer = told_live(first);
    assert_eq!(answer["blocks"][0]["text"], "Before");
    // One past that text, and one who has none of it yet.
    state(&mut host, 2, "session");
    let past = reads_along(&mut host, answer["cursor"].as_str(), 10_000);
    state(&mut host, 3, "replacement");
    let later = reads_along(&mut host, None, 10_000);
    text(&mut host, "session", 2, "Late");
    text(&mut host, "replacement", 3, "After");
    let past = told_live(past);
    assert_eq!(
        (&past["error"], &past["rejected"], &past["blocks"]),
        (&json!("stale_identity"), &json!(true), &Value::Null)
    );
    let later = told_live(later);
    assert_eq!(later["identity"]["session_id"], "replacement");
    assert_eq!(later["blocks"][0]["text"], "After");
    // Also with no text before it.
    host.reads.clear();
    let empty = reads_along(&mut host, None, 10_000);
    state(&mut host, 4, "third");
    text(&mut host, "third", 4, "Third");
    assert_eq!(told_live(empty)["error"], "stale_identity");
}
#[test]
fn a_mod_that_sends_no_text_is_not_waited_on() {
    let mut host = host();
    let inspected = |host: &Host| {
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Inspect,
        };
        let mut response = host.response();
        host.operation(request, &mut response).unwrap();
        response["live"].clone()
    };
    assert_eq!(inspected(&host), true);
    host.snapshot.as_mut().unwrap().live = false;
    assert_eq!(inspected(&host), false);
    let answer = told_live(reads_along(&mut host, None, 10_000));
    assert_eq!(
        (&answer["ok"], &answer["supported"]),
        (&json!(true), &json!(false))
    );
    assert!(host.reads.due().is_none());
    // Of another session: refused.
    host.snapshot.as_mut().unwrap().live = true;
    let (ours, theirs) = UnixStream::pair().unwrap();
    let mut identity = json!(host.identity);
    identity["session_id"] = json!("before");
    let asked = json!({"v":1,"identity":identity,"op":"live","wait_ms":10_000});
    (&ours).write_all(format!("{asked}\n").as_bytes()).unwrap();
    host.external(theirs).unwrap();
    let refused = told_live(std::io::BufReader::new(ours));
    assert_eq!(
        (&refused["error"], &refused["identity"]),
        (&json!("stale_identity"), &identity)
    );
}
