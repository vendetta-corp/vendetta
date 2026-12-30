//! Tests for native harness bridge path and installation checks.

use super::*;
use vendetta_harness::native::Known;

#[test]
fn replaced_installation_keeps_its_path_identity() {
    let installed = Path::new("/home/user/.local/bin/vendetta-harness-claude");
    assert_eq!(installation(installed), installed);
    assert_eq!(
        installation(Path::new(
            "/home/user/.local/bin/vendetta-harness-claude (deleted)"
        )),
        installed
    );
    assert_ne!(
        installation(Path::new("/tmp/other/vendetta-harness-claude (deleted)")),
        installed
    );
}

#[test]
fn a_helper_is_the_roots_own_child_running_its_harness_binary() {
    let pid = std::process::id();
    let start = process_start(pid);
    // This test binary is no Claude root, and no helper of itself.
    assert!(verify_helper("bridged", pid, pid, &start).is_err());
    assert!(verify_helper("bridged", pid, 1, "1").is_err());
}

/// A native record of root 1 (started "1") by helper `helper` (started "1").
fn record(dir: &Path, helper: u32, state: State, known: Option<Known>, heartbeat_ms: i64) {
    let record = NativeRecord {
        hook: HookRecord {
            shared: false,
            provider: "bridged".into(),
            pid: 1,
            process_start: "1".into(),
            session_id: "session".into(),
            state,
            activity: None,
            question_pending: Some(false),
            detail: "bridged-native-unknown".into(),
            updated_ms: 1,
            cwd: String::new(),
            terminal: Vec::new(),
            heartbeat_ms,
            stale: false,
            background: Vec::new(),
            limit_resets_ms: None,
            auth_failed: None,
            background_since_ms: None,
            policy_wait: false,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
            turn: None,
            unseen: None,
            question_call: None,
            model_moved: None,
            approval_ms: None,
            title: None,
        },
        known,
        replaced: false,
        first_session: String::new(),
        outdated: false,
    };
    fs::write(
        dir.join(format!("bridged-native-1-1-{helper}-1.json")),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
}

#[test]
fn a_stale_mod_is_read_by_the_state_it_last_knew() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    // Helpers long gone: their lifetimes no longer match.
    let idle = Known {
        state: State::Idle,
        question: false,
    };
    record(dir.path(), 4_000_000, State::Unknown, Some(idle), 1);
    let stale = stale_in(dir.path(), "bridged", 1, "1").unwrap();
    assert_eq!((stale.state, stale.question), (State::Idle, false));
    assert_eq!(stale.session_id, "session");
    // Another process's records say nothing of this one.
    assert!(stale_in(dir.path(), "bridged", 1, "2").is_none());
    // The newest record wins: running when it went quiet is never idle.
    let running = Known {
        state: State::Running,
        question: false,
    };
    record(dir.path(), 4_000_001, State::Unknown, Some(running), 2);
    assert_eq!(
        stale_in(dir.path(), "bridged", 1, "1").unwrap().state,
        State::Running
    );
    // Unknown from its start, it knew nothing.
    let never = dir.path().join("never");
    fs::create_dir(&never).unwrap();
    record(&never, 4_000_002, State::Unknown, None, 1);
    assert!(stale_in(&never, "bridged", 1, "1").is_none());
}

#[test]
fn a_stale_mod_whose_work_may_still_run_is_never_read_idle() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let idle = Known {
        state: State::Idle,
        question: false,
    };
    record(dir.path(), 4_000_000, State::Unknown, Some(idle), 1);
    let path = dir.path().join("bridged-native-1-1-4000000-1.json");
    let mut kept: NativeRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    kept.hook.background = serde_json::from_value(serde_json::json!([
        {"id": "sub", "kind": "subagent"}
    ]))
    .unwrap();
    fs::write(&path, serde_json::to_vec(&kept).unwrap()).unwrap();
    assert_eq!(
        stale_in(dir.path(), "bridged", 1, "1").unwrap().state,
        State::Running
    );
    let named = || super::work_in(dir.path(), "bridged", 1, "1");
    assert_eq!(named(), Some(vec!["sub".to_owned()]));
    kept.hook.background[0].kind = vendetta_harness::status::BackgroundKind::Shell;
    fs::write(&path, serde_json::to_vec(&kept).unwrap()).unwrap();
    assert_eq!(named(), None);
    kept.hook.background[0].serving = true;
    fs::write(&path, serde_json::to_vec(&kept).unwrap()).unwrap();
    assert_eq!(named(), Some(Vec::new()));
}

#[test]
fn only_a_harness_with_a_helper_names_native_records() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    record(dir.path(), 4_000_000, State::Unknown, None, 1);
    let path = dir.path().join("bridged-native-1-1-4000000-1.json");
    let hook: NativeRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    // A gone helper's record is native, and not fresh.
    assert_eq!(record_fresh(&path, &hook.hook), Some(false));
    // A harness without a helper keeps no native records; a hook record is none.
    assert_eq!(
        record_fresh(&dir.path().join("fixture-native-1-1-2-1.json"), &hook.hook),
        None
    );
    assert_eq!(
        record_fresh(&dir.path().join("1-session.json"), &hook.hook),
        None
    );
}

#[test]
fn the_worker_says_each_new_helper_failure_once_and_never_an_old_one() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let path = dir.path().join(vendetta_harness::native::FAILURES);
    std::fs::write(&path, "old\n").unwrap();
    let mut read = None;
    // The first read only marks where the file ends.
    assert!(super::new_failures(&path, &mut read).is_empty());
    std::fs::write(&path, "old\nnew one\npartial").unwrap();
    assert_eq!(super::new_failures(&path, &mut read), ["new one"]);
    assert!(super::new_failures(&path, &mut read).is_empty());
    std::fs::write(&path, "old\nnew one\npartial line\n").unwrap();
    assert_eq!(super::new_failures(&path, &mut read), ["partial line"]);
    // Started over: read from its start.
    std::fs::write(&path, "fresh\n").unwrap();
    assert_eq!(super::new_failures(&path, &mut read), ["fresh"]);
}

#[test]
fn only_a_running_helper_says_its_session_keeps_an_older_mod() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let start = vendetta_protocol_rt::process::process_start(std::process::id());
    let mark = |helper: &str| {
        record(dir.path(), 4_000_000, State::Idle, None, 1);
        let gone = dir.path().join("bridged-native-1-1-4000000-1.json");
        let mut told = NativeRecord::read(&gone).unwrap();
        told.outdated = true;
        fs::write(&gone, serde_json::to_vec(&told).unwrap()).unwrap();
        let path = dir.path().join(format!("bridged-native-1-1-{helper}.json"));
        fs::rename(gone, path).unwrap();
        super::outdated_in(dir.path(), "bridged", 1, "1")
    };
    assert!(!mark("4000000-1"));
    assert!(mark(&format!("{}-{start}", std::process::id())));
    assert!(!super::outdated_in(dir.path(), "bridged", 1, "2"));
}
