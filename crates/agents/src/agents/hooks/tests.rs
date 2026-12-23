//! Tests for harness observer hook parsing and state transitions.

use super::*;
use crate::agents::discovery::process_start;
use crate::agents::history::Activity;

#[test]
fn dead_native_bridge_cannot_recover_readiness_from_observer_records() {
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut record = HookRecord {
        provider: "bridged".into(),
        pid: std::process::id(),
        process_start: process_start(std::process::id()),
        shared: false,
        session_id: "native-session".into(),
        state: State::Idle,
        activity: Some(Activity::Completed),
        question_pending: Some(false),
        detail: "bridged-native-idle".into(),
        updated_ms: chrono::Utc::now().timestamp_millis(),
        heartbeat_ms: chrono::Utc::now().timestamp_millis(),
        cwd: String::new(),
        terminal: Vec::new(),
        stale: false,
        background: Vec::new(),
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: None,
        turn: None,
        unseen: None,
        model_moved: None,
        approval_ms: None,
    };
    let native = dir.path().join(format!(
        "bridged-native-{}-{}-{}-0.json",
        record.pid,
        record.process_start,
        u32::MAX
    ));
    fs::write(&native, serde_json::to_vec(&record).unwrap()).unwrap();
    record.updated_ms += 1000;
    record.detail = "Ready for a prompt".into();
    fs::write(
        dir.path().join("observer.json"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    let (loaded, _) = load_from(dir.path(), dir.path(), true);
    let records = &loaded[&record.pid];
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].state, State::Unknown);
    assert_eq!(records[0].session_id, "native-session");
    assert_eq!(records[0].activity, None);
    // Marked stale, with when its Mod last reported.
    assert!(records[0].stale);
    assert_eq!(records[0].heartbeat_ms, record.heartbeat_ms);
    assert!(native.exists());
}

#[test]
fn loading_reclaims_dead_records_but_preserves_live_and_unknown_files() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let live = HookRecord {
        provider: "codex".into(),
        pid: std::process::id(),
        process_start: process_start(std::process::id()),
        shared: false,
        session_id: "fixture".into(),
        state: State::Idle,
        activity: None,
        question_pending: None,
        detail: String::new(),
        updated_ms: 0,
        heartbeat_ms: 0,
        cwd: String::new(),
        terminal: Vec::new(),
        stale: false,
        background: Vec::new(),
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: None,
        turn: None,
        unseen: None,
        model_moved: None,
        approval_ms: None,
    };
    let live_path = dir.path().join("live.json");
    fs::write(&live_path, serde_json::to_vec(&live).unwrap()).unwrap();
    let dead_path = dir.path().join("dead.json");
    let dead = HookRecord {
        pid: u32::MAX,
        ..live
    };
    fs::write(&dead_path, serde_json::to_vec(&dead).unwrap()).unwrap();
    let unknown = dir.path().join("unknown.json");
    fs::write(&unknown, b"{}").unwrap();
    // A command that lists agents leaves an exited agent's record for the
    // worker, which journals it as it clears it.
    let (hooks, observed) = load_from(dir.path(), dir.path(), false);
    assert!(!hooks.contains_key(&u32::MAX));
    assert!(observed.iter().all(|record| record.pid != u32::MAX));
    assert!(dead_path.exists());
    let (hooks, observed) = load_from(dir.path(), dir.path(), true);
    assert_eq!(hooks[&std::process::id()][0].session_id, "fixture");
    assert!(!hooks.contains_key(&u32::MAX));
    assert!(observed.iter().any(|record| record.pid == u32::MAX));
    assert!(!dead_path.exists());
    assert!(live_path.exists());
    assert!(unknown.exists());
}

#[test]
fn a_native_record_a_listing_missed_keeps_its_session() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let pid = std::process::id();
    let start = process_start(pid);
    let record = HookRecord {
        provider: "bridged".into(),
        pid,
        process_start: start.clone(),
        shared: false,
        session_id: "native-session".into(),
        state: State::Idle,
        activity: None,
        question_pending: Some(false),
        detail: "bridged-native-idle".into(),
        updated_ms: chrono::Utc::now().timestamp_millis(),
        heartbeat_ms: chrono::Utc::now().timestamp_millis(),
        cwd: String::new(),
        terminal: Vec::new(),
        stale: false,
        background: Vec::new(),
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: None,
        turn: None,
        unseen: None,
        model_moved: None,
        approval_ms: None,
    };
    let native = dir
        .path()
        .join(format!("bridged-native-{pid}-{start}-{}-0.json", u32::MAX));
    fs::write(&native, serde_json::to_vec(&record).unwrap()).unwrap();
    let mut seen = std::collections::HashSet::new();
    let listed = |paths: Vec<PathBuf>, seen: &mut std::collections::HashSet<PathBuf>| {
        let found = vendetta_base::listing::complete(paths, seen, |_: &std::path::Path| true);
        load_paths(found.into_iter().map(|(path, _)| (path, true)), true).0
    };
    assert_eq!(
        listed(vec![native.clone()], &mut seen)[&pid][0].session_id,
        "native-session"
    );
    // The helper's heartbeat renamed over it while the directory was listed.
    let temporary = native.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec(&record).unwrap()).unwrap();
    fs::rename(&temporary, &native).unwrap();
    let missed = listed(Vec::new(), &mut seen);
    assert_eq!(missed[&pid].len(), 1);
    assert_eq!(missed[&pid][0].session_id, "native-session");
}

#[test]
fn the_history_gets_each_hook_record_once_and_each_later_change() {
    let record = |session: &str, updated_ms: i64| HookRecord {
        provider: "agy".into(),
        pid: 7,
        process_start: "8".into(),
        shared: false,
        session_id: session.into(),
        state: State::Running,
        activity: Some(Activity::Working),
        question_pending: Some(false),
        detail: "Working".into(),
        updated_ms,
        heartbeat_ms: 0,
        cwd: String::new(),
        terminal: Vec::new(),
        stale: false,
        background: Vec::new(),
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: None,
        turn: None,
        unseen: None,
        model_moved: None,
        approval_ms: None,
    };
    let mut journaled = HashMap::new();
    let sessions = |records: Vec<(HookRecord, bool)>| -> Vec<(String, i64, bool)> {
        records
            .into_iter()
            .map(|(record, first)| (record.session_id, record.updated_ms, first))
            .collect()
    };
    assert_eq!(
        sessions(unjournaled(
            &mut journaled,
            vec![record("a", 1), record("b", 1)]
        )),
        [("a".into(), 1, true), ("b".into(), 1, true)]
    );
    assert!(unjournaled(&mut journaled, vec![record("a", 1), record("b", 1)]).is_empty());
    assert_eq!(
        sessions(unjournaled(
            &mut journaled,
            vec![record("a", 2), record("b", 1)]
        )),
        [("a".into(), 2, false)]
    );
}

#[test]
fn a_finished_turn_with_background_work_loads_running_unless_it_serves() {
    use vendetta_harness::status::{Background, BackgroundKind};
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut record = HookRecord {
        provider: "omp".into(),
        pid: std::process::id(),
        process_start: process_start(std::process::id()),
        shared: false,
        session_id: "fixture".into(),
        state: State::Input,
        activity: Some(Activity::Completed),
        question_pending: Some(false),
        detail: "Turn complete · ready for you".into(),
        updated_ms: 1,
        heartbeat_ms: 0,
        cwd: String::new(),
        terminal: Vec::new(),
        stale: false,
        background: vec![Background {
            id: "task-1".into(),
            kind: BackgroundKind::Subagent,
            serving: false,
        }],
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: None,
        turn: None,
        unseen: None,
        model_moved: None,
        approval_ms: None,
    };
    let path = dir.path().join("omp.json");
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let (loaded, _) = load_from(dir.path(), dir.path(), false);
    let shown = &loaded[&record.pid][0];
    assert_eq!(shown.state, State::Running);
    assert_eq!(shown.activity, Some(Activity::Working));
    // Working since its turn ended, for its one job: never a turn's own time.
    assert_eq!(
        (shown.background_since_ms, shown.background_jobs()),
        (Some(1), 1)
    );
    // A shell it started in the background too, unless it serves.
    record.background[0].kind = BackgroundKind::Shell;
    record.updated_ms = 2;
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let (loaded, _) = load_from(dir.path(), dir.path(), false);
    assert_eq!(loaded[&record.pid][0].state, State::Running);
    record.background[0].serving = true;
    record.updated_ms = 3;
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let (loaded, _) = load_from(dir.path(), dir.path(), false);
    assert_eq!(loaded[&record.pid][0].state, State::Input);
    assert_eq!(loaded[&record.pid][0].background_since_ms, None);
    record.background[0].serving = false;
    // Once its jobs end, it is done.
    record.background.clear();
    record.updated_ms = 4;
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let (loaded, _) = load_from(dir.path(), dir.path(), false);
    assert_eq!(loaded[&record.pid][0].state, State::Input);
}

#[test]
fn native_records_are_read_only_from_the_runtime_records_folder() {
    vendetta_layers_testing::serve();
    let state = vendetta_layers_testing::tempdir().unwrap();
    let records = vendetta_layers_testing::tempdir().unwrap();
    let record = HookRecord {
        provider: "bridged".into(),
        pid: std::process::id(),
        process_start: process_start(std::process::id()),
        shared: false,
        session_id: "state-only".into(),
        state: State::Idle,
        activity: Some(Activity::Completed),
        question_pending: Some(false),
        detail: "bridged-native-idle".into(),
        updated_ms: chrono::Utc::now().timestamp_millis(),
        heartbeat_ms: chrono::Utc::now().timestamp_millis(),
        cwd: String::new(),
        terminal: Vec::new(),
        stale: false,
        background: Vec::new(),
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: None,
        turn: None,
        unseen: None,
        model_moved: None,
        approval_ms: None,
    };
    let name = format!(
        "bridged-native-{}-{}-{}-0.json",
        record.pid,
        record.process_start,
        u32::MAX
    );
    fs::write(
        state.path().join(&name),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    let (loaded, _) = load_from(state.path(), records.path(), false);
    assert!(!loaded.contains_key(&record.pid));

    fs::write(
        records.path().join(&name),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    let (loaded, _) = load_from(state.path(), records.path(), false);
    assert_eq!(loaded[&record.pid][0].session_id, "state-only");
}

#[test]
fn a_state_a_helper_left_after_its_record_was_read_stands() {
    use crate::agents::discovery::tests::{environment, idler};
    use vendetta_harness::native::NativeRecord;
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let mut root = idler(dir.path(), Some("bridged-agent")).spawn().unwrap();
    environment(&root);
    let start = process_start(root.id());
    // Its helper is gone: its lifetime matches no process.
    let path = dir.path().join(format!(
        "bridged-native-{}-{start}-{}-0.json",
        root.id(),
        u32::MAX
    ));
    let now = chrono::Utc::now().timestamp_millis();
    let record = |heartbeat_ms: i64, replaced: bool| -> NativeRecord {
        serde_json::from_value(serde_json::json!({
            "provider": "bridged", "pid": root.id(), "process_start": start,
            "session_id": "session", "state": "running", "detail": "bridged-native-running",
            "updated_ms": 1, "heartbeat_ms": heartbeat_ms, "replaced": replaced,
        }))
        .unwrap()
    };
    let write = |record: &NativeRecord| {
        fs::write(&path, serde_json::to_vec(record).unwrap()).unwrap();
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    };
    // Read while the helper ran; replaced, it wrote its last state and ended.
    let read = record(now - 500, false).hook;
    write(&record(now, true));
    let (left, fresh) = judged(&path, read.clone());
    // One that ended with no such word is gone.
    write(&record(now, false));
    let (_, crashed) = judged(&path, read);
    // One that ended but is not reaped yet handed over just the same.
    let mut helper = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let ended = dir.path().join(format!(
        "bridged-native-{}-{start}-{}-{}.json",
        root.id(),
        helper.id(),
        process_start(helper.id())
    ));
    helper.kill().unwrap();
    while !vendetta_protocol_rt::process::zombie(helper.id()) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    write(&record(now, true));
    fs::rename(&path, &ended).unwrap();
    let unreaped = crate::agents::native::record_fresh(&ended, &record(now, true).hook);
    helper.wait().unwrap();
    root.kill().unwrap();
    root.wait().unwrap();
    assert_eq!(unreaped, Some(true));
    assert_eq!(
        (left.state, left.heartbeat_ms, fresh),
        (State::Running, now, Some(true))
    );
    assert_eq!(crashed, Some(false));
}
