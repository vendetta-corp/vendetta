use super::*;
use crate::agents::discovery::process_start;
use crate::agents::providers::registry::Harness;
use crate::chooser::history::Activity;
use serde_json::json;
use vendetta_provider::{HookSettings, install::merge};

fn harness(id: &str) -> &'static Harness {
    registry::get(id).unwrap()
}

fn settings(id: &str) -> HookSettings {
    harness(id).plugin.hook_settings().unwrap()
}

#[test]
fn dead_native_bridge_cannot_recover_readiness_from_observer_records() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut record = HookRecord {
        provider: "claude".into(),
        pid: std::process::id(),
        process_start: process_start(std::process::id()),
        session_id: "native-session".into(),
        state: State::Idle,
        activity: Some(Activity::Completed),
        question_pending: Some(false),
        detail: "claude-native-idle".into(),
        updated_ms: chrono::Utc::now().timestamp_millis(),
        heartbeat_ms: chrono::Utc::now().timestamp_millis(),
        stale: false,
    };
    let native = dir.path().join(format!(
        "claude-native-{}-{}-{}-0.json",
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
    let (loaded, _) = load_from(dir.path());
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
    let dir = crate::test_support::tempdir().unwrap();
    let live = HookRecord {
        provider: "codex".into(),
        pid: std::process::id(),
        process_start: process_start(std::process::id()),
        session_id: "fixture".into(),
        state: State::Idle,
        activity: None,
        question_pending: None,
        detail: String::new(),
        updated_ms: 0,
        heartbeat_ms: 0,
        stale: false,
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
    let (hooks, _) = load_from(dir.path());
    assert_eq!(hooks[&std::process::id()][0].session_id, "fixture");
    assert!(!hooks.contains_key(&u32::MAX));
    assert!(!dead_path.exists());
    assert!(live_path.exists());
    assert!(unknown.exists());
}

#[test]
fn merge_preserves_existing_hooks_and_is_idempotent() {
    let existing =
        json!({"matcher":"Bash","hooks":[{"command":"existing-observer","type":"command"}]});
    let mut value = json!({"description":"mine","hooks":{"PreToolUse":[existing.clone()]}});
    assert!(merge(&mut value, "/tmp/it's here/vendetta", &settings("codex")).unwrap());
    assert_eq!(value["hooks"]["PreToolUse"][0], existing);
    assert_eq!(value["description"], "mine");
    assert!(!merge(&mut value, "/tmp/it's here/vendetta", &settings("codex")).unwrap());
}
#[test]
fn installed_codex_hooks_name_their_harness() {
    let mut value = json!({});
    assert!(merge(&mut value, "/opt/vendetta", &settings("codex")).unwrap());
    for event in value["hooks"].as_object().unwrap().values() {
        let command = event[0]["hooks"][0]["command"].as_str().unwrap();
        assert_eq!(command, "'/opt/vendetta' hook --provider codex");
    }
}

#[test]
fn a_reinstall_replaces_this_executables_earlier_hook_and_keeps_others() {
    let earlier =
        |command: &str| json!({"hooks":[{"type":"command","command":command,"timeout":3}]});
    let mine = "'/opt/vendetta' hook";
    let other = "'/elsewhere/vendetta' hook";
    let mut value = json!({"hooks":{"Stop":[earlier(mine), earlier(other)]}});
    assert!(merge(&mut value, "/opt/vendetta", &settings("codex")).unwrap());
    let commands: Vec<_> = value["hooks"]["Stop"]
        .as_array()
        .unwrap()
        .iter()
        .map(|group| group["hooks"][0]["command"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(commands, [other, "'/opt/vendetta' hook --provider codex"]);
    assert!(!merge(&mut value, "/opt/vendetta", &settings("codex")).unwrap());
}
#[test]
fn a_native_record_a_listing_missed_keeps_its_session() {
    let dir = crate::test_support::tempdir().unwrap();
    let pid = std::process::id();
    let start = process_start(pid);
    let record = HookRecord {
        provider: "claude".into(),
        pid,
        process_start: start.clone(),
        session_id: "native-session".into(),
        state: State::Idle,
        activity: None,
        question_pending: Some(false),
        detail: "claude-native-idle".into(),
        updated_ms: chrono::Utc::now().timestamp_millis(),
        heartbeat_ms: chrono::Utc::now().timestamp_millis(),
        stale: false,
    };
    let native = dir
        .path()
        .join(format!("claude-native-{pid}-{start}-{}-0.json", u32::MAX));
    fs::write(&native, serde_json::to_vec(&record).unwrap()).unwrap();
    let mut seen = std::collections::HashSet::new();
    let listed = |paths: Vec<PathBuf>, seen: &mut std::collections::HashSet<PathBuf>| {
        let found = crate::listing::complete(paths, seen, |_: &std::path::Path| true);
        load_paths(found.into_iter().map(|(path, _)| path)).0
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
        provider: "gemini".into(),
        pid: 7,
        process_start: "8".into(),
        session_id: session.into(),
        state: State::Running,
        activity: Some(Activity::Working),
        question_pending: Some(false),
        detail: "Working".into(),
        updated_ms,
        heartbeat_ms: 0,
        stale: false,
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
