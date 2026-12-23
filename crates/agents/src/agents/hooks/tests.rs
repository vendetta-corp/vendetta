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
        events: Vec::new(),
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
        events: Vec::new(),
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
        events: Vec::new(),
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
    vendetta_layers_testing::serve();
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
        events: Vec::new(),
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
    // A terminal that journals itself is its history's only writer.
    let mut own = record("c", 1);
    own.provider = vendetta_layers_testing::SELF_SHOWN.into();
    assert!(unjournaled(&mut journaled, vec![own]).is_empty());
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
            pid: None,
        }],
        limit_resets_ms: None,
        auth_failed: None,
        background_since_ms: None,
        policy_wait: false,
        permission_mode: None,
        turn: None,
        unseen: None,
        model_moved: None,
        events: Vec::new(),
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
        events: Vec::new(),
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
fn a_background_shell_with_its_process_is_work_until_it_serves() {
    let _instance = vendetta_instance::Instance::new("judged-shells").enter();
    let shell = |id: &str, kind, pid| Background {
        id: id.into(),
        kind,
        serving: false,
        pid,
    };
    let own = Some(std::process::id());
    // A test run beside this one may listen in this process too: only that
    // this listener makes it a server is told here.
    let _listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut work = [
        shell("server", BackgroundKind::Shell, own),
        shell("task", BackgroundKind::Task, own),
        shell("unknown", BackgroundKind::Shell, None),
    ];
    let start = Instant::now();
    let mut read = |after: u64| {
        judge_at(&mut work, start + Duration::from_millis(after));
        work.iter().map(|work| work.serving).collect::<Vec<_>>()
    };
    assert_eq!(read(0), [false; 3]);
    assert_eq!(read(4_000), [false; 3]);
    assert_eq!(read(5_000), [true, false, false]);

    // Kept for the next one asked, as a record read again or an entry is.
    let mut again = [shell("server", BackgroundKind::Shell, own)];
    judge_at(&mut again, start + Duration::from_millis(5_100));
    assert!(again[0].serving);
    // A minute unasked, it is judged anew.
    let mut later = [shell("server", BackgroundKind::Shell, own)];
    judge_at(&mut later, start + Duration::from_secs(70));
    assert!(!later[0].serving);
}
