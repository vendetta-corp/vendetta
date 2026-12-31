//! Tests for launching, resuming, and restoring agent processes.

use super::*;
use crate::agents::discovery::Agent;
use crate::agents::harness::sessions::tests::exited_entry;
use crate::terminals::terminal::tests::master_pane;

#[test]
fn a_restore_requires_matching_persisted_metadata() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let id = "01a10c46-bcad-7172-95c1-f8d8e2f28d6f";
    let path = dir.path().join(format!("{id}.jsonl"));
    let header = serde_json::json!({"type":"session","id":id,"cwd":dir.path()});
    fs::write(&path, format!("{header}\n")).unwrap();
    let mut entry = exited_entry(dir.path());
    entry.provider = "fixture".into();
    entry.session_id = id.into();
    entry.session_file = path.to_string_lossy().into_owned();
    entry.cwd.clear();
    crate::agents::harness::recover_metadata(&mut entry).unwrap();
    assert_eq!(entry.cwd, dir.path().to_string_lossy());
    let saved = SavedLaunch {
        provider: entry.provider.clone(),
        cwd: entry.cwd.clone(),
        session: Some(entry.session_id.clone()),
        resumed: None,
        own: None,
        launched_by: None,
        scheduled_by: None,
        logins: Vec::new(),
        login: None,
        picked: false,
        headless: false,
        command: vec![
            "env".into(),
            "--".into(),
            "FIXTURE_ENV=/isolated fixture".into(),
            std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            "--model".into(),
            "fixture-model".into(),
        ],
    };
    let launch_path = dir.path().join("saved-launch.json");
    save_launch_value(&launch_path, &saved).unwrap();
    let restored = read_private_json::<SavedLaunch>(&launch_path)
        .unwrap()
        .unwrap();
    restored.validate(&entry).unwrap();
    let original = entry.clone();
    entry.cwd = "/".into();
    assert!(restored.validate(&entry).is_err());
    // A live agent that went elsewhere since resumes where its transcript began.
    crate::agents::harness::at_home(&mut entry).unwrap();
    restored.validate(&entry).unwrap();
    entry = original;
    // Given another folder since, its launch is repeated there.
    let given = vendetta_layers_testing::tempdir().unwrap();
    let given = given.path().to_str().unwrap();
    save_launch_value(
        &resume_store().unwrap().join(format!(
            "folder-{}.json",
            launch_key(&[&entry.provider, "launch-in-another-folder"])
        )),
        &serde_json::json!({"cwd": given}),
    )
    .unwrap();
    let mut followed = read_private_json::<SavedLaunch>(&launch_path)
        .unwrap()
        .unwrap();
    followed.follow(&entry.provider, &entry.session_id).unwrap();
    assert_eq!(followed.cwd, restored.cwd);
    followed
        .follow(&entry.provider, "launch-in-another-folder")
        .unwrap();
    assert_eq!(followed.cwd, given);
    // A conversation whose transcript is gone resumes nothing.
    fs::remove_file(&path).unwrap();
    assert!(resume_arguments(&entry).is_err());
}

/// The lock, with no launch before it live or uncertain.
fn at(dir: &Path, key: &str) -> Result<ResumeGuard> {
    let guard = ResumeGuard::lock(dir, key)?;
    guard.settled("fixture")?;
    Ok(guard)
}

/// A lock just released can stay held for a moment by a child another
/// test forked meanwhile, until that child execs.
fn reacquire(dir: &Path, key: &str) -> ResumeGuard {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match at(dir, key) {
            Ok(guard) => return guard,
            Err(error)
                if format!("{error:#}").contains("already in progress")
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("{error:#}"),
        }
    }
}

#[test]
fn resume_fence_serializes_launches_and_retains_unknown_outcomes() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("resume-fence");
    instance.set_var("XDG_STATE_HOME", dir.path());
    let _entered = instance.enter();
    let boot = vendetta_protocol_rt::process::boot_id();
    let server = format!("/tmp/test,1,1,{}", boot.trim());
    let first = at(dir.path(), "thread").unwrap();
    assert!(at(dir.path(), "thread").is_err());
    first.claim().unwrap();
    drop(first);
    assert!(at(dir.path(), "thread").is_err());
    let receipt = crate::agents::master_start::Receipt {
        target: "$1:@1.%1".into(),
        server: server.clone(),
        pane_pid: std::process::id(),
        pane_start: crate::agents::discovery::process_start(std::process::id()),
    };
    let path = dir.path().join("thread.json");
    save_launch_value(
        &path,
        &ResumeIntent {
            receipt: Some(receipt),
            claim: None,
        },
    )
    .unwrap();
    assert!(at(dir.path(), "thread").is_err());
    // It runs, but another conversation by now.
    let mut next = exited_entry(dir.path());
    next.boot = boot.to_owned();
    next.provider = "fixture".into();
    next.pid = std::process::id();
    next.process_start = crate::agents::discovery::process_start(next.pid);
    next.session_id = "next".into();
    let history = crate::agents::hooks::directory().join("history");
    std::fs::create_dir_all(&history).unwrap();
    let journal = format!("hook-fixture-{}-{}.json", next.pid, next.process_start);
    std::fs::write(history.join(journal), serde_json::to_vec(&[next]).unwrap()).unwrap();
    drop(reacquire(dir.path(), "thread"));
    save_launch_value(
        &path,
        &ResumeIntent {
            receipt: Some(crate::agents::master_start::Receipt {
                target: "$1:@1.%1".into(),
                server,
                pane_pid: u32::MAX,
                pane_start: "1".into(),
            }),
            claim: None,
        },
    )
    .unwrap();
    let recovered = reacquire(dir.path(), "thread");
    recovered.claim().unwrap();
    drop(recovered);
    assert!(at(dir.path(), "thread").is_err());
}

/// The worker died, or lost its terminal, between a launch and its receipt.
#[test]
fn an_unknown_launch_holds_a_resume_back_only_while_its_process_may_run() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("unknown-launch");
    let _entered = instance.enter();
    let refused = || match at(dir.path(), "thread") {
        Ok(_) => String::new(),
        Err(error) => format!("{error:#}"),
    };
    let first = at(dir.path(), "thread").unwrap();
    first.claim().unwrap();
    let mark = format!("{START}={}", first.mark);
    drop(first);
    let held = |why: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let said = refused();
            if said.contains(why) {
                return;
            }
            assert!(std::time::Instant::now() < deadline, "{why}: {said}");
            // sleep-ok: a step of the poll, until a forked child let go of the lock or came up.
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    held("may still come up");
    instance.set_var("VENDETTA_TEST_RESUME_SETTLES_MS", "0");
    // The agent, by what it carries; then a command still to start it, by its arguments.
    let idles = "import sys; sys.stdin.read()";
    for by_argument in [false, true] {
        let mut command = vendetta_instance::command("python3");
        command
            .args(["-c", idles])
            .stdin(std::process::Stdio::piped());
        match by_argument {
            true => command.arg(&mark),
            false => command.env(START, mark.split_once('=').unwrap().1),
        };
        let mut child = command.spawn().unwrap();
        held(&format!("Process {} (", child.id()));
        drop(child.stdin.take());
        child.wait().unwrap();
    }
    // None is left: the next start goes on, and one of an earlier boot is over at once.
    let next = reacquire(dir.path(), "thread");
    next.claim().unwrap();
    instance.set_var("VENDETTA_TEST_RESUME_SETTLES_MS", "60000");
    drop(next);
    held("may still come up");
    let path = dir.path().join("thread.json");
    let mut intent: ResumeIntent = read_private_json(&path).unwrap().unwrap();
    intent.claim.as_mut().unwrap().boot = "another boot".into();
    save_launch_value(&path, &intent).unwrap();
    reacquire(dir.path(), "thread");
}

/// What a start that was cut short left.
fn cut_short() -> Claim {
    Claim {
        boot: vendetta_protocol_rt::process::boot_id().to_owned(),
        at_ms: vendetta_protocol::now_ms_i64(),
        mark: vendetta_protocol_rt::process::uuid().unwrap(),
    }
}

#[test]
fn servers_that_outlive_the_agent_hold_no_resume_back() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("outliving-servers");
    let _entered = instance.enter();
    instance.set_var("VENDETTA_TEST_RESUME_SETTLES_MS", "0");
    let claim = cut_short();
    instance.set_var(START, &claim.mark);
    let shared_agent = crate::agents::discovery::tests::shared_agent;
    let mut server = shared_agent(dir.path(), "shared-agent", true);
    let carried = vendetta_protocol_rt::process::environment(server.id()).unwrap();
    let nobody = claim.over("shared", &Known::default());
    let mut agent = shared_agent(dir.path(), "shared-agent", false);
    let runs = claim.over("shared", &Known::default());
    // A terminal's server, by the arguments it was brought up with.
    let known = Known {
        servers: vec![agent.id()],
        ..Known::default()
    };
    let terminal = claim.over("shared", &known);
    for child in [&mut server, &mut agent] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert!(String::from_utf8_lossy(&carried).contains(&claim.mark));
    nobody.unwrap();
    let runs = format!("{:#}", runs.unwrap_err());
    assert!(
        runs.contains(&format!("Process {} (", agent.id())),
        "{runs}"
    );
    terminal.unwrap();
}

/// As Codex's release builds do. Of a harness no test beside it looks for.
#[cfg(target_os = "linux")]
#[test]
fn an_agent_that_hides_its_environment_holds_a_resume_back() {
    use std::io::{BufRead, BufReader};
    vendetta_layers_testing::serve();
    let instance = vendetta_instance::Instance::new("hidden-agent");
    let _entered = instance.enter();
    instance.set_var("VENDETTA_TEST_RESUME_SETTLES_MS", "0");
    let claim = cut_short();
    // PR_SET_NAME, then PR_SET_DUMPABLE.
    let hides = "import ctypes, sys; libc = ctypes.CDLL(None); \
        libc.prctl(15, b'strict-agent', 0, 0, 0); libc.prctl(4, 0, 0, 0, 0); \
        print(flush=True); sys.stdin.read()";
    let mut child = vendetta_instance::command("python3")
        .args(["-c", hides])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut said)
        .unwrap();
    let pid = child.id();
    let hidden = vendetta_protocol_rt::process::environment(pid).is_none();
    let runs = claim.over("strict", &Known::default());
    let known = Known {
        others: vec![pid],
        ..Known::default()
    };
    let another = claim.over("strict", &known);
    drop(child.stdin.take());
    child.wait().unwrap();
    assert!(hidden);
    let runs = format!("{:#}", runs.unwrap_err());
    assert!(runs.contains(&format!("Process {pid} (")), "{runs}");
    another.unwrap();
}

#[test]
fn what_a_fenced_launch_starts_carries_the_mark_its_claim_keeps() {
    crate::agents::above::stand_in();
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let stub = crate::agents::any_terminal_tests::Stub::new(None);
    let guard = at(dir.path(), "thread").unwrap();
    let launch = RememberLaunch {
        provider: "fixture",
        cwd: "/",
        destination: LaunchDestination::New { name: "project" },
        command: &["idles"],
        own: 1..1,
        resume: Some(&guard),
        saved: None,
    };
    let error = remember_launch(&stub, launch).err().unwrap();
    assert_eq!(error.to_string(), "no answer");
    let intent: ResumeIntent = read_private_json(&guard.path).unwrap().unwrap();
    let mark = format!("{START}={}", intent.claim.unwrap().mark);
    assert!(stub.typed().contains(&mark), "{:?}", stub.typed());
}

#[test]
fn a_launch_that_started_nothing_leaves_no_claim() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let stub = crate::agents::any_terminal_tests::Stub::new(None);
    let launched = |command| {
        let guard = reacquire(dir.path(), "thread");
        let destination = LaunchDestination::New { name: "project" };
        let error = place(&stub, "/", destination, &[command], Some(&guard)).unwrap_err();
        (error.to_string(), guard.claimed.get())
    };
    assert_eq!(
        launched("refused"),
        ("Taken. Nothing was started.".into(), false)
    );
    // Free for the next try, which is not answered: that one stays fenced.
    assert!(launched("lost").1);
    assert!(at(dir.path(), "thread").is_err());
}

#[test]
fn a_resume_that_fails_before_its_launch_started_nothing() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut entry = crate::agents::harness::sessions::tests::exited_entry(dir.path());
    entry.provider = "fixture".into();
    entry.session_id = "--last".into();
    let terminals = crate::terminals::terminal::Terminals::new(dir.path().join("unused.sock"));
    let error = restore(&terminals, &entry).unwrap_err();
    assert!(error.is::<NothingStarted>(), "{error:#}");
}

#[test]
fn rejected_launch_does_not_consume_resume() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let guard = at(dir.path(), "thread").unwrap();
    let terminals = crate::terminals::terminal::Terminals::new(dir.path().join("unused.sock"));
    let error = command_with_resume(
        &terminals,
        dir.path().join("missing").to_str().unwrap(),
        LaunchDestination::New {
            name: "owned-rejected-resume",
        },
        &["sleep", "300"],
        Some(&guard),
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("cwd must be an existing absolute directory")
    );
    drop(guard);
    // A child another test spawns holds a copy of the lock until it execs.
    let reacquired = (0..200).any(|_| {
        at(dir.path(), "thread").is_ok() || {
            // sleep-ok: a step of the poll above, until the lock is free.
            std::thread::sleep(std::time::Duration::from_millis(10));
            false
        }
    });
    assert!(reacquired);
}

#[test]
fn saved_profile_cannot_be_missing_or_substituted() {
    vendetta_layers_testing::serve();
    let profile: crate::agents::session_profiles::Profile = serde_json::from_value(
        serde_json::json!({"name": "restricted", "provider": "fixture", "tools": []}),
    )
    .unwrap();
    let saved = SavedLaunch {
        provider: "fixture".into(),
        cwd: "/tmp".into(),
        session: Some("thread".into()),
        resumed: None,
        own: None,
        launched_by: None,
        scheduled_by: None,
        logins: Vec::new(),
        login: None,
        picked: false,
        headless: false,
        command: vec![
            "env".into(),
            "--".into(),
            format!("{}=original", crate::agents::session_profiles::MARKER),
            "/bin/fixture".into(),
            "--no-tools".into(),
        ],
    };
    saved
        .validate_profile(Some(("original".into(), profile.clone())))
        .unwrap();
    assert!(saved.validate_profile(None).is_err());
    assert!(
        saved
            .validate_profile(Some(("other".into(), profile.clone())))
            .is_err()
    );
    let changed = crate::agents::session_profiles::Profile {
        tools: Some(vec!["bash".into()]),
        ..profile
    };
    assert!(
        saved
            .validate_profile(Some(("original".into(), changed)))
            .is_err()
    );
}

#[test]
fn a_resume_launch_names_its_conversation_for_that_process_alone() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let saved = |provider: &str, resumed: Option<&str>| SavedLaunch {
        provider: provider.into(),
        cwd: "/tmp".into(),
        session: None,
        resumed: resumed.map(String::from),
        own: None,
        launched_by: None,
        scheduled_by: None,
        logins: Vec::new(),
        login: None,
        picked: false,
        headless: false,
        command: vec!["/bin/claude".into()],
    };
    let path = dir.path().join(process_launch_name("server", 7, "70"));
    save_launch_value(&path, &saved("claude", Some("abc-1"))).unwrap();
    let found =
        |provider, pid, start| resumed_session_in(dir.path(), "server", provider, pid, start);
    assert_eq!(found("claude", 7, "70").as_deref(), Some("abc-1"));
    assert_eq!(found("codex", 7, "70"), None);
    assert_eq!(found("claude", 7, "71"), None);
    assert_eq!(found("claude", 8, "70"), None);
    save_launch_value(&path, &saved("claude", None)).unwrap();
    assert_eq!(found("claude", 7, "70"), None);
    save_launch_value(&path, &saved("claude", Some("../escape"))).unwrap();
    assert_eq!(found("claude", 7, "70"), None);
}

#[test]
fn a_launch_remembers_the_conversation_or_schedule_that_launched_it() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let path = dir.path().join(process_launch_name("server", 7, "70"));
    let mut saved = SavedLaunch {
        provider: "claude".into(),
        cwd: "/tmp".into(),
        session: None,
        resumed: None,
        own: None,
        launched_by: None,
        scheduled_by: None,
        logins: Vec::new(),
        login: None,
        picked: false,
        headless: false,
        command: vec!["/bin/claude".into()],
    };
    save_launch_value(&path, &saved).unwrap();
    assert!(!origin_in(dir.path(), "server", 7, "70").is_known());
    saved.launched_by = Some("conv-master".into());
    save_launch_value(&path, &saved).unwrap();
    let found = |pid, start| origin_in(dir.path(), "server", pid, start);
    assert_eq!(found(7, "70").agent.as_deref(), Some("conv-master"));
    assert_eq!(found(7, "71"), Origin::default());
    assert_eq!(origin_in(dir.path(), "other", 7, "70"), Origin::default());
    saved.launched_by = None;
    saved.scheduled_by = Some("daily-seo".into());
    save_launch_value(&path, &saved).unwrap();
    assert_eq!(
        found(7, "70"),
        Origin {
            agent: None,
            schedule: Some("daily-seo".into())
        }
    );
}

#[test]
fn saved_launch_rejects_corruption_symlinks_and_conversation_changes() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let path = dir.path().join("launch.json");
    let mut entry = exited_entry(dir.path());
    let saved = SavedLaunch {
        provider: entry.provider.clone(),
        cwd: entry.cwd.clone(),
        session: Some(entry.session_id.clone()),
        resumed: None,
        own: None,
        launched_by: None,
        scheduled_by: None,
        logins: Vec::new(),
        login: None,
        picked: false,
        headless: false,
        command: vec![std::env::current_exe().unwrap().to_str().unwrap().into()],
    };
    save_launch_value(&path, &saved).unwrap();
    let restored = read_private_json::<SavedLaunch>(&path).unwrap().unwrap();
    restored.validate(&entry).unwrap();
    entry.session_id = "other".into();
    assert!(restored.validate(&entry).is_err());
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(read_private_json::<SavedLaunch>(&link).is_err());
    fs::write(&path, b"{").unwrap();
    assert!(read_private_json::<SavedLaunch>(&path).is_err());
}

#[test]
fn real_session_controls_grouping_and_master_guard() {
    let mut pane = master_pane();
    pane.managed_project = Some("old-project-name".into());
    assert_eq!(pane.project(), "configured-master");
    assert_eq!(
        format!("{}:{}.{}", pane.session, pane.window, pane.id),
        "$1:@1.%1"
    );
    let processes = [(100, (1, "fixture".into()))].into();
    assert!(
        ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes).is_err()
    );
    assert!(
        ensure_master_panes_absent("different-project", [&pane].into_iter(), &processes).is_ok()
    );
    pane.session_name = "renamed-project".into();
    assert_eq!(pane.project(), "renamed-project");
    assert!(
        ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes).is_ok()
    );
}

/// The Master's agent, process 102, in `pane`.
fn live_agent(pane: &Pane) -> Agent {
    Agent {
        provider: "fixture".parse().unwrap(),
        title: "Master".into(),
        pid: 102,
        session_id: "replacement-conversation".into(),
        state: crate::agents::discovery::State::Input,
        question_pending: false,
        detail: String::new(),
        updated_ms: 0,
        source: "hook".into(),
        cwd: pane.cwd.clone(),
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

#[test]
fn master_launch_and_old_restore_reject_live_nested_replacement() {
    let mut pane = master_pane();
    pane.agents.push(live_agent(&pane));
    let processes = [
        (100, (1, "fish".into())),
        (101, (100, "fish".into())),
        (102, (101, "fixture".into())),
    ]
    .into();
    let error = ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes)
        .unwrap_err()
        .to_string();
    assert!(error.contains("already has a live agent"));
    assert!(
        ensure_master_panes_absent(
            "configured-master",
            [&pane].into_iter(),
            &Default::default()
        )
        .is_err()
    );
}

/// The Master's own processes keep no start of it from coming, any other's do.
#[test]
fn a_master_restarts_only_where_nothing_else_runs_in_its_folder() {
    let mut own = master_pane();
    own.agents.push(live_agent(&own));
    let mut beside = master_pane();
    beside.id = "%2".into();
    beside.pid = 200;
    let running = [
        (100, (1, "fish".into())),
        (101, (100, "env".into())),
        (102, (101, "fixture".into())),
        (103, (102, "server".into())),
        (200, (1, "fish".into())),
    ];
    let alone = |panes: &[&Pane], more: &[(u32, (u32, String))]| {
        let mut panes: Vec<Pane> = panes.iter().map(|pane| (*pane).clone()).collect();
        let mut processes = running.iter().chain(more).cloned().collect();
        without_agent(&mut panes, &mut processes, 102);
        ensure_master_panes_absent("configured-master", panes.iter(), &processes).is_ok()
    };
    let editor = [(201, (200, "vim".into()))];
    let job = [(104, (100, "make".into()))];
    assert!(alone(&[&own, &beside], &[]));
    assert!(!alone(&[&own, &beside], &editor));
    assert!(
        !alone(&[&own], &job),
        "its shell stays, and what runs in it"
    );
    own.managed_project = Some("configured-master".into());
    assert!(alone(&[&own], &job), "its pane goes with it");
}

#[test]
fn master_process_only_and_starting_children_block_launch() {
    let pane = master_pane();
    for processes in [
        [(100, (1, "fixture".into()))].into(),
        [
            (100, (1, "fish".into())),
            (101, (100, "fish".into())),
            (102, (101, "fixture".into())),
        ]
        .into(),
        [(100, (1, "fish".into())), (101, (100, "env".into()))].into(),
        std::collections::HashMap::new(),
    ] {
        assert!(
            ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes)
                .is_err()
        );
    }
}

#[test]
fn master_absence_allows_empty_shell_dead_pane_and_ordinary_projects() {
    let mut pane = master_pane();
    let processes = [(100, (1, "fish".into()))].into();
    assert!(
        ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes).is_ok()
    );
    pane.dead = true;
    assert!(
        ensure_master_panes_absent(
            "configured-master",
            [&pane].into_iter(),
            &Default::default()
        )
        .is_ok()
    );
    pane.dead = false;
    // A chat beside the Master in its project is not the Master's.
    let mut chat = pane.clone();
    chat.cwd = "/tmp".into();
    assert!(
        ensure_master_panes_absent(
            "configured-master",
            [&chat].into_iter(),
            &Default::default()
        )
        .is_ok()
    );
    pane.session_name = "ordinary-workers".into();
    assert!(
        ensure_master_panes_absent(
            "configured-master",
            [&pane].into_iter(),
            &Default::default()
        )
        .is_ok()
    );
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[test]
fn a_live_choice_replaces_the_launch_own_flags_in_place() {
    let flags = || {
        ChoiceFlags::written(
            &strings(&["--model=x", "--effort=low"]),
            &Default::default(),
        )
    };
    // Both forms of a flag go, the new ones taking the first one's place.
    assert_eq!(
        rechosen(
            &strings(&["--verbose", "--model=opus", "--effort", "high"]),
            &strings(&["--model=sonnet", "--effort=max"]),
            flags(),
        ),
        strings(&["--verbose", "--model=sonnet", "--effort=max"])
    );
    // Only the part changed is replaced; a launch without it gets it first.
    assert_eq!(
        rechosen(
            &strings(&["--model=x"]),
            &strings(&["--effort=low"]),
            flags()
        ),
        strings(&["--effort=low", "--model=x"])
    );
    // A model's name may hold a `=`.
    assert_eq!(
        rechosen(
            &strings(&["--model=old"]),
            &strings(&["--model=a=b"]),
            flags()
        ),
        strings(&["--model=a=b"])
    );
}

#[test]
fn a_pick_stands_in_for_the_same_configured_flag_in_any_form() {
    let written = strings(&["--model=x", "--config=model_reasoning_effort=\"high\""]);
    let shorts = [("--model", "-m"), ("--config", "-c")];
    let shorts = shorts
        .map(|(long, short)| (long.into(), short.into()))
        .into();
    let flags = || ChoiceFlags::written(&written, &shorts);
    let configured = strings(&[
        "--search",
        "--model",
        "a",
        "-m",
        "b",
        "-mb",
        "-m=b",
        "--model=c",
        "-c",
        "model_reasoning_effort=low",
        "-cmodel_reasoning_effort=low",
        "--config=model_reasoning_effort=low",
        "-c",
        "tools.web=true",
        "--models=d",
    ]);
    let others = ["-c", "tools.web=true", "--models=d"];
    assert_eq!(
        flags().beside(
            &configured,
            &strings(&["--model=y", "--config=model_reasoning_effort=\"high\""])
        ),
        [&["--search"][..], &others].concat()
    );
    // Only what was picked: the configured model stays beside a picked effort.
    assert_eq!(
        flags().beside(
            &configured,
            &strings(&["--config=model_reasoning_effort=\"high\""])
        ),
        [
            &[
                "--search",
                "--model",
                "a",
                "-m",
                "b",
                "-mb",
                "-m=b",
                "--model=c"
            ][..],
            &others
        ]
        .concat()
    );
    assert_eq!(
        flags().beside(&configured, &strings(&["--tools="])),
        configured
    );
}

#[test]
fn a_pick_stands_in_for_the_short_flags_codex_declares() {
    vendetta_base::harnesses::serve_in_process(vec![
        &vendetta_harness_codex::Codex,
        &vendetta_harness_opencode::OpenCode,
    ]);
    let provider = "codex";
    let choice = crate::agents::harnesses::Choice {
        model: Some("c/d".into()),
        effort: None,
    };
    let own = crate::agents::harnesses::arguments(provider, &choice).unwrap();
    for configured in [
        &["-m", "a/b"][..],
        &["-ma/b"],
        &["-m=a/b"],
        &["--model", "a/b"],
        &["--model=a/b"],
    ] {
        let configured = [&strings(configured)[..], &strings(&["--verbose"])].concat();
        let left = ChoiceFlags::of(provider).unwrap().beside(&configured, &own);
        assert_eq!(left, ["--verbose"], "{provider}: {configured:?}");
    }
    // OpenCode's terminal ends on a model's flag.
    let model = crate::agents::harnesses::Choice {
        model: Some("c/d".into()),
        effort: None,
    };
    let refused = crate::agents::harnesses::arguments("opencode", &model).unwrap_err();
    assert!(
        refused
            .to_string()
            .starts_with("OpenCode takes no model at launch")
    );
    // `-c` sets one setting of Codex's many, and is another flag of OpenCode's.
    let effort = crate::agents::harnesses::Choice {
        model: None,
        effort: Some("high".into()),
    };
    let own = crate::agents::harnesses::arguments("codex", &effort).unwrap();
    let configured = strings(&["-c", "model_reasoning_effort=low", "-c", "tools.web=true"]);
    let flags = ChoiceFlags::of("codex").unwrap();
    assert_eq!(flags.beside(&configured, &own), ["-c", "tools.web=true"]);
    let flags = ChoiceFlags::of("opencode").unwrap();
    assert_eq!(flags.split(&strings(&["-c"])).1, ["-c"]);
}

#[test]
fn a_resume_drops_a_model_its_harness_refuses_by_now() {
    vendetta_base::harnesses::serve_in_process(vec![
        &vendetta_harness_codex::Codex,
        &vendetta_harness_opencode::OpenCode,
    ]);
    let own = || strings(&["--model=a/b", "--auto", "--model", "c/d"]);
    assert_eq!(flags::still_taken("opencode", own()), ["--auto"]);
    assert_eq!(flags::still_taken("codex", own()), own());
}

#[test]
fn a_resume_takes_the_configured_flags_and_variables_as_they_are_now() {
    let marker = format!("{}=token", crate::agents::session_profiles::MARKER);
    let saved = |command: &[&str], own: Option<&[&str]>| SavedLaunch {
        provider: "fixture".into(),
        cwd: "/tmp".into(),
        command: strings(command),
        own: own.map(strings),
        session: None,
        resumed: None,
        launched_by: None,
        scheduled_by: None,
        logins: Vec::new(),
        login: None,
        picked: false,
        headless: false,
    };
    let policy = crate::agents::harnesses::LaunchPolicy {
        arguments: strings(&["--skip", "--verbose"]),
        environment: strings(&["NEW=1"]),
    };
    let program = strings(&["/opt/new/fixture", "agent.js"]);
    let flags = ChoiceFlags::written(
        &strings(&["--model=x", "--thinking=low"]),
        &Default::default(),
    );
    let resumed = |saved: SavedLaunch| {
        let own = saved.own(&policy.arguments, &flags, &[]);
        saved.repeated_with(&policy, &program, own).0
    };
    // The launch's model stays; the program, flags, and variables are today's.
    assert_eq!(
        resumed(saved(
            &["env", "--", "OLD=1", "/bin/fixture", "--old", "--model=x"],
            Some(&["--model=x"]),
        )),
        strings(&[
            "env",
            "--",
            "NEW=1",
            "/opt/new/fixture",
            "agent.js",
            "--skip",
            "--verbose",
            "--model=x"
        ])
    );
    // A session profile keeps its marker, last, so no variable replaces it.
    assert_eq!(
        resumed(saved(
            &["env", "--", &marker, "/bin/fixture", "--no-tools"],
            Some(&["--no-tools"]),
        ))[..5],
        strings(&["env", "--", "NEW=1", &marker, "/opt/new/fixture"])
    );
    // One saved before its own arguments were kept apart: no flag twice, and
    // none configured then and no more, whatever came before it.
    for command in [
        &["/bin/fixture", "agent.js", "--skip", "--model=x"][..],
        &[
            "env",
            "--",
            "OLD=a=b",
            "/bin/fixture",
            "--skip",
            "--model=x",
        ],
        &[
            "/bin/fixture",
            "/opt/old/agent.js",
            "--gone",
            "--verbose",
            "--skip",
            "--model=x",
        ],
    ] {
        assert_eq!(
            resumed(saved(command, None))[5..],
            strings(&["--skip", "--verbose", "--model=x"])
        );
    }
    let own = |command: &[&str], configured: &[&str], profile: &[&str]| {
        saved(command, None).own(&strings(configured), &flags, &strings(profile))
    };
    // A configured model is no pick; a picked one after it is.
    assert!(own(&["/bin/fixture", "--model=x"], &["--model=x"], &[]).is_empty());
    assert_eq!(
        own(
            &["/bin/fixture", "--model=x", "--model=y"],
            &["--model=x"],
            &[]
        ),
        ["--model=y"]
    );
    // A session profile's arguments stay last, and whole.
    assert_eq!(
        own(
            &[
                "/bin/fixture",
                "--gone",
                "--thinking=low",
                "--no-tools",
                "--model=z"
            ],
            &[],
            &["--no-tools", "--model=z"]
        ),
        ["--thinking=low", "--no-tools", "--model=z"]
    );
}

#[test]
fn a_launch_with_a_picked_model_leaves_the_configured_one_out() {
    vendetta_layers_testing::serve();
    let policy = crate::agents::harnesses::LaunchPolicy {
        arguments: strings(&["--model=a", "--skip", "--thinking=low"]),
        environment: Vec::new(),
    };
    assert_eq!(
        policy
            .clone()
            .beside("fixture", &strings(&["--model=b"]))
            .unwrap()
            .arguments,
        ["--skip", "--thinking=low"]
    );
    assert_eq!(policy.clone().beside("fixture", &[]).unwrap(), policy);
}

#[test]
fn what_stays_beside_a_pick_fits_it() {
    vendetta_layers_testing::serve();
    let beside = |configured: &[&str], own: &str| {
        let policy = crate::agents::harnesses::LaunchPolicy {
            arguments: strings(configured),
            environment: Vec::new(),
        };
        let policy = policy.beside("fixture", &strings(&[own])).unwrap();
        policy.arguments
    };
    // A configured model may name an effort: the one picked is what starts.
    let effort = "--thinking=low";
    assert_eq!(
        beside(&["--skip", "--model=big@high"], effort),
        ["--model=big", "--skip"]
    );
    assert_eq!(
        beside(
            &["--model", "big@high", "--thinking=high", "--skip"],
            effort
        ),
        ["--model=big", "--skip"]
    );
    assert_eq!(beside(&["--model=big"], effort), ["--model=big"]);
    // A configured effort goes where the model picked takes none.
    let configured = ["--thinking=high", "--skip"];
    assert_eq!(beside(&configured, "--model=solo"), ["--skip"]);
    assert_eq!(beside(&configured, "--model=big"), configured);
    // Nothing picked leaves all as it is.
    let configured = ["--model=big@high", "--skip"];
    assert_eq!(beside(&configured, "--tools="), configured);
}

#[test]
fn a_launch_readies_the_harness_its_command_runs() {
    vendetta_layers_testing::serve();
    assert_eq!(
        launches(&["fixture", "--resume", "x"]),
        Some("fixture".parse().unwrap())
    );
    assert_eq!(
        launches(&[
            "env",
            "--",
            "A=1",
            "/home/me/.local/bin/fixture",
            "--model=big"
        ]),
        Some("fixture".parse().unwrap())
    );
    assert_eq!(
        launches(&["fixture", "--provider", "claude"]),
        Some("fixture".parse().unwrap())
    );
    assert_eq!(launches(&["env", "A=1"]), None);
    assert_eq!(launches(&["/bin/bash", "-l"]), None);
}

#[test]
fn only_the_very_process_a_start_began_is_its() {
    let desk = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("last-start");
    instance.set_var("XDG_STATE_HOME", desk.path());
    let _entered = instance.enter();
    assert!(last_start("claude", "thread").is_none());
    let own = std::process::id();
    let boot = vendetta_protocol_rt::process::boot_id();
    let receipt = crate::agents::master_start::Receipt {
        target: "$1:@1.%1".into(),
        server: format!("/tmp/test,1,1,{}", boot.trim()),
        pane_pid: own,
        pane_start: crate::agents::discovery::process_start(own),
    };
    let key = launch_key(&["claude", "thread"]);
    let path = resume_store().unwrap().join(format!("{key}.json"));
    let intent = ResumeIntent {
        receipt: Some(receipt),
        claim: None,
    };
    save_launch_value(&path, &intent).unwrap();
    let last = last_start("claude", "thread").unwrap();
    assert!(last.is_process(own) && !last.exited());
    // One started by hand beside it.
    assert!(!last.is_process(own + 1));
}

fn kind(headless: bool) -> Switch {
    Switch {
        headless: Some(headless),
        login: None,
    }
}

/// A chat that came from another computer runs with the model it had there, and with nothing else that
/// one says; what it was started with here before stays.
#[test]
fn a_moved_chat_keeps_its_model_and_takes_no_other_argument() {
    vendetta_layers_testing::serve();
    let desk = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("came-with");
    instance.set_var("XDG_STATE_HOME", desk.path());
    let program = desk.path().join("fixture");
    std::fs::write(&program, "#!/bin/sh\n").unwrap();
    let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&program, runs).unwrap();
    instance.set_var("PATH", desk.path());
    let _entered = instance.enter();
    let entry: crate::agents::history::Entry = serde_json::from_value(serde_json::json!({
        "boot": "moved", "server": "", "pane": "", "tmux_session": "x", "provider": "fixture",
        "pid": 1, "process_start": "7", "session_id": "one", "cwd": desk.path(), "state": "idle",
        "updated_ms": 1, "title": "", "project": "x", "tab": "",
    }))
    .unwrap();
    let said = |choice: &[&str], others| ChatLaunch {
        choice: strings(choice),
        others,
        headless: false,
        login: None,
    };
    came_with(
        &entry,
        &said(&["--model", "large", "--unsafe"], true),
        |_, _| true,
    )
    .unwrap();
    let there = of_ended(&entry).unwrap();
    assert_eq!(there, said(&["--model", "large"], false));

    let path = process_launch_path("", 1, "7").unwrap();
    let mut saved = read_private_json::<SavedLaunch>(&path).unwrap().unwrap();
    saved.own = Some(strings(&["--verbose", "--model", "large"]));
    save_launch_value(&path, &saved).unwrap();
    came_with(&entry, &said(&["--model", "small"], false), |_, _| true).unwrap();
    let saved = read_private_json::<SavedLaunch>(&path).unwrap().unwrap();
    assert_eq!(saved.own, Some(strings(&["--verbose", "--model", "small"])));
    assert!(of_ended(&entry).unwrap().others);
    // Without a terminal there, it starts without one here, and says so when it goes on.
    assert!(!is_headless(&entry));
    let without = ChatLaunch {
        headless: true,
        ..said(&[], false)
    };
    came_with(&entry, &without, |_, _| true).unwrap();
    assert!(is_headless(&entry) && of_ended(&entry).unwrap().headless);
    assert!(ran_headless("fixture", "one"));
    switch(&entry, &kind(false)).unwrap();
    assert!(!is_headless(&entry) && !ran_headless("fixture", "one"));
}

#[test]
fn the_newest_start_alone_says_whether_a_chat_has_a_terminal() {
    vendetta_layers_testing::serve();
    let desk = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("newest-start");
    instance.set_var("XDG_STATE_HOME", desk.path());
    let program = desk.path().join("fixture");
    std::fs::write(&program, "#!/bin/sh\n").unwrap();
    let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&program, runs).unwrap();
    instance.set_var("PATH", desk.path());
    let _entered = instance.enter();
    let boot = vendetta_protocol_rt::process::boot_id();
    let own = std::process::id();
    let start = crate::agents::discovery::process_start(own);
    let began = crate::agents::history::started_ms(boot, &start).unwrap();
    let without = crate::terminals::headless::server();
    let folder = crate::agents::history::directory();
    std::fs::create_dir_all(&folder).unwrap();
    let ran = |server: &str, pid: u32, updated_ms: i64| {
        let entry = serde_json::json!({
            "boot": boot, "server": server, "pane": "", "tmux_session": "x", "provider": "fixture",
            "pid": pid, "process_start": "7", "session_id": "one", "cwd": desk.path(),
            "state": "idle", "updated_ms": updated_ms, "title": "", "project": "x", "tab": "",
        });
        let file = folder.join(format!("observed-{pid}.json"));
        std::fs::write(file, serde_json::json!([entry]).to_string()).unwrap();
        serde_json::from_value::<crate::agents::history::Entry>(entry).unwrap()
    };
    let headless = || ran_headless("fixture", "one");
    assert!(!headless(), "it never ran");
    let first = ran(&without, 1, began - 3000);
    switch(&first, &kind(true)).unwrap();
    assert!(headless());
    // By hand, in a terminal: no launch of it is saved.
    ran("", 2, began - 2000);
    assert!(!headless(), "it has a terminal since");
    let third = ran(&without, 3, began - 1000);
    assert!(headless());
    switch(&third, &kind(false)).unwrap();
    assert!(!headless(), "it was told to change");
    // Started a moment ago, and in no record yet.
    let path = resume_store()
        .unwrap()
        .join(format!("{}.json", launch_key(&["fixture", "one"])));
    let receipt = crate::agents::master_start::Receipt {
        target: String::new(),
        server: without,
        pane_pid: own,
        pane_start: start,
    };
    let intent = ResumeIntent {
        receipt: Some(receipt),
        claim: None,
    };
    save_launch_value(&path, &intent).unwrap();
    assert!(headless());
    ran("", 4, began + 60_000);
    assert!(!headless(), "that start is older");
}
