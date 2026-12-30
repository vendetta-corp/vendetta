//! Tests for agent process discovery across `/proc` and tmux panes.

use super::*;
use crate::agents::stopping;
use std::fs;
use vendetta_harness::native::{Drawn, Run};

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
        vendetta_protocol_rt::dirs::var_os("XDG_STATE_HOME").unwrap(),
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
        match vendetta_protocol_rt::process::environment(child.id()) {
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

#[cfg(target_os = "linux")]
#[test]
fn a_process_hiding_its_environment_goes_by_its_parents() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut parent = idler(dir.path(), None)
        .env(INTERNAL_ENV, "1")
        .spawn()
        .unwrap();
    // PR_SET_DUMPABLE 0: its /proc environ reads as no one's but root's.
    let mut hidden = std::process::Command::new("python3")
        .args([
            "-c",
            "import ctypes, time\nctypes.CDLL(None).prctl(4, 0, 0, 0, 0)\nprint(flush=True)\ntime.sleep(30)",
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(hidden.stdout.take().unwrap()),
        &mut line,
    )
    .unwrap();
    let table = HashMap::from([(hidden.id(), (parent.id(), "agy".to_owned()))]);
    let _ = environment(&parent);
    assert_eq!(
        vendetta_protocol_rt::process::environment(hidden.id()),
        None
    );
    assert!(internal(&reported_environment(hidden.id(), &table)));
    // A supervised harness plugin's own environment names nothing internal,
    // but carries its socket and harness binary name: what it starts is ours.
    let mut plugin = idler(dir.path(), Some("vendetta-harness-agy"))
        .env_remove(INTERNAL_ENV)
        .env(vendetta_protocol::SOCKET_ENV, "/tmp/control.sock")
        .spawn()
        .unwrap();
    let table = HashMap::from([
        (hidden.id(), (plugin.id(), "agy".to_owned())),
        (plugin.id(), (1, "vendetta-harnes".to_owned())),
    ]);
    let _ = environment(&plugin);
    assert!(internal(&reported_environment(hidden.id(), &table)));
    // An ordinary vendetta* process is not treated as internal.
    let mut plain_vendetta = idler(dir.path(), Some("vendetta-tui"))
        .env_remove(INTERNAL_ENV)
        .env_remove(vendetta_protocol::SOCKET_ENV)
        .spawn()
        .unwrap();
    let table = HashMap::from([
        (hidden.id(), (plain_vendetta.id(), "agy".to_owned())),
        (plain_vendetta.id(), (1, "vendetta-tui".to_owned())),
    ]);
    let _ = environment(&plain_vendetta);
    assert!(!internal(&reported_environment(hidden.id(), &table)));
    let _ = plain_vendetta.kill();
    let _ = plain_vendetta.wait();
    // Under anything else, it goes by that process's environment.
    let table = HashMap::from([
        (hidden.id(), (plugin.id(), "agy".to_owned())),
        (plugin.id(), (1, "bash".to_owned())),
    ]);
    assert!(!internal(&reported_environment(hidden.id(), &table)));
    let _ = plugin.kill();
    let _ = plugin.wait();
    for child in [&mut parent, &mut hidden] {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[test]
fn processes_reporting_to_another_state_directory_are_recognized_by_their_environment() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut other = idler(dir.path(), None)
        .env("XDG_STATE_HOME", dir.path())
        .spawn()
        .unwrap();
    let mut plain = idler(dir.path(), None).spawn().unwrap();
    let state = vendetta_protocol_rt::state_directory();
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
    // A process started long ago (this host may have booted a minute ago: in
    // ticks of 10 ms or in microseconds, 1000 s at least), or one the clock
    // cannot place.
    let old = start.parse::<i64>().unwrap() - 1_000_000_000;
    assert!(!starting(0, &old.to_string()));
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
            .all_agents(&[])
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
    while vendetta_protocol_rt::process::info(other.id()).is_none_or(|(_, name)| name != "fixture")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the other agent never ran"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let mut monitor = Monitor::default();
    for _ in 0..2 {
        let listed: Vec<u32> = monitor
            .all_agents(&[])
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
            let found = Monitor::default().all_agents(&[]).into_iter().any(|found| {
                vendetta_protocol_rt::process::cwd(found.agent.pid)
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
    while !vendetta_protocol_rt::process::table()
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
        ..Discovered::outside_tmux(agent(pid))
    };
    // 30 runs `claude -p` (50) from a Bash tool shell (40); 60 is separate.
    let kept = without_nested(
        vec![
            found(50, vec![50, 40, 30, 20, 1]),
            found(30, vec![30, 20, 1]),
            found(60, vec![60, 20, 1]),
        ],
        &HashSet::new(),
    );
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
    // One the last read found as the shell that then ran the agent in its place.
    let mut last = whole.clone();
    last.insert(me, (parent, "sh".into()));
    monitor.processes = std::sync::Arc::new(last);
    assert_eq!(monitor.table([me].into_iter()).0[&me], whole[&me]);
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
                .all_agents(&[])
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
    let now = chrono::Utc::now().timestamp_millis();
    // How often a conversation's chat was told its model moved.
    let told = |name: &str| {
        crate::agents::annotations::notes()
            .notes
            .iter()
            .filter(|note| {
                note.conversation_key.contains(&format!("fixture-{name}"))
                    && note.text.starts_with("Resumed on two/b")
            })
            .count()
    };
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
            "model_moved": {"from": "one/a", "to": "two/b", "at_ms": now},
        });
        fs::write(
            state.join(format!("case-{name}.json")),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
    };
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
    // Its record says it moved to another model: its chat hears it once, and
    // nobody's from a record that was not its own.
    find(pid);
    assert_eq!((told("own"), told("claimed"), told("stale")), (1, 0, 0));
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

#[test]
fn a_replaced_helpers_state_stands_however_far_its_exit_got() {
    use crate::agents::native::record_fresh;
    use std::os::unix::fs::PermissionsExt;
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut root = idler(dir.path(), Some("bridged-agent")).spawn().unwrap();
    environment(&root);
    // Exited and not reaped, as Claude leaves a helper for a moment: its
    // start still reads, its program no longer does.
    let mut helper = idler(dir.path(), None).spawn().unwrap();
    let (pid, start) = (root.id(), process_start(root.id()));
    let name = format!(
        "bridged-native-{pid}-{start}-{}-{}.json",
        helper.id(),
        process_start(helper.id())
    );
    let path = dir.path().join(name);
    let write = |replaced: bool, heartbeat_ms: i64| -> HookRecord {
        let value = serde_json::json!({
            "provider": "bridged", "pid": pid, "process_start": start,
            "session_id": "session", "state": "idle", "detail": "bridged-native-idle",
            "updated_ms": 1, "heartbeat_ms": heartbeat_ms, "replaced": replaced,
        });
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        serde_json::from_value(value).unwrap()
    };
    let now = chrono::Utc::now().timestamp_millis();
    let last = write(true, now);
    assert_eq!(record_fresh(&path, &last), Some(false), "not the root's");
    helper.kill().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while vendetta_protocol_rt::process::executable(helper.id()).is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "the helper never ended"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let before = write(false, now - 1);
    assert_eq!(record_fresh(&path, &before), Some(false), "not replaced");
    let last = write(true, now);
    assert_eq!(record_fresh(&path, &last), Some(true), "not reaped yet");
    // Read just before the helper wrote its last record.
    assert_eq!(record_fresh(&path, &before), Some(true), "read before");
    helper.wait().unwrap();
    assert_eq!(record_fresh(&path, &last), Some(true), "gone");
    root.kill().unwrap();
    root.wait().unwrap();
    assert_eq!(record_fresh(&path, &last), Some(false), "its root is gone");
}

/// Starts a stand-in of `provider`, running as `name`, by a shell that exits
/// at once: its ancestry holds no tmux this test may itself run under. It
/// reports conversation `id` and holds `open` open, then this answers what
/// it is discovered as by the pass after it is titled `title`, its harness
/// having answered by then, else as after the deadline.
fn orphan_titled(
    dir: &std::path::Path,
    (provider, name): (&str, &str),
    id: &str,
    open: &std::path::Path,
    title: &str,
) -> Discovered {
    // A copy of its own: the one before, just killed, may still run its copy.
    let program = dir.join(format!("program-{id}"));
    fs::create_dir_all(&program).unwrap();
    let idle = idler(&program, Some(name));
    let mut shell = vendetta_instance::command("/bin/sh");
    shell
        .args(["-c", "\"$@\" < \"$OPEN\" > /dev/null 2>&1 & echo $!", "sh"])
        .arg(idle.get_program())
        .args(idle.get_args())
        .env("OPEN", open)
        .current_dir(dir);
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
        "provider": provider, "pid": pid, "process_start": process_start(pid),
        "session_id": id, "state": "idle", "detail": "Ready",
        "updated_ms": chrono::Utc::now().timestamp_millis(),
    });
    fs::write(
        state.join(format!("{provider}-{pid}.json")),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    let mut monitor = Monitor::default();
    let mut scan = || {
        monitor
            .all_agents(&[])
            .into_iter()
            .find(|found| found.agent.pid == pid && found.agent.session_id == id)
    };
    let wait = std::time::Duration::from_secs(10);
    let deadline = std::time::Instant::now() + wait;
    loop {
        // The first pass asks; a later one reads the answer.
        let found = scan();
        if found
            .as_ref()
            .is_some_and(|found| found.agent.title == title)
            || std::time::Instant::now() > deadline
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Harness calls run in turn: this one after every ask so far.
    crate::agents::harness_link::within(wait, || ()).expect("the harness answered");
    let discovered = scan();
    // SAFETY: kill takes no pointers; the pid is the orphan this test started.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    let discovered = discovered.expect("discovered with its conversation");
    assert!(!discovered.multiplexed);
    discovered
}

/// Writes conversation `id`'s transcript, as the fixture harness keeps omp's:
/// `<time>_<id>.jsonl`, its title before its header.
fn titled_transcript(folder: &std::path::Path, id: &str, title: &str) -> std::path::PathBuf {
    fs::create_dir_all(folder).unwrap();
    let transcript = folder.join(format!("2026-12-12T10-55-41-724Z_{id}.jsonl"));
    let title = serde_json::json!({"type": "title", "v": 1, "title": title});
    let header = serde_json::json!({"type": "session", "id": id, "cwd": folder});
    fs::write(&transcript, format!("{title}\n{header}\n")).unwrap();
    transcript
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
    let transcript = titled_transcript(dir.path(), id, "Install Helix");
    let fixture = ("fixture", "fixture");
    let titled = orphan_titled(dir.path(), fixture, id, &transcript, "Install Helix");
    assert_eq!(titled.agent.title, "Install Helix");
}

/// Claude holds no transcript open, and omp a lock named for the conversation
/// that is none: the harness finds the transcript by the conversation's id.
#[test]
fn an_agent_outside_tmux_that_holds_no_transcript_open_is_titled_by_its_id() {
    vendetta_layers_testing::serve();
    vendetta_base::serving();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    // SAFETY: each test runs in its own process, before any thread of it reads this.
    unsafe { std::env::set_var("FIXTURE_AGENT_DIR", dir.path()) };
    let fixture = ("fixture", "fixture");
    let (none, locked) = (
        "01a269e4-f29c-757b-8963-aced61ccb3d2",
        "01a269e4-f29c-757b-8963-aced61ccb3d3",
    );
    let lock = dir.path().join(format!("{locked}.lock"));
    fs::write(&lock, "").unwrap();
    for (id, open) in [(none, std::path::Path::new("/dev/null")), (locked, &lock)] {
        titled_transcript(&dir.path().join("sessions/project"), id, "Pair the Mac");
        let titled = orphan_titled(dir.path(), fixture, id, open, "Pair the Mac");
        assert_eq!(titled.agent.title, "Pair the Mac", "holding {open:?}");
    }
}

/// OpenCode keeps no transcript: its title comes from its harness's store.
/// Without one yet, an agent keeps its folder's name.
#[test]
fn an_agent_outside_tmux_of_a_harness_without_transcripts_is_titled_from_its_store() {
    vendetta_layers_testing::serve();
    vendetta_base::serving();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    // SAFETY: each test runs in its own process, before any thread of it reads this.
    unsafe { std::env::set_var("FIXTURE_AGENT_DIR", dir.path()) };
    let titles = dir.path().join("titles");
    fs::create_dir_all(&titles).unwrap();
    fs::write(titles.join("ses_1"), "Fix the invoice totals").unwrap();
    let nothing = std::path::Path::new("/dev/null");
    let stored = (vendetta_layers_testing::STORED, "stored-agent");
    let titled = orphan_titled(
        dir.path(),
        stored,
        "ses_1",
        nothing,
        "Fix the invoice totals",
    );
    assert_eq!(titled.agent.title, "Fix the invoice totals");
    let folder = project(&dir.path().to_string_lossy());
    let untitled = orphan_titled(dir.path(), stored, "ses_2", nothing, &folder);
    assert_eq!(untitled.agent.title, folder);
}

/// An agent reporting to another state directory, as an owned test's
/// fixture does, is never watched by this worker's harness: its status
/// record would land in this worker's state and its history would journal
/// it, as every real worker's did for the tests' stand-in Codexes. The one
/// of this worker's beside it is watched.
#[test]
fn another_workers_agent_is_never_watched_so_no_record_of_it_lands_here() {
    vendetta_layers_testing::serve();
    vendetta_base::serving();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let other = dir.path().join("other");
    let idle = idler(dir.path(), Some("watched-agent"));
    let spawn = |name: &str, foreign: bool| {
        let transcript = dir.path().join(format!("watched-{name}.jsonl"));
        fs::write(
            &transcript,
            format!("{{\"id\":\"{name}\"}}\n{{\"state\":\"running\"}}\n"),
        )
        .unwrap();
        let mut command = vendetta_instance::command(idle.get_program());
        command.args(idle.get_args());
        for (key, value) in idle.get_envs() {
            match value {
                Some(value) => command.env(key, value),
                None => command.env_remove(key),
            };
        }
        command.stdin(fs::File::open(&transcript).unwrap());
        if foreign {
            command.env("XDG_STATE_HOME", &other);
        }
        let child = command.spawn().unwrap();
        environment(&child);
        child
    };
    let mut ours = spawn("ours", false);
    let mut theirs = spawn("theirs", true);
    let state = crate::agents::hooks::directory();
    let record = |pid: u32, id: &str| state.join(format!("{pid}-{id}.json"));
    let mut monitor = Monitor::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // The harness writes each newly watched agent's record before its watch
    // call returns: once ours is written, theirs would have been too.
    while !record(ours.id(), "ours").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "our agent was never watched"
        );
        monitor.all_agents(&[]);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let leaked: Vec<_> = fs::read_dir(&state)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(&format!("{}-", theirs.id())))
        .collect();
    for child in [&mut ours, &mut theirs] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert!(
        leaked.is_empty(),
        "another worker's agent was watched here: {leaked:?}"
    );
}

/// One that moved to another conversation with no record of it yet, as agy's
/// `/clear` does, is in the one whose file it holds, at rest: a message sent
/// to it now is that conversation's.
#[test]
fn an_agent_is_in_the_conversation_it_holds_open_not_in_its_last_records() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let presence = dir.path().join("presence");
    fs::create_dir_all(&presence).unwrap();
    let lock = presence.join("second.lock");
    fs::write(&lock, "").unwrap();
    let mut command = idler(dir.path(), Some("recorded-agent"));
    let mut child = command
        .stdin(fs::File::open(&lock).unwrap())
        .spawn()
        .unwrap();
    environment(&child);
    let pid = child.id();
    let start = vendetta_protocol_rt::process::process_start(pid);
    let told = |session: &str, at: i64| {
        let record = serde_json::json!({
            "provider": vendetta_layers_testing::RECORDED, "pid": pid, "process_start": start,
            "session_id": session, "state": "running", "detail": session, "updated_ms": at,
            "cwd": "/project",
        });
        write_record(pid, session, &record);
    };
    let seen = || {
        let agents = Monitor::default().all_agents(&[]);
        let found = agents.into_iter().find(|agent| agent.agent.pid == pid);
        let agent = found.expect("the stand-in is listed").agent;
        (agent.session_id, agent.state, agent.detail)
    };
    told("first", 2_000);
    let moved = seen();
    told("second", 1_000);
    let told = seen();
    child.kill().unwrap();
    child.wait().unwrap();
    let at_rest = ("second".into(), State::Idle, "Ready for a prompt".into());
    assert_eq!(moved, at_rest);
    assert_eq!(told, ("second".into(), State::Running, "second".into()));
}

#[test]
fn a_held_file_names_a_conversation_only_in_a_folder_and_alone() {
    let held = |names: &[&str], prefix| {
        let open: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
        held_conversation(&open, prefix)
    };
    assert_eq!(held(&["/d/presence/a.lock"], "presence/"), Some("a".into()));
    let twice = ["/d/presence/a.lock", "/d/presence/a.lock"];
    assert_eq!(held(&twice, "presence/"), Some("a".into()));
    let two = ["/d/presence/a.lock", "/d/presence/b.lock"];
    assert_eq!(held(&two, "presence/"), None);
    assert_eq!(held(&["/d/rollout-1-a.jsonl"], "rollout-"), None);
    assert_eq!(held(&[], "presence/"), None);
}

/// A stand-in, `name`, of a harness whose clients share a server, or the server.
pub(in crate::agents) fn shared_agent(
    dir: &std::path::Path,
    name: &str,
    server: bool,
) -> std::process::Child {
    let program = dir.join(if server { "server" } else { "client" });
    fs::create_dir_all(&program).unwrap();
    let copy = program.join(name);
    let idle = idler(&program, (!copy.exists()).then_some(name));
    let mut command = vendetta_instance::command(copy);
    if server {
        command.arg(vendetta_layers_testing::SERVES);
    }
    if !server || cfg!(target_os = "macos") {
        command.args(idle.get_args());
    }
    for (key, value) in idle.get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        }
    }
    let child = command.current_dir(dir).spawn().unwrap();
    environment(&child);
    child
}

fn agent(pid: u32) -> Agent {
    Agent {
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
        running_jobs: 0,
        turn_started_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    }
}

/// A server and its clients, as Codex 0.179's terminals are, each in a pane
/// of its own.
struct Sharing {
    dir: tempfile::TempDir,
    server: std::process::Child,
    clients: Vec<std::process::Child>,
    panes: Vec<Pane>,
    monitor: Monitor,
}

impl Drop for Sharing {
    fn drop(&mut self) {
        for child in self.clients.iter_mut().chain([&mut self.server]) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// What the panes of these clients show.
static SCREENS: std::sync::Mutex<BTreeMap<u32, Drawn>> = std::sync::Mutex::new(BTreeMap::new());

struct Screens;

impl Looks for Screens {
    fn panes(&self) -> Vec<Pane> {
        Vec::new()
    }

    fn screen(&self, pane: &Pane) -> Option<Drawn> {
        SCREENS.lock().unwrap().get(&pane.pid).cloned()
    }
}

fn write_record(pid: u32, session: &str, value: &serde_json::Value) {
    let state = crate::agents::hooks::directory();
    fs::create_dir_all(&state).unwrap();
    let path = state.join(format!("{pid}-{session}.json"));
    fs::write(path, value.to_string()).unwrap();
}

impl Looks for Sharing {
    fn panes(&self) -> Vec<Pane> {
        self.panes.clone()
    }

    fn screen(&self, pane: &Pane) -> Option<Drawn> {
        SCREENS.lock().unwrap().get(&pane.pid).cloned()
    }
}

impl Sharing {
    fn with(clients: usize) -> Self {
        vendetta_layers_testing::serve();
        vendetta_base::serving();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let server = shared_agent(dir.path(), "shared-agent", true);
        let clients: Vec<_> = (0..clients)
            .map(|_| shared_agent(dir.path(), "shared-agent", false))
            .collect();
        let pane = crate::terminals::terminal::tests::panes().remove(0);
        let panes = clients.iter().map(|client| Pane {
            pid: client.id(),
            title: "New".into(),
            agents: Vec::new(),
            ..pane.clone()
        });
        Self {
            panes: panes.collect(),
            dir,
            server,
            clients,
            monitor: Monitor::default(),
        }
    }

    fn client(&self, index: usize) -> u32 {
        self.clients[index].id()
    }

    /// Client `index` shows `session` from now on, whose transcript says
    /// `state`; one with none before its first prompt. Its title says so.
    fn show(&mut self, index: usize, session: Option<&str>, state: Option<&str>) {
        let shown = session.map(|session| vendetta_harness::wire::Shown {
            session_id: session.into(),
            transcript: state.map(|state| {
                let path = self.dir.path().join(format!("watched-{session}.jsonl"));
                let lines = format!("{{\"id\":\"{session}\"}}\n{{\"state\":\"{state}\"}}\n");
                fs::write(&path, lines).unwrap();
                path
            }),
        });
        vendetta_layers_testing::SHOWN
            .lock()
            .unwrap()
            .insert(self.client(index), shown);
        self.panes[index].title = format!("Title {}", session.unwrap_or("unsaid"));
    }

    /// What a hook of conversation `session`, run by `pid`, last reported.
    fn record(&self, pid: u32, shared: bool, session: &str, state: &str) {
        write_record(pid, session, &self.recorded(pid, shared, session, state));
    }

    fn recorded(&self, pid: u32, shared: bool, session: &str, state: &str) -> serde_json::Value {
        serde_json::json!({
            "provider": vendetta_layers_testing::SHARED, "pid": pid, "shared": shared,
            "process_start": process_start(pid), "session_id": session, "state": state,
            "detail": "From its hook", "updated_ms": chrono::Utc::now().timestamp_millis(),
        })
    }

    fn found(&mut self) -> Vec<Agent> {
        let found = self.monitor.discover(&self.panes);
        let agent = |pid: u32| {
            let mut its = found.iter().filter(|found| found.agent.pid == pid);
            its.next().unwrap().agent.clone()
        };
        let agents = self.clients.iter().map(|client| agent(client.id()));
        let agents: Vec<Agent> = agents.collect();
        let server = self.server.id();
        assert!(!found.iter().any(|found| found.agent.pid == server));
        agents
    }

    /// Discovers until each client reads as `expected`.
    fn until(&mut self, what: &str, expected: &[(&str, State)]) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            let found = self.found();
            let read: Vec<(&str, State)> = found
                .iter()
                .map(|agent| (agent.session_id.as_str(), agent.state))
                .collect();
            if read == expected {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "{what}: {found:#?}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// Each client shows the conversation its harness says it does, and no other,
/// whatever records name; one that is not certain shows none.
#[test]
fn clients_of_one_server_each_show_their_own_conversation_or_none() {
    let instance = vendetta_instance::Instance::new("sharing");
    instance.set_var("VENDETTA_TEST_RECORDED_MS", "500");
    let _entered = instance.enter();
    let mut sharing = Sharing::with(2);
    let server = sharing.server.id();
    sharing.show(0, Some("a"), Some("running"));
    sharing.show(1, Some("b"), None);
    sharing.until("each its own", &[("a", State::Running), ("", State::Idle)]);

    // The server's records speak for whoever shows their conversation; one a
    // client left says nothing of it, however new.
    sharing.record(server, true, "left", "approval");
    sharing.record(server, true, "b", "approval");
    sharing.record(sharing.client(0), false, "older", "approval");
    let mine = [("a", State::Running), ("b", State::Approval)];
    sharing.until("the server's records", &mine);

    // Ended where another terminal left it, which this one now shows.
    sharing.show(1, Some("b"), Some("idle"));
    let mut ended = sharing.recorded(server, true, "b", "idle");
    ended["activity"] = "stopped".into();
    ended["detail"] = "Session ended".into();
    write_record(server, "b", &ended);
    let mine = [("a", State::Running), ("b", State::Idle)];
    sharing.until("ended elsewhere", &mine);
    assert_eq!(sharing.found()[1].detail, "Ready for a prompt");
    sharing.record(server, true, "b", "approval");

    // Switched to the other's conversation: both show it.
    sharing.show(0, Some("b"), Some("running"));
    let both = [("b", State::Approval), ("b", State::Approval)];
    sharing.until("switched", &both);

    // Not certain any more: no conversation, and no state of one.
    sharing.show(1, None, None);
    let unsure = [("b", State::Approval), ("", State::Unknown)];
    sharing.until("not certain", &unsure);

    // Its server gone, what a client showed is not known, and no record,
    // its own of before among them, ever speaks for it again.
    sharing.server.kill().unwrap();
    sharing.server.wait().unwrap();
    let gone = [("", State::Unknown), ("", State::Unknown)];
    sharing.until("the server gone", &gone);
    for _ in 0..3 {
        sharing.monitor = Monitor::default();
        sharing.until("still gone", &gone);
    }
}

/// One whose title does not settle what it shows is asked about again with
/// its screen.
#[test]
fn a_client_whose_title_may_be_anothers_is_known_by_its_screen() {
    let mut sharing = Sharing::with(2);
    look_through(std::sync::Arc::new(Screens));
    let (first, second) = (sharing.client(0), sharing.client(1));
    vendetta_layers_testing::UNREAD
        .lock()
        .unwrap()
        .extend([first, second]);
    let row = |text: &str| Run {
        text: text.into(),
        ..Run::default()
    };
    let shows = |row| Drawn {
        rows: vec![vec![row]],
        cursor: None,
    };
    // One too big to send costs the other nothing.
    let huge = row(&"x".repeat(2 << 20));
    let screens = [(first, shows(row("Sure"))), (second, shows(huge))];
    SCREENS.lock().unwrap().extend(screens);
    sharing.show(0, Some("a"), Some("running"));
    sharing.show(1, Some("b"), Some("running"));
    let read = [("a", State::Running), ("", State::Unknown)];
    sharing.until("by their screens", &read);
    let shows = |pid, session| {
        still_shows(vendetta_layers_testing::SHARED, pid, &sharing, session).is_some()
    };
    assert!(shows(first, "a") && !shows(second, "b"));
}

/// Before a prompt is typed: whether the terminal is still on the
/// conversation it was listed with, as its server says now.
#[test]
fn a_client_that_switched_no_longer_shows_what_it_is_listed_with() {
    let mut sharing = Sharing::with(2);
    sharing.show(0, Some("a"), Some("idle"));
    sharing.show(1, Some("b"), None);
    sharing.until("each its own", &[("a", State::Idle), ("", State::Idle)]);
    let shows = |sharing: &Sharing, pid: u32, session: &str| {
        still_shows(vendetta_layers_testing::SHARED, pid, sharing, session)
    };
    let (first, second) = (sharing.client(0), sharing.client(1));
    let server = sharing.server.id();
    let runs = |session: &str| {
        Some(Runs::Shared {
            server: Process {
                pid: server,
                start: process_start(server),
            },
            session_id: session.into(),
        })
    };
    assert_eq!(shows(&sharing, first, "a"), runs("a"));
    assert_eq!(
        shows(&sharing, second, ""),
        runs("b"),
        "before its first prompt"
    );
    sharing.show(0, Some("b"), Some("idle"));
    sharing.show(1, Some("c"), None);
    assert_eq!(shows(&sharing, first, "a"), None);
    assert_eq!(shows(&sharing, second, ""), None);
    sharing.show(0, None, None);
    assert_eq!(shows(&sharing, first, "a"), None);
    // Any other agent is its own conversation's.
    let own = Some(Runs::Itself);
    assert_eq!(shows(&sharing, std::process::id(), "a"), own);
    assert_eq!(still_shows("fixture", first, &sharing, "a"), own);
}

/// Closing a client ends its conversation's work in the server, unless
/// another client shows it or may.
#[test]
fn a_closing_client_ends_only_what_nothing_else_shows() {
    use vendetta_layers_testing::{ENDED, ENDLESS, SHARED};
    let mut sharing = Sharing::with(2);
    let (first, second) = (sharing.client(0), sharing.client(1));
    let process = |pid: u32| Process {
        pid,
        start: process_start(pid),
    };
    // Each stop fails, so the next one starts from two running clients.
    let stop = |sharing: &Sharing, pid: u32| {
        let ended = stopping::begin("stop", SHARED, &process(pid), sharing);
        stopping::forget("stop");
        ended
    };
    sharing.show(0, Some("ended"), Some("running"));
    sharing.show(1, Some(ENDLESS), Some("running"));
    let each = [("ended", State::Running), (ENDLESS, State::Running)];
    sharing.until("each its own", &each);
    assert_eq!(stop(&sharing, first), Some(Ended::Yes));
    assert_eq!(stop(&sharing, second), Some(Ended::Refused));
    // An interrupt ends the turn of the very conversation it saw there.
    let Some(Runs::Shared { server, session_id }) = still_shows(SHARED, first, &sharing, "ended")
    else {
        panic!("it shows its own");
    };
    end_turn(SHARED, server, session_id, false).unwrap();
    let ended: Vec<_> = ENDED
        .lock()
        .unwrap()
        .iter()
        .filter(|turn| turn.session_id == "ended")
        .map(|turn| (turn.server.pid, turn.all))
        .collect();
    let server = sharing.server.id();
    assert_eq!(ended, [(server, true), (server, false)]);

    sharing.show(1, Some("ended"), Some("running"));
    sharing.until("both", &[("ended", State::Running); 2]);
    assert_eq!(stop(&sharing, first), Some(Ended::ShownElsewhere));
    // Both stopped at once: the later one ends it.
    let two = [("first", first), ("second", second)];
    let processes = two.map(|(key, pid)| (key, process(pid)));
    let both = processes.each_ref().map(|(key, one)| (*key, SHARED, one));
    let ended = stopping::begin_all(&both, &sharing);
    assert_eq!(ended, [Some(Ended::Yes); 2]);
    for (key, _) in two {
        stopping::forget(key);
    }

    sharing.show(1, None, None);
    let unsure = [("ended", State::Running), ("", State::Unknown)];
    sharing.until("one may", &unsure);
    assert_eq!(stop(&sharing, first), Some(Ended::ShownElsewhere));
    assert_eq!(stop(&sharing, second), Some(Ended::Unknown));
    let own = stopping::begin("fixture", "fixture", &process(first), &sharing);
    assert_eq!(own, None);
}

/// What the others show is asked as one closes, not taken from the last scan:
/// one that switches meanwhile, or has yet to say, keeps the turn running.
#[test]
fn a_closing_client_leaves_what_another_may_just_have_switched_to() {
    use vendetta_layers_testing::{ENDED, SHARED, STARTING};
    let mut sharing = Sharing::with(2);
    let process = |pid: u32| Process {
        pid,
        start: process_start(pid),
    };
    let first = process(sharing.client(0));
    let stop = |sharing: &Sharing| {
        let ended = stopping::begin("stop", SHARED, &first, sharing);
        stopping::forget("stop");
        ended
    };
    sharing.show(0, Some("a"), Some("running"));
    sharing.show(1, Some("b"), Some("running"));
    let each = [("a", State::Running), ("b", State::Running)];
    sharing.until("each its own", &each);
    let mut fresh = shared_agent(sharing.dir.path(), "shared-agent", false);
    STARTING.lock().unwrap().push(process(fresh.id()));
    assert_eq!(stop(&sharing), Some(Ended::ShownElsewhere), "one started");
    fresh.kill().unwrap();
    fresh.wait().unwrap();
    // Switched, and not scanned since.
    sharing.show(1, Some("a"), Some("running"));
    assert_eq!(stop(&sharing), Some(Ended::ShownElsewhere));
    sharing.show(1, Some("c"), Some("running"));
    assert_eq!(stop(&sharing), Some(Ended::ShownElsewhere), "switching");
    sharing.until("switched", &[("a", State::Running), ("c", State::Running)]);
    assert_eq!(stop(&sharing), Some(Ended::ShownElsewhere), "just switched");
    assert!(ENDED.lock().unwrap().is_empty());
    sharing.clients[1].kill().unwrap();
    sharing.clients[1].wait().unwrap();
    assert_eq!(stop(&sharing), Some(Ended::Yes));
}

/// Several closed at once end their turns together, in the time of one.
#[test]
fn clients_closing_together_end_their_turns_together() {
    use vendetta_layers_testing::{SHARED, TOGETHER};
    let mut sharing = Sharing::with(2);
    let sessions = [1, 2].map(|n| format!("{TOGETHER}-{n}"));
    for (index, session) in sessions.iter().enumerate() {
        sharing.show(index, Some(session), Some("running"));
    }
    let each = sessions.each_ref();
    let each = each.map(|session| (session.as_str(), State::Running));
    sharing.until("each its own", &each);
    let closing = [0, 1].map(|index| Process {
        pid: sharing.client(index),
        start: process_start(sharing.client(index)),
    });
    let both = [
        ("first", SHARED, &closing[0]),
        ("second", SHARED, &closing[1]),
    ];
    let ended = stopping::begin_all(&both, &sharing);
    assert_eq!(ended, [Some(Ended::Yes); 2]);
}

/// A harness whose title says when a question waits: the permission it was
/// asked for is answered once that goes, or the title spins.
#[test]
fn a_permission_is_answered_once_the_title_no_longer_asks() {
    let title = vendetta_protocol::PaneTitle {
        asking: vec!["[ ! ] Action Required".into()],
        ..Default::default()
    };
    let now = chrono::Utc::now().timestamp_millis();
    let pid = std::process::id();
    let read = |title: &vendetta_protocol::PaneTitle, terminal: &str, ago: i64, state: State| {
        let mut agent = agent(pid);
        agent.state = state;
        agent.updated_ms = now - ago;
        answered(&mut agent, title, terminal);
        agent.state
    };
    let asked = State::Approval;
    assert_eq!(read(&title, "⠙ Fix | app", 10_000, asked), State::Running);
    assert_eq!(read(&title, "⠙ Fix | app", 500, asked), asked);
    let named = "⠙ Why [ ! ] Action Required | app";
    assert_eq!(read(&title, named, 10_000, asked), State::Running);
    assert_eq!(read(&title, "⠙ Fix", 10_000, State::Idle), State::Idle);
    let other = vendetta_protocol::PaneTitle::default();
    assert_eq!(read(&other, "⠙ Fix | app", 10_000, asked), asked);
    // Without a spinner, as with animations off: seen asking, then not.
    assert_eq!(
        read(&title, "Fix | app", 9_000, asked),
        asked,
        "not asked yet"
    );
    let asks = "[ ! ] Action Required | Fix | app";
    assert_eq!(read(&title, asks, 9_000, asked), asked);
    assert_eq!(read(&title, "Fix | app", 9_000, asked), State::Running);
    assert_eq!(read(&title, "Fix | app", 100, asked), asked, "the next one");
}

/// A tool of a conversation the server runs belongs to the client showing
/// it, never to the client that happened to start the server.
#[test]
fn above_a_shared_server_stands_the_client_whose_conversation_asks() {
    use vendetta_layers_testing::SHARED_SESSION;
    let mut sharing = Sharing::with(2);
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let tool = |session: &str| {
        let child = idler(dir.path(), None)
            .env(SHARED_SESSION, session)
            .spawn()
            .unwrap();
        environment(&child);
        child
    };
    let (mut asks, mut other) = (tool("a"), tool("b"));
    sharing.show(0, Some("a"), Some("running"));
    sharing.show(1, Some("c"), Some("running"));
    let each = [("a", State::Running), ("c", State::Running)];
    sharing.until("each its own", &each);
    let (server, client) = (sharing.server.id(), sharing.client(0));
    let above = |below: &[u32]| above_server(server, "shared-agent", below);
    assert_eq!(above(&[asks.id()]), Some(client));
    // What a tool runs may name another conversation, as a Codex of its own
    // does for its tools: the server gave the outer one its own.
    assert_eq!(above(&[other.id(), asks.id()]), Some(client));
    assert_eq!(above(&[asks.id(), other.id()]), Some(1));
    // A conversation no client certainly shows, or none named: no agent's,
    // whatever a client's own records say.
    sharing.record(sharing.client(1), false, "b", "running");
    assert_eq!(above(&[other.id()]), Some(1));
    assert_eq!(above(&[]), Some(1));
    // One not asked about yet, whose own hooks say it shows it.
    let mut fresh = shared_agent(sharing.dir.path(), "shared-agent", false);
    sharing.record(fresh.id(), false, "b", "running");
    sharing.record(server, true, "b", "running");
    assert_eq!(above(&[other.id()]), Some(fresh.id()));
    fresh.kill().unwrap();
    fresh.wait().unwrap();
    assert_eq!(above(&[other.id()]), Some(1), "it ended");
    // Any other process keeps its own parent.
    assert_eq!(above_server(client, "shared-agent", &[asks.id()]), None);
    // What runs under the server is an agent's, not the owner's.
    let table = HashMap::from([
        (server, (1, "shared-agent".to_owned())),
        (asks.id(), (server, "sh".to_owned())),
    ]);
    let runs = crate::agents::owner::agent_among(asks.id(), &table);
    assert_eq!(runs, Some((server, "shared".to_owned())));
    for child in [&mut asks, &mut other] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// Terminals that record the conversation they show, as OpenCode 2's: each
/// shows its own record's, one with none shows none, and the harness is never
/// asked. The terminals a conversation is shown in are found by those records.
#[test]
fn terminals_that_record_what_they_show_are_never_asked_about() {
    use std::sync::atomic::Ordering;
    use vendetta_layers_testing::{SELF_ASKED, SELF_SHOWN};
    vendetta_layers_testing::serve();
    vendetta_base::serving();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut agents: Vec<_> = [true, false, false, false]
        .map(|server| shared_agent(dir.path(), "self-agent", server))
        .into();
    let [server, one, two, none] = [0, 1, 2, 3].map(|at: usize| agents[at].id());
    let state = crate::agents::hooks::directory();
    fs::create_dir_all(&state).unwrap();
    let record = |pid: u32, session: &str, start: &str, updated_ms: i64| {
        let value = serde_json::json!({
            "provider": SELF_SHOWN, "pid": pid, "process_start": start, "session_id": session,
            "state": "running", "detail": "Working", "updated_ms": updated_ms,
        });
        let path = state.join(format!("{pid}-{session}.json"));
        fs::write(&path, value.to_string()).unwrap();
        path
    };
    let mut records = vec![
        record(one, "ses_shown", &process_start(one), 1),
        // The one it showed before, not removed yet.
        record(two, "ses_left", &process_start(two), 1),
        record(two, "ses_shown", &process_start(two), 2),
        // A process gone whose pid is another's now.
        record(none, "ses_shown", "1", 3),
    ];
    let mut monitor = Monitor::default();
    for _ in 0..3 {
        let found: HashMap<u32, String> = monitor
            .discover(&[])
            .into_iter()
            .filter(|found| found.agent.provider == SELF_SHOWN)
            .map(|found| (found.agent.pid, found.agent.session_id))
            .collect();
        let shown = |session: &str| session.to_owned();
        let each = [
            (one, shown("ses_shown")),
            (two, shown("ses_shown")),
            (none, shown("")),
        ];
        assert_eq!(found, each.into(), "the server {server} is no agent");
    }
    assert_eq!(SELF_ASKED.load(Ordering::SeqCst), 0);
    let showing: Vec<u32> = shared::showing(SELF_SHOWN, "ses_shown")
        .iter()
        .map(|client| client.pid)
        .collect();
    assert_eq!(showing, [two, one], "the newest first");
    assert_eq!(shared::showing(SELF_SHOWN, "ses_left"), []);
    assert!(!conversation_unknown(SELF_SHOWN, one));
    let mut tool = idler(dir.path(), None)
        .env(vendetta_layers_testing::SHARED_SESSION, "ses_shown")
        .spawn()
        .unwrap();
    environment(&tool);
    let above = above_server(server, "self-agent", &[tool.id()]);
    assert_eq!(above, Some(two));
    tool.kill().unwrap();
    tool.wait().unwrap();
    // An empty name is no conversation's, not that of one that shows none.
    records.push(record(none, "", &process_start(none), 4));
    let mut tool = idler(dir.path(), None)
        .env(vendetta_layers_testing::SHARED_SESSION, "")
        .spawn()
        .unwrap();
    environment(&tool);
    assert_eq!(above_server(server, "self-agent", &[tool.id()]), Some(1));
    tool.kill().unwrap();
    tool.wait().unwrap();
    let runs = still_shows(SELF_SHOWN, one, &Screens, "ses_shown");
    assert_eq!(runs, Some(Runs::Itself), "nothing there asks a server");
    // What one shows ends with the last terminal that does, as it says itself.
    let process = |pid: u32| Process {
        pid,
        start: process_start(pid),
    };
    let (first, second, third) = (process(one), process(two), process(none));
    let ended = stopping::begin("one", SELF_SHOWN, &first, &Screens);
    assert_eq!(ended, Some(Ended::ShownElsewhere));
    // Another worker's records what it shows elsewhere.
    let mut theirs = vendetta_instance::command(dir.path().join("client/self-agent"))
        .args(idler(dir.path(), None).get_args())
        .env("VENDETTA_TEST_IDLE", "1")
        .env("XDG_STATE_HOME", dir.path())
        .spawn()
        .unwrap();
    environment(&theirs);
    assert!(
        !shared::unrecorded(SELF_SHOWN)
            .0
            .contains(&process(theirs.id()))
    );
    theirs.kill().unwrap();
    theirs.wait().unwrap();
    // One just opened has yet to say what it shows: it may be this.
    agents.push(shared_agent(dir.path(), "self-agent", false));
    let fresh = process(agents[4].id());
    let ended = stopping::begin("two", SELF_SHOWN, &second, &Screens);
    assert_eq!(ended, Some(Ended::ShownElsewhere));
    let ended = stopping::begin("fresh", SELF_SHOWN, &fresh, &Screens);
    assert_eq!(ended, Some(Ended::Unknown), "it never said what it shows");
    // The last one, with no bridge to ask: what it ran may go on.
    let left = [("two", SELF_SHOWN, &second), ("none", SELF_SHOWN, &third)];
    let ended = stopping::begin_all(&left, &Screens);
    assert_eq!(ended, [Some(Ended::Refused), None]);
    assert_eq!(SELF_ASKED.load(Ordering::SeqCst), 0);
    for path in records {
        fs::remove_file(path).unwrap();
    }
    for child in &mut agents {
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn record_title_falls_below_transcript_and_owner_rename_and_above_project() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut record = HookRecord {
        shared: false,
        provider: "claude".into(),
        pid: 42,
        process_start: "1".into(),
        session_id: "sess-1".into(),
        state: State::Idle,
        detail: "Idle".into(),
        updated_ms: 1,
        activity: None,
        question_pending: None,
        question_call: None,
        heartbeat_ms: 0,
        cwd: String::new(),
        terminal: Vec::new(),
        stale: false,
        background: Vec::new(),
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        turn: None,
        approval_ms: None,
        policy_wait: false,
        unseen: None,
        model_moved: None,
        headless: true,
        title: Some("  HeadlessSub  ".into()),
    };
    assert_eq!(hook_title(&record).as_deref(), Some("HeadlessSub"));

    // Invalid titles in a record are ignored.
    for bad in ["", "   ", "bad\ntitle", &"x".repeat(201)] {
        record.title = Some(bad.into());
        assert_eq!(hook_title(&record), None, "{bad:?}");
    }

    // Order: provider transcript title > keeper record title > project folder.
    let cwd = "/tmp/my-project";
    assert_eq!(choose_title(None, None, cwd), "my-project");
    assert_eq!(choose_title(None, Some("HeadlessSub"), cwd), "HeadlessSub");
    assert_eq!(
        choose_title(Some("From Transcript"), Some("HeadlessSub"), cwd),
        "From Transcript"
    );

    // Owner's own rename in names.json wins over both record and transcript titles.
    let instance = vendetta_instance::Instance::new("record-title-order");
    instance.set_var("XDG_STATE_HOME", dir.path());
    let _entered = instance.enter();
    let key = crate::agents::names::key("claude", 42, "sess-1");
    crate::agents::names::set(&key, "Owner Renamed").unwrap();
    let names = crate::agents::names::current();
    assert_eq!(names.get(&key).map(String::as_str), Some("Owner Renamed"));
}
