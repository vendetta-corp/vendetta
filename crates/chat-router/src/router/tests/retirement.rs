//! Offline retirement of uncertain operations (`recovery list`/`retire`) without replay.

use super::*;

const CHECKPOINT: &str = "messaging-telegram-account-owner.json";

fn checkpoint(router: &Router, directory: &TempDir) -> PathBuf {
    let path = directory.path().join(CHECKPOINT);
    let (mut store, _) = StateFile::open(path.clone()).unwrap();
    let mut state: State =
        serde_json::from_value(serde_json::to_value(&router.state).unwrap()).unwrap();
    store.save(&mut state).unwrap();
    path
}

fn selected(directory: &TempDir, kind: &str) -> (String, String) {
    let inspection = recovery::inspect(directory.path()).unwrap().remove(0);
    let operation = inspection
        .operations
        .iter()
        .find(|op| op.kind == kind)
        .unwrap();
    assert!(operation.retire_supported);
    (inspection.revision, operation.operation.clone())
}

fn retire(directory: &TempDir, kind: &str) {
    let (revision, operation) = selected(directory, kind);
    recovery::retire(directory.path(), CHECKPOINT, &revision, &operation).unwrap();
}

#[test]
fn resume_retirement_preserves_full_state_and_all_other_fences() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.offset = Some(100);
    router.state.topics[0].pending = Some(Pending::Resume {
        sequence: 11,
        previous_process: router.state.topics[0].process_key.clone(),
    });
    router.state.topics[0].retired_input = Some(RetiredInput {
        process_key: "older-process".into(),
        sequence: 4,
    });
    let mut other: Topic =
        serde_json::from_value(serde_json::to_value(&router.state.topics[0]).unwrap()).unwrap();
    other.conversation_key = "other-conversation".into();
    other.process_key = "other-process".into();
    other.destination = Some(destination(Some("other")));
    other.pending = Some(Pending::Blocked);
    router.state.topics.push(other);
    router.state.update = Some(UpdateClaim {
        sequence: 90,
        destination: destination(Some("other")),
    });
    router.state.history.push(HistoryCursor {
        destination: router.state.topics[0].destination.clone().unwrap(),
        message_id: 101,
    });
    let path = checkpoint(&router, &directory);
    let before: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let calls = harness.lock().calls.clone();
    let creates = harness.lock().creates;
    let sends = harness.lock().send_attempts;
    retire(&directory, "resume");
    assert_eq!(harness.lock().calls, calls);
    assert_eq!(harness.lock().creates, creates);
    assert_eq!(harness.lock().send_attempts, sends);
    assert!(harness.lock().deleted_topics.is_empty());
    let mut after: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let receipts = after["topics"][0]
        .as_object_mut()
        .unwrap()
        .remove("retired_operations")
        .unwrap();
    assert_eq!(receipts.as_array().unwrap().len(), 1);
    let receipt = &receipts[0];
    assert_eq!(receipt["pending"], before["topics"][0]["pending"]);
    assert_eq!(receipt["process_key"], before["topics"][0]["process_key"]);
    assert_eq!(receipt["destination"], before["topics"][0]["destination"]);
    assert_eq!(receipt["consumed_offset"], 100);
    assert_eq!(receipt["disposition"], "without_replay");
    assert!(receipt["retired_at_ms"].as_i64().unwrap() > 0);
    assert!(after["topics"][0]["pending"].is_null());
    after["topics"][0]["pending"] = before["topics"][0]["pending"].clone();
    // Each write of the file is the next generation.
    after["generation"] = before["generation"].clone();
    assert_eq!(after, before);
}

#[test]
fn retired_resume_reopens_without_old_prompt_and_accepts_only_new_input() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    router.state.offset = Some(12);
    router.state.topics[0].pending = Some(Pending::Resume {
        sequence: 11,
        previous_process: router.state.topics[0].process_key.clone(),
    });
    router.state.history.push(HistoryCursor {
        destination: destination.clone(),
        message_id: 101,
    });
    let mut blocked: Topic =
        serde_json::from_value(serde_json::to_value(&router.state.topics[0]).unwrap()).unwrap();
    blocked.conversation_key = "blocked-conversation".into();
    blocked.process_key = "blocked-process".into();
    blocked.destination = Some(super::destination(Some("blocked")));
    blocked.pending = Some(Pending::Blocked);
    router.state.topics.push(blocked);
    let path = checkpoint(&router, &directory);
    prepare_dead_resume(&harness);
    drop(router);
    retire(&directory, "resume");
    let receipt: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    harness.lock().rich_updates = vec![
        historical_update(11, destination.clone(), 101, "lost original prompt"),
        historical_update(12, destination.clone(), 101, "lost original prompt"),
    ];
    let mut router = open(
        path.clone(),
        harness.clone(),
        false,
        Arc::new(AtomicBool::new(false)),
    );
    assert!(router.tick().is_err()); // The unrelated topic remains fenced.
    assert!(mutations(&harness).is_empty());
    assert!(resume_calls(&harness).is_empty());
    harness.lock().rich_updates.push(historical_update(
        13,
        destination,
        102,
        "new authorized input",
    ));
    assert!(router.tick().is_err());
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["text"], "new authorized input");
    assert_eq!(resume_calls(&harness).len(), 1);
    harness.lock().rich_updates.push(historical_update(
        14,
        super::destination(Some("blocked")),
        201,
        "must remain blocked",
    ));
    assert!(router.tick().is_err());
    assert_eq!(mutations(&harness), calls);
    assert!(matches!(
        router.state.topics[1].pending,
        Some(Pending::Blocked)
    ));
    let state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        state["topics"][0]["retired_operations"],
        receipt["topics"][0]["retired_operations"]
    );
    assert!(
        !fs::read_to_string(path)
            .unwrap()
            .contains("lost original prompt")
    );
}

#[test]
fn later_resume_retirement_appends_receipts_and_capacity_never_evicts() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.offset = Some(12);
    router.state.topics[0].pending = Some(Pending::Resume {
        sequence: 11,
        previous_process: router.state.topics[0].process_key.clone(),
    });
    router.state.topics[0].retired_input = Some(RetiredInput {
        process_key: "earlier-input-process".into(),
        sequence: 4,
    });
    let path = checkpoint(&router, &directory);
    drop(router);
    retire(&directory, "resume");
    let first: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let first_inspection = recovery::inspect(directory.path()).unwrap().remove(0);
    let (mut store, state) = StateFile::open(path.clone()).unwrap();
    let mut state = state.unwrap();
    state.offset = Some(22);
    state.topics[0].pending = Some(Pending::Resume {
        sequence: 21,
        previous_process: state.topics[0].process_key.clone(),
    });
    store.save(&mut state).unwrap();
    let before = fs::read(&path).unwrap();
    let (revision, operation) = selected(&directory, "resume");
    assert!(
        recovery::retire(
            directory.path(),
            CHECKPOINT,
            &first_inspection.revision,
            &operation
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    recovery::retire(directory.path(), CHECKPOINT, &revision, &operation).unwrap();
    let second: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let receipts = second["topics"][0]["retired_operations"]
        .as_array()
        .unwrap();
    assert_eq!(receipts.len(), 2);
    assert_eq!(receipts[0], first["topics"][0]["retired_operations"][0]);
    assert_eq!(receipts[0]["consumed_offset"], 12);
    assert_eq!(receipts[1]["consumed_offset"], 22);
    assert_eq!(receipts[1]["pending"]["sequence"], 21);
    assert_eq!(
        second["topics"][0]["retired_input"],
        first["topics"][0]["retired_input"]
    );
    assert_eq!(second["topics"][0]["cursor"], first["topics"][0]["cursor"]);
    assert_eq!(second["offset"], 22);
    assert!(mutations(&harness).is_empty());
    assert!(resume_calls(&harness).is_empty());

    let mut full = second.clone();
    for index in 2..64 {
        let mut receipt = receipts[1].clone();
        receipt["pending"]["sequence"] = json!(20 + index);
        receipt["consumed_offset"] = json!(21 + index);
        full["topics"][0]["retired_operations"]
            .as_array_mut()
            .unwrap()
            .push(receipt);
    }
    full["offset"] = json!(85);
    full["topics"][0]["pending"] = json!({
        "kind":"resume", "sequence":84,
        "previous_process":full["topics"][0]["process_key"],
    });
    let (mut store, _) = StateFile::open(path.clone()).unwrap();
    store
        .save(&mut serde_json::from_value(full).unwrap())
        .unwrap();
    let before = fs::read(&path).unwrap();
    let inspection = recovery::inspect(directory.path()).unwrap().remove(0);
    assert!(!inspection.operations[0].retire_supported);
    assert!(
        recovery::retire(
            directory.path(),
            CHECKPOINT,
            &inspection.revision,
            &inspection.operations[0].operation
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn retired_create_is_quarantined_across_restart_and_rediscovery() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    harness.lock().fail_create = true;
    assert!(router.tick().is_err());
    let path = checkpoint(&router, &directory);
    drop(router);
    let calls = harness.lock().calls.clone();
    retire(&directory, "create");
    assert_eq!(harness.lock().calls, calls);
    assert_eq!(harness.lock().creates, 1);
    harness.lock().fail_create = false;
    for absent in [false, true, false] {
        let mut router = open(
            path.clone(),
            harness.clone(),
            false,
            Arc::new(AtomicBool::new(false)),
        );
        let agents = if absent {
            Vec::new()
        } else {
            vec![agent("idle")]
        };
        harness.lock().agents = agents;
        router.tick().unwrap();
        assert_eq!(router.state.topics.len(), 1);
        assert!(recovery::quarantined_create(&router.state.topics[0]));
        assert!(!router.state.topics[0].deleted);
        assert!(router.state.topics[0].destination.is_none());
        assert_eq!(harness.lock().creates, 1);
        assert!(mutations(&harness).is_empty());
        assert!(harness.lock().deleted_topics.is_empty());
    }
    let (_, state) = StateFile::open(path).unwrap();
    let state = state.unwrap();
    let mut invalid = serde_json::to_value(&state).unwrap();
    for field in ["superseded", "closed", "deleted", "question_pending"] {
        let old = invalid["topics"][0][field].clone();
        invalid["topics"][0][field] = json!(field != "superseded");
        let candidate: State = serde_json::from_value(invalid.clone()).unwrap();
        assert!(
            candidate
                .validate_scope("telegram", "account", "owner", false, false, None)
                .is_err()
        );
        invalid["topics"][0][field] = old;
    }
}

#[test]
fn create_quarantine_never_merges_a_discovered_session_identity() {
    for provisional in [false, true] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        harness.lock().fail_create = true;
        assert!(router.tick().is_err());
        if provisional {
            router.state.topics[0].session_known = false;
            router.state.topics[0].conversation_key = router.state.topics[0].process_key.clone();
        }
        let path = checkpoint(&router, &directory);
        drop(router);
        retire(&directory, "create");
        let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut discovered = agent("idle");
        discovered["conversation_key"] = json!("different-known-conversation");
        discovered["session_id"] = json!("different-session");
        harness.lock().agents = vec![discovered];
        harness.lock().fail_create = false;
        let mut router = open(
            path,
            harness.clone(),
            false,
            Arc::new(AtomicBool::new(false)),
        );
        router.tick().unwrap();
        assert_eq!(
            serde_json::to_value(&router.state.topics[0]).unwrap(),
            original["topics"][0],
        );
        // An exact known tombstone does not claim unrelated sessions
        // sharing a process. A provisional tombstone cannot safely
        // distinguish its now-known session, so keeps that process fenced.
        assert_eq!(router.state.topics.len(), if provisional { 1 } else { 2 });
        assert_eq!(harness.lock().creates, if provisional { 1 } else { 2 });
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn recovery_rejects_stale_unsupported_claims_paths_and_corruption_atomically() {
    let (directory, _harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.offset = Some(12);
    router.state.topics[0].pending = Some(Pending::Resume {
        sequence: 11,
        previous_process: router.state.topics[0].process_key.clone(),
    });
    let path = checkpoint(&router, &directory);
    let (revision, operation) = selected(&directory, "resume");
    let original = fs::read(&path).unwrap();
    for (name, rev, op) in [
        (
            "../messaging-telegram-account-owner.json",
            revision.as_str(),
            operation.as_str(),
        ),
        (CHECKPOINT, "stale", operation.as_str()),
        (CHECKPOINT, revision.as_str(), "wrong-operation"),
    ] {
        assert!(recovery::retire(directory.path(), name, rev, op).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    let base: Value = serde_json::from_slice(&original).unwrap();
    for invalid in [
        "scope",
        "offset",
        "process",
        "claim",
        "unsupported",
        "corrupt",
    ] {
        let mut state = base.clone();
        match invalid {
            "scope" => state["owner"] = json!("someone-else"),
            "offset" => state["offset"] = json!(11),
            "process" => state["topics"][0]["pending"]["previous_process"] = json!("other"),
            "claim" => {
                state["update"] = json!({
                    "sequence":11, "destination":state["topics"][0]["destination"],
                })
            }
            "unsupported" => {
                state["topics"][0]["pending"] = json!({"kind":"reply","message_id":"m","chunk":0})
            }
            _ => state["topics"][0]["unexpected"] = json!(true),
        }
        let raw = serde_json::to_vec(&state).unwrap();
        fs::write(&path, &raw).unwrap();
        if let Ok(mut inspected) = recovery::inspect(directory.path()) {
            let inspection = inspected.remove(0);
            assert!(!inspection.operations[0].retire_supported);
            assert!(
                recovery::retire(
                    directory.path(),
                    CHECKPOINT,
                    &inspection.revision,
                    &inspection.operations[0].operation
                )
                .is_err()
            );
        }
        assert!(recovery::retire(directory.path(), CHECKPOINT, &revision, &operation).is_err());
        assert_eq!(fs::read(&path).unwrap(), raw);
    }
    fs::write(&path, &original).unwrap();
    retire(&directory, "resume");
    let retired = fs::read(&path).unwrap();
    assert!(recovery::retire(directory.path(), CHECKPOINT, &revision, &operation).is_err());
    assert_eq!(fs::read(&path).unwrap(), retired);
    for (field, value) in [
        ("disposition", json!("replay")),
        ("consumed_offset", json!(100)),
        (
            "pending",
            json!({"kind":"reply", "message_id":"m", "chunk":0}),
        ),
        (
            "pending",
            json!({"kind":"resume", "sequence":12, "previous_process":"process-a"}),
        ),
    ] {
        let mut invalid: Value = serde_json::from_slice(&retired).unwrap();
        invalid["topics"][0]["retired_operations"][0][field] = value;
        let raw = serde_json::to_vec(&invalid).unwrap();
        fs::write(&path, &raw).unwrap();
        assert!(recovery::inspect(directory.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), raw);
    }
    let mut state: Value = serde_json::from_slice(&retired).unwrap();
    state["topics"][0]["pending"] = base["topics"][0]["pending"].clone();
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    assert!(!recovery::inspect(directory.path()).unwrap()[0].operations[0].retire_supported);
    fs::remove_file(&path).unwrap();
    let target = directory.path().join("private-target");
    fs::write(&target, &original).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(recovery::inspect(directory.path()).is_err());
    assert!(recovery::retire(directory.path(), CHECKPOINT, &revision, &operation).is_err());
    assert_eq!(fs::read(target).unwrap(), original);
}
