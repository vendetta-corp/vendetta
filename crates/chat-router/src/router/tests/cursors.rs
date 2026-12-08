//! A cursor advance, or a running turn's receipt, write the small cursors
//! file, never the whole state file; any other change writes the state file.

use super::*;

fn file(path: &Path) -> (Vec<u8>, u64) {
    (fs::read(path).unwrap(), fs::metadata(path).unwrap().ino())
}

#[test]
fn a_cursor_advance_writes_bytes_not_the_state_file() {
    let (_directory, _harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.persist().unwrap();
    let path = router.store.path.clone();
    let cursors = router.store.cursors_path();
    let before = file(&path);

    router.state.topics[0].cursor = Some("moved-once".into());
    router.persist().unwrap();
    router.state.topics[0].cursor = Some("moved-twice".into());
    router.persist().unwrap();
    assert_eq!(file(&path), before, "the state file was rewritten");
    let small = fs::read(&cursors).unwrap();
    assert!(small.len() < 1024, "{} bytes", small.len());
    let (_, reopened) = StateFile::open(path.clone()).unwrap();
    assert_eq!(
        reopened.unwrap().topics[0].cursor.as_deref(),
        Some("moved-twice")
    );

    // A running turn's receipt and reply support go to the small file too,
    // beside the cursors, and the state file stays as it was.
    router.state.topics[0].running = Some(RunningMessage {
        process_key: router.state.topics[0].process_key.clone(),
        turn_id: Some("turn".into()),
        message_id: Some("m1".into()),
        additional_message_ids: Vec::new(),
        uncertain: true,
    });
    router.state.topics[0].supported = Some(true);
    router.persist().unwrap();
    assert_eq!(file(&path), before, "the state file was rewritten");
    let side = fs::read(&cursors).unwrap();
    assert!(side.len() < 4 * 1024, "{} bytes", side.len());
    let (_, reopened) = StateFile::open(path.clone()).unwrap();
    let reopened = reopened.unwrap();
    assert!(
        reopened.topics[0]
            .running
            .as_ref()
            .is_some_and(|running| running.uncertain)
    );
    assert_eq!(reopened.topics[0].supported, Some(true));
    assert_eq!(reopened.topics[0].cursor.as_deref(), Some("moved-twice"));

    // Any other change of a topic writes the state file, which other readers
    // take bindings and marks from.
    router.state.topics[0].pending = Some(Pending::Blocked);
    router.persist().unwrap();
    assert_ne!(file(&path).0, before.0);
    let before = file(&path);
    let side = fs::read(&cursors).unwrap();
    let raw: Value = serde_json::from_slice(&before.0).unwrap();
    assert_eq!(raw["topics"][0]["running"]["uncertain"], true);
    let (_, reopened) = StateFile::open(path.clone()).unwrap();
    assert!(matches!(
        reopened.unwrap().topics[0].pending,
        Some(Pending::Blocked)
    ));

    // Anything beside the topics reaches the state file, the topics with it,
    // and the small file of the earlier write no longer applies.
    router.state.offset = Some(router.state.offset.unwrap_or(0) + 1);
    router.persist().unwrap();
    assert_ne!(file(&path).0, before.0);
    assert_eq!(fs::read(&cursors).unwrap(), side);
    let written = file(&path);
    let (_, reopened) = StateFile::open(path.clone()).unwrap();
    let reopened = reopened.unwrap();
    assert!(matches!(reopened.topics[0].pending, Some(Pending::Blocked)));
    assert_eq!(reopened.topics[0].cursor.as_deref(), Some("moved-twice"));
    router.state.topics[0].cursor = Some("after-the-write".into());
    router.persist().unwrap();
    assert_eq!(file(&path), written);
    let (_, reopened) = StateFile::open(path).unwrap();
    assert_eq!(
        reopened.unwrap().topics[0].cursor.as_deref(),
        Some("after-the-write")
    );
}

#[test]
fn a_cursor_past_the_small_file_s_bound_writes_the_state_file() {
    let (_directory, _harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.persist().unwrap();
    let path = router.store.path.clone();
    let before = file(&path);
    router.state.topics[0].cursor = Some("c".repeat(80 * 1024));
    router.persist().unwrap();
    assert_ne!(file(&path).0, before.0);
    let (_, reopened) = StateFile::open(path).unwrap();
    assert_eq!(
        reopened.unwrap().topics[0].cursor.as_ref().map(String::len),
        Some(80 * 1024)
    );
}

#[test]
fn a_save_that_changes_nothing_writes_nothing() {
    let (_directory, _harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.persist().unwrap();
    let path = router.store.path.clone();
    let before = file(&path);
    router.persist().unwrap();
    router.tick().unwrap();
    assert_eq!(file(&path), before);
}

#[test]
fn a_running_turn_s_progress_edits_leave_the_state_file() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.configure_progress(vendetta_protocol::ProgressContent {
        commentary: true,
        reasoning: false,
        tool_calls: false,
        separate_responses: false,
    });
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("running");
    let path = router.store.path.clone();
    let mut before = None;
    for number in 1..=5 {
        harness.lock().commentary.push_back(json!({
            "supported":true,"cursor":format!("progress-{number}"),
            "turn_id":"user","text":format!("\n\nComment {number}"),"reset":false,
        }));
        allow_progress_edit(&mut router);
        router.tick().unwrap();
        router.persist().unwrap();
        // The first sends the running message; each later one edits it.
        match &before {
            None => before = Some(file(&path)),
            Some(before) => {
                assert_eq!(&file(&path), before, "edit {number} rewrote the state file")
            }
        }
    }
    assert_eq!(harness.lock().edits.len(), 4);
    let (_, reopened) = StateFile::open(path).unwrap();
    assert!(reopened.unwrap().topics[0].running.is_some());
}

#[test]
fn a_deleted_topic_keeps_no_cursor_or_final_from_its_load_on() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.persist().unwrap();
    let path = router.store.path.clone();
    // As a build before this one left a deleted topic.
    let mut raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    raw["topics"][0]["deleted"] = json!(true);
    raw["topics"][0]["closed"] = json!(true);
    raw["topics"][0]["cursor"] = json!("c".repeat(4096));
    fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
    let (_, state) = StateFile::open(path).unwrap();
    let state = state
        .unwrap()
        .repaired(&FakeTransport(harness.clone()))
        .unwrap();
    assert!(state.topics[0].deleted && state.topics[0].cursor.is_none());
}
