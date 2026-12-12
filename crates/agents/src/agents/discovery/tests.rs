use super::*;
use std::fs;

/// Not a test: what [`idler`] runs on macOS, idling until killed.
#[test]
#[ignore]
fn idle_until_killed() {
    if vendetta_instance::var_os("VENDETTA_TEST_IDLE").is_some() {
        // sleep-ok: a stand-in agent process that idles until the test kills it.
        std::thread::sleep(std::time::Duration::from_secs(30));
    }
}

/// Waits until `copy` can be run. A process another test forks while the
/// copy is being written inherits its write handle until that process execs,
/// and running the copy meanwhile fails with "Text file busy". The handle is
/// closed once the copy is written, so no process takes it after: once one
/// run succeeds, every later one does.
fn settle(copy: &std::path::Path) {
    if cfg!(target_os = "macos") {
        return;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match vendetta_instance::command(copy).arg("0").status() {
            Ok(status) => {
                assert!(status.success(), "{} 0: {status}", copy.display());
                return;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("{}: {error}", copy.display()),
        }
    }
}

/// A harmless child that idles: `sleep`, or on macOS, which kills copies
/// of its own programs and hides their environment, this test binary in
/// [`idle_until_killed`]. With a `name`, a copy by that name in `dir` runs.
fn idler(dir: &std::path::Path, name: Option<&str>) -> std::process::Command {
    let program = if cfg!(target_os = "macos") {
        std::env::current_exe().unwrap()
    } else {
        PathBuf::from("/bin/sleep")
    };
    let program = match name {
        Some(name) => {
            let copy = dir.join(name);
            fs::copy(&program, &copy).unwrap();
            settle(&copy);
            copy
        }
        None => program,
    };
    let mut command = vendetta_instance::command(program);
    // This test process's own state folder, as a process of this worker has.
    command.env(
        "XDG_STATE_HOME",
        vendetta_protocol::dirs::var_os("XDG_STATE_HOME").unwrap(),
    );
    if cfg!(target_os = "macos") {
        command
            .args([
                "--exact",
                "agents::discovery::tests::idle_until_killed",
                "--ignored",
            ])
            .env("VENDETTA_TEST_IDLE", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
    } else {
        command.arg("30");
    }
    command
}

/// A spawned process's environment, once the kernel has finished its
/// exec: just after spawn returns it can still read as empty.
fn environment(child: &std::process::Child) -> Vec<u8> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match vendetta_protocol::process::environment(child.id()) {
            Some(environment) if !environment.is_empty() => return environment,
            _ => {
                assert!(std::time::Instant::now() < deadline, "the child never ran");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

#[test]
fn processes_marked_internal_are_recognized_by_their_environment() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut child = idler(dir.path(), None)
        .env(INTERNAL_ENV, "1")
        .spawn()
        .unwrap();
    let mut plain = idler(dir.path(), None).spawn().unwrap();
    assert!(internal(&environment(&child)));
    assert!(!internal(&environment(&plain)));
    let _ = child.kill();
    let _ = plain.kill();
    let _ = child.wait();
    let _ = plain.wait();
}

#[test]
fn processes_reporting_to_another_state_directory_are_recognized_by_their_environment() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut other = idler(dir.path(), None)
        .env("XDG_STATE_HOME", dir.path())
        .spawn()
        .unwrap();
    let mut plain = idler(dir.path(), None).spawn().unwrap();
    let state = vendetta_protocol::state_directory();
    assert!(elsewhere(&environment(&other), &state));
    assert!(!elsewhere(&environment(&plain), &state));
    // An environment that names no state directory is this worker's.
    assert!(!elsewhere(b"PATH=/bin\0", &state));
    let _ = other.kill();
    let _ = plain.kill();
    let _ = other.wait();
    let _ = plain.wait();
}

#[test]
fn every_process_is_listed_with_its_parent() {
    let all = processes();
    let me = all.get(&std::process::id()).unwrap();
    assert_eq!(me.0, std::os::unix::process::parent_id());
}
#[test]
fn projects_are_git_roots_or_directories() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let nested = dir.path().join("repo/src/deep");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(dir.path().join("repo/.git")).unwrap();
    assert_eq!(project(nested.to_str().unwrap()), "repo");
    let plain = dir.path().join("plain");
    fs::create_dir(&plain).unwrap();
    assert_eq!(project(plain.to_str().unwrap()), "plain");
}

#[test]
fn an_agent_is_starting_until_its_provider_reports_for_a_few_minutes() {
    let start = process_start(std::process::id());
    assert!(starting(0, &start));
    assert!(!starting(1, &start));
    // A process started at boot, or one the clock cannot place.
    let old = if cfg!(target_os = "macos") {
        "1000000"
    } else {
        "1"
    };
    assert!(!starting(0, old));
    assert!(!starting(0, ""));
}

#[test]
fn agents_are_discovered_before_any_pane_places_them() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    // A new session has no controlling terminal, like a headless agent.
    let mut command = idler(dir.path(), Some("fixture"));
    command.current_dir(dir.path());
    // SAFETY: setsid takes no arguments and allocates nothing.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    let pid = child.id();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let found = loop {
        // Tests may themselves run under an agent, which discover() omits.
        let found = Monitor::default()
            .all_agents()
            .into_iter()
            .find(|found| found.agent.pid == pid);
        if found.is_some() || std::time::Instant::now() > deadline {
            break found;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    // Another worker's agent is never this one's, on its first read or once known.
    let elsewhere = vendetta_layers_testing::tempdir().unwrap();
    let mut other = idler(elsewhere.path(), Some("fixture"))
        .env("XDG_STATE_HOME", elsewhere.path())
        .spawn()
        .unwrap();
    while vendetta_protocol::process::info(other.id()).is_none_or(|(_, name)| name != "fixture") {
        assert!(
            std::time::Instant::now() < deadline,
            "the other agent never ran"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let mut monitor = Monitor::default();
    for _ in 0..2 {
        let listed: Vec<u32> = monitor
            .all_agents()
            .iter()
            .map(|found| found.agent.pid)
            .collect();
        assert!(
            listed.contains(&pid) && !listed.contains(&other.id()),
            "{listed:?}"
        );
    }
    let _ = other.kill();
    let _ = other.wait();
    child.kill().unwrap();
    child.wait().unwrap();
    let found = found.expect("discovered without a pane");
    assert_eq!(found.agent.provider, "fixture");
    assert_eq!(
        found.agent.cwd,
        dir.path().canonicalize().unwrap().to_str().unwrap()
    );
    assert!(!found.terminal);
    let mut panes = crate::terminals::terminal::tests::panes();
    assert!(place(vec![found.clone()], &mut panes).is_empty());
    assert!(panes.iter().all(|pane| pane.agents.is_empty()));
    panes[1].pid = std::process::id();
    assert!(place(vec![found.clone()], &mut panes).is_empty());
    assert_eq!(panes[1].agents[0].pid, pid);
    assert_eq!(panes[1].agents[0].title, "Terminal title");
    let mut panes = crate::terminals::terminal::tests::panes();
    let terminal = Discovered {
        terminal: true,
        multiplexed: false,
        ..found
    };
    let unplaced = place(vec![terminal.clone()], &mut panes);
    assert_eq!(
        unplaced[0].agent.title,
        dir.path().file_name().unwrap().to_str().unwrap()
    );
    let other_server = Discovered {
        multiplexed: true,
        ..terminal
    };
    assert!(place(vec![other_server], &mut panes).is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn agents_in_another_pid_namespace_are_not_listed() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let claude = idler(dir.path(), Some("fixture"));
    let program = claude.get_program().to_owned();
    let spawn = |isolated: bool| {
        let mut command = vendetta_instance::command("unshare");
        command.arg("--user");
        if isolated {
            command.args(["--pid", "--fork", "--kill-child"]);
        }
        command.arg(&program).arg("30").current_dir(dir.path());
        command.spawn()
    };
    let find = || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let found = Monitor::default().all_agents().into_iter().any(|found| {
                vendetta_protocol::process::cwd(found.agent.pid)
                    .is_some_and(|cwd| cwd == dir.path().canonicalize().unwrap())
                    && found.agent.provider == "fixture"
            });
            if found || std::time::Instant::now() > deadline {
                return found;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    let Ok(mut shared) = spawn(false) else {
        eprintln!("skipped: no unshare");
        return;
    };
    let listed = find();
    shared.kill().unwrap();
    shared.wait().unwrap();
    if !listed {
        eprintln!("skipped: this kernel refuses unprivileged user namespaces");
        return;
    }
    let mut isolated = spawn(true).unwrap();
    // The namespace's process exists before discovery looks.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !vendetta_protocol::process::table()
        .iter()
        .any(|(_, (parent, name))| *parent == isolated.id() && name == "fixture")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "isolated agent never started"
        );
        // sleep-ok: a step of the poll above, until the isolated process shows.
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let listed = find();
    isolated.kill().unwrap();
    isolated.wait().unwrap();
    assert!(!listed, "an agent in another PID namespace was listed");
}

#[test]
fn agents_started_by_another_agent_are_not_listed() {
    let found = |pid: u32, ancestry: Vec<u32>| Discovered {
        ancestry,
        ..Discovered::outside_tmux(Agent {
            provider: "claude".parse().unwrap(),
            title: String::new(),
            pid,
            session_id: String::new(),
            state: State::Unknown,
            question_pending: false,
            detail: String::new(),
            updated_ms: 0,
            source: "process".into(),
            cwd: "/project".into(),
            bridge_stale_ms: None,
            limit_resets_ms: None,
            auth_failed: None,
            background: None,
            turn_started_ms: None,
        })
    };
    // 30 runs `claude -p` (50) from a Bash tool shell (40); 60 is separate.
    let kept = without_nested(vec![
        found(50, vec![50, 40, 30, 20, 1]),
        found(30, vec![30, 20, 1]),
        found(60, vec![60, 20, 1]),
    ]);
    let pids: Vec<_> = kept.iter().map(|found| found.agent.pid).collect();
    assert_eq!(pids, [30, 60]);
}

#[test]
fn a_stale_bridge_reads_stale_since_its_first_stale_heartbeat_until_it_is_fresh() {
    // A pid no other test uses: the latch is the process's own.
    let (pid, start) = (u32::MAX - 7, "77");
    assert_eq!(stale_since(pid, start, "s", Some(1_000)), Some(1_000));
    // Its stale records' heartbeat moves on; what is listed does not.
    assert_eq!(stale_since(pid, start, "s", Some(2_500)), Some(1_000));
    assert_eq!(stale_since(pid, start, "s", Some(4_000)), Some(1_000));
    // Another conversation of the process is its own.
    assert_eq!(stale_since(pid, start, "t", Some(4_000)), Some(4_000));
    // Fresh again, then stale again: since the new time.
    assert_eq!(stale_since(pid, start, "s", None), None);
    assert_eq!(stale_since(pid, start, "s", Some(9_000)), Some(9_000));
}

#[test]
fn a_reused_table_reads_only_the_processes_records_name_and_their_ancestors() {
    let mut monitor = Monitor::default();
    let (whole, reused) = monitor.table(std::iter::empty());
    assert!(!reused && whole.contains_key(&std::process::id()));
    // A table the last read found, without this process or its parent.
    let me = std::process::id();
    let parent = whole[&me].0;
    let mut last = whole.clone();
    last.remove(&me);
    last.remove(&parent);
    monitor.processes = std::sync::Arc::new(last);
    monitor.reuse_table(Some(std::time::Duration::from_secs(60)));
    let (table, reused) = monitor.table([me].into_iter());
    assert!(reused);
    assert_eq!(table[&me], whole[&me]);
    assert!(table.contains_key(&parent), "its ancestors too");
    // Off again: read whole.
    monitor.reuse_table(None);
    assert!(!monitor.table(std::iter::empty()).1);
}

#[test]
fn a_limited_agent_says_when_its_limit_resets_and_reads_idle_once_it_has() {
    let limited = |resets: Option<i64>| Signal {
        state: State::Limited,
        detail: "claude-native-limited".into(),
        updated_ms: 1,
        limit_resets_ms: resets,
        ..Signal::default()
    };
    let now = chrono::Utc::now().timestamp_millis();
    let later = now + 3_600_000;
    let shown = limit_shown(limited(Some(later)), now);
    assert_eq!(shown.state, State::Limited);
    assert_eq!(shown.limit_resets_ms, Some(later));
    assert_eq!(shown.detail, limited_detail(Some(later)));
    assert!(shown.detail.starts_with("Usage limit reached · resets "));
    // No known reset: limited until its next turn.
    let unknown = limit_shown(limited(None), now);
    assert_eq!(
        (unknown.state, unknown.detail.as_str()),
        (State::Limited, LIMITED)
    );
    // Past its reset: idle, ready for a prompt.
    let reset = limit_shown(limited(Some(now - 1)), now);
    assert_eq!(
        (reset.state, reset.detail.as_str(), reset.limit_resets_ms),
        (State::Idle, LIMIT_RESET, None)
    );
    // Another state carries no reset time.
    let running = limit_shown(
        Signal {
            state: State::Running,
            ..limited(Some(later))
        },
        now,
    );
    assert_eq!(running.limit_resets_ms, None);
}

#[test]
fn an_unknown_agent_waiting_on_claudes_policy_says_so() {
    let record = |state: &str, wait: bool| -> vendetta_harness::status::HookRecord {
        serde_json::from_value(serde_json::json!({
            "provider": "claude", "pid": 1, "process_start": "1", "session_id": "s",
            "state": state, "detail": format!("claude-native-{state}"), "updated_ms": 0,
            "policy_wait": wait,
        }))
        .unwrap()
    };
    assert_eq!(hook_detail(&record("unknown", true)), POLICY_WAIT);
    assert_eq!(
        hook_detail(&record("unknown", false)),
        "claude-native-unknown"
    );
    // Only while unknown: a state the Mod reported stands.
    assert_eq!(hook_detail(&record("idle", true)), "claude-native-idle");
}

#[test]
fn an_open_transcript_is_named_by_its_prefix_or_its_folder() {
    let open = |path: &str, prefix: &str| super::open_transcript(Path::new(path), prefix);
    assert!(open("/h/.codex/sessions/rollout-1.jsonl", "rollout-"));
    assert!(!open("/h/.codex/sessions/other.jsonl", "rollout-"));
    assert!(open(
        "/h/.gemini/antigravity-cli/conversations/a.db",
        "conversations/"
    ));
    assert!(!open(
        "/h/.gemini/antigravity-cli/log/cli.log",
        "conversations/"
    ));
    assert!(open("/h/x/conversations/a.db", "conversations/a"));
    assert!(!open("/h/x/conversations/b.db", "conversations/a"));
}

#[test]
fn a_status_record_counts_only_for_its_own_harness_process_and_start() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut fixture = idler(dir.path(), Some("fixture")).spawn().unwrap();
    let mut bridged = idler(dir.path(), Some("bridged-agent")).spawn().unwrap();
    let mut monitor = Monitor::default();
    let mut find = |pid: u32| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(found) = monitor
                .all_agents()
                .into_iter()
                .find(|found| found.agent.pid == pid)
            {
                return found.agent;
            }
            assert!(std::time::Instant::now() < deadline, "{pid} not discovered");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let state = crate::agents::hooks::directory();
    fs::create_dir_all(&state).unwrap();
    let record = |name: &str, provider: &str, pid: u32, start: &str, state_: &str, updated: i64| {
        for old in fs::read_dir(&state).unwrap() {
            let path = old.unwrap().path();
            if path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("case-")
            {
                fs::remove_file(path).unwrap();
            }
        }
        let value = serde_json::json!({
            "provider": provider, "pid": pid, "process_start": start,
            "session_id": format!("fixture-{name}"), "state": state_, "detail": "Working",
            "updated_ms": updated,
        });
        fs::write(
            state.join(format!("case-{name}.json")),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
    };
    let now = chrono::Utc::now().timestamp_millis();
    let (pid, start) = (fixture.id(), process_start(fixture.id()));

    let before = find(pid);
    assert_eq!(before.provider, "fixture");
    assert_eq!(before.source, "process");
    // Another harness's record of the same process, or one of a process
    // that reused its pid, is never its status.
    record("claimed", "strict", pid, &start, "approval", now);
    let claimed = find(pid);
    assert_eq!(
        (claimed.state, claimed.source.as_str()),
        (before.state, "process")
    );
    record("stale", "fixture", pid, "0", "approval", now);
    assert_eq!(find(pid).state, before.state, "a reused pid's record");
    record("own", "fixture", pid, &start, "approval", now);
    let own = find(pid);
    assert_eq!(own.state, State::Approval);
    assert_eq!(own.source, "extension");
    // Age alone never turns a quiet running agent idle.
    record("old", "fixture", pid, &start, "running", 1);
    assert_eq!(find(pid).state, State::Running);
    // A harness with a Mod reports only through its native bridge.
    let bridged_pid = bridged.id();
    record(
        "classic",
        "bridged",
        bridged_pid,
        &process_start(bridged_pid),
        "approval",
        now,
    );
    let native_only = find(bridged_pid);
    assert_eq!(native_only.provider, "bridged");
    assert_eq!(
        (native_only.state, native_only.source.as_str()),
        (State::Unknown, "process")
    );
    for child in [&mut fixture, &mut bridged] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// An omp started by hand in a terminal, outside tmux, has no pane title:
/// its title is the one omp writes into the transcript it holds open, named
/// `<time>_<id>.jsonl` with no prefix the harness declares, never its
/// folder's name. The fixture harness keeps omp's transcripts and titles.
#[test]
fn an_agent_outside_tmux_is_titled_from_the_transcript_it_holds_open() {
    vendetta_layers_testing::serve();
    vendetta_base::serving();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let id = "01a269e4-f29c-757b-8963-aced61ccb3d1";
    let transcript = dir
        .path()
        .join(format!("2026-12-12T10-55-41-724Z_{id}.jsonl"));
    let title = serde_json::json!({"type": "title", "v": 1, "title": "Install Helix"});
    let header = serde_json::json!({"type": "session", "id": id, "cwd": dir.path()});
    fs::write(&transcript, format!("{title}\n{header}\n")).unwrap();
    // Started by a shell that exits at once: its ancestry holds no tmux this
    // test may itself run under.
    let idle = idler(dir.path(), Some("fixture"));
    let mut shell = vendetta_instance::command("/bin/sh");
    shell
        .args([
            "-c",
            "\"$@\" < \"$TRANSCRIPT\" > /dev/null 2>&1 & echo $!",
            "sh",
        ])
        .arg(idle.get_program())
        .args(idle.get_args())
        .env("TRANSCRIPT", &transcript)
        .current_dir(dir.path());
    for (name, value) in idle.get_envs() {
        match value {
            Some(value) => shell.env(name, value),
            None => shell.env_remove(name),
        };
    }
    let output = shell.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let pid: u32 = String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let state = crate::agents::hooks::directory();
    fs::create_dir_all(&state).unwrap();
    let record = serde_json::json!({
        "provider": "fixture", "pid": pid, "process_start": process_start(pid),
        "session_id": id, "state": "idle", "detail": "Ready",
        "updated_ms": chrono::Utc::now().timestamp_millis(),
    });
    fs::write(
        state.join(format!("fixture-{pid}.json")),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    let mut monitor = Monitor::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let titled = loop {
        // The first pass asks; a later one reads the answer.
        let found = monitor
            .all_agents()
            .into_iter()
            .find(|found| found.agent.pid == pid && found.agent.session_id == id);
        if let Some(found) = &found
            && found.agent.title == "Install Helix"
        {
            break Some(found.clone());
        }
        if std::time::Instant::now() > deadline {
            break found;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    // SAFETY: kill takes no pointers; the pid is the orphan this test started.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    let titled = titled.expect("discovered with its conversation");
    assert!(!titled.multiplexed);
    assert_eq!(titled.agent.title, "Install Helix");
}
