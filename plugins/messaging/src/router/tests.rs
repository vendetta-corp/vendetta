use super::*;
use parking_lot::Mutex;
use std::os::unix::fs::PermissionsExt;
use tempfile::TempDir;
include!("../idle_timeout_tests.rs");
include!("../delivery_timeout_tests.rs");

mod recovery_tests {
    use super::*;

    const CHECKPOINT: &str = "messaging-telegram-account-owner.json";

    fn checkpoint(router: &Router, directory: &TempDir) -> PathBuf {
        let path = directory.path().join(CHECKPOINT);
        let (mut store, _) = StateFile::open(path.clone()).unwrap();
        store.save(&router.state).unwrap();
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
            "",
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
        store.save(&state).unwrap();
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
        store.save(&serde_json::from_value(full).unwrap()).unwrap();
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
                "",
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
                    .validate_scope("telegram", "account", "owner", false, None)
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
                router.state.topics[0].conversation_key =
                    router.state.topics[0].process_key.clone();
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
            let mut router = open(path, harness.clone(), "", Arc::new(AtomicBool::new(false)));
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
                    state["topics"][0]["pending"] =
                        json!({"kind":"reply","message_id":"m","chunk":0})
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
}

fn hub_snapshot(generation: &str, count: usize) -> Value {
    json!({"generation":generation,"complete":true,"errors":[],"timezone":"Europe/Athens",
            "as_of":"2026-10-01T12:00:00Z","tasks":
            (0..count).map(|index| json!({"id":format!("task-{index:04}"),
                "title":format!("Private task {index}: **literal** {}", "x".repeat(160)),
                "status":"pending","priority":"normal","project_ids":[]})).collect::<Vec<_>>()})
}

fn enable_hub(directory: &TempDir, harness: &Arc<Mutex<Harness>>, router: &mut Router) {
    harness.lock().hub_snapshot_path = Some(directory.path().join("snapshot.json"));
    router.master_project = "project".into();
    harness
        .lock()
        .services
        .push(json!({"name": "tasks", "plugin": "hub", "methods": []}));
    router.discover().unwrap();
}

#[test]
#[ignore = "requires an owned loopback Bot API and synthetic snapshot fixture"]
fn personal_telegram_projection_send_smoke() {
    use super::super::Transport;
    let endpoint = std::env::var("MUXSCOPE_HUB_PREVIEW_ENDPOINT").unwrap();
    let path = std::env::var("MUXSCOPE_HUB_PREVIEW_SNAPSHOT").unwrap();
    let snapshot = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let projection = personal_projection(Ok(snapshot));
    let settings = super::super::TelegramSettings {
        owner_id: 42,
        token: muxscope_credentials::TokenSource::Env {
            env: "UNUSED_SYNTHETIC_HUB_TOKEN".into(),
        },
    };
    let mut transport = super::super::telegram::Telegram::connect_for_test(
        &settings,
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        &endpoint,
        &format!("123:{}", "x".repeat(35)),
    )
    .unwrap();
    let parts = transport.render_styled(&projection).unwrap();
    let joined: String = parts
        .iter()
        .map(|part| part.payload["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        joined, projection.text,
        "Chunking must preserve the complete task list"
    );
    let mut receipts = Vec::new();
    let destination = Destination {
        channel: "42".into(),
        thread: Some("7".into()),
        group: None,
    };
    for part in &parts {
        let text = part.payload["text"].as_str().unwrap();
        assert!(text.encode_utf16().count() <= 4000);
        assert!(part.payload.get("parse_mode").is_none());
        for entity in part.payload["entities"].as_array().unwrap() {
            let end = entity["offset"].as_u64().unwrap() + entity["length"].as_u64().unwrap();
            assert!(end <= text.encode_utf16().count() as u64);
        }
        receipts.push(transport.send_tracked(&destination, part).unwrap());
    }
    println!(
        "HUB_PREVIEW {}",
        json!({"text":projection.text,"receipts":receipts})
    );
}

#[test]
fn personal_projection_is_complete_sorted_and_never_an_empty_error() {
    let mut snapshot = hub_snapshot("g1", 600);
    snapshot["tasks"].as_array_mut().unwrap().reverse();
    snapshot["tasks"].as_array_mut().unwrap().push(
            json!({"id":"finished","title":"Completed secret","status":"done","priority":"normal","project_ids":[]}));
    let projection = personal_projection(Ok(snapshot));
    assert_eq!(projection.text.matches("Private task ").count(), 600);
    assert!(
        projection.text.find("Private task 0:").unwrap()
            < projection.text.find("Private task 599:").unwrap()
    );
    assert!(!projection.text.contains("Completed secret"));
    for mut invalid in [
        json!({"generation":"g","complete":false,"errors":[],"tasks":[]}),
        json!({"generation":"g","complete":true,"errors":["unreadable"],"tasks":[]}),
        json!({"generation":"g","complete":true,"errors":[]}),
        json!({"generation":"g","complete":true,"errors":[],"tasks":[{"id":"a"}]}),
    ] {
        invalid["timezone"] = json!("Europe/Athens");
        invalid["as_of"] = json!("2026-10-01T12:00:00Z");
        let projection = personal_projection(Ok(invalid));
        assert!(projection.text.contains("unavailable"));
    }
    assert!(
        personal_projection(Err(anyhow::anyhow!("private path")))
            .text
            .contains("unavailable")
    );
    assert!(
        !personal_projection(Err(anyhow::anyhow!("private path")))
            .text
            .contains("private path")
    );
    let empty = personal_projection(Ok(hub_snapshot("empty", 0))).text;
    assert!(!empty.contains("unavailable"));
    assert!(!empty.contains("\n- "));
}

#[test]
fn personal_projection_sparse_tasks_hide_machine_data_and_descriptions() {
    let mut snapshot = hub_snapshot("hidden-generation", 0);
    snapshot["tasks"] = json!([
        {"id":"hidden-task-a","title":"  Buy\ncoffee  ","status":"open",
         "description":"Hidden full description","raw_text":"Hidden raw capture"},
        {"id":"hidden-task-b","title":"Book a checkup","status":"pending",
         "priority":null,"project_ids":null,"deadline":null,"scheduled":null,
         "snoozed_until":"","next_reminder":null},
        {"id":"hidden-task-c","title":"Pick up parcel","status":"open",
         "priority":"normal","project_ids":[]}
    ]);
    let text = personal_projection(Ok(snapshot)).text;
    assert_eq!(
        text.lines()
            .filter(|line| line.starts_with("- "))
            .collect::<Vec<_>>(),
        ["- Buy coffee", "- Book a checkup", "- Pick up parcel"]
    );
    assert_eq!(
        text.lines().count(),
        4,
        "Sparse tasks need no metadata rows"
    );
    for hidden in [
        "hidden-",
        "Europe/",
        "snapshot",
        "normal",
        "none",
        "null",
        "Hidden full",
        "Hidden raw",
        "Due ",
        "Starts ",
        "Snoozed",
        "Remind",
        "Priority",
        "Projects",
    ] {
        assert!(!text.contains(hidden), "Leaked {hidden}");
    }
}

#[test]
fn personal_projection_preserves_dates_priorities_and_actionable_order() {
    let mut snapshot = hub_snapshot("temporal", 6);
    snapshot["project_names"] = json!({"project-home-uuid":"Home", "project-health-uuid":"Health"});
    let tasks = snapshot["tasks"].as_array_mut().unwrap();
    tasks[0]["priority"] = json!("low");
    tasks[0]["created_at"] = json!("2020-01-01T00:00:00Z");
    tasks[1]["deadline"] = json!({"instant":"2026-10-01T11:59:00Z",
            "local":"2026-10-01T14:59:00+03:00","zone":"Europe/Athens"});
    tasks[1]["priority"] = json!("low");
    tasks[2]["deadline"] = json!({"date":"2026-10-01","zone":"America/Los_Angeles",
            "sort_instant":"2026-10-02T06:59:00Z"});
    tasks[2]["project_ids"] = json!(["project-home-uuid", "project-health-uuid"]);
    tasks[2]["snoozed_until"] = json!("2026-10-01T13:00:00Z");
    tasks[2]["next_reminder"] = json!("2026-10-01T14:00:00Z");
    tasks[3]["scheduled"] = json!({"instant":"2026-10-01T12:30:00Z",
            "local":"2026-10-01T15:30:00+03:00","zone":"Europe/Athens"});
    tasks[4]["priority"] = json!("high");
    tasks[4]["created_at"] = json!("2021-01-01T00:00:00Z");
    tasks[5]["priority"] = json!("high");
    tasks[5]["created_at"] = json!("2020-01-01T00:00:00Z");
    let text = personal_projection(Ok(snapshot.clone())).text;
    let positions: Vec<_> = [1, 3, 2, 5, 4, 0]
        .into_iter()
        .map(|id| text.find(&format!("Private task {id}:")).unwrap())
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(text.matches("Due ").count(), 2);
    assert_eq!(text.matches("Starts ").count(), 1);
    assert!(text.contains("Due 1 Oct, 14:59"));
    assert!(text.contains("Starts 1 Oct, 15:30"));
    assert!(text.contains("Due 1 Oct · Snoozed until 1 Oct, 16:00 · Remind 1 Oct, 17:00"));
    assert!(text.contains("Home · Health"));
    assert_eq!(text.matches("Priority: high").count(), 2);
    assert_eq!(text.matches("overdue").count(), 1);
    assert!(!text.contains("task-"));
    assert!(!text.contains("uuid"));
    assert!(!text.contains("Europe/"));
    assert!(!text.contains("America/"));
    snapshot["as_of"] = json!("2026-10-02T06:58:59Z");
    assert_eq!(
        personal_projection(Ok(snapshot.clone()))
            .text
            .matches("overdue")
            .count(),
        1
    );
    snapshot["as_of"] = json!("2026-10-02T07:00:00Z");
    assert_eq!(
        personal_projection(Ok(snapshot.clone()))
            .text
            .matches("overdue")
            .count(),
        2
    );
    snapshot["tasks"][2]["deadline"]["sort_instant"] = Value::Null;
    let invalid = personal_projection(Ok(snapshot)).text;
    assert!(invalid.contains("unavailable"));
    assert!(!invalid.contains("Private task"));
}

#[test]
fn personal_projection_uses_date_specific_offsets_and_keeps_calendar_dates() {
    let mut snapshot = hub_snapshot("seasonal", 1);
    snapshot["tasks"][0]["deadline"] = json!({"date":"2027-01-02","zone":"America/Los_Angeles",
            "sort_instant":"2027-01-03T07:59:00Z"});
    snapshot["tasks"][0]["scheduled"] = json!({"instant":"2027-01-02T10:00:00Z",
            "local":"2027-01-02T02:00:00-08:00","zone":"America/Los_Angeles"});
    snapshot["tasks"][0]["snoozed_until"] = json!("2026-07-02T10:00:00Z");
    snapshot["tasks"][0]["next_reminder"] = json!("2026-12-02T10:00:00Z");
    let text = personal_projection(Ok(snapshot)).text;
    assert!(text.contains("Due 2 Jan 2027"));
    assert!(text.contains("Starts 2 Jan 2027, 12:00"));
    assert!(text.contains("Snoozed until 2 Jul, 13:00"));
    assert!(text.contains("Remind 2 Dec, 12:00"));
    assert!(!text.contains("Due 3 Jan"));
}

#[test]
fn personal_projection_names_projects_once_without_exposing_unresolved_ids() {
    let mut snapshot = hub_snapshot("names", 3);
    snapshot["project_names"] = json!({"p-a":"Home", "p-b":"Home", "p-c":"Garden"});
    snapshot["tasks"][0]["title"] = json!("Home: Fix the tap");
    snapshot["tasks"][0]["project_ids"] = json!(["p-a", "p-b", "p-c"]);
    snapshot["tasks"][1]["title"] = json!("[Home] Buy paint");
    snapshot["tasks"][1]["project_ids"] = json!(["p-a"]);
    snapshot["tasks"][2]["project_ids"] = json!(["missing-uuid"]);
    let text = personal_projection(Ok(snapshot.clone())).text;
    assert_eq!(
        text.matches("Home").count(),
        2,
        "Do not duplicate project title prefixes"
    );
    assert_eq!(text.matches("Garden").count(), 1);
    assert_eq!(text.matches("\n- ").count(), 3);
    assert!(text.contains("unavailable"));
    assert!(!text.contains("missing-uuid"));
    assert!(!text.contains("p-a"));
    snapshot["project_names"] = json!({});
    snapshot["presentation_warnings"] = json!(["private/path/must-not-leak"]);
    let text = personal_projection(Ok(snapshot)).text;
    assert!(!text.contains("private/path"));
    assert_eq!(text.matches("\n- ").count(), 3);
}

#[test]
fn personal_final_pagination_keeps_one_generation_across_drain_ticks() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("original", 600).to_string(),
    )
    .unwrap();
    harness.lock().paginate_plain = true;
    harness.lock().sent.clear();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", "Answer")], false),
    );
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    assert!(!router.drain(0, &agent).unwrap());
    let mut replacement = hub_snapshot("replacement", 1);
    replacement["tasks"][0]["title"] = json!("Replacement task");
    fs::write(
        directory.path().join("snapshot.json"),
        replacement.to_string(),
    )
    .unwrap();
    while !router.drain(0, &agent).unwrap() {}
    let text: String = harness
        .lock()
        .sent
        .iter()
        .map(|part| part["text"].as_str().unwrap())
        .collect();
    assert_eq!(text.matches("Private task ").count(), 600);
    for index in 0..600 {
        assert_eq!(text.matches(&format!("Private task {index}:")).count(), 1);
    }
    assert!(!text.contains("Replacement task"));
    let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!state.contains("Private task"));
}

#[test]
fn personal_notices_and_question_prompts_are_scoped_and_fail_honestly() {
    for telegram in [false, true] {
        let (directory, harness, mut router) = platform_fixture("idle", telegram);
        router.tick().unwrap();
        enable_hub(&directory, &harness, &mut router);
        fs::write(
            directory.path().join("snapshot.json"),
            hub_snapshot("notice", 2).to_string(),
        )
        .unwrap();
        // Legacy checkpoints lack project; display names are not identity.
        router.state.topics[0].project.clear();
        router.state.topics[0].name = "Renamed by owner".into();
        let destination = router.state.topics[0].destination.clone().unwrap();
        harness.lock().sent.clear();
        router.notice(&destination, "Notice").unwrap();
        let text: String = harness
            .lock()
            .sent
            .iter()
            .map(|part| part["text"].as_str().unwrap())
            .collect();
        assert_eq!(text.contains("Private task"), telegram);
        harness.lock().sent.clear();
        router.request_reply(&destination, "Question").unwrap();
        let text: String = harness
            .lock()
            .sent
            .iter()
            .map(|part| part["text"].as_str().unwrap())
            .collect();
        assert_eq!(text.contains("Private task"), telegram);
        assert_eq!(harness.lock().sent.last().unwrap()["text"], "Question");
        harness.lock().sent.clear();
        router
            .notice(&super::tests::destination(Some("unrelated")), "Other")
            .unwrap();
        assert!(
            !harness
                .lock()
                .sent
                .iter()
                .any(|part| part["text"].as_str().unwrap().contains("Private task"))
        );
        fs::write(directory.path().join("snapshot.json"), "invalid JSON").unwrap();
        harness.lock().sent.clear();
        router.notice(&destination, "Source error").unwrap();
        let text: String = harness
            .lock()
            .sent
            .iter()
            .map(|part| part["text"].as_str().unwrap())
            .collect();
        assert_eq!(text.contains("unavailable"), telegram);
        assert!(!text.contains("Private task"));
    }
}

#[test]
fn personal_projection_requires_the_current_unique_master_not_a_topic_name() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("scope", 1).to_string(),
    )
    .unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    router.state.topics[0].project.clear();
    assert!(router.personal_destination(&destination));
    harness.lock().agents[0]["project"] = json!("worker");
    router.state.topics[0].name = "Master".into();
    router.discover().unwrap();
    harness.lock().sent.clear();
    router.notice(&destination, "Worker notice").unwrap();
    assert!(
        !harness
            .lock()
            .sent
            .iter()
            .any(|part| part["text"].as_str().unwrap().contains("Private task"))
    );
    harness.lock().agents[0]["project"] = json!("project");
    let mut duplicate = agent("idle");
    duplicate["id"] = json!("second");
    duplicate["conversation_key"] = json!("other-conversation");
    duplicate["process_key"] = json!("other-process");
    duplicate["session_id"] = json!("other-session");
    harness.lock().agents.push(duplicate);
    router.discover().unwrap();
    assert!(!router.personal_destination(&destination));
}

#[test]
fn personal_reminder_markers_require_an_explicit_leading_correlation() {
    assert_eq!(
        reminder_marker("[muxscope-schedule abc-123]\nReminder"),
        Some(("abc-123", "Reminder"))
    );
    assert_eq!(reminder_marker("Quoted [muxscope-schedule abc-123]"), None);
    assert_eq!(reminder_marker("[muxscope-schedule ]\nReminder"), None);
    assert_eq!(
        reminder_marker("[muxscope-schedule abc 123]\nReminder"),
        None
    );
    let echo = "[muxscope-schedule abc-123]\nReminder";
    assert_eq!(strip_reminder_marker(echo, None), echo);
    assert_eq!(strip_reminder_marker(echo, Some("other")), echo);
    assert_eq!(strip_reminder_marker(echo, Some("abc-123")), "Reminder");
}

#[test]
fn personal_assistant_marker_without_input_association_does_not_suppress_output() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("echo", 1).to_string(),
    )
    .unwrap();
    let echo = "[muxscope-schedule not-owned]\nOrdinary response quoting a marker.";
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", echo)], false),
    );
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    assert!(router.drain(0, &agent).unwrap());
    assert!(harness.lock().sent.iter().any(|part| part["text"] == echo));
}

#[test]
fn schedule_runs_ask_the_plugin_whose_name_prefixes_them() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("runs", 1).to_string(),
    )
    .unwrap();
    {
        let mut harness = harness.lock();
        harness.services = vec![json!({"name": "hub-runs", "plugin": "hub",
            "methods": [{"name": "run_status"}, {"name": "run_receipt"}]})];
        harness
            .runs
            .insert("hub-said".into(), ("submitted".into(), true));
        harness
            .runs
            .insert("hub-stale".into(), ("submitted".into(), false));
        let mut finished = batch("finished", &[], false);
        finished["messages"] = json!([
            {"id": "said", "text": "Call the bank", "schedule_run": "hub-said"},
            {"id": "stale", "text": "Already done", "schedule_run": "hub-stale"},
            {"id": "other", "text": "Nobody tracks this", "schedule_run": "elsewhere-1"},
        ]);
        harness.batches.insert(Some("baseline".into()), finished);
    }
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    assert!(router.drain(0, &agent).unwrap());
    let harness = harness.lock();
    let texts: Vec<_> = harness
        .sent
        .iter()
        .map(|part| part["text"].clone())
        .collect();
    assert!(texts.contains(&json!("Call the bank")), "{texts:?}");
    assert!(texts.contains(&json!("Nobody tracks this")), "{texts:?}");
    assert!(!texts.contains(&json!("Already done")), "{texts:?}");
    // The run the plugin no longer wants said is acknowledged as suppressed.
    assert_eq!(harness.runs["hub-stale"].0, "suppressed");
    assert!(
        harness
            .calls
            .iter()
            .all(|(name, args)| name != "service_call"
                || args["service"] == "hub-runs"
                || args["method"] == "projection")
    );
}

#[test]
fn personal_progress_is_not_capped_and_errors_replace_the_old_projection() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    let mut snapshot = hub_snapshot("progress", 600);
    for task in snapshot["tasks"].as_array_mut().unwrap() {
        task["title"] = json!(format!(
            "{} {}",
            task["title"].as_str().unwrap(),
            "z".repeat(2000)
        ));
    }
    fs::write(directory.path().join("snapshot.json"), snapshot.to_string()).unwrap();
    harness.lock().paginate_plain = true;
    harness.lock().sent.clear();
    commentary(&harness, "personal-turn", "Commentary");
    let agent: Agent = serde_json::from_value(agent("running")).unwrap();
    router.sync_running(0, &agent, true).unwrap();
    let running = router.state.topics[0].running.as_ref().unwrap();
    assert!(running.additional_message_ids.len() > 256);
    let text: String = harness
        .lock()
        .sent
        .iter()
        .map(|part| part["text"].as_str().unwrap())
        .collect();
    assert_eq!(text.matches("Private task ").count(), 600);
    fs::write(directory.path().join("snapshot.json"), "broken").unwrap();
    allow_progress_edit(&mut router);
    router.sync_running(0, &agent, true).unwrap();
    let edits = &harness.lock().edits;
    assert!(edits[0].2["text"].as_str().unwrap().contains("unavailable"));
    assert!(
        edits
            .iter()
            .all(|edit| !edit.2["text"].as_str().unwrap().contains("Private task"))
    );
}

#[test]
fn personal_final_uncertainty_preserves_receipts_and_never_replays() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    enable_hub(&directory, &harness, &mut router);
    fs::write(
        directory.path().join("snapshot.json"),
        hub_snapshot("failure", 600).to_string(),
    )
    .unwrap();
    {
        let mut harness = harness.lock();
        harness.paginate_plain = true;
        harness.fail_send_at = Some(harness.send_attempts + 2);
        harness.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("final", "Answer")], false),
        );
    }
    let agent: Agent = serde_json::from_value(agent("idle")).unwrap();
    assert!(router.drain(0, &agent).is_err());
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { chunk: 1, .. })
    ));
    let attempts = harness.lock().send_attempts;
    harness.lock().fail_send_at = None;
    assert!(router.drain(0, &agent).is_err());
    assert_eq!(harness.lock().send_attempts, attempts);
}

#[derive(Default)]
struct Harness {
    /// Voice downloads fail as too large for the transport to fetch.
    oversized_voice: bool,
    /// The worker refuses every mutation with this text, for a machine.
    machine_refusal: Option<String>,
    /// Pages a machine serves by name, and image files by path inside it.
    machine_pages: HashMap<String, Vec<u8>>,
    machine_files: HashMap<String, Vec<u8>>,
    /// The receipt `resume_agent` gives instead of a host terminal's.
    resume_receipt: Option<Value>,
    /// Listings `list_agents` gives first, one per call, before `agents`.
    listings: std::collections::VecDeque<Vec<Value>>,
    /// Listings queued once `resume_agent` runs, as a lagging machine's.
    listings_after_resume: Vec<Vec<Value>>,
    /// The worker refuses reading transcripts with this text.
    refuse_reads: Option<String>,
    /// The worker's fired alerts, newest first.
    alerts: Vec<Value>,
    /// The worker's notes for agents' chats, oldest first.
    notes: Vec<Value>,
    /// Notes between people in the shared chat of `conversation-a`.
    person_notes: Vec<Value>,
    /// The worker's tracked prompts, as `prompts` lists them.
    prompts: Vec<Value>,
    idle_activity: Option<String>,
    idle_eligible: bool,
    idle_state_path: Option<PathBuf>,
    status_enabled: bool,
    silent_renames: bool,
    started_agents: Option<Vec<Value>>,
    fail_master_start: bool,
    fail_list_sessions: bool,
    master_start_state: Option<PathBuf>,
    readiness_block: Option<String>,
    telegram: bool,
    /// The transport says it is Discord.
    discord: bool,
    acknowledgments: Vec<(Destination, String, InputOutcome)>,
    acknowledgment_state_path: Option<PathBuf>,
    fail_acknowledgment: bool,
    fail_callback: bool,
    status_creates: Vec<(Destination, Value)>,
    status_reads: Vec<(Destination, String, Value)>,
    fail_status_create: bool,
    fail_status_before_dispatch: bool,
    defer_status_create: Option<Duration>,
    fail_status_read: bool,
    missing_status: bool,
    status_state_path: Option<PathBuf>,
    fail_interrupt: bool,
    refuse_interrupt: bool,
    agents: Vec<Value>,
    history: Vec<Value>,
    transcript_history: Vec<Value>,
    history_reads: usize,
    resumed_agents: Option<Vec<Value>>,
    fail_resume: bool,
    resume_state_path: Option<PathBuf>,
    after_read: Option<Vec<Value>>,
    fail_discovery: bool,
    fail_input: bool,
    reject_input: bool,
    input_receipt: Option<Value>,
    reset_state_path: Option<PathBuf>,
    after_reset: Option<Vec<Value>>,
    after_baseline: Option<Vec<Value>>,
    break_store_on_baseline: Option<PathBuf>,
    fail_create: bool,
    groups_projects: bool,
    group_creates: Vec<String>,
    fail_group: Option<String>,
    group_receipt: Option<String>,
    destination_group: Option<Option<String>>,
    group_state_path: Option<PathBuf>,
    stop_after_group: Option<Arc<AtomicBool>>,
    fail_send_at: Option<usize>,
    refuse_send_at: Option<(usize, Option<Duration>)>,
    stop_on_read: Option<Arc<AtomicBool>>,
    stop_after_input: Option<Arc<AtomicBool>>,
    break_store_after_input: Option<PathBuf>,
    stop_after_send: Option<Arc<AtomicBool>>,
    batches: HashMap<Option<String>, Value>,
    commentary: std::collections::VecDeque<Value>,
    todos: Option<Value>,
    after_todos: Option<Vec<Value>>,
    tracked: Vec<(Destination, String)>,
    edits: Vec<(Destination, String, Value)>,
    fail_edit: bool,
    fail_edit_only: bool,
    fail_edit_at: Option<usize>,
    /// Edits fail as Telegram's do: "gone", "refused" (429), or "uncertain".
    edit_failure: Option<&'static str>,
    paginate_plain: bool,
    cleared_keyboards: Vec<(Destination, String)>,
    calls: Vec<(String, Value)>,
    /// The worker refuses a history deletion's plan, so /delete deletes the topic alone.
    refuse_history_plan: bool,
    /// What `process_gone` answers: proven gone, and because its project was removed.
    gone: (bool, bool),
    documents: HashMap<String, Vec<u8>>,
    document_downloads: usize,
    after_document: Option<Vec<Value>>,
    after_document_question: Option<Value>,
    updates: Vec<(i64, String, Destination, bool)>,
    rich_updates: Vec<Incoming>,
    photos: HashMap<String, Vec<u8>>,
    voices: HashMap<String, Vec<u8>>,
    photo_downloads: usize,
    voice_downloads: usize,
    transcriptions: usize,
    fail_transcription: bool,
    after_transcription: Option<Vec<Value>>,
    after_transcription_question: Option<Value>,
    questions: HashMap<String, Value>,
    native_images: HashSet<String>,
    reject_answer: bool,
    answer_receipt: Option<Value>,
    sent_images: Vec<(Destination, Vec<u8>, Option<String>)>,
    callbacks: Vec<(String, String)>,
    views: Vec<(String, Value)>,
    private_callbacks: HashSet<String>,
    fail_view: bool,
    stop_after_view: Option<Arc<AtomicBool>>,
    sent: Vec<Value>,
    send_attempts: usize,
    creates: usize,
    renamed: Vec<String>,
    rename_outcomes: std::collections::VecDeque<RenameOutcome>,
    fail_rename_read: bool,
    rename_reads: usize,
    confirmed_names: Vec<String>,
    remote_name: Option<String>,
    fail_confirm: bool,
    break_store_on_rename: Option<PathBuf>,
    stop_after_rename: Option<Arc<AtomicBool>>,
    deleted_topics: Vec<Destination>,
    fail_delete: bool,
    fail_close: bool,
    reject_close: bool,
    lifecycle: Vec<&'static str>,
    deletions: Vec<Deletion>,
    replaced: Vec<(String, String)>,
    hub_snapshot_path: Option<PathBuf>,
    /// What `services` lists.
    services: Vec<Value>,
    /// Schedule runs a plugin tracks: status and eligibility, by schedule.
    runs: HashMap<String, (String, bool)>,
    /// The tracked messages the transport still shows, when it can tell.
    shown: Option<HashSet<String>>,
    /// The transport offers Allow/Deny, as the app does.
    approval_buttons: bool,
    /// The permission dialog open in the agent, as its bridge reads it.
    approval: Option<Value>,
    /// The answer's receipt; else accepted for the open dialog.
    approval_receipt: Option<Value>,
    /// How each settled permission dialog ended, by its message.
    settled: Vec<(String, crate::app_wire::ApprovalDecision)>,
    /// The chats the transport was last told of.
    chats: Option<Vec<crate::Chat>>,
    /// A mute reaches listings only when the test says so.
    mute_lags: bool,
    /// The transport's quiet switch, and its state at each send.
    quiet: bool,
    sent_quiet: Vec<bool>,
}

struct FakeTransport(Arc<Mutex<Harness>>);

struct FakeTranscriber {
    harness: Arc<Mutex<Harness>>,
    text: String,
}

impl muxscope_transcription::Transcriber for FakeTranscriber {
    fn transcribe(
        &self,
        _audio: muxscope_transcription::Audio,
        _stop: &AtomicBool,
    ) -> Result<String> {
        let mut harness = self.harness.lock();
        harness.transcriptions += 1;
        if let Some(agents) = harness.after_transcription.take() {
            harness.agents = agents;
        }
        if let Some(question) = harness.after_transcription_question.take() {
            harness.questions.insert("live-a".into(), question);
        }
        ensure!(
            !harness.fail_transcription,
            "Synthetic transcription failure"
        );
        Ok(self.text.clone())
    }
}

impl Transport for FakeTransport {
    fn acknowledge_input(
        &mut self,
        destination: &Destination,
        message_id: &str,
        outcome: InputOutcome,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.acknowledgment_state_path {
            let state: State = serde_json::from_slice(&fs::read(path)?)?;
            assert!(state.update.is_none());
            assert!(state.offset.is_some());
            assert!(
                !state
                    .topics
                    .iter()
                    .any(|topic| { matches!(topic.pending, Some(Pending::Input { .. })) })
            );
        }
        harness
            .acknowledgments
            .push((destination.clone(), message_id.into(), outcome));
        ensure!(!harness.fail_acknowledgment, "Reaction receipt lost");
        Ok(())
    }
    fn bot_username(&self) -> Option<&str> {
        Some("owned_bot")
    }

    fn status_root(&self) -> Option<Destination> {
        self.0.lock().status_enabled.then(|| destination(None))
    }
    fn set_chats(&mut self, chats: &[crate::Chat]) {
        self.0.lock().chats = Some(chats.to_vec());
    }
    fn set_quiet(&mut self, quiet: bool) {
        self.0.lock().quiet = quiet;
    }
    fn silent_renames(&self) -> bool {
        self.0.lock().silent_renames
    }
    fn status_link(&self, destination: &Destination, message_id: Option<&str>) -> Option<String> {
        self.0.lock().status_enabled.then(|| {
            format!(
                "https://discord.com/channels/1/{}{}",
                destination.thread.as_deref().unwrap_or("2"),
                message_id.map(|id| format!("/{id}")).unwrap_or_default()
            )
        })
    }
    fn create_status(
        &mut self,
        destination: &Destination,
        message: &super::super::Rendered,
    ) -> Result<super::super::StatusCreateOutcome> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.status_state_path {
            let state: State = serde_json::from_slice(&fs::read(path)?)?;
            let receipt = if destination.thread.is_some() {
                state
                    .topics
                    .iter()
                    .find(|topic| topic.destination.as_ref() == Some(destination))
                    .and_then(|topic| topic.card.as_ref())
                    .unwrap()
            } else {
                &state
                    .dashboard
                    .iter()
                    .find(|page| page.receipt.creating)
                    .unwrap()
                    .receipt
            };
            assert!(receipt.creating && receipt.message_id.is_none());
        }
        harness
            .status_creates
            .push((destination.clone(), message.payload.clone()));
        ensure!(
            !harness.fail_status_before_dispatch,
            "Status request not dispatched"
        );
        if let Some(delay) = harness.defer_status_create {
            return Ok(super::super::StatusCreateOutcome::Deferred(delay));
        }
        if harness.fail_status_create {
            return Ok(super::super::StatusCreateOutcome::Uncertain);
        }
        Ok(super::super::StatusCreateOutcome::Created(format!(
            "status-{}",
            harness.status_creates.len()
        )))
    }
    fn reconcile_status(
        &mut self,
        destination: &Destination,
        id: &str,
        message: &super::super::Rendered,
    ) -> Result<bool> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.status_state_path {
            let state: State = serde_json::from_slice(&fs::read(path)?)?;
            assert!(
                state
                    .topics
                    .iter()
                    .filter_map(|topic| topic.card.as_ref())
                    .chain(state.dashboard.iter().map(|page| &page.receipt))
                    .any(|receipt| receipt.message_id.as_deref() == Some(id) && !receipt.creating)
            );
        }
        harness
            .status_reads
            .push((destination.clone(), id.into(), message.payload.clone()));
        ensure!(!harness.fail_status_read, "Status read unavailable");
        Ok(!std::mem::take(&mut harness.missing_status))
    }
    fn platform(&self) -> &str {
        let harness = self.0.lock();
        if harness.telegram {
            "telegram"
        } else if harness.discord {
            "discord"
        } else {
            "fake"
        }
    }
    fn account(&self) -> &str {
        "account"
    }
    fn owner(&self) -> &str {
        "owner"
    }
    fn poll(
        &mut self,
        offset: Option<i64>,
        _destinations: &[Destination],
        _history: &[HistoryCursor],
    ) -> Result<Vec<Incoming>> {
        let harness = self.0.lock();
        let text = harness
            .updates
            .iter()
            .filter(|(sequence, _, _, _)| offset.is_none_or(|offset| *sequence >= offset))
            .map(|(sequence, text, destination, authorized)| Incoming {
                sequence: *sequence,
                message_id: Some(format!("owner-message-{sequence}")),
                text: Some(text.clone()),
                authorized: *authorized,
                ..Incoming::new(destination.clone())
            });
        Ok(text
            .chain(
                harness
                    .rich_updates
                    .iter()
                    .filter(|update| offset.is_none_or(|offset| update.sequence >= offset))
                    .cloned(),
            )
            .collect())
    }
    fn created_cursor(&self, _destination: &Destination) -> Option<HistoryCursor> {
        None
    }
    fn groups_projects(&self) -> bool {
        self.0.lock().groups_projects
    }
    fn create_group(&mut self, project: &str) -> Result<String> {
        let mut harness = self.0.lock();
        let path = harness.group_state_path.as_ref().expect("group state path");
        let state: State = serde_json::from_slice(&fs::read(path)?).unwrap();
        assert!(
            state
                .projects
                .iter()
                .any(|group| group.project == project && group.id.is_none())
        );
        harness.group_creates.push(project.into());
        if let Some(stop) = &harness.stop_after_group {
            stop.store(true, Ordering::Release);
        }
        ensure!(
            harness.fail_group.as_deref() != Some(project),
            "lost category receipt"
        );
        Ok(harness
            .group_receipt
            .clone()
            .unwrap_or_else(|| format!("group-{}", harness.group_creates.len())))
    }
    fn create(&mut self, _name: &str, group: Option<&str>) -> Result<Destination> {
        let mut harness = self.0.lock();
        if harness.groups_projects {
            let path = harness.group_state_path.as_ref().expect("group state path");
            let state: State = serde_json::from_slice(&fs::read(path)?).unwrap();
            assert!(group.is_some());
            assert!(
                state
                    .projects
                    .iter()
                    .any(|entry| entry.id.as_deref() == group)
            );
        } else {
            assert!(group.is_none());
        }
        harness.creates += 1;
        ensure!(!harness.fail_create, "lost create receipt");
        let mut destination = destination(Some(&harness.creates.to_string()));
        destination.group = harness
            .destination_group
            .clone()
            .unwrap_or_else(|| group.map(str::to_owned));
        Ok(destination)
    }
    fn rename(&mut self, _destination: &Destination, name: &str) -> Result<RenameOutcome> {
        let mut harness = self.0.lock();
        harness.rename_reads += 1;
        ensure!(!harness.fail_rename_read, "pre-dispatch read failed");
        harness.renamed.push(name.into());
        if let Some(path) = &harness.break_store_on_rename {
            fs::write(path, b"external repair in progress").unwrap();
        }
        if let Some(stop) = &harness.stop_after_rename {
            stop.store(true, Ordering::Release);
        }
        Ok(harness
            .rename_outcomes
            .pop_front()
            .unwrap_or(RenameOutcome::Applied))
    }
    fn confirm_rename(&mut self, _destination: &Destination, name: &str) -> Result<bool> {
        let mut harness = self.0.lock();
        harness.confirmed_names.push(name.into());
        ensure!(!harness.fail_confirm, "confirmation read failed");
        Ok(harness.remote_name.as_deref() == Some(name))
    }
    fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        let mut harness = self.0.lock();
        harness.deleted_topics.push(destination.clone());
        harness.lifecycle.push("deleted");
        ensure!(!harness.fail_delete, "lost topic deletion receipt");
        Ok(())
    }
    fn render(&self, text: &str, format: Format) -> Result<Vec<super::super::Rendered>> {
        if self.0.lock().status_enabled && text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let (parts, markdown): (Vec<_>, _) = match format {
            Format::Plain if self.0.lock().paginate_plain => {
                let mut parts = Vec::new();
                let mut start = 0;
                let mut units = 0;
                for (offset, ch) in text.char_indices() {
                    if units + ch.len_utf16() > 4096 {
                        parts.push(&text[start..offset]);
                        start = offset;
                        units = 0;
                    }
                    units += ch.len_utf16();
                }
                parts.push(&text[start..]);
                (parts, false)
            }
            Format::Plain | Format::Question => (vec![text], false),
            Format::Markdown => (text.split('|').collect(), true),
        };
        Ok(parts
            .into_iter()
            .map(|text| super::super::Rendered {
                payload: json!({"text": text, "markdown": markdown}),
            })
            .collect())
    }
    fn render_progress(&self, text: &str) -> Result<super::super::Rendered> {
        Ok(super::super::Rendered {
            payload: json!({"text":text,"markdown":false}),
        })
    }
    fn send_tracked(
        &mut self,
        destination: &Destination,
        message: &super::super::Rendered,
    ) -> Result<String> {
        self.send(destination, message)?;
        let mut harness = self.0.lock();
        let id = harness.send_attempts.to_string();
        harness.tracked.push((destination.clone(), id.clone()));
        Ok(id)
    }
    fn shows_message(&self, _destination: &Destination, id: &str) -> Option<bool> {
        Some(self.0.lock().shown.as_ref()?.contains(id))
    }
    fn approval_buttons(&self) -> bool {
        self.0.lock().approval_buttons
    }
    fn edit(
        &mut self,
        destination: &Destination,
        id: &str,
        message: &super::super::Rendered,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        harness
            .edits
            .push((destination.clone(), id.into(), message.payload.clone()));
        ensure!(
            !harness.fail_edit
                && !harness.fail_edit_only
                && harness.fail_edit_at != Some(harness.edits.len()),
            "lost edit receipt"
        );
        match harness.edit_failure {
            Some("gone") => Err(anyhow::Error::new(crate::MessageGone)
                .context("Telegram editMessageText refused (400): message to edit not found")),
            Some("refused") => Err(anyhow::Error::new(crate::Refused {
                retry_after: Some(Duration::from_secs(7)),
            })
            .context("Telegram editMessageText rate limited; not retried")),
            Some(_) => {
                bail!("Telegram editMessageText transport failure; outcome may be uncertain")
            }
            None => Ok(()),
        }
    }
    fn settle_approval(
        &mut self,
        destination: &Destination,
        id: &str,
        decision: crate::app_wire::ApprovalDecision,
    ) -> Result<()> {
        self.0.lock().settled.push((id.into(), decision));
        self.clear_keyboard(destination, id)
    }
    fn clear_keyboard(&mut self, destination: &Destination, id: &str) -> Result<()> {
        let mut harness = self.0.lock();
        harness
            .cleared_keyboards
            .push((destination.clone(), id.into()));
        ensure!(!harness.fail_edit, "lost keyboard edit receipt");
        Ok(())
    }
    fn send(&mut self, _destination: &Destination, message: &super::super::Rendered) -> Result<()> {
        let mut harness = self.0.lock();
        // Discord refuses a control it does not route, before any request.
        if harness.discord {
            for row in message.payload["reply_markup"]["inline_keyboard"]
                .as_array()
                .into_iter()
                .flatten()
            {
                for button in row.as_array().into_iter().flatten() {
                    let id = button["callback_data"].as_str().unwrap_or_default();
                    ensure!(
                        crate::discord::callback_data(id),
                        "Unexpected Discord action"
                    );
                }
            }
        }
        harness.send_attempts += 1;
        ensure!(
            harness.fail_send_at != Some(harness.send_attempts),
            "lost delivery receipt"
        );
        if let Some((attempt, retry_after)) = harness.refuse_send_at
            && attempt == harness.send_attempts
        {
            return Err(crate::Refused { retry_after }.into());
        }
        harness.sent.push(message.payload.clone());
        let quiet = harness.quiet;
        harness.sent_quiet.push(quiet);
        if let Some(stop) = &harness.stop_after_send {
            stop.store(true, Ordering::Release);
        }
        Ok(())
    }
    fn download_document(&mut self, document: &super::super::RemoteDocument) -> Result<Vec<u8>> {
        let mut harness = self.0.lock();
        harness.document_downloads += 1;
        if let Some(agents) = harness.after_document.take() {
            harness.agents = agents;
        }
        if let Some(question) = harness.after_document_question.take() {
            harness.questions.insert("live-a".into(), question);
        }
        harness
            .documents
            .get(&document.id)
            .cloned()
            .context("Missing document")
    }
    fn download(&mut self, photo: &super::super::RemotePhoto) -> Result<muxscope_media::Image> {
        self.0.lock().photo_downloads += 1;
        let bytes = self
            .0
            .lock()
            .photos
            .get(&photo.id)
            .cloned()
            .context("Unknown fixture photo")?;
        muxscope_media::Image::from_bytes(bytes)
    }
    fn download_voice(
        &mut self,
        voice: &super::super::RemoteVoice,
    ) -> Result<muxscope_transcription::Audio> {
        let mut harness = self.0.lock();
        harness.voice_downloads += 1;
        if harness.oversized_voice {
            return Err(
                super::super::OversizedVoice("This voice note is over 20 MB".into()).into(),
            );
        }
        let bytes = harness
            .voices
            .get(&voice.id)
            .cloned()
            .context("Unknown fixture voice")?;
        muxscope_transcription::Audio::from_bytes(bytes)
    }
    fn send_image(
        &mut self,
        destination: &Destination,
        image: &muxscope_media::Image,
        caption: Option<&str>,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        harness.send_attempts += 1;
        ensure!(
            harness.fail_send_at != Some(harness.send_attempts),
            "lost image receipt"
        );
        if let Some((attempt, retry_after)) = harness.refuse_send_at
            && attempt == harness.send_attempts
        {
            return Err(crate::Refused { retry_after }.into());
        }
        harness.sent_images.push((
            destination.clone(),
            image.bytes().to_vec(),
            caption.map(str::to_owned),
        ));
        Ok(())
    }
    fn answer_callback(&mut self, id: &str, text: &str) -> Result<()> {
        self.0
            .lock()
            .callbacks
            .push((id.to_owned(), text.to_owned()));
        ensure!(!self.0.lock().fail_callback, "Callback acknowledgment lost");
        Ok(())
    }
    fn is_private_view(&self, id: &str) -> bool {
        self.0.lock().private_callbacks.contains(id)
    }
    fn answer_view(&mut self, id: &str, message: &super::super::Rendered) -> Result<()> {
        let mut harness = self.0.lock();
        if let Some(stop) = &harness.stop_after_view {
            stop.store(true, Ordering::Release);
        }
        harness.views.push((id.to_owned(), message.payload.clone()));
        ensure!(!harness.fail_view, "lost private view receipt");
        Ok(())
    }
    fn request_reply(&mut self, destination: &Destination, text: &str) -> Result<String> {
        self.send(
            destination,
            &super::super::Rendered {
                payload: json!({"text":text,"force_reply":true}),
            },
        )?;
        Ok(self.0.lock().send_attempts.to_string())
    }
}

fn destination(thread: Option<&str>) -> Destination {
    Destination {
        channel: "owner".into(),
        thread: thread.map(str::to_owned),
        group: None,
    }
}

fn agent(state: &str) -> Value {
    json!({"id":"live-a","provider":"omp","conversation_key":"conversation-a","process_key":"process-a",
            "session_id":"session-a","project":"project","title":"Worker","state":state,
            "server_key":"server-exact","tmux_session_id":"$1","window":"@1","pane":"%1"})
}

fn voice_fixture(state: &str, text: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture(state);
    router.tick().unwrap();
    harness.lock().voices.insert(
        "private-voice-file".into(),
        STANDARD
            .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
            .unwrap(),
    );
    router.transcriber = Some(Arc::new(FakeTranscriber {
        harness: harness.clone(),
        text: text.into(),
    }));
    (directory, harness, router)
}

/// Hears a recording only once its gate opens, reporting the limit asked.
struct GatedTranscriber {
    gate: Arc<AtomicBool>,
    text: String,
    heard: u32,
    cut: bool,
    limits: Arc<Mutex<Vec<u32>>>,
}

impl muxscope_transcription::Transcriber for GatedTranscriber {
    fn transcribe(
        &self,
        audio: muxscope_transcription::Audio,
        stop: &AtomicBool,
    ) -> Result<String> {
        Ok(self.transcribe_up_to(audio, 1800, stop)?.text)
    }

    fn transcribe_up_to(
        &self,
        _audio: muxscope_transcription::Audio,
        max_seconds: u32,
        stop: &AtomicBool,
    ) -> Result<muxscope_transcription::Transcript> {
        // An unopened gate gives up after a minute, so a test of what
        // happens meanwhile fails rather than hangs.
        let opened = Instant::now();
        while !self.gate.load(Ordering::SeqCst) {
            ensure!(!stop.load(Ordering::SeqCst), "Transcription cancelled");
            ensure!(
                opened.elapsed() < Duration::from_secs(60),
                "Gate never opened"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        self.limits.lock().push(max_seconds);
        Ok(muxscope_transcription::Transcript {
            text: self.text.clone(),
            seconds: self.heard.min(max_seconds),
            cut: self.cut,
        })
    }
}

fn gated(
    text: &str,
    heard: u32,
    cut: bool,
) -> (Arc<AtomicBool>, Arc<Mutex<Vec<u32>>>, Arc<GatedTranscriber>) {
    let gate = Arc::new(AtomicBool::new(false));
    let limits = Arc::new(Mutex::new(Vec::new()));
    let transcriber = Arc::new(GatedTranscriber {
        gate: gate.clone(),
        text: text.into(),
        heard,
        cut,
        limits: limits.clone(),
    });
    (gate, limits, transcriber)
}

#[test]
fn voice_is_heard_off_the_router_thread_and_later_input_keeps_its_place() {
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    let (gate, limits, transcriber) = gated("spoken first", 10, false);
    router.transcriber = Some(transcriber);
    router.configure_voice(crate::VoiceSettings { max_seconds: 600 });
    queue_voice(&router, &harness, 1);
    update(&mut router, &harness, 2, "typed second", false);
    // The router keeps ticking while the voice is heard; what came after
    // it in the chat waits behind it.
    // Heard on the router thread, the first tick would wait out the
    // gate's minute: 10 s tells them apart on any machine.
    let started = Instant::now();
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(mutations(&harness).is_empty());
    gate.store(true, Ordering::SeqCst);
    settle_voice(&mut router).unwrap();
    let prompts: Vec<_> = mutations(&harness)
        .iter()
        .map(|(_, args)| args["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(prompts, ["spoken first", "typed second"]);
    assert_eq!(*limits.lock(), [600]);
}

#[test]
fn a_voice_note_past_the_limit_is_cut_and_the_owner_told() {
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    let (gate, _limits, transcriber) = gated("the first fifteen minutes", 900, true);
    gate.store(true, Ordering::SeqCst);
    router.transcriber = Some(transcriber);
    queue_voice(&router, &harness, 1);
    harness
        .lock()
        .rich_updates
        .last_mut()
        .unwrap()
        .voice
        .as_mut()
        .unwrap()
        .duration = 1290;
    tick_voice(&mut router).unwrap();
    assert_eq!(
        mutations(&harness)[0].1["text"],
        "the first fifteen minutes"
    );
    assert!(sent_texts(&harness).iter().any(|text| text
            == "Your voice note ran 21:30; the first 15:00 was transcribed and sent. The rest was not."));
}

fn retry_button(harness: &Arc<Mutex<Harness>>) -> Option<String> {
    harness.lock().sent.iter().rev().find_map(|message| {
        let button = &message["reply_markup"]["inline_keyboard"][0][0];
        (button["text"] == "Retry").then(|| button["callback_data"].as_str().unwrap().to_owned())
    })
}

#[test]
fn a_failed_voice_note_offers_retry_that_fetches_it_again_once() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().telegram = true;
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    assert!(mutations(&harness).is_empty());
    let token = retry_button(&harness).expect("a Retry button");
    assert!(token.starts_with("vr:") && token.len() <= 64);
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("Transcribing your voice note failed"))
    );
    assert_eq!(harness.lock().voice_downloads, 1);
    harness.lock().fail_transcription = false;
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 2, destination.clone(), &token);
    tick_voice(&mut router).unwrap();
    assert_eq!(harness.lock().voice_downloads, 2);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(mutations(&harness)[0].1["text"], "heard on retry");
    assert!(!harness.lock().cleared_keyboards.is_empty());
    // Spent: a second press does nothing but say so.
    let mut again = rich_update(3, destination);
    again.message_id = None;
    let message_id = {
        let harness = harness.lock();
        harness.cleared_keyboards[0].1.clone()
    };
    again.callback = Some(super::super::Callback {
        id: "callback-3".into(),
        data: token,
        message_id,
    });
    harness.lock().rich_updates.push(again);
    tick_voice(&mut router).unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().voice_downloads, 2);
    assert!(
        harness
            .lock()
            .callbacks
            .iter()
            .any(|(_, text)| text.contains("expired"))
    );
}

/// Review (voice): CONTRACT-voice.md 3.6 binds a Retry to the target
/// agent's process and conversation keys. A press after the topic's agent
/// was replaced must not submit the old voice note to the replacement.
#[test]
fn review_retry_never_reaches_a_replacement_agent() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().telegram = true;
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    let token = retry_button(&harness).expect("a Retry button");
    harness.lock().fail_transcription = false;
    // The conversation now runs in another process.
    {
        let mut harness = harness.lock();
        harness.agents[0]["id"] = json!("live-b");
        harness.agents[0]["process_key"] = json!("process-b");
        harness.agents[0]["pane"] = json!("%2");
    }
    let _ = router.tick();
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 2, destination, &token);
    let _ = tick_voice(&mut router);
    let sent = mutations(&harness);
    assert!(
        sent.iter()
            .all(|(_, args)| args["process_key"] != "process-b" && args["id"] != "live-b"),
        "the retry went to the replacement: {sent:?}"
    );
    assert!(sent.is_empty(), "{sent:?}");
    assert!(sent_texts(&harness).iter().any(|text| {
        text.contains("The agent this voice note was for has been replaced or has ended")
    }));
}

#[test]
fn discord_sends_the_voice_retry_and_takes_its_press() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().discord = true;
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    let token = retry_button(&harness).expect("a Retry button Discord sends");
    assert!(
        router.state.notices.is_empty(),
        "the notice's outcome is certain"
    );
    harness.lock().fail_transcription = false;
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 2, destination, &token);
    tick_voice(&mut router).unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(mutations(&harness)[0].1["text"], "heard on retry");
}

#[test]
fn input_behind_a_voice_note_is_described_truly_when_full_and_after_a_restart() {
    let (directory, harness, mut router) = voice_fixture("idle", "unused");
    let (_gate, _limits, transcriber) = gated("never heard", 10, false);
    router.transcriber = Some(transcriber);
    queue_voice(&router, &harness, 1);
    router.tick().unwrap();
    for sequence in 0..=crate::spoken::MAX_HELD as i64 {
        update(&mut router, &harness, 2 + sequence, "typed behind", false);
    }
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert!(sent_texts(&harness).iter().any(|text| {
        text.starts_with("Muxscope is still transcribing your voice note, and 16 more messages")
    }));
    // A restart reports what waited behind the voice note as unsent.
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    let _ = resumed.tick();
    let texts = sent_texts(&harness);
    let notice = texts
        .iter()
        .find(|text| text.starts_with("Action needed:"))
        .unwrap_or_else(|| panic!("{texts:#?}"));
    assert!(
        notice.contains("a voice message being transcribed"),
        "{notice}"
    );
    assert!(mutations(&harness).is_empty());
}

#[test]
fn a_retry_goes_after_input_already_held_in_its_chat() {
    let (directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().telegram = true;
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    let token = retry_button(&harness).expect("a Retry button");
    harness.lock().fail_transcription = false;
    // A later prompt waits in memory for the conversation's terminal.
    let destination = router.state.topics[0].destination.clone().unwrap();
    let key = router.state.topics[0].conversation_key.clone();
    let process = router.state.topics[0].process_key.clone();
    let mut later = rich_update(5, destination.clone());
    later.text = Some("typed later".into());
    router.hold_resume_prompt(&later, &key, process).unwrap();
    click(&harness, 6, destination, &token);
    let _ = tick_voice(&mut router);
    assert!(
        !sent_texts(&harness)
            .iter()
            .any(|text| text.contains("could not be completed")),
        "{:#?}",
        sent_texts(&harness)
    );
    let checkpoint: Value =
        serde_json::from_str(&fs::read_to_string(directory.path().join("state.json")).unwrap())
            .unwrap();
    let held = checkpoint["held_inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|receipt| receipt["conversation_key"] == key.as_str())
        .map(|receipt| receipt["sequences"].clone());
    // The earlier prompt may have gone meanwhile; the Retry waits after it.
    assert!(
        held.as_ref()
            .and_then(Value::as_array)
            .is_some_and(|held| held.last() == Some(&json!(6))),
        "{checkpoint}"
    );
    assert!(
        mutations(&harness)
            .iter()
            .all(|(_, args)| args["text"] == "typed later")
    );
}

/// Review (voice, second pass): a Retry whose agent has ended must not
/// resume its conversation to then refuse the voice: the press is bound
/// to that exact process, so nothing should be launched for it.
#[test]
fn review_retry_for_an_ended_agent_launches_nothing() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().telegram = true;
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    let token = retry_button(&harness).expect("a Retry button");
    harness.lock().fail_transcription = false;
    prepare_dead_resume(&harness);
    let _ = router.tick();
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 2, destination, &token);
    let _ = tick_voice(&mut router);
    assert!(mutations(&harness).is_empty(), "{:?}", mutations(&harness));
    assert_eq!(
        resume_calls(&harness),
        Vec::<Value>::new(),
        "the Retry resumed the ended conversation"
    );
}

#[test]
fn a_voice_note_whose_agent_changed_meanwhile_gets_no_retry() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard");
    harness.lock().telegram = true;
    let mut replaced = harness.lock().agents.clone();
    replaced[0]["id"] = json!("live-b");
    replaced[0]["process_key"] = json!("process-b");
    harness.lock().after_transcription = Some(replaced);
    queue_voice(&router, &harness, 1);
    let _ = tick_voice(&mut router);
    assert!(mutations(&harness).is_empty());
    assert!(retry_button(&harness).is_none());
    assert!(sent_texts(&harness).iter().any(|text| text.contains(
            "The agent changed while your voice note was transcribed. The voice prompt was not submitted; send it again."
        )));
}

/// Review (voice, third pass): the same agent, now awaiting an approval,
/// has not changed. Its notice must not say it did, and once the owner
/// answers the approval a Retry would go to that exact agent.
#[test]
fn review_same_agent_awaiting_approval_is_not_told_as_changed() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard");
    harness.lock().telegram = true;
    let mut waiting = harness.lock().agents.clone();
    waiting[0]["state"] = json!("approval");
    harness.lock().after_transcription = Some(waiting);
    queue_voice(&router, &harness, 1);
    let _ = tick_voice(&mut router);
    assert!(mutations(&harness).is_empty());
    let texts = sent_texts(&harness);
    assert!(
        !texts.iter().any(|text| text.contains("The agent changed")),
        "{texts:#?}"
    );
    assert!(retry_button(&harness).is_some(), "{texts:#?}");
}

#[test]
fn oversized_voice_and_the_app_get_no_retry() {
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    harness.lock().telegram = true;
    harness.lock().oversized_voice = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    assert!(retry_button(&harness).is_none());
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("over 20 MB"))
    );
    // The app sends again from the device instead.
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    assert!(retry_button(&harness).is_none());
    assert!(mutations(&harness).is_empty());
}

/// Ticks until no voice is being transcribed, as the plugin's loop does.
fn settle_voice(router: &mut Router) -> Result<()> {
    let started = Instant::now();
    let mut result = Ok(());
    while !router.spoken.is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "Voice never settled"
        );
        std::thread::sleep(Duration::from_millis(2));
        result = result.and(router.tick());
    }
    result
}

/// One tick, then the voice it started, transcribed off the router thread.
fn tick_voice(router: &mut Router) -> Result<()> {
    let first = router.tick();
    first.and(settle_voice(router))
}

fn queue_voice(router: &Router, harness: &Arc<Mutex<Harness>>, sequence: i64) {
    let mut incoming = rich_update(
        sequence,
        router.state.topics[0].destination.clone().unwrap(),
    );
    incoming.voice = Some(super::super::RemoteVoice {
        id: "private-voice-file".into(),
        unique_id: "private-voice-identity".into(),
        size: None,
        duration: 1,
    });
    harness.lock().rich_updates.push(incoming);
}

#[test]
fn voice_reply_includes_transcription_and_literal_current_message_once() {
    let (directory, harness, mut router) =
        voice_fixture("running", "private quoted voice sentinel");
    queue_voice(&router, &harness, 1);
    {
        let mut harness = harness.lock();
        let update = &mut harness.rich_updates[0];
        update.reply_voice = update.voice.take();
        update.text = Some("Explain this reply.".into());
    }
    router.tick().unwrap();
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_message");
    let prompt = sent[0].1["text"].as_str().unwrap();
    assert!(prompt.contains("private quoted voice sentinel"));
    assert!(prompt.ends_with("Explain this reply."));
    assert_eq!(harness.lock().transcriptions, 1);
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("private quoted voice sentinel"));
    assert!(!checkpoint.contains("private-voice-file"));
}

#[test]
fn voice_reply_photo_keeps_quoted_context_in_the_native_caption() {
    let (_directory, harness, mut router) =
        voice_fixture("running", "Voice describing the picture");
    queue_voice(&router, &harness, 1);
    {
        let mut harness = harness.lock();
        harness.native_images.insert("live-a".into());
        harness.photos.insert("image".into(), image_bytes());
        let update = &mut harness.rich_updates[0];
        update.reply_voice = update.voice.take();
        update.text = Some("Compare this image.".into());
        update.photo = Some(super::super::RemotePhoto {
            id: "image".into(),
            unique_id: "unique".into(),
            size: None,
        });
    }
    tick_voice(&mut router).unwrap();
    let harness = harness.lock();
    let images: Vec<_> = harness
        .calls
        .iter()
        .filter(|(name, _)| name == "send_image")
        .collect();
    assert_eq!(images.len(), 1);
    let caption = images[0].1["text"].as_str().unwrap();
    assert!(caption.contains("Voice describing the picture"));
    assert!(caption.ends_with("Compare this image."));
    assert_eq!(
        STANDARD
            .decode(images[0].1["images"][0]["data"].as_str().unwrap())
            .unwrap(),
        image_bytes()
    );
}

#[test]
fn voice_reply_failures_never_send_the_current_message_without_context() {
    for failure in ["transcription", "replacement", "combined-limit"] {
        let transcript = if failure == "combined-limit" {
            "x".repeat(65520)
        } else {
            "Original voice".into()
        };
        let (_directory, harness, mut router) = voice_fixture("running", &transcript);
        queue_voice(&router, &harness, 1);
        {
            let mut harness = harness.lock();
            let update = &mut harness.rich_updates[0];
            update.reply_voice = update.voice.take();
            update.text = Some("Reply referring to the voice".into());
            harness.fail_transcription = failure == "transcription";
            if failure == "replacement" {
                let mut replacement = agent("running");
                replacement["conversation_key"] = json!("replacement");
                harness.after_transcription = Some(vec![replacement]);
            }
        }
        let _ = router.tick();
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{failure}");
        assert_eq!(harness.lock().transcriptions, 1, "{failure}");
    }
}

fn text_reply(
    router: &Router,
    harness: &Arc<Mutex<Harness>>,
    sequence: i64,
    text: &str,
    quoted: &str,
    owner: bool,
) {
    let mut update = rich_update(
        sequence,
        router.state.topics[0].destination.clone().unwrap(),
    );
    update.text = Some(text.into());
    update.reply_text = Some(super::super::ReplyText {
        text: quoted.into(),
        owner,
    });
    harness.lock().rich_updates.push(update);
}

fn sent_texts(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .sent
        .iter()
        .filter_map(|message| message["text"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn text_replies_quote_the_replied_to_text_whether_idle_or_mid_turn() {
    const ORIGINAL: &str = "Opening a chat isn't as snappy as I'd like it to be";
    for provider in ["omp", "codex", "claude"] {
        for state in ["idle", "running"] {
            for owner in [true, false] {
                let (directory, harness, mut router) = platform_fixture(state, true);
                harness.lock().agents[0]["provider"] = json!(provider);
                router.tick().unwrap();
                text_reply(&router, &harness, 1, "Did you see this?", ORIGINAL, owner);
                router.tick().unwrap();
                let author = if owner { "the user" } else { "the agent" };
                assert_eq!(
                    mutations(&harness),
                    [(
                        "send_message".to_owned(),
                        json!({"id": "live-a", "text": format!(
                            "Replied-to message from {author} (quoted context):\n\"{ORIGINAL}\"\n\nCurrent message:\nDid you see this?"
                        )})
                    )],
                    "{provider} {state}"
                );
                assert_eq!(harness.lock().acknowledgments[0].2, InputOutcome::Accepted);
                // The quote is prompt text only: never persisted or echoed.
                let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
                assert!(!checkpoint.contains("snappy") && !checkpoint.contains("see this"));
                assert!(
                    sent_texts(&harness)
                        .iter()
                        .all(|text| !text.contains("snappy"))
                );
            }
        }
    }
}

#[test]
fn a_voice_note_replying_to_text_carries_the_quote_and_its_transcript() {
    let (directory, harness, mut router) = voice_fixture("running", "spoken follow-up");
    queue_voice(&router, &harness, 1);
    harness.lock().rich_updates[0].reply_text = Some(super::super::ReplyText {
        text: "Earlier agent answer".into(),
        owner: false,
    });
    router.tick().unwrap();
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].1["text"],
        "Replied-to message from the agent (quoted context):\n\"Earlier agent answer\"\n\nCurrent message:\nspoken follow-up"
    );
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("Earlier agent answer"));
    assert!(
        sent_texts(&harness)
            .iter()
            .all(|text| !text.contains("Earlier agent answer"))
    );
}

#[test]
fn long_quotes_are_cut_at_a_boundary_and_the_combined_prompt_stays_bounded() {
    let lines = (0..300)
        .map(|number| format!("line {number} of the answer"))
        .collect::<Vec<_>>()
        .join("\n");
    let words = "word ".repeat(1000);
    let solid = "x".repeat(5000);
    let wide = "é".repeat(5000);
    for long in [&lines, &words, &solid, &wide] {
        let quote = quote_excerpt(long);
        assert_eq!(quote.chars().last(), Some('…'));
        assert!(quote.chars().count() <= MAX_QUOTE_CHARS);
        assert!(quote.chars().count() > MAX_QUOTE_CHARS - 200);
        assert!(long.starts_with(quote.trim_end_matches('…')));
    }
    assert!(quote_excerpt(&lines).ends_with("of the answer…"));
    assert!(quote_excerpt(&words).ends_with("word…"));
    assert_eq!(quote_excerpt(&"x".repeat(2000)), "x".repeat(2000));
    assert_eq!(quote_excerpt(" a\u{7f}b\0\r\n\tc \u{85}"), "ab\n\tc");

    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    text_reply(&router, &harness, 1, "Current", &lines, false);
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    let prompt = sent[0].1["text"].as_str().unwrap();
    let (quote, current) = prompt
        .strip_prefix("Replied-to message from the agent (quoted context):\n")
        .unwrap()
        .split_once("\n\nCurrent message:\n")
        .unwrap();
    assert_eq!(current, "Current");
    assert_eq!(
        serde_json::from_str::<String>(quote).unwrap(),
        quote_excerpt(&lines)
    );

    // A reply whose quote would overflow the prompt is refused, never sent bare.
    let (directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    text_reply(
        &router,
        &harness,
        1,
        &"y".repeat(65000),
        &"z".repeat(1000),
        true,
    );
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert_eq!(harness.lock().acknowledgments[0].2, InputOutcome::Rejected);
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("reply context exceed 65536"))
    );
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("zzz"));
    assert!(router.state.topics[0].pending.is_none());

    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    text_reply(&router, &harness, 1, "Current", " \u{7f} ", false);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("no text to quote"))
    );
}

#[test]
fn text_replies_are_never_question_answers_or_commands() {
    // A reply to ordinary text during a question neither answers nor prompts.
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    pending_question(&harness);
    router.tick().unwrap();
    text_reply(
        &router,
        &harness,
        1,
        "Choice A sentinel",
        "Earlier text",
        false,
    );
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(harness.lock().calls.iter().all(|(name, _)| {
        !matches!(name.as_str(), "answer_agent_question" | "answer_question")
    }));
    assert_eq!(harness.lock().acknowledgments[0].2, InputOutcome::Rejected);
    // Slash commands, local or the provider's, are refused with reply context.
    for command in ["/status", "/native args", "/stop"] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        text_reply(&router, &harness, 1, command, "Earlier text", true);
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty(), "{command}");
        assert!(
            sent_texts(&harness).iter().any(|text| {
                text.contains("Send slash commands separately from media and replies")
            }),
            "{command}"
        );
    }
}

#[test]
fn voice_prompts_target_topics_or_unique_master_without_command_parsing() {
    for root in [false, true] {
        let (_directory, harness, mut router) = voice_fixture("idle", "/stop");
        queue_voice(&router, &harness, 1);
        if root {
            router.master_project = "project".into();
            harness.lock().rich_updates[0].destination = destination(None);
        }
        router.tick().unwrap();
        router.tick().unwrap();
        assert_eq!(
            mutations(&harness),
            vec![(
                "send_message".into(),
                json!({
                    "id":"live-a", "text":"/stop"
                })
            )]
        );
        assert_eq!(harness.lock().voice_downloads, 1);
        assert_eq!(harness.lock().transcriptions, 1);
        let echoes: Vec<_> = harness
            .lock()
            .sent
            .iter()
            .filter(|message| {
                message["text"]
                    .as_str()
                    .is_some_and(|text| text.ends_with("\n\n/stop"))
            })
            .cloned()
            .collect();
        assert_eq!(echoes.len(), 1);
        assert_eq!(echoes[0]["markdown"], false);
    }
}

#[test]
fn voice_accepts_running_transition_and_subsequent_running_prompts() {
    let (_directory, harness, mut router) =
        voice_fixture("idle", "Continue with this voice instruction");
    harness.lock().after_transcription = Some(vec![agent("running")]);
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    queue_voice(&router, &harness, 2);
    tick_voice(&mut router).unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 2);
    assert!(sent.iter().all(|(name, args)| name == "send_message"
        && args["text"] == "Continue with this voice instruction"));
    assert_eq!(harness.lock().transcriptions, 2);
    assert_eq!(
        harness
            .lock()
            .sent
            .iter()
            .filter(|message| message["text"]
                .as_str()
                .is_some_and(|text| text.ends_with("\n\nContinue with this voice instruction")))
            .count(),
        2
    );
}

#[test]
fn rejected_voice_never_downloads_or_transcribes_private_audio() {
    for boundary in [
        "disabled",
        "unauthorized",
        "mixed",
        "approval",
        "unknown",
        "question",
        "stale-question",
    ] {
        let state = if matches!(boundary, "approval" | "unknown") {
            boundary
        } else {
            "idle"
        };
        let (_directory, harness, mut router) = voice_fixture(state, "private voice prompt");
        queue_voice(&router, &harness, 1);
        match boundary {
            "disabled" => router.transcriber = None,
            "unauthorized" => harness.lock().rich_updates[0].authorized = false,
            "mixed" => harness.lock().rich_updates[0].text = Some("/stop".into()),
            "question" => pending_question(&harness),
            "stale-question" => {
                harness.lock().rich_updates[0].reply_to = Some("old-question".into())
            }
            _ => {}
        }
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{boundary}");
        assert_eq!(harness.lock().voice_downloads, 0, "{boundary}");
        assert_eq!(harness.lock().transcriptions, 0, "{boundary}");
    }
}

#[test]
fn voice_revalidates_process_conversation_and_native_question_after_transcription() {
    for race in [
        "restart",
        "conversation",
        "unknown",
        "approval",
        "question",
        "native-question",
        "duplicate",
    ] {
        let (_directory, harness, mut router) = voice_fixture("idle", "must not be submitted");
        queue_voice(&router, &harness, 1);
        let mut changed = agent("idle");
        match race {
            "restart" => {
                changed["id"] = json!("replacement");
                changed["process_key"] = json!("replacement-process");
            }
            "conversation" => {
                changed["conversation_key"] = json!("replacement-conversation");
                changed["session_id"] = json!("replacement-session");
            }
            "unknown" | "approval" => changed["state"] = json!(race),
            "question" => changed["question_pending"] = json!(true),
            "native-question" => {
                pending_question(&harness);
                let mut state = harness.lock();
                state.agents[0]["question_pending"] = json!(false);
                state.after_transcription_question = state.questions.remove("live-a");
            }
            _ => {}
        }
        harness.lock().after_transcription = Some(if race == "duplicate" {
            vec![changed.clone(), changed]
        } else {
            vec![changed]
        });
        let _ = router.tick();
        assert_eq!(harness.lock().transcriptions, 1, "{race}");
        assert!(mutations(&harness).is_empty(), "{race}");
    }
}

#[test]
fn failed_or_invalid_voice_transcription_never_submits_or_replays() {
    for failure in ["download", "service", "empty", "oversized", "control"] {
        let text = match failure {
            "empty" => " \n ".into(),
            "oversized" => "x".repeat(65537),
            "control" => "unsafe\u{1b}[31m".into(),
            _ => "private transcript sentinel".into(),
        };
        let (_directory, harness, mut router) = voice_fixture("idle", &text);
        queue_voice(&router, &harness, 1);
        if failure == "download" {
            harness.lock().voices.clear();
        }
        harness.lock().fail_transcription = failure == "service";
        router.tick().unwrap();
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty(), "{failure}");
        assert_eq!(harness.lock().voice_downloads, 1, "{failure}");
        assert_eq!(
            harness.lock().transcriptions,
            usize::from(failure != "download"),
            "{failure}"
        );
    }
}

#[test]
fn uncertain_voice_echo_never_resubmits_or_persists_the_transcript() {
    let (directory, harness, mut router) = voice_fixture("idle", "private echo **literal**");
    tick_voice(&mut router).unwrap();
    let next_send = harness.lock().send_attempts + 1;
    harness.lock().fail_send_at = Some(next_send);
    queue_voice(&router, &harness, 1);
    assert!(tick_voice(&mut router).is_err());
    assert_eq!(mutations(&harness).len(), 1);
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(router.state.notices.len(), 1);
    let attempts = harness.lock().send_attempts;
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("private echo"));
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    let _ = tick_voice(&mut resumed);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().send_attempts, attempts);
    assert_eq!(harness.lock().transcriptions, 1);
}

#[test]
fn uncertain_voice_input_preserves_checkpoint_without_audio_text_or_replay() {
    let (directory, harness, mut router) = voice_fixture("idle", "private transcript sentinel");
    queue_voice(&router, &harness, 1);
    harness.lock().fail_input = true;
    assert!(tick_voice(&mut router).is_err());
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("private transcript sentinel"))
    }));
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    for private in [
        "private transcript sentinel",
        "private-voice-file",
        "private-voice-identity",
    ] {
        assert!(!checkpoint.contains(private));
    }
    drop(router);
    harness.lock().fail_input = false;
    let mut resumed = reopen(&directory, &harness);
    resumed.transcriber = Some(Arc::new(FakeTranscriber {
        harness: harness.clone(),
        text: "must not replay".into(),
    }));
    let _ = tick_voice(&mut resumed);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().transcriptions, 1);
    assert!(matches!(
        resumed.state.topics[0].pending,
        Some(Pending::Input { sequence: 1 })
    ));
}

#[test]
fn completion_changes_title_without_input_or_readiness_notice() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    assert!(router.state.topics[0].name.starts_with("▶ "));
    let notices = harness.lock().sent.len();
    harness.lock().agents[0]["state"] = json!("input");
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "✓ project / Worker");
    assert_eq!(harness.lock().sent.len(), notices);
    harness.lock().agents[0]["state"] = json!("idle");
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.len(), 1);
    assert_eq!(harness.lock().sent.len(), notices);
    assert!(harness.lock().updates.is_empty());
}

#[test]
fn a_starting_agent_shows_it_in_its_topic_name() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("unknown");
    harness.lock().agents[0]["starting"] = json!(true);
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "◌ project / Worker");
    assert_eq!(
        crate::app_wire::parse_name("◌ project / Worker"),
        (crate::app_wire::TopicState::Starting, "project / Worker")
    );
}

#[test]
fn an_untitled_agent_keeps_its_topic_name() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().agents[0]["title"] = json!("");
    harness.lock().agents[0]["state"] = json!("idle");
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "✓ project / Worker");
}

#[test]
fn delete_no_cancels_and_duplicate_callbacks_do_not_mutate() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    let click = delete_click(&router, false);
    router.handle(&click).unwrap();
    assert_eq!(harness.lock().cleared_keyboards.len(), 1);
    assert!(
        harness.lock().edits.last().unwrap().2["text"]
            .as_str()
            .unwrap()
            .contains("cancelled")
    );
    assert!(harness.lock().lifecycle.is_empty());
    let mut replay = click;
    replay.callback.as_mut().unwrap().data = "x:1:yes".into();
    router.handle(&replay).unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    assert_eq!(harness.lock().agents[0]["id"], "live-a");
}

#[test]
fn delete_rejects_wrong_destination_message_owner_and_restart() {
    let (directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    let valid = delete_click(&router, true);
    for kind in ["owner", "topic", "message", "token"] {
        let mut invalid = valid.clone();
        match kind {
            "owner" => invalid.authorized = false,
            "topic" => invalid.destination.thread = Some("other".into()),
            "message" => invalid.callback.as_mut().unwrap().message_id = "other".into(),
            _ => invalid.callback.as_mut().unwrap().data = "x:0:yes".into(),
        }
        router.handle(&invalid).unwrap();
    }
    assert!(harness.lock().lifecycle.is_empty());
    assert!(harness.lock().cleared_keyboards.is_empty());
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.handle(&valid).unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    assert!(harness.lock().cleared_keyboards.is_empty());
}

#[test]
fn delete_needs_acknowledged_resolved_controls_before_shutdown() {
    for failure in ["ack", "keyboard", "edit"] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        update(&mut router, &harness, 1, "/delete", false);
        router.tick().unwrap();
        let click = delete_click(&router, true);
        if failure == "ack" {
            harness.lock().fail_callback = true;
        } else if failure == "keyboard" {
            harness.lock().fail_edit = true;
        } else {
            harness.lock().fail_edit_only = true;
        }
        assert!(router.handle(&click).is_err());
        assert!(harness.lock().lifecycle.is_empty());
        harness.lock().fail_callback = false;
        harness.lock().fail_edit = false;
        harness.lock().fail_edit_only = false;
        router.handle(&click).unwrap();
        assert!(harness.lock().lifecycle.is_empty());
    }
}

#[test]
fn old_delete_confirmation_cannot_shutdown_replacement_or_ambiguous_agent() {
    for change in [
        "process",
        "conversation",
        "duplicate",
        "approval",
        "question",
        "native-question",
        "missing",
    ] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        update(&mut router, &harness, 1, "/delete", false);
        router.tick().unwrap();
        let click = delete_click(&router, true);
        {
            let mut h = harness.lock();
            match change {
                "process" => h.agents[0]["process_key"] = json!("replacement"),
                "conversation" => {
                    h.agents[0]["conversation_key"] = json!("process-a");
                    h.agents[0]["session_id"] = json!("");
                }
                "duplicate" => {
                    let copy = h.agents[0].clone();
                    h.agents.push(copy);
                }
                "approval" => h.agents[0]["state"] = json!("approval"),
                "missing" => h.agents.clear(),
                _ => h.agents[0]["question_pending"] = json!(true),
            }
        }
        if change == "native-question" {
            pending_question(&harness);
            harness.lock().agents[0]["question_pending"] = json!(false);
        }
        assert!(router.handle(&click).is_err(), "{change}");
        assert!(harness.lock().lifecycle.is_empty(), "{change}");
        assert!(router.state.topics[0].pending.is_none());
    }
}

#[test]
fn telegram_stop_terminates_once_and_preserves_archived_topic() {
    for state in ["idle", "input", "running"] {
        let (_directory, harness, mut router) = platform_fixture(state, true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone();
        update(&mut router, &harness, 1, "/stop", false);
        router.tick().unwrap();
        assert_eq!(harness.lock().lifecycle, ["terminated"]);
        assert!(harness.lock().deleted_topics.is_empty());
        assert!(router.state.topics[0].closed);
        assert!(!router.state.topics[0].deleted);
        assert_eq!(router.state.topics[0].destination, destination);
        update(&mut router, &harness, 2, "/stop", false);
        router.tick().unwrap();
        assert_eq!(harness.lock().lifecycle, ["terminated"]);
    }
}

#[test]
fn telegram_stop_blocks_approval_questions_and_uncertain_retry() {
    for blocked in [
        "approval",
        "unknown",
        "question",
        "native-question",
        "rejected",
        "uncertain",
    ] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        match blocked {
            "approval" | "unknown" => harness.lock().agents[0]["state"] = json!(blocked),
            "question" => harness.lock().agents[0]["question_pending"] = json!(true),
            "native-question" => {
                pending_question(&harness);
                harness.lock().agents[0]["question_pending"] = json!(false);
            }
            "rejected" => harness.lock().reject_close = true,
            _ => harness.lock().fail_close = true,
        }
        update(&mut router, &harness, 1, "/stop", false);
        let _ = router.tick();
        assert!(harness.lock().lifecycle.is_empty());
        assert!(harness.lock().deleted_topics.is_empty());
        if blocked == "uncertain" {
            drop(router);
            let mut router = reopen(&directory, &harness);
            update(&mut router, &harness, 2, "/stop", false);
            let _ = router.tick();
            assert_eq!(
                harness
                    .lock()
                    .calls
                    .iter()
                    .filter(|(name, _)| name == "close_agent")
                    .count(),
                1
            );
            assert!(matches!(
                router.state.topics[0].pending,
                Some(Pending::Terminate { .. })
            ));
        }
    }
}

#[test]
fn telegram_stop_allows_prompt_to_resume_exact_saved_conversation() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.history[0]["id"] = json!("archive-a");
        h.history[0]["cwd"] = json!("/owned");
        let mut resumed = agent("idle");
        resumed["id"] = json!("resumed");
        resumed["process_key"] = json!("process-resumed");
        h.resumed_agents = Some(vec![resumed]);
    }
    update(&mut router, &harness, 2, "continue saved work", false);
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness), [json!({"id":"archive-a"})]);
    assert!(harness.lock().calls.iter().any(|(name, args)| {
        name == "send_message" && args == &json!({"id":"resumed","text":"continue saved work"})
    }));
    assert_eq!(router.state.topics[0].destination, destination);
    assert!(harness.lock().deleted_topics.is_empty());
    assert_eq!(harness.lock().creates, 1);
}

#[test]
fn local_prepared_recovery_requires_exit_and_retains_history_tombstone() {
    for exited in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let notifications = directory.path().join("notifications");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&notifications)
            .unwrap();
        let harness = Arc::new(Mutex::new(Harness {
            telegram: true,
            agents: vec![agent("idle")],
            ..Harness::default()
        }));
        let mut router = open(
            notifications.join("state.json"),
            harness.clone(),
            "",
            Arc::new(AtomicBool::new(false)),
        );
        router.tick().unwrap();
        local_request(&mut router, &harness, DeletionState::Prepared);
        if exited {
            harness.lock().agents.clear();
        }
        router.tick().unwrap();
        let state = harness.lock().deletions[0].state;
        assert_eq!(
            state,
            if exited {
                DeletionState::Deleted
            } else {
                DeletionState::Prepared
            }
        );
        assert_eq!(harness.lock().deleted_topics.len(), usize::from(exited));
        assert!(
            harness
                .lock()
                .calls
                .iter()
                .all(|(name, _)| name != "close_agent")
        );
    }
}

fn local_request(
    router: &mut Router,
    harness: &Arc<Mutex<Harness>>,
    state: DeletionState,
) -> Deletion {
    let topic = &router.state.topics[0];
    let request = Deletion {
        id: "1-1-1".into(),
        provider: topic.provider.to_string(),
        conversation_key: topic.conversation_key.clone(),
        process_key: topic.process_key.clone(),
        topics: vec![muxscope_protocol::TopicRef {
            account: router.transport.account().into(),
            owner: router.transport.owner().into(),
            destination: topic.destination.clone().unwrap(),
        }],
        state,
        process_exited: true,
    };
    harness.lock().deletions.push(request.clone());
    request
}

#[test]
fn local_deletion_survives_worker_downtime_and_only_removes_selected_topic() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    let mut other = agent("running");
    other["id"] = json!("live-b");
    other["conversation_key"] = json!("conversation-b");
    other["process_key"] = json!("process-b");
    other["session_id"] = json!("session-b");
    harness.lock().agents.push(other.clone());
    router.tick().unwrap();
    let selected = router.state.topics[0].destination.clone().unwrap();
    let request = local_request(&mut router, &harness, DeletionState::Ready);
    harness.lock().agents = vec![other];
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().deleted_topics, [selected]);
    assert!(router.state.topics[0].deleted);
    assert!(!router.state.topics[1].deleted);
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Deleted);
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .all(|(name, _)| name != "close_agent")
    );
    let mut late = agent("running");
    late["conversation_key"] = json!(request.conversation_key);
    late["process_key"] = json!(request.process_key);
    harness.lock().agents.push(late);
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 2);
    assert_eq!(harness.lock().deleted_topics.len(), 1);
}

#[test]
fn local_uncertain_topic_deletion_never_replays_after_restart() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    local_request(&mut router, &harness, DeletionState::Ready);
    harness.lock().agents.clear();
    harness.lock().fail_delete = true;
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Uncertain);
    drop(router);
    harness.lock().fail_delete = false;
    let mut router = reopen(&directory, &harness);
    let _ = router.tick();
    assert_eq!(harness.lock().deleted_topics.len(), 1);
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .all(|(name, _)| name != "close_agent")
    );
}

#[test]
fn local_delete_rejects_replacement_or_changed_destination_without_dispatch() {
    for replacement in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        local_request(&mut router, &harness, DeletionState::Ready);
        if replacement {
            harness.lock().agents[0]["process_key"] = json!("replacement");
        } else {
            harness.lock().agents.clear();
            router.state.topics[0].destination.as_mut().unwrap().thread =
                Some("replacement".into());
            router.save().unwrap();
        }
        router.tick().unwrap();
        assert!(harness.lock().deleted_topics.is_empty());
        assert!(
            harness
                .lock()
                .calls
                .iter()
                .all(|(name, _)| name != "close_agent")
        );
        assert_eq!(harness.lock().deletions[0].state, DeletionState::Blocked);
    }
}

fn delete_click(router: &Router, yes: bool) -> Incoming {
    let confirmation = router.delete_confirmations.values().next().unwrap();
    let mut update = rich_update(100, confirmation.destination.clone());
    update.message_id = None;
    update.callback = Some(super::super::Callback {
        id: "delete-callback".into(),
        data: format!("{}:{}", confirmation.token, if yes { "yes" } else { "no" }),
        message_id: confirmation.message_id.clone(),
    });
    update
}

/// A chat whose agent, history, and project are gone, as one made before
/// removing a project ended its chats.
fn orphan(harness: &Arc<Mutex<Harness>>, router: &mut Router) {
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history.clear();
    }
    router.state.topics[0].closed = true;
    router.save().unwrap();
}

#[test]
fn an_orphan_chat_whose_process_the_core_proves_gone_is_deleted() {
    let (_directory, harness, mut router) = fixture("idle");
    orphan(&harness, &mut router);
    harness.lock().gone = (true, true);
    let destination = router.state.topics[0].destination.clone().unwrap();
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    // Nothing to stop: its chat goes, through the confirmed path.
    assert!(!harness.lock().lifecycle.contains(&"terminated"));
    assert_eq!(harness.lock().deleted_topics, [destination]);
    assert!(router.state.topics[0].deleted);
}

#[test]
fn an_orphan_chat_whose_process_is_not_proven_gone_is_kept() {
    let (_directory, harness, mut router) = fixture("idle");
    orphan(&harness, &mut router);
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    assert!(router.handle(&delete_click(&router, true)).is_err());
    assert!(harness.lock().deleted_topics.is_empty());
    assert!(!router.state.topics[0].deleted);
}

#[test]
fn a_prompt_to_an_orphan_chat_says_plainly_it_cannot_continue() {
    let (_directory, harness, mut router) = fixture("idle");
    orphan(&harness, &mut router);
    harness.lock().gone = (true, true);
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    let texts = sent_texts(&harness);
    assert_eq!(
        texts,
        [
            "Nothing was submitted and this prompt will not be replayed. This conversation's project was removed; delete it or start a new chat"
        ]
    );
    // Without a project removed, the same plain way out.
    harness.lock().gone = (false, false);
    update(&mut router, &harness, 2, "again", false);
    router.tick().unwrap();
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("its saved conversation is gone"))
    );
}

#[test]
fn delete_deletes_the_conversation_as_the_chooser_does_once_its_exit_is_in_the_history() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let topic = &router.state.topics[0];
    let exited = json!({"id": "history-1", "conversation_key": topic.conversation_key,
            "process_key": topic.process_key, "provider": topic.provider, "exited": true});
    harness.lock().history = vec![exited];
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    let click = delete_click(&router, true);
    router.handle(&click).unwrap();
    // Stopped first; then its history entry goes, and the topic with the
    // deletion request that brings, never deleted here on its own.
    assert_eq!(
        harness.lock().lifecycle,
        ["terminated", "conversation deleted"]
    );
    assert!(harness.lock().deleted_topics.is_empty());
    assert!(harness.lock().history.is_empty());
    let calls: Vec<String> = harness
        .lock()
        .calls
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let at = |name: &str| calls.iter().position(|call| call == name).unwrap();
    assert!(at("close_agent") < at("plan_history_deletion"));
    assert!(at("plan_history_deletion") < at("delete_history"));
}

#[test]
fn delete_terminates_before_removing_topic_and_stays_deleted_until_resumed() {
    let (directory, harness, mut router) = fixture("running");
    // The worker cannot plan its conversation's deletion: its topic goes alone.
    harness.lock().refuse_history_plan = true;
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    let click = delete_click(&router, true);
    router.handle(&click).unwrap();
    router.handle(&click).unwrap();
    assert_eq!(harness.lock().lifecycle, ["terminated", "deleted"]);
    assert_eq!(
        harness.lock().deleted_topics,
        std::slice::from_ref(&destination)
    );
    assert!(harness.lock().agents.is_empty());
    drop(router);
    // Even rediscovery of this conversation must not recreate the topic.
    harness.lock().agents = vec![agent("idle")];
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    update(&mut router, &harness, 2, "/help", false);
    let sent = harness.lock().send_attempts;
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(harness.lock().lifecycle, ["terminated", "deleted"]);
    assert_eq!(harness.lock().send_attempts, sent);
    // Another process of the conversation, not proven a replacement of
    // the deleted one, gets nothing either.
    harness.lock().agents[0]["process_key"] = json!("process-resumed");
    harness.lock().agents[0]["id"] = json!("live-resumed");
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    assert!(router.state.topics[0].deleted);
    // Once the core proves the deleted process exited and this one holds the
    // conversation, the resumed conversation gets a new topic in its place.
    harness
        .lock()
        .replaced
        .push(("process-a".into(), "process-resumed".into()));
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 2);
    assert_eq!(router.state.topics.len(), 1);
    let topic = &router.state.topics[0];
    assert!(!topic.deleted && !topic.closed && topic.pending.is_none());
    assert_eq!(topic.process_key, "process-resumed");
    assert_ne!(topic.destination.as_ref(), Some(&destination));
    assert_eq!(harness.lock().deleted_topics, [destination]);
}

#[test]
fn deletion_does_not_replay_uncertain_termination_or_topic_removal() {
    for fail_close in [true, false] {
        let (directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        harness.lock().fail_close = fail_close;
        harness.lock().fail_delete = !fail_close;
        harness.lock().refuse_history_plan = true;
        update(&mut router, &harness, 1, "/delete", false);
        router.tick().unwrap();
        assert!(router.handle(&delete_click(&router, true)).is_err());
        assert_eq!(
            harness.lock().deleted_topics.len(),
            usize::from(!fail_close)
        );
        drop(router);
        let mut router = reopen(&directory, &harness);
        let _ = router.tick();
        update(&mut router, &harness, 2, "/delete", false);
        let _ = router.tick();
        assert_eq!(
            harness
                .lock()
                .calls
                .iter()
                .filter(|(name, _)| name == "close_agent")
                .count(),
            1
        );
        assert_eq!(
            harness.lock().deleted_topics.len(),
            usize::from(!fail_close)
        );
        assert!(router.state.topics[0].pending.is_some());
    }
}

#[test]
fn deleting_old_topic_never_terminates_a_different_conversation() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let old_destination = router.state.topics[0].destination.clone().unwrap();
    let mut replacement = agent("running");
    replacement["id"] = json!("replacement");
    replacement["session_id"] = json!("different-session");
    replacement["conversation_key"] = json!("different-conversation");
    harness.lock().agents = vec![replacement];
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    assert_eq!(harness.lock().lifecycle, ["deleted"]);
    assert_eq!(harness.lock().deleted_topics, [old_destination]);
    assert_eq!(harness.lock().agents[0]["id"], "replacement");
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "close_agent")
    );
}

#[test]
fn root_unauthorized_and_rejected_deletions_preserve_process_and_topic() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    router.master_project = "project".into();
    update(&mut router, &harness, 1, "/delete", true);
    router.tick().unwrap();
    update(&mut router, &harness, 2, "/delete", false);
    harness.lock().updates.last_mut().unwrap().3 = false;
    router.tick().unwrap();
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .all(|(name, _)| name != "close_agent")
    );
    harness.lock().reject_close = true;
    update(&mut router, &harness, 3, "/delete", false);
    router.tick().unwrap();
    router.handle(&delete_click(&router, true)).unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    assert!(harness.lock().deleted_topics.is_empty());
    assert_eq!(harness.lock().agents[0]["id"], "live-a");
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn archived_topic_replaces_stale_status_once_and_reactivates() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    // Existing archives can retain an old OMP prompt prefix after the running marker.
    router.state.topics[0].name = "▶ project / > Worker".into();
    router.state.topics[0].closed = true;
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["■ project / Worker"]);
    harness.lock().agents = vec![agent("input")];
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.last().unwrap(), "✓ project / Worker");
    assert_eq!(router.state.topics[0].destination, destination);
    assert!(!router.state.topics[0].closed);
}

#[test]
fn exited_agent_archives_its_topic_silently() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let sent = harness.lock().sent.len();
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
    assert!(harness.lock().renamed.is_empty());
    let after = harness.lock().sent.len();
    assert_eq!(after, sent, "{:?}", sent_text(&harness));
}

#[test]
fn exited_topic_takes_the_name_its_owner_gave_the_conversation() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let key = router.state.topics[0].conversation_key.clone();
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(harness.lock().renamed.is_empty());
    harness.lock().history = vec![
        json!({"conversation_key": key, "title": "Worker", "named": false}),
        json!({"conversation_key": "other", "title": "Elsewhere", "named": true}),
    ];
    router.tick().unwrap();
    assert!(harness.lock().renamed.is_empty());
    harness.lock().history =
        vec![json!({"conversation_key": key, "title": "Coach", "named": true})];
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["■ project / Coach"]);
}

#[test]
fn exited_idle_agent_shows_exited_where_renames_are_silent() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().silent_renames = true;
    router.tick().unwrap();
    let sent = harness.lock().sent.len();
    harness.lock().agents.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
    assert_eq!(harness.lock().renamed, ["■ project / Worker"]);
    assert_eq!(harness.lock().sent.len(), sent, "{:?}", sent_text(&harness));
}

#[test]
fn a_topic_seen_again_says_resumed_only_when_another_process_took_it_back() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let resumed = |harness: &Arc<Mutex<Harness>>| {
        sent_text(harness)
            .iter()
            .filter(|text| text.contains("Agent resumed in this conversation"))
            .count()
    };
    // The same process again, as after the worker restarted: nothing resumed.
    router.state.topics[0].closed = true;
    router.tick().unwrap();
    assert!(!router.state.topics[0].closed);
    assert_eq!(resumed(&harness), 0, "{:?}", sent_text(&harness));
    // A new process took the conversation back.
    router.state.topics[0].closed = true;
    router.state.topics[0].process_key = "the-exited-process".into();
    router.tick().unwrap();
    assert!(!router.state.topics[0].closed);
    assert_eq!(resumed(&harness), 1, "{:?}", sent_text(&harness));
}

#[test]
fn brief_unknown_state_keeps_the_topic_quiet() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let name = router.state.topics[0].name.clone();
    let sent = harness.lock().sent.len();
    harness.lock().agents = vec![agent("unknown")];
    let _ = router.tick();
    let _ = router.tick();
    assert_eq!(router.state.topics[0].name, name);
    let after = harness.lock().sent.len();
    assert_eq!(after, sent, "{:?}", sent_text(&harness));
    let key = router.unknown_since.keys().next().unwrap().clone();
    router
        .unknown_since
        .insert(key, Instant::now() - UNKNOWN_GRACE);
    let _ = router.tick();
    assert_eq!(router.state.topics[0].name, "○ project / Worker");
    // Its name says so; nothing is posted into the topic.
    assert_eq!(harness.lock().sent.len(), sent, "{:?}", sent_text(&harness));
}

#[test]
fn switched_conversation_loses_old_running_marker_without_rebinding() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    let mut replacement = agent("input");
    replacement["id"] = json!("replacement");
    replacement["conversation_key"] = json!("different-conversation");
    replacement["session_id"] = json!("different-session");
    replacement["title"] = json!("Different task");
    harness.lock().agents = vec![replacement];
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].name, "○ project / Worker");
    assert_eq!(router.state.topics[0].destination, destination);
    assert!(!router.state.topics[0].closed);
    update(
        &mut router,
        &harness,
        1,
        "must not reach the new conversation",
        false,
    );
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    harness.lock().agents = vec![agent("input")];
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].name, "✓ project / Worker");
}

#[test]
fn leading_status_preserves_unicode_title_limit() {
    let mut value = agent("running");
    value["project"] = json!("p");
    value["title"] = json!("🚀".repeat(100));
    let agent: Agent = serde_json::from_value(value).unwrap();
    let name = topic_name(&agent, false);
    assert!(name.starts_with("▶ p / "));
    assert_eq!(name.encode_utf16().count(), 128);
    assert!(name.ends_with('🚀'));
}

#[test]
fn topic_rename_compares_visible_name_and_survives_restart() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["title"] = json!("Worker \t\n");
    router.tick().unwrap();
    assert!(harness.lock().renamed.is_empty());
    harness.lock().agents[0]["title"] = json!("New title");
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.len(), 1);
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().agents[0]["title"] = json!("New title ");
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.len(), 1);
}

#[test]
fn uncertain_rename_routes_input_and_final_replies_once_across_restart() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let confirmed = router.state.topics[0].name.clone();
    {
        let mut harness = harness.lock();
        harness.agents[0]["title"] = json!("New title");
        harness.rename_outcomes.push_back(RenameOutcome::Uncertain);
        harness.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("reply", "final reply")], false),
        );
    }
    update(&mut router, &harness, 1, "private prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(replies(&harness), ["final reply"]);
    assert_eq!(router.state.topics[0].name, confirmed);
    assert!(router.state.topics[0].pending.is_none());
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    resumed.state.topics[0].rename_after_ms = Some(0);
    resumed.tick().unwrap();
    resumed.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["✓ project / New title"]);
    assert_eq!(harness.lock().confirmed_names, ["✓ project / New title"]);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(replies(&harness), ["final reply"]);
    update(&mut resumed, &harness, 2, "/agents", false);
    resumed.tick().unwrap();
    assert!(harness.lock().sent.iter().any(|message| {
        message["text"].as_str().is_some_and(|text| {
            text.contains("topic title uncertain") && !text.contains("private prompt")
        })
    }));
}

#[test]
fn unknown_rename_target_never_reads_or_replays_and_lifecycle_continues() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    router.state.topics[0].rename = Some(RenameIntent { name: None });
    router.save().unwrap();
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    {
        let mut harness = harness.lock();
        harness.agents[0]["id"] = json!("replacement");
        harness.agents[0]["process_key"] = json!("replacement-process");
        harness.agents[0]["title"] = json!("Changed title");
    }
    update(&mut resumed, &harness, 1, "new owner input", false);
    resumed.tick().unwrap();
    assert_eq!(mutations(&harness)[0].1["id"], "replacement");
    assert_eq!(resumed.state.topics[0].process_key, "replacement-process");
    harness.lock().agents.clear();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("reply", "last reply")], false),
    );
    resumed.tick().unwrap();
    resumed.tick().unwrap();
    assert!(resumed.state.topics[0].closed);
    assert_eq!(replies(&harness), ["last reply"]);
    harness.lock().agents.push(agent("idle"));
    resumed.tick().unwrap();
    assert!(!resumed.state.topics[0].closed);
    assert!(harness.lock().renamed.is_empty());
    assert!(harness.lock().confirmed_names.is_empty());
    let persisted: Value =
        serde_json::from_slice(&fs::read(directory.path().join("state.json")).unwrap()).unwrap();
    assert_eq!(persisted["topics"][0]["rename"], json!({"name":null}));
    assert!(persisted["topics"][0]["pending"].is_null());
}

#[test]
fn confirmed_rename_uses_only_read_and_clears_exact_target() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents[0]["title"] = json!("New title");
        harness.rename_outcomes.push_back(RenameOutcome::Uncertain);
    }
    router.tick().unwrap();
    router.state.topics[0].rename_after_ms = Some(0);
    harness.lock().remote_name = Some("✓ project / New title".into());
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed.len(), 1);
    assert_eq!(harness.lock().confirmed_names, ["✓ project / New title"]);
    assert_eq!(router.state.topics[0].name, "✓ project / New title");
    assert!(router.state.topics[0].rename.is_none());
}

#[test]
fn failed_rename_confirmation_is_throttled_without_blocking_delivery() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    router.state.topics[0].rename = Some(RenameIntent {
        name: Some("✓ project / Earlier title".into()),
    });
    harness.lock().fail_confirm = true;
    update(&mut router, &harness, 1, "first input", false);
    router.tick().unwrap();
    router.tick().unwrap();
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    update(&mut resumed, &harness, 2, "second input", false);
    resumed.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 2);
    assert_eq!(
        harness.lock().confirmed_names,
        ["✓ project / Earlier title"]
    );
    assert!(harness.lock().renamed.is_empty());
    assert!(resumed.state.topics[0].rename.is_some());
}

#[test]
fn deferred_rename_routes_and_uses_latest_name_after_durable_cooldown() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents[0]["title"] = json!("Rejected title");
        harness
            .rename_outcomes
            .push_back(RenameOutcome::Deferred(Duration::from_secs(60)));
        harness.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("reply", "rate limited final")], false),
        );
    }
    update(&mut router, &harness, 1, "input while rate limited", false);
    router.tick().unwrap();
    assert!(router.state.topics[0].rename.is_none());
    assert_eq!(replies(&harness), ["rate limited final"]);
    assert_eq!(mutations(&harness).len(), 1);
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    harness.lock().agents[0]["title"] = json!("Latest title");
    resumed.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["✓ project / Rejected title"]);
    resumed.state.topics[0].rename_after_ms = Some(0);
    resumed.tick().unwrap();
    assert_eq!(
        harness.lock().renamed,
        ["✓ project / Rejected title", "✓ project / Latest title"]
    );
    assert!(harness.lock().confirmed_names.is_empty());
    assert_eq!(resumed.state.topics[0].name, "✓ project / Latest title");
}

#[test]
fn rename_read_failure_before_dispatch_does_not_poison_routing() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.agents[0]["title"] = json!("New title");
        harness.fail_rename_read = true;
    }
    update(
        &mut router,
        &harness,
        1,
        "input despite read failure",
        false,
    );
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().rename_reads, 1);
    assert!(harness.lock().renamed.is_empty());
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.topics[0].rename.is_none());
    harness.lock().fail_rename_read = false;
    router.state.topics[0].rename_after_ms = Some(0);
    router.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["✓ project / New title"]);
}

#[test]
fn rename_persistence_failure_prevents_further_side_effects() {
    for after_dispatch in [false, true] {
        let (directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let attempts = harness.lock().send_attempts;
        let path = directory.path().join("state.json");
        harness.lock().agents[0]["title"] = json!("New title");
        if after_dispatch {
            harness.lock().break_store_on_rename = Some(path);
        } else {
            fs::write(path, b"external repair in progress").unwrap();
        }
        harness.lock().batches.insert(
            Some("baseline".into()),
            batch("finished", &[("reply", "must not send")], false),
        );
        update(&mut router, &harness, 1, "must not submit", false);
        assert!(router.tick().is_err());
        assert!(router.tick().is_err());
        assert!(router.store.broken);
        assert_eq!(harness.lock().renamed.len(), usize::from(after_dispatch));
        assert_eq!(harness.lock().send_attempts, attempts);
        assert!(harness.lock().confirmed_names.is_empty());
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn stop_after_rename_prevents_delivery_and_input() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["title"] = json!("New title");
    harness.lock().stop_after_rename = Some(router.stop.clone());
    update(&mut router, &harness, 1, "must not submit", false);
    let attempts = harness.lock().send_attempts;
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().renamed.len(), 1);
    assert_eq!(harness.lock().send_attempts, attempts);
    assert!(mutations(&harness).is_empty());
}

#[test]
fn cosmetic_intent_never_overwrites_uncertain_input_or_reply() {
    for pending in [
        Pending::Input { sequence: 1 },
        Pending::Reply {
            message_id: "reply".into(),
            chunk: 0,
            started_ms: Some(chrono::Utc::now().timestamp_millis()),
        },
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let expected = serde_json::to_value(&pending).unwrap();
        router.state.topics[0].pending = Some(pending);
        router.state.topics[0].rename = Some(RenameIntent {
            name: Some("✓ project / Previous title".into()),
        });
        router.save().unwrap();
        harness.lock().agents[0]["title"] = json!("New title");
        update(&mut router, &harness, 2, "must not submit", false);
        assert!(router.tick().is_err());
        assert!(
            router
                .rename_topic(0, "✓ project / New title".into())
                .is_err()
        );
        assert_eq!(
            serde_json::to_value(&router.state.topics[0].pending).unwrap(),
            expected
        );
        assert!(harness.lock().renamed.is_empty());
        assert!(harness.lock().confirmed_names.is_empty());
        assert!(mutations(&harness).is_empty());
        assert!(replies(&harness).is_empty());
    }
}

#[test]
fn uncertain_title_keeps_native_question_controls_working() {
    let (_directory, harness, mut router) = fixture("input");
    router.tick().unwrap();
    router.state.topics[0].rename = Some(RenameIntent { name: None });
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "2");
    click(&harness, 1, destination.clone(), &data);
    router.tick().unwrap();
    click(&harness, 2, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert_eq!(
        native_answers(&harness)[0]["answers"][0]["selected_options"],
        json!(["Choice B sentinel"])
    );
    assert!(harness.lock().renamed.is_empty());
    assert!(mutations(&harness).is_empty());
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.topics[0].rename.is_some());
}

#[test]
fn unrepresentable_rename_deferral_never_retries_early() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["title"] = json!("Rate limited title");
    harness
        .lock()
        .rename_outcomes
        .push_back(RenameOutcome::Deferred(Duration::MAX));
    router.tick().unwrap();
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    harness.lock().agents[0]["title"] = json!("Latest title");
    update(
        &mut resumed,
        &harness,
        1,
        "input during long deferral",
        false,
    );
    resumed.tick().unwrap();
    assert_eq!(harness.lock().renamed, ["✓ project / Rate limited title"]);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(resumed.state.topics[0].rename_after_ms, Some(i64::MAX));
    assert!(resumed.state.topics[0].rename.is_none());
}

#[test]
fn every_provider_routes_to_its_exact_topic_and_survives_restart() {
    let (directory, harness, mut router) = fixture("idle");
    let providers = ["omp", "codex", "claude", "opencode", "gemini", "aider"];
    harness.lock().agents = providers
        .iter()
        .map(|provider| {
            let mut value = agent("idle");
            value["provider"] = json!(provider);
            value["id"] = json!(format!("{provider}-handle"));
            value["process_key"] = json!(format!("{provider}-process"));
            value["conversation_key"] = json!(format!("{provider}-conversation"));
            if matches!(*provider, "gemini" | "aider") {
                value["session_id"] = json!("");
                value["conversation_key"] = value["process_key"].clone();
            }
            value
        })
        .collect();
    router.tick().unwrap();
    let bindings: Vec<_> = router
        .state
        .topics
        .iter()
        .map(|topic| (topic.provider.clone(), topic.destination.clone().unwrap()))
        .collect();
    for (sequence, (provider, destination)) in bindings.iter().enumerate() {
        harness.lock().updates.push((
            sequence as i64,
            format!("prompt for {provider}"),
            destination.clone(),
            true,
        ));
    }
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), providers.len());
    for provider in providers {
        assert!(calls.iter().any(|(name, args)| name == "send_message"
            && args["id"] == format!("{provider}-handle")
            && args["text"] == format!("prompt for {provider}")));
    }
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), providers.len());
    assert_eq!(harness.lock().creates, providers.len());
    assert_eq!(
        router
            .state
            .topics
            .iter()
            .map(|topic| (topic.provider.clone(), topic.destination.clone().unwrap()))
            .collect::<Vec<_>>(),
        bindings
    );
}

#[test]
fn codex_uses_completed_replies_not_terminal_snapshots() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents[0]["provider"] = json!("codex");
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "done",
            &[("codex-final", "**Codex completed reply**")],
            false,
        ),
    );
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["**Codex completed reply**"]);
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .unwrap()
            .contains("UNTRUSTED TERMINAL DATA")
    }));
}

#[test]
fn terminal_providers_deliver_observed_completion_once_without_startup_replay() {
    for provider in ["opencode", "gemini", "aider"] {
        let (directory, harness, mut router) = fixture("unknown");
        harness.lock().agents[0]["provider"] = json!(provider);
        router.tick().unwrap();
        harness.lock().agents[0]["state"] = json!("idle");
        harness.lock().agents[0]["updated_ms"] = json!(1);
        router.tick().unwrap();
        assert!(!harness.lock().sent.iter().any(|message| {
            message["text"]
                .as_str()
                .unwrap()
                .contains("UNTRUSTED TERMINAL DATA")
        }));
        // A quick turn can finish between scans without a visible running state.
        harness.lock().agents[0]["updated_ms"] = json!(2);
        router.tick().unwrap();
        let snapshots = |harness: &Arc<Mutex<Harness>>| {
            harness
                .lock()
                .sent
                .iter()
                .filter(|message| {
                    message["text"]
                        .as_str()
                        .unwrap()
                        .contains("UNTRUSTED TERMINAL DATA")
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        let delivered = snapshots(&harness);
        assert_eq!(delivered.len(), 1, "{provider}");
        assert_eq!(delivered[0]["markdown"], false);
        assert!(
            delivered[0]["text"]
                .as_str()
                .unwrap()
                .contains("not a parsed assistant reply")
        );
        drop(router);
        let mut router = reopen(&directory, &harness);
        router.tick().unwrap();
        assert_eq!(snapshots(&harness), delivered);
        // A resumed process establishes its own baseline, not a completion.
        {
            let mut fixture = harness.lock();
            fixture.agents[0]["id"] = json!("resumed-agent");
            fixture.agents[0]["process_key"] = json!("resumed-process");
            fixture.agents[0]["updated_ms"] = json!(3);
        }
        router.tick().unwrap();
        assert_eq!(snapshots(&harness), delivered);
        harness.lock().agents[0]["updated_ms"] = json!(4);
        router.tick().unwrap();
        assert_eq!(snapshots(&harness).len(), 2, "{provider}");
    }
}

#[test]
fn running_text_is_submitted_once_without_interrupting() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    router.state.topics[0].cursor = None;
    update(
        &mut router,
        &harness,
        1,
        "Continue with this additional instruction.",
        false,
    );
    router.tick().unwrap();
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_message");
    assert_eq!(
        sent[0].1["text"],
        "Continue with this additional instruction."
    );
}

#[test]
fn terminal_snapshot_races_and_unknown_states_do_not_authorize_input() {
    for state in ["approval", "unknown"] {
        let (_directory, harness, mut router) = fixture(state);
        harness.lock().agents[0]["provider"] = json!("gemini");
        router.tick().unwrap();
        update(&mut router, &harness, 1, "must not send", false);
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty());
    }
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["provider"] = json!("gemini");
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("idle");
    let mut changed = harness.lock().agents.clone();
    changed[0]["state"] = json!("approval");
    harness.lock().after_read = Some(changed);
    assert!(router.tick().is_err());
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .unwrap()
            .contains("UNTRUSTED TERMINAL DATA")
    }));
}

fn batch(cursor: &str, messages: &[(&str, &str)], more: bool) -> Value {
    json!({"cursor":cursor,"supported":true,"has_more":more,"reset":false,"untrusted":true,
            "messages":messages.iter().map(|(id,text)| json!({"id":id,"text":text})).collect::<Vec<_>>()})
}

fn open(
    path: PathBuf,
    harness: Arc<Mutex<Harness>>,
    master: &str,
    stop: Arc<AtomicBool>,
) -> Router {
    let transport = Box::new(FakeTransport(harness.clone()));
    open_with(path, harness, master, stop, transport)
}

fn open_with(
    path: PathBuf,
    harness: Arc<Mutex<Harness>>,
    master: &str,
    stop: Arc<AtomicBool>,
    transport: Box<dyn Transport>,
) -> Router {
    let control_harness = harness.clone();
    let backend = Backend::script(move |name, args| {
        let mut harness = control_harness.lock();
        harness.calls.push((name.into(), args.clone()));
        if let Some(refusal) = &harness.refuse_reads
            && name == "read_agent_messages"
        {
            bail!("{refusal}");
        }
        if let Some(refusal) = &harness.machine_refusal
            && matches!(
                name,
                "send_message"
                    | "send_image"
                    | "interrupt_agent"
                    | "close_agent"
                    | "resume_agent"
                    | "create_agent"
            )
        {
            bail!("{refusal}");
        }
        match name {
            "read_agent_page" => {
                let page = args["page"].as_str().unwrap_or_default();
                let data = harness
                    .machine_pages
                    .get(page)
                    .context("machine_unsupported: No such page in the machine.")?;
                Ok(json!({"id":args["id"],"page":page,"data":STANDARD.encode(data)}))
            }
            "read_agent_file_image" => {
                let path = args["path"].as_str().unwrap_or_default();
                let data = harness.machine_files.get(path).context("No such image")?;
                Ok(
                    json!({"id":args["id"],"image":{"mime_type":"image/png","data":STANDARD.encode(data)}}),
                )
            }
            "start_master" => {
                // The worker starts what its own `[master.start]` says.
                assert_eq!(args, json!({}));
                if let Some(path) = &harness.master_start_state {
                    let state: State = serde_json::from_slice(&fs::read(path)?)?;
                    assert_eq!(state.offset, Some(2));
                    assert_eq!(state.update.as_ref().unwrap().sequence, 1);
                }
                if let Some(agents) = harness.started_agents.take() {
                    harness.agents = agents;
                }
                ensure!(!harness.fail_master_start, "Uncertain startup");
                Ok(
                    json!({"target":"$1:@1.%1","tmux_session_id":"$1","window":"@1",
                        "pane":"%1","server_key":"server-exact","project":"project","created":true}),
                )
            }
            "confirm_master_start" => Ok(json!({"confirmed":true})),
            "report_shown" => Ok(json!({})),
            "alerts" => Ok(json!({"alerts":harness.alerts})),
            "live" => Ok(json!({"activities": []})),
            "agent_notes" => Ok(json!({"notes":harness.notes})),
            "people" => Ok(json!({"me": {"name": "ana", "display_name": "Ana"}, "people": []})),
            "person_notes" if args["conversation_key"] == "conversation-a" => {
                Ok(json!({"notes":harness.person_notes}))
            }
            "prompts" => Ok(json!({"prompts":harness.prompts})),
            "deletions_list" => Ok(json!({"requests":harness.deletions})),
            "deletions_transition" => {
                let expected: DeletionState = serde_json::from_value(args["expected"].clone())?;
                let next: DeletionState = serde_json::from_value(args["next"].clone())?;
                ensure!(
                    matches!(
                        (expected, next),
                        (
                            DeletionState::Prepared,
                            DeletionState::Ready | DeletionState::Blocked
                        ) | (
                            DeletionState::Ready,
                            DeletionState::Uncertain
                                | DeletionState::Blocked
                                | DeletionState::Deleted
                        ) | (
                            DeletionState::Uncertain,
                            DeletionState::Deleted | DeletionState::Blocked
                        )
                    ),
                    "Invalid deletion receipt transition"
                );
                let request = harness
                    .deletions
                    .iter_mut()
                    .find(|request| request.id == args["id"])
                    .context("Unknown deletion request")?;
                ensure!(
                    request.state == expected,
                    "Deletion receipt changed; operation not replayed"
                );
                request.state = next;
                Ok(json!({}))
            }
            "deletions_recover_prepared" => {
                let request = harness
                    .deletions
                    .iter_mut()
                    .find(|request| request.id == args["id"])
                    .context("Unknown deletion request")?;
                let recovered = request.state == DeletionState::Prepared && request.process_exited;
                if recovered {
                    request.state = DeletionState::Ready;
                }
                Ok(json!({"recovered":recovered}))
            }
            "process_replaced" => Ok(json!({"replaced":harness.replaced.contains(&(
                args["previous"].as_str().unwrap().to_owned(),
                args["current"].as_str().unwrap().to_owned(),
            ))})),
            "read_agent_history" => {
                harness.history_reads += 1;
                Ok(json!({"supported":true,"messages":harness.transcript_history}))
            }
            "services" => Ok(json!({"services": harness.services})),
            "service_call" if args["method"] == "run_status" => {
                let schedule = args["args"]["schedule"].as_str().unwrap();
                Ok(match harness.runs.get(schedule) {
                    Some((status, eligible)) => json!({"status": status, "eligible": eligible}),
                    None => json!({"status": null}),
                })
            }
            "service_call" if args["method"] == "run_receipt" => {
                let schedule = args["args"]["schedule"].as_str().unwrap().to_owned();
                let status = args["args"]["status"].as_str().unwrap().to_owned();
                harness.runs.get_mut(&schedule).context("Unknown run")?.0 = status;
                Ok(json!({}))
            }
            "service_call" if args["method"] == "projection" => {
                let path = harness
                    .hub_snapshot_path
                    .clone()
                    .context("Personal hub is disabled")?;
                let value: Value = serde_json::from_slice(&fs::read(path)?)?;
                ensure!(
                    value.is_object() && value.get("error").is_none(),
                    "Personal hub error"
                );
                Ok(value)
            }
            "list_agents" => {
                ensure!(!harness.fail_discovery, "discovery unavailable");
                if let Some(listing) = harness.listings.pop_front() {
                    return Ok(json!({"agents":listing}));
                }
                Ok(json!({"agents":harness.agents}))
            }
            "idle_agent_status" => Ok(json!({
                "id":args["id"], "eligible":harness.idle_eligible,
                "reason":if harness.idle_eligible { "safely idle" } else { "unsupported or unsafe" },
                "activity_key":harness.idle_activity.as_deref().unwrap_or("baseline"),
            })),
            "list_history" => Ok(json!({"entries":harness.history})),
            "process_gone" => {
                Ok(json!({"gone": harness.gone.0, "project_removed": harness.gone.1}))
            }
            "plan_history_deletion" => {
                ensure!(!harness.refuse_history_plan, "Refuses a live agent");
                let entry = harness
                    .history
                    .iter()
                    .find(|entry| entry["id"] == args["id"]);
                let entry = entry.context("Unknown history handle")?;
                Ok(json!({"plan": {"conversation_key": entry["conversation_key"]}}))
            }
            "delete_history" => {
                harness.lifecycle.push("conversation deleted");
                let key = args["plan"]["conversation_key"].clone();
                harness
                    .history
                    .retain(|entry| entry["conversation_key"] != key);
                Ok(json!({}))
            }
            "resume_agent" => {
                if let Some(path) = &harness.resume_state_path {
                    let state: State = serde_json::from_slice(&fs::read(path)?)?;
                    assert!(matches!(
                        state.topics[0].pending,
                        Some(Pending::Resume { sequence: 1, .. })
                    ));
                    assert_eq!(state.offset, Some(2));
                }
                if let Some(agents) = harness.resumed_agents.take() {
                    harness.agents = agents;
                }
                ensure!(!harness.fail_resume, "Lost restore receipt");
                let lagging = std::mem::take(&mut harness.listings_after_resume);
                harness.listings.extend(lagging);
                if let Some(receipt) = &harness.resume_receipt {
                    return Ok(receipt.clone());
                }
                Ok(json!({"target":"$1:@1.%1","server_key":"server-exact"}))
            }
            "read_agent" => {
                // As the worker: an agent outside tmux has no terminal, so
                // only a readiness check answers for it, with no text.
                let terminal = harness
                    .agents
                    .iter()
                    .find(|agent| agent["id"] == args["id"])
                    .map(|agent| agent["pane"] != "");
                ensure!(
                    terminal == Some(true) || (terminal.is_some() && args["check_input"] == true),
                    "This agent has no terminal that Muxscope can type into."
                );
                if let Some(agents) = harness.after_read.take() {
                    harness.agents = agents;
                }
                if let Some(stop) = &harness.stop_on_read {
                    stop.store(true, Ordering::Release);
                }
                let text = if terminal == Some(true) {
                    "UNTRUSTED TERMINAL DATA"
                } else {
                    ""
                };
                let mut snapshot = json!({"id":args["id"],"text":text,"untrusted":true});
                if args["check_input"] == true {
                    snapshot["input_ready"] = json!(harness.readiness_block.is_none());
                    snapshot["input_blocked_reason"] = json!(harness.readiness_block);
                }
                Ok(snapshot)
            }
            "read_agent_messages" | "prepare_agent_messages" => {
                if name == "prepare_agent_messages"
                    && let Some(agents) = harness.after_baseline.take()
                {
                    harness.agents = agents;
                }
                if name == "prepare_agent_messages"
                    && let Some(path) = &harness.break_store_on_baseline
                {
                    fs::write(path, b"external repair in progress")?;
                }
                let cursor = args["cursor"].as_str().map(str::to_owned);
                let mut result =
                    harness.batches.get(&cursor).cloned().unwrap_or_else(|| {
                        batch(cursor.as_deref().unwrap_or("baseline"), &[], false)
                    });
                result["id"] = args["id"].clone();
                Ok(result)
            }
            "read_agent_progress" => {
                let mut result = harness.commentary.pop_front().unwrap_or_else(|| {
                    json!({
                        "supported":false,"cursor":"","text":"","turn_id":null,"reset":false
                    })
                });
                result["id"] = args["id"].clone();
                Ok(result)
            }
            "read_agent_todos" => {
                let result = json!({
                    "id":args["id"], "supported":harness.todos.is_some(),
                    "todos":harness.todos.clone().unwrap_or(Value::Null),
                });
                if let Some(agents) = harness.after_todos.take() {
                    harness.agents = agents;
                }
                Ok(result)
            }
            "read_agent_approval" => {
                Ok(json!({"id":args["id"],"approval":harness.approval.clone()}))
            }
            "answer_agent_approval" => {
                if let Some(receipt) = &harness.approval_receipt {
                    return Ok(receipt.clone());
                }
                let id = args["id"].as_str().unwrap();
                if harness
                    .approval
                    .as_ref()
                    .is_none_or(|open| open["id"] != args["approval_id"])
                {
                    return Ok(json!({"id":id,"answered":false,"rejected":true}));
                }
                harness.approval = None;
                for agent in &mut harness.agents {
                    if agent["id"] == id {
                        agent["state"] = json!("running");
                    }
                }
                Ok(json!({"id":id,"answered":true,"allow":args["allow"]}))
            }
            "read_agent_question" => Ok(json!({
                "id":args["id"],"question":harness.questions.get(args["id"].as_str().unwrap()),
                "images_supported":harness.native_images.contains(args["id"].as_str().unwrap()),
            })),
            "answer_agent_question" => {
                ensure!(!harness.fail_input, "question receipt lost");
                if let Some(receipt) = &harness.answer_receipt {
                    return Ok(receipt.clone());
                }
                let id = args["id"].as_str().unwrap();
                if harness.reject_answer
                    || harness
                        .questions
                        .get(id)
                        .is_none_or(|question| question["id"] != args["question_id"])
                {
                    return Ok(json!({"id":id,"submitted":false,"rejected":true}));
                }
                harness.questions.remove(id);
                for agent in &mut harness.agents {
                    if agent["id"] == id {
                        agent["question_pending"] = json!(false);
                        agent["state"] = json!(if args["cancel"] == true {
                            "idle"
                        } else {
                            "running"
                        });
                    }
                }
                Ok(json!({"id":id,"submitted":true}))
            }
            "send_message" | "send_image" => {
                if args["text"] == "/new" && args["require_idle"] == true {
                    if let Some(path) = &harness.reset_state_path {
                        let state: State = serde_json::from_slice(&fs::read(path)?)?;
                        assert!(matches!(
                            state.topics[0].pending,
                            Some(Pending::ConversationReset {
                                sequence: 1,
                                candidate: None,
                                ..
                            })
                        ));
                        assert_eq!(state.offset, Some(2));
                        assert_eq!(state.topics[0].conversation_key, "conversation-a");
                    }
                    if let Some(agents) = harness.after_reset.take() {
                        harness.agents = agents;
                    }
                }
                ensure!(!harness.fail_input, "paste receipt lost");
                if let Some(receipt) = &harness.input_receipt {
                    return Ok(receipt.clone());
                }
                if harness.reject_input {
                    return Ok(json!({"id":args["id"],"submitted":false,"rejected":true}));
                }
                if let Some(stop) = &harness.stop_after_input {
                    stop.store(true, Ordering::Release);
                }
                if let Some(path) = &harness.break_store_after_input {
                    fs::write(path, b"external repair in progress")?;
                }
                Ok(json!({"id":args["id"],"submitted":true,"completed":false}))
            }
            "interrupt_agent" => {
                if let Some(path) = &harness.status_state_path {
                    let state: State = serde_json::from_slice(&fs::read(path)?)?;
                    assert!(matches!(
                        state.topics[0].pending,
                        Some(Pending::Interrupt { .. })
                    ));
                }
                ensure!(!harness.fail_interrupt, "Lost interrupt receipt");
                if harness.refuse_interrupt {
                    return Ok(
                        json!({"id":args["id"],"interrupt_sent":false,"rejected":true,"reason":"not_running"}),
                    );
                }
                Ok(json!({"id":args["id"],"interrupt_sent":true}))
            }
            "mute_agents" => {
                let muted = args["muted"].as_bool().context("Missing muted")?;
                let keys: Vec<String> = args["agents"]
                    .as_array()
                    .context("Missing agents")?
                    .iter()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect();
                let harness = &mut *harness;
                for entry in harness
                    .agents
                    .iter_mut()
                    .chain(harness.history.iter_mut())
                    .filter(|_| !harness.mute_lags)
                {
                    if keys.iter().any(|key| entry["conversation_key"] == **key) {
                        entry["muted"] = json!(muted);
                    }
                }
                Ok(json!({"agents":keys,"muted":muted}))
            }
            "keep_agents" => {
                let kept = args["kept"].as_bool().context("Missing kept")?;
                let keys: Vec<String> = args["agents"]
                    .as_array()
                    .context("Missing agents")?
                    .iter()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect();
                let harness = &mut *harness;
                for entry in harness
                    .agents
                    .iter_mut()
                    .chain(harness.history.iter_mut())
                    .filter(|_| !harness.mute_lags)
                {
                    if keys.iter().any(|key| entry["conversation_key"] == **key) {
                        entry["kept"] = json!(kept);
                        if kept && let Some(entry) = entry.as_object_mut() {
                            entry.remove("deletes_ms");
                        }
                    }
                }
                Ok(json!({"agents":keys,"kept":kept}))
            }
            "close_agent" | "close_idle_agent" => {
                if name == "close_idle_agent"
                    && let Some(path) = &harness.idle_state_path
                {
                    let state: Value = serde_json::from_slice(&fs::read(path)?)?;
                    assert_eq!(state["idle_stops"][0]["phase"], "requested");
                    assert_eq!(
                        state["idle_stops"][0]["process_key"],
                        harness.agents[0]["process_key"]
                    );
                }
                ensure!(!harness.fail_close, "termination receipt lost");
                if harness.reject_close {
                    return Ok(json!({"id":args["id"],"terminated":false,"rejected":true}));
                }
                if let Some(mut entry) = harness
                    .agents
                    .iter()
                    .find(|agent| agent["id"] == args["id"])
                    .cloned()
                {
                    entry["exited"] = json!(true);
                    entry["resumed"] = json!(false);
                    harness.history.push(entry);
                }
                harness.agents.retain(|agent| agent["id"] != args["id"]);
                harness.lifecycle.push("terminated");
                Ok(json!({"id":args["id"],"terminated":true}))
            }
            _ => bail!("Unexpected control operation"),
        }
    });
    Router::open(path, backend, transport, master.into(), stop, None).unwrap()
}

/// The router on the state file in `directory`, as the plugin opens it at each start.
fn reopen(directory: &TempDir, harness: &Arc<Mutex<Harness>>) -> Router {
    open(
        directory.path().join("state.json"),
        harness.clone(),
        "",
        Arc::new(AtomicBool::new(false)),
    )
}

fn fixture(state: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    platform_fixture(state, false)
}

fn platform_fixture(state: &str, telegram: bool) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let directory = tempfile::tempdir().unwrap();
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let harness = Arc::new(Mutex::new(Harness {
        agents: vec![agent(state)],
        telegram,
        ..Harness::default()
    }));
    let router = reopen(&directory, &harness);
    (directory, harness, router)
}

#[test]
fn a_dropped_prompt_is_marked_on_telegram_once_and_never_sent_again() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().input_receipt =
        Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
    update(&mut router, &harness, 42, "held prompt", false);
    router.tick().unwrap();
    // Still waiting: nothing more is shown.
    harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"waiting"})];
    router.receipts.due = true;
    router.tick().unwrap();
    assert_eq!(harness.lock().acknowledgments.len(), 1);
    harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"dropped"})];
    router.receipts.due = true;
    router.tick().unwrap();
    router.receipts.due = true;
    router.tick().unwrap();
    assert_eq!(
        harness.lock().acknowledgments,
        [
            (
                destination.clone(),
                "owner-message-42".into(),
                InputOutcome::Accepted
            ),
            (
                destination,
                "owner-message-42".into(),
                InputOutcome::Rejected
            ),
        ]
    );
    let notices = harness
        .lock()
        .sent
        .iter()
        .filter(|value| value["text"] == receipts::DROPPED)
        .count();
    assert_eq!(notices, 1);
    assert_eq!(
        mutations(&harness).len(),
        1,
        "A dropped prompt is never sent again"
    );
}

#[test]
fn rejected_input_display_failure_never_replays_or_blocks_later_acceptance_and_final() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    {
        let mut h = harness.lock();
        h.reject_input = true;
        h.fail_acknowledgment = true;
        h.acknowledgment_state_path = Some(directory.path().join("state.json"));
    }
    update(&mut router, &harness, 42, "rejected prompt", false);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.notices.is_empty());
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(
        harness.lock().acknowledgments,
        [(
            destination.clone(),
            "owner-message-42".into(),
            InputOutcome::Rejected
        )]
    );
    harness.lock().reject_input = false;
    update(&mut router, &harness, 43, "accepted prompt", false);
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("reply", "completed answer")], false),
    );
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 2);
    assert_eq!(replies(&harness), ["completed answer"]);
    assert_eq!(
        harness.lock().acknowledgments,
        [
            (
                destination.clone(),
                "owner-message-42".into(),
                InputOutcome::Rejected
            ),
            (
                destination,
                "owner-message-43".into(),
                InputOutcome::Accepted
            ),
        ]
    );
}

#[test]
fn rejection_receipts_require_exact_id_and_explicit_false_submission() {
    for receipt in [
        json!({"id":"different-agent","submitted":false,"rejected":true}),
        json!({"id":"live-a","rejected":true}),
        json!({"id":"live-a","submitted":false}),
        json!({"id":"live-a","submitted":false,"rejected":false}),
    ] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        harness.lock().input_receipt = Some(receipt.clone());
        update(&mut router, &harness, 42, "prompt", false);
        assert!(router.tick().is_err(), "{receipt}");
        assert!(matches!(
            router.state.topics[0].pending,
            Some(Pending::Input { sequence: 42 })
        ));
        assert!(harness.lock().acknowledgments.is_empty(), "{receipt}");
        drop(router);
        let mut router = reopen(&directory, &harness);
        let _ = router.tick();
        assert_eq!(mutations(&harness).len(), 1, "{receipt}");
        assert!(harness.lock().acknowledgments.is_empty(), "{receipt}");
    }
}

#[test]
fn confirmed_preflight_refusals_react_without_submitting() {
    for refusal in [
        "approval",
        "unknown",
        "invalid",
        "oversized",
        "blocked",
        "identity",
        "photo",
        "voice-unconfigured",
        "voice-download",
        "transcription",
        "empty-transcription",
        "question",
        "question-mismatch",
        "stale-reply",
        "empty-queue",
    ] {
        let (directory, harness, mut router) = platform_fixture(
            if matches!(refusal, "approval" | "unknown") {
                refusal
            } else {
                "idle"
            },
            true,
        );
        if matches!(refusal, "question" | "question-mismatch") {
            pending_question(&harness);
        }
        tick_voice(&mut router).unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        let mut incoming = rich_update(42, destination.clone());
        incoming.text = Some("owner prompt".into());
        match refusal {
            "invalid" => incoming.text = Some("invalid\u{1}".into()),
            "empty-queue" => incoming.text = Some("/q@owned_bot".into()),
            "oversized" => incoming.text = Some("a".repeat(65537)),
            "blocked" => router.state.topics[0].superseded = true,
            "identity" => {
                let mut changed = agent("idle");
                changed["process_key"] = json!("different-process");
                harness.lock().after_read = Some(vec![changed]);
            }
            "photo" => {
                incoming.photo = Some(super::super::RemotePhoto {
                    id: "missing-photo".into(),
                    unique_id: "photo".into(),
                    size: None,
                })
            }
            "voice-unconfigured" | "voice-download" | "transcription" | "empty-transcription" => {
                incoming.text = None;
                incoming.voice = Some(super::super::RemoteVoice {
                    id: "voice".into(),
                    unique_id: "voice".into(),
                    size: None,
                    duration: 1,
                });
                if refusal != "voice-unconfigured" {
                    router.transcriber = Some(Arc::new(FakeTranscriber {
                        harness: harness.clone(),
                        text: if refusal == "empty-transcription" {
                            ""
                        } else {
                            "spoken"
                        }
                        .into(),
                    }));
                }
                if matches!(refusal, "transcription" | "empty-transcription") {
                    harness.lock().voices.insert(
                        "voice".into(),
                        STANDARD
                            .decode(
                                "UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==",
                            )
                            .unwrap(),
                    );
                    harness.lock().fail_transcription = refusal == "transcription";
                }
            }
            "question-mismatch" | "stale-reply" => incoming.reply_to = Some("stale-menu".into()),
            _ => {}
        }
        harness.lock().acknowledgment_state_path = Some(directory.path().join("state.json"));
        harness.lock().rich_updates.push(incoming);
        let _ = tick_voice(&mut router);
        assert!(mutations(&harness).is_empty(), "{refusal}");
        assert!(native_answers(&harness).is_empty(), "{refusal}");
        assert_eq!(
            harness.lock().acknowledgments,
            [(
                destination,
                "owner-message-42".into(),
                InputOutcome::Rejected
            )],
            "{refusal}"
        );
    }
}

#[test]
fn informational_and_control_commands_do_not_display_input_outcomes() {
    for command in [
        "/help",
        "/agents",
        "/status",
        "/status invalid",
        "/read",
        "/photo missing",
        "/stop",
        "/delete",
        "/q@another_bot",
    ] {
        let (_directory, harness, mut router) = platform_fixture("approval", true);
        router.tick().unwrap();
        update(&mut router, &harness, 42, command, false);
        let _ = router.tick();
        assert!(harness.lock().acknowledgments.is_empty(), "{command}");
    }
}

#[test]
fn accepted_input_reaction_failure_never_replays_or_blocks_replies() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    {
        let mut h = harness.lock();
        h.fail_acknowledgment = true;
        h.acknowledgment_state_path = Some(directory.path().join("state.json"));
    }
    update(&mut router, &harness, 42, "accepted prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(
        harness.lock().acknowledgments,
        [(
            destination.clone(),
            "owner-message-42".into(),
            InputOutcome::Accepted
        )]
    );
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.notices.is_empty());
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("reply", "completed answer")], false),
    );
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["completed answer"]);
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().acknowledgments.len(), 1);
    update(&mut router, &harness, 43, "next prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 2);
    assert_eq!(
        harness.lock().acknowledgments,
        [
            (
                destination.clone(),
                "owner-message-42".into(),
                InputOutcome::Accepted
            ),
            (
                destination,
                "owner-message-43".into(),
                InputOutcome::Accepted
            ),
        ]
    );
}

#[test]
fn input_reactions_require_owner_message_and_confirmed_durable_outcome() {
    for boundary in [
        "unauthorized",
        "callback",
        "no-id",
        "discord",
        "help",
        "approval",
        "rejected",
        "uncertain",
        "shutdown",
        "save-failure",
    ] {
        let (directory, harness, mut router) = platform_fixture(
            if boundary == "approval" {
                "approval"
            } else {
                "idle"
            },
            boundary != "discord",
        );
        router.tick().unwrap();
        let mut incoming = rich_update(42, router.state.topics[0].destination.clone().unwrap());
        incoming.text = Some("owner prompt".into());
        match boundary {
            "unauthorized" => incoming.authorized = false,
            "callback" => {
                incoming.callback = Some(super::super::Callback {
                    id: "callback".into(),
                    data: "stale-question".into(),
                    message_id: "bot-message".into(),
                })
            }
            "no-id" => incoming.message_id = None,
            "help" => incoming.text = Some("/help".into()),
            "rejected" => harness.lock().reject_input = true,
            "uncertain" => harness.lock().fail_input = true,
            "shutdown" => harness.lock().stop_after_input = Some(router.stop.clone()),
            "save-failure" => {
                harness.lock().break_store_after_input = Some(directory.path().join("state.json"))
            }
            _ => {}
        }
        harness.lock().rich_updates.push(incoming);
        let result = router.tick();
        assert_eq!(
            result.is_err(),
            matches!(boundary, "uncertain" | "shutdown" | "save-failure"),
            "{boundary}"
        );
        let expected = if matches!(boundary, "approval" | "rejected") {
            vec![(
                router.state.topics[0].destination.clone().unwrap(),
                "owner-message-42".into(),
                InputOutcome::Rejected,
            )]
        } else {
            Vec::new()
        };
        assert_eq!(harness.lock().acknowledgments, expected, "{boundary}");
        assert_eq!(
            mutations(&harness).len(),
            usize::from(matches!(
                boundary,
                "no-id" | "discord" | "rejected" | "uncertain" | "shutdown" | "save-failure"
            )),
            "{boundary}"
        );
    }
}

#[test]
fn accepted_native_queue_photo_and_voice_react_to_current_owner_message() {
    for kind in ["queue", "photo", "voice"] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        harness.lock().acknowledgment_state_path = Some(directory.path().join("state.json"));
        let destination = router.state.topics[0].destination.clone().unwrap();
        if kind == "voice" {
            harness.lock().voices.insert(
                "private-voice-file".into(),
                STANDARD
                    .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
                    .unwrap(),
            );
            router.transcriber = Some(Arc::new(FakeTranscriber {
                harness: harness.clone(),
                text: "spoken prompt".into(),
            }));
            queue_voice(&router, &harness, 42);
        } else {
            let mut incoming = rich_update(42, destination.clone());
            incoming.text = Some(
                if kind == "queue" {
                    "/queue next prompt"
                } else {
                    "describe"
                }
                .into(),
            );
            if kind == "photo" {
                let mut h = harness.lock();
                h.native_images.insert("live-a".into());
                h.photos.insert("photo".into(), image_bytes());
                incoming.photo = Some(super::super::RemotePhoto {
                    id: "photo".into(),
                    unique_id: "private-photo".into(),
                    size: None,
                });
            }
            harness.lock().rich_updates.push(incoming);
        }
        router.tick().unwrap();
        router.tick().unwrap();
        assert_eq!(
            harness.lock().acknowledgments,
            [(
                destination,
                "owner-message-42".into(),
                InputOutcome::Accepted
            )],
            "{kind}"
        );
        let h = harness.lock();
        let submissions: Vec<_> = h
            .calls
            .iter()
            .filter(|(name, _)| matches!(name.as_str(), "send_message" | "send_image"))
            .collect();
        assert_eq!(submissions.len(), 1, "{kind}");
        assert_eq!(
            submissions[0].0,
            if kind == "photo" {
                "send_image"
            } else {
                "send_message"
            }
        );
    }
}

#[test]
fn typed_question_reacts_only_after_confirmed_outcome() {
    for outcome in [
        "accepted",
        "rejected",
        "uncertain",
        "wrong-id",
        "missing-submitted",
        "callback",
        "callback-rejected",
    ] {
        let (directory, harness, mut router) = platform_fixture("input", true);
        pending_question(&harness);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        harness.lock().acknowledgment_state_path = Some(directory.path().join("state.json"));
        if matches!(outcome, "callback" | "callback-rejected") {
            harness.lock().reject_answer = outcome == "callback-rejected";
            click(&harness, 1, destination, &button(&harness, "1"));
        } else {
            click(
                &harness,
                1,
                destination.clone(),
                &button(&harness, "Other / custom"),
            );
            router.tick().unwrap();
            assert!(harness.lock().acknowledgments.is_empty());
            let mut incoming = rich_update(2, destination);
            incoming.reply_to = Some(harness.lock().send_attempts.to_string());
            incoming.text = Some("typed answer".into());
            let mut h = harness.lock();
            h.reject_answer = outcome == "rejected";
            h.fail_input = outcome == "uncertain";
            h.answer_receipt = match outcome {
                "wrong-id" => {
                    Some(json!({"id":"different-agent","submitted":false,"rejected":true}))
                }
                "missing-submitted" => Some(json!({"id":"live-a","rejected":true})),
                _ => None,
            };
            h.rich_updates.push(incoming);
        }
        assert_eq!(
            router.tick().is_err(),
            matches!(outcome, "uncertain" | "wrong-id"),
            "{outcome}"
        );
        assert_eq!(native_answers(&harness).len(), 1, "{outcome}");
        let expected = if matches!(outcome, "accepted" | "rejected") {
            vec![(
                router.state.topics[0].destination.clone().unwrap(),
                "owner-message-2".into(),
                if outcome == "accepted" {
                    InputOutcome::Accepted
                } else {
                    InputOutcome::Rejected
                },
            )]
        } else {
            Vec::new()
        };
        assert_eq!(harness.lock().acknowledgments, expected, "{outcome}");
        drop(router);
        let mut router = reopen(&directory, &harness);
        let _ = router.tick();
        assert_eq!(native_answers(&harness).len(), 1, "{outcome}");
        assert_eq!(harness.lock().acknowledgments, expected, "{outcome}");
    }
}

fn reset_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.master_project = "project".into();
    {
        let mut h = harness.lock();
        h.agents[0]["process_key"] = json!(muxscope_protocol::process_key(
            "owned-socket",
            "omp",
            123,
            "456"
        ));
        h.agents[0]["tmux_session_id"] = json!("$1");
        h.agents[0]["window"] = json!("@1");
        h.agents[0]["pane"] = json!("%1");
        h.reset_state_path = Some(directory.path().join("state.json"));
    }
    router.tick().unwrap();
    (directory, harness, router)
}

fn reset_agent(harness: &Arc<Mutex<Harness>>) -> Value {
    let mut next = harness.lock().agents[0].clone();
    next["id"] = json!("live-new");
    next["conversation_key"] = json!("conversation-new");
    next["session_id"] = json!("session-new");
    next
}

#[test]
fn claude_reset_commands_are_local_only_without_mutation_or_pending_intent() {
    for master in [false, true] {
        for text in ["/new", "/clear", "/new argument", "/clear argument"] {
            let (_directory, harness, mut router) = platform_fixture("idle", true);
            harness.lock().agents[0]["provider"] = json!("claude");
            if master {
                router.master_project = "project".into();
            }
            router.tick().unwrap();
            let destination = router.state.topics[0].destination.clone();
            let conversation = router.state.topics[0].conversation_key.clone();
            update(&mut router, &harness, 1, text, master);
            router.tick().unwrap();
            assert!(router.state.topics[0].pending.is_none());
            assert_eq!(router.state.topics[0].destination, destination);
            assert_eq!(router.state.topics[0].conversation_key, conversation);
            assert!(mutations(&harness).is_empty());
            assert_eq!(harness.lock().acknowledgments.len(), 1);
            assert_eq!(harness.lock().acknowledgments[0].2, InputOutcome::Rejected);
        }
    }
}

#[test]
fn master_reset_keeps_destination_and_followup_uses_new_session_after_restart() {
    for root in [false, true] {
        let (directory, harness, mut router) = reset_fixture();
        let destination = router.state.topics[0].destination.clone();
        let process = router.state.topics[0].process_key.clone();
        let next = reset_agent(&harness);
        harness.lock().after_reset = Some(vec![next]);
        update(&mut router, &harness, 1, "/new", root);
        router.tick().unwrap();
        let reset_destination = if root {
            super::tests::destination(None)
        } else {
            destination.clone().unwrap()
        };
        assert_eq!(
            harness.lock().acknowledgments,
            [(
                reset_destination,
                "owner-message-1".into(),
                InputOutcome::Accepted
            )]
        );
        assert!(matches!(
            router.state.topics[0].pending,
            Some(Pending::ConversationReset { .. })
        ));
        drop(router);
        let mut router = open(
            directory.path().join("state.json"),
            harness.clone(),
            "project",
            Arc::new(AtomicBool::new(false)),
        );
        let _ = router.tick();
        assert_eq!(harness.lock().acknowledgments.len(), 1);
        assert_eq!(router.state.topics.len(), 1);
        assert_eq!(router.state.topics[0].destination, destination);
        assert_eq!(router.state.topics[0].process_key, process);
        assert_eq!(router.state.topics[0].conversation_key, "conversation-new");
        assert!(router.state.topics[0].pending.is_none());
        assert_eq!(router.state.offset, Some(2));
        update(&mut router, &harness, 2, "follow-up", false);
        router.tick().unwrap();
        let calls = mutations(&harness);
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0].1,
            json!({"id":"live-a","text":"/new","require_idle":true})
        );
        assert_eq!(calls[1].1["id"], "live-new");
        assert_eq!(calls[1].1["text"], "follow-up");
        assert_eq!(harness.lock().creates, 1);
        assert!(resume_calls(&harness).is_empty());
    }
}

#[test]
fn worker_reset_keeps_destination_and_followup_uses_new_session_after_restart() {
    let (directory, harness, mut router) = reset_fixture();
    router.master_project = "another-project".into();
    let destination = router.state.topics[0].destination.clone();
    let process = router.state.topics[0].process_key.clone();
    let next = reset_agent(&harness);
    harness.lock().after_reset = Some(vec![next]);
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    drop(router);
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        "another-project",
        Arc::new(AtomicBool::new(false)),
    );
    // The tick reports the pending checkpoint observed before reconciliation.
    assert!(router.tick().is_err());
    assert_eq!(router.state.topics.len(), 1);
    assert_eq!(router.state.topics[0].destination, destination);
    assert_eq!(router.state.topics[0].process_key, process);
    assert_eq!(router.state.topics[0].conversation_key, "conversation-new");
    update(&mut router, &harness, 2, "worker follow-up", false);
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1["id"], "live-new");
    assert_eq!(calls[1].1["text"], "worker follow-up");
    assert_eq!(harness.lock().creates, 1);
    assert!(resume_calls(&harness).is_empty());
}

#[test]
fn worker_reset_uncertainty_blocks_replay_not_other_workers_in_the_project() {
    let (directory, harness, mut router) = reset_fixture();
    router.master_project.clear();
    harness.lock().fail_input = true;
    update(&mut router, &harness, 1, "/new", false);
    assert!(router.tick().is_err());
    drop(router);
    harness.lock().fail_input = false;
    let mut router = reopen(&directory, &harness);
    let mut other = reset_agent(&harness);
    other["process_key"] = json!("other-process");
    other["pane"] = json!("%2");
    harness.lock().agents.push(other);
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().creates, 2);
    for (sequence, text) in [(2, "/new"), (3, "follow-up")] {
        update(&mut router, &harness, sequence, text, false);
        let _ = router.tick();
    }
    assert_eq!(mutations(&harness).len(), 1);
    assert!(resume_calls(&harness).is_empty());
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    assert!(router.state.topics[0].pending.is_some());
}

#[test]
fn master_reset_uncertain_submission_never_replays_or_restores_previous_session() {
    let (directory, harness, mut router) = reset_fixture();
    harness.lock().fail_input = true;
    update(&mut router, &harness, 1, "/new", false);
    assert!(router.tick().is_err());
    drop(router);
    harness.lock().fail_input = false;
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        "project",
        Arc::new(AtomicBool::new(false)),
    );
    for (sequence, text, root) in [
        (2, "/new", false),
        (3, "follow-up", false),
        (4, "root", true),
    ] {
        update(&mut router, &harness, sequence, text, root);
        let _ = router.tick();
    }
    let next = reset_agent(&harness);
    harness.lock().agents.clear();
    update(&mut router, &harness, 5, "do not resume", false);
    let _ = router.tick();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::ConversationReset { sequence: 1, .. })
    ));
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().creates, 1);
    assert!(resume_calls(&harness).is_empty());
    harness.lock().agents = vec![next];
    let _ = router.tick();
    assert_eq!(router.state.topics[0].conversation_key, "conversation-new");
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(
        harness
            .lock()
            .acknowledgments
            .iter()
            .map(|(_, id, outcome)| (id.as_str(), *outcome))
            .collect::<Vec<_>>(),
        [
            ("owner-message-2", InputOutcome::Rejected),
            ("owner-message-3", InputOutcome::Rejected),
            ("owner-message-4", InputOutcome::Rejected),
            ("owner-message-5", InputOutcome::Rejected),
        ]
    );
}

#[test]
fn conversation_reset_rejects_unsafe_requests_and_unknown_process_identity() {
    for (guard, master) in [
        "running",
        "approval",
        "unknown",
        "question",
        "process",
        "placement",
        "arguments",
        "reply",
        "unauthorized",
        "ambiguous",
    ]
    .into_iter()
    .flat_map(|guard| [true, false].map(|master| (guard, master)))
    {
        let (_directory, harness, mut router) = reset_fixture();
        if !master {
            router.master_project.clear();
        }
        let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        incoming.text = Some("/new".into());
        match guard {
            "running" | "approval" | "unknown" => harness.lock().agents[0]["state"] = json!(guard),
            "question" => harness.lock().agents[0]["question_pending"] = json!(true),
            "process" => {
                harness.lock().agents[0]["process_key"] = json!("unknown-process");
                router.state.topics[0].process_key = "unknown-process".into();
            }
            "placement" => harness.lock().agents[0]["pane"] = json!(""),
            "arguments" => incoming.text = Some("/new argument".into()),
            "reply" => incoming.reply_to = Some("old-question".into()),
            "unauthorized" => incoming.authorized = false,
            "ambiguous" => {
                let second = if master {
                    let mut second = reset_agent(&harness);
                    second["process_key"] = json!("another-process");
                    second
                } else {
                    harness.lock().agents[0].clone()
                };
                harness.lock().agents.push(second);
            }
            _ => unreachable!(),
        }
        router.state.offset = Some(2);
        let _ = router.handle(&incoming);
        assert!(mutations(&harness).is_empty(), "{guard}");
        assert!(router.state.topics[0].pending.is_none(), "{guard}");
    }
}

#[test]
fn conversation_reset_identity_loss_replacement_and_conflicts_cannot_create_topic() {
    for (guard, master) in [
        "missing",
        "unknown-session",
        "replacement",
        "placement",
        "provider",
        "duplicate",
        "bound",
        "local-delete",
    ]
    .into_iter()
    .flat_map(|guard| [true, false].map(|master| (guard, master)))
    {
        let (_directory, harness, mut router) = reset_fixture();
        if !master {
            router.master_project = "another-project".into();
        }
        let mut next = reset_agent(&harness);
        if guard == "bound" {
            let mut bound = next.clone();
            bound["project"] = json!("worker");
            bound["process_key"] = json!("other-process");
            router
                .adopt(&serde_json::from_value(bound).unwrap(), false)
                .unwrap();
        }
        update(&mut router, &harness, 1, "/new", false);
        router.tick().unwrap();
        match guard {
            "missing" => harness.lock().agents.clear(),
            "unknown-session" => {
                next["session_id"] = json!("");
                next["conversation_key"] = next["process_key"].clone();
                harness.lock().agents = vec![next];
            }
            "replacement" => {
                next["process_key"] = json!(muxscope_protocol::process_key(
                    "owned-socket",
                    "omp",
                    124,
                    "457"
                ));
                harness.lock().agents = vec![next];
            }
            "placement" => {
                next["pane"] = json!("%2");
                harness.lock().agents = vec![next];
            }
            "provider" => {
                next["provider"] = json!("codex");
                harness.lock().agents = vec![next];
            }
            "duplicate" => harness.lock().agents = vec![next.clone(), next],
            "local-delete" => {
                router.local_deletions.insert("conversation-a".into());
                assert!(
                    router
                        .reset_candidate(0, &[serde_json::from_value(next).unwrap()])
                        .is_none()
                );
                continue;
            }
            "bound" => harness.lock().agents = vec![next],
            _ => unreachable!(),
        }
        let creates = harness.lock().creates;
        let _ = router.tick();
        assert_eq!(
            router.state.topics[0].conversation_key, "conversation-a",
            "{guard}"
        );
        assert!(
            matches!(
                router.state.topics[0].pending,
                Some(Pending::ConversationReset { .. })
            ),
            "{guard}"
        );
        assert_eq!(harness.lock().creates, creates, "{guard}");
        assert_eq!(mutations(&harness).len(), 1, "{guard}");
    }
}

#[test]
fn master_reset_baseline_race_pins_candidate_and_keeps_old_binding() {
    let (directory, harness, mut router) = reset_fixture();
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    let next = reset_agent(&harness);
    let mut raced = next.clone();
    raced["id"] = json!("racing-handle");
    raced["conversation_key"] = json!("third-conversation");
    raced["session_id"] = json!("third-session");
    harness.lock().agents = vec![next];
    harness.lock().after_baseline = Some(vec![raced]);
    assert!(router.tick().is_err());
    drop(router);
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        "project",
        Arc::new(AtomicBool::new(false)),
    );
    let _ = router.tick();
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    assert!(matches!(&router.state.topics[0].pending,
            Some(Pending::ConversationReset { candidate: Some(key), .. }) if key == "conversation-new"));
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn master_reset_explicit_rejection_unblocks_without_changing_identity() {
    let (_directory, harness, mut router) = reset_fixture();
    harness.lock().reject_input = true;
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().acknowledgments,
        [(
            router.state.topics[0].destination.clone().unwrap(),
            "owner-message-1".into(),
            InputOutcome::Rejected,
        )]
    );
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    harness.lock().reject_input = false;
    update(&mut router, &harness, 2, "ordinary prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness)[1].1["id"], "live-a");
    assert_eq!(harness.lock().creates, 1);
}

#[test]
fn other_provider_new_remains_literal_and_creation_is_not_blocked_by_master_reset() {
    let (_directory, harness, mut router) = reset_fixture();
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    let mut worker = agent("idle");
    worker["provider"] = json!("codex");
    worker["id"] = json!("worker");
    worker["project"] = json!("unrelated");
    worker["conversation_key"] = json!("worker-conversation");
    worker["process_key"] = json!("worker-process");
    harness.lock().agents.push(worker);
    let _ = router.tick();
    let worker = router
        .state
        .topics
        .iter()
        .find(|topic| topic.conversation_key == "worker-conversation")
        .unwrap();
    let mut incoming = rich_update(2, worker.destination.clone().unwrap());
    incoming.text = Some("/new argument".into());
    router.state.offset = Some(3);
    router.handle(&incoming).unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1["id"], "worker");
    assert_eq!(calls[1].1["text"], "/new argument");
    assert!(calls[1].1.get("require_idle").is_none());
    assert_eq!(harness.lock().creates, 2);
}

#[test]
fn master_reset_retains_owner_cursor_but_invalidates_old_controls_and_delivery_state() {
    let (_directory, harness, mut router) = reset_fixture();
    let destination = router.state.topics[0].destination.clone().unwrap();
    router
        .record_history(&HistoryCursor {
            destination: destination.clone(),
            message_id: 42,
        })
        .unwrap();
    router.confirm_delete(0, 0).unwrap();
    let stale_delete = delete_click(&router, true);
    {
        let topic = &mut router.state.topics[0];
        topic.latest_reply = Some("old-final".into());
        topic.running = Some(RunningMessage {
            process_key: topic.process_key.clone(),
            turn_id: Some("old-turn".into()),
            message_id: Some("old-running".into()),
            additional_message_ids: Vec::new(),
            uncertain: false,
        });
        topic.control = Some(StatusControl {
            process_key: topic.process_key.clone(),
            token: "a".repeat(32),
        });
        topic.progress.push(Progress {
            message_id: "old-final".into(),
            chunks: 1,
            total_chunks: 2,
            fingerprint: "a".repeat(64),
        });
        topic.question_menus.push("old-question".into());
    }
    let next = reset_agent(&harness);
    let mut incoming = rich_update(1, destination.clone());
    incoming.text = Some("/new".into());
    router.state.offset = Some(2);
    router.handle(&incoming).unwrap();
    harness.lock().agents = vec![next];
    let agents = router.discover().unwrap();
    router.complete_conversation_reset(0, &agents).unwrap();
    let topic = &router.state.topics[0];
    assert_eq!(topic.destination.as_ref(), Some(&destination));
    assert!(topic.progress.is_empty());
    assert!(topic.running.is_none());
    assert!(topic.control.is_none());
    assert!(topic.latest_reply.is_none());
    assert_eq!(topic.question_menus, ["old-question"]);
    assert_eq!(router.state.history[0].message_id, 42);
    router.handle(&stale_delete).unwrap();
    let mut stale_reply = rich_update(3, destination);
    stale_reply.text = Some("old answer".into());
    stale_reply.reply_to = Some("old-question".into());
    router.handle(&stale_reply).unwrap();
    assert!(harness.lock().deleted_topics.is_empty());
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(router.state.topics[0].conversation_key, "conversation-new");
}

#[test]
fn master_reset_checkpoint_rejects_unbounded_or_unpinned_authority() {
    let (_directory, harness, mut router) = reset_fixture();
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    router.state.validate(router.transport.as_ref()).unwrap();
    let original = serde_json::to_value(&router.state).unwrap();
    for (field, value) in [
        ("sequence", json!(-1)),
        ("sequence", json!(2)),
        ("project", json!("")),
        ("project", json!("p".repeat(8193))),
        ("session", json!("")),
        ("window", json!("w".repeat(257))),
        ("pane", json!("\n")),
        ("candidate", json!("conversation-a")),
        ("candidate", json!("c".repeat(8193))),
    ] {
        let mut changed = original.clone();
        changed["topics"][0]["pending"][field] = value;
        let state: State = serde_json::from_value(changed).unwrap();
        assert!(
            state.validate(router.transport.as_ref()).is_err(),
            "{field}"
        );
    }
    for process in [
        "unknown",
        "muxscope:process:v1/1:s/3:omp/1:0/1:1",
        "muxscope:process:v1/1:s/3:omp/1:1/0:",
    ] {
        let mut changed = original.clone();
        changed["topics"][0]["process_key"] = json!(process);
        let state: State = serde_json::from_value(changed).unwrap();
        assert!(
            state.validate(router.transport.as_ref()).is_err(),
            "{process}"
        );
    }
}

#[test]
fn master_reset_requires_durable_intent_before_any_submission() {
    let (directory, harness, mut router) = reset_fixture();
    let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    incoming.text = Some("/new".into());
    router.state.offset = Some(2);
    let path = directory.path().join("state.json");
    fs::write(&path, b"external repair in progress").unwrap();
    assert!(router.handle(&incoming).is_err());
    assert!(mutations(&harness).is_empty());
    assert_eq!(fs::read(&path).unwrap(), b"external repair in progress");
    assert!(router.active().is_err());
}

#[test]
fn master_reset_failed_handoff_commit_disables_routing_without_overwriting_external_state() {
    let (directory, harness, mut router) = reset_fixture();
    update(&mut router, &harness, 1, "/new", false);
    router.tick().unwrap();
    let next = reset_agent(&harness);
    harness.lock().agents = vec![next];
    let path = directory.path().join("state.json");
    harness.lock().break_store_on_baseline = Some(path.clone());
    let agents = router.discover().unwrap();
    assert!(router.complete_conversation_reset(0, &agents).is_err());
    assert!(router.active().is_err());
    let mut incoming = rich_update(2, router.state.topics[0].destination.clone().unwrap());
    incoming.text = Some("must not submit".into());
    assert!(router.handle(&incoming).is_err());
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(fs::read(&path).unwrap(), b"external repair in progress");
}

fn status_click(router: &Router, action: &str) -> Incoming {
    let topic = &router.state.topics[0];
    let mut update = rich_update(500, topic.destination.clone().unwrap());
    update.message_id = None;
    update.callback = Some(super::super::Callback {
        id: "status-callback".into(),
        data: format!("s:{}:{action}", topic.control.as_ref().unwrap().token),
        message_id: topic.card.as_ref().unwrap().message_id.clone().unwrap(),
    });
    update
}

fn dashboard_click(router: &Router, data: &str) -> Incoming {
    let mut update = rich_update(1, router.transport.status_root().unwrap());
    update.message_id = None;
    update.callback = Some(super::super::Callback {
        id: "dashboard-callback".into(),
        data: data.into(),
        message_id: router.state.dashboard[0]
            .receipt
            .message_id
            .clone()
            .unwrap(),
    });
    update
}

#[test]
fn dashboard_views_keep_blocked_input_and_approvals_read_only() {
    let (_directory, harness, mut router) = fixture("running");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        let mut approval = project_agent("approval-project", "approval");
        approval["state"] = json!("approval");
        h.agents.push(approval);
    }
    router.tick().unwrap();
    router.state.topics[0].pending = Some(Pending::Input { sequence: 5 });
    router.state.offset = Some(6);
    router.save().unwrap();
    harness.lock().calls.clear();
    let update = dashboard_click(&router, "d:view:attention:0");
    router.handle(&update).unwrap();
    {
        let h = harness.lock();
        let text = super::super::discord_components::text_content(&h.views[0].1).unwrap();
        assert!(text.contains("Worker") && text.contains("Approval"));
        assert!(text.contains("unconfirmed"));
        assert!(h.calls.iter().all(|(method, _)| method == "list_agents"));
    }
    harness.lock().fail_discovery = true;
    router
        .handle(&dashboard_click(&router, "d:view:all:0"))
        .unwrap();
    let h = harness.lock();
    let text = super::super::discord_components::text_content(&h.views[1].1).unwrap();
    assert!(text.contains("Unknown") && text.contains("unavailable"));
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Input { sequence: 5 })
    ));
    assert!(h.calls.iter().all(|(method, _)| method == "list_agents"));
}

#[test]
fn dashboard_controls_require_owner_root_and_verified_receipt() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    harness.lock().calls.clear();
    for invalid in 0..5 {
        let mut update = dashboard_click(&router, "d:view:all:0");
        match invalid {
            0 => update.authorized = false,
            1 => update.destination = router.state.topics[0].destination.clone().unwrap(),
            2 => update.callback.as_mut().unwrap().message_id = "unverified-view".into(),
            3 => update.callback.as_mut().unwrap().data = "d:view:invalid:0".into(),
            _ => update.text = Some("must not become a prompt".into()),
        }
        router.handle(&update).unwrap();
    }
    assert!(harness.lock().views.is_empty());
    assert!(harness.lock().calls.is_empty());
    let mut private = dashboard_click(&router, "d:view:running:0");
    private.callback.as_mut().unwrap().message_id = "verified-private-view".into();
    harness
        .lock()
        .private_callbacks
        .insert("dashboard-callback".into());
    router.handle(&private).unwrap();
    let h = harness.lock();
    let text = super::super::discord_components::text_content(&h.views[0].1).unwrap();
    assert!(text.contains("Worker"));
    assert!(h.calls.iter().all(|(method, _)| method == "list_agents"));
}

#[test]
fn crashed_private_view_never_replays_or_blocks_root_input_after_restart() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    router.master_project = "project".into();
    router.tick().unwrap();
    let view = dashboard_click(&router, "d:refresh");
    {
        let mut h = harness.lock();
        h.rich_updates.push(view);
        h.fail_view = true;
        h.stop_after_view = Some(router.stop.clone());
    }
    assert!(router.tick().is_err());
    drop(router);
    {
        let mut h = harness.lock();
        h.fail_view = false;
        h.stop_after_view = None;
    }
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        "project",
        Arc::new(AtomicBool::new(false)),
    );
    update(
        &mut router,
        &harness,
        2,
        "new owner prompt after display crash",
        true,
    );
    router.tick().unwrap();
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_message");
    assert_eq!(sent[0].1["text"], "new owner prompt after display crash");
    assert_eq!(harness.lock().views.len(), 1);
}

#[test]
fn status_names_stay_stable_and_old_rename_intents_are_untouched() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].name, "project / Worker");
    router.state.topics[0].rename = Some(RenameIntent {
        name: Some("old uncertain title".into()),
    });
    harness.lock().agents[0]["state"] = json!("running");
    router.tick().unwrap();
    assert!(harness.lock().renamed.is_empty());
    assert_eq!(
        router.state.topics[0]
            .rename
            .as_ref()
            .unwrap()
            .name
            .as_deref(),
        Some("old uncertain title")
    );
    let idle: Agent = serde_json::from_value(agent("idle")).unwrap();
    let running: Agent = serde_json::from_value(agent("running")).unwrap();
    assert_eq!(
        stable_topic_name(&idle, false),
        stable_topic_name(&running, false)
    );
    assert_ne!(topic_name(&idle, false), topic_name(&running, false));
}

#[test]
fn uncertain_status_creates_survive_restart_without_blocking_input() {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.fail_status_create = true;
    }
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.topics[0].card.as_ref().unwrap().creating);
    let attempts = harness.lock().status_creates.len();
    let destination = router.state.topics[0].destination.clone().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness
        .lock()
        .updates
        .push((10, "normal input".into(), destination, true));
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, args)| name == "send_message" && args["text"] == "normal input")
    );
}

#[test]
fn known_status_receipts_are_read_after_restart_and_missing_only_recreates() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    let attempts = harness.lock().status_creates.len();
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().status_reads.clear();
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    assert_eq!(harness.lock().status_reads.len(), 2);
    router.status_cache.clear();
    harness.lock().fail_status_read = true;
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    router.status_cache.clear();
    {
        let mut h = harness.lock();
        h.fail_status_read = false;
        h.missing_status = true;
    }
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts + 1);
}

#[test]
fn status_controls_reject_stale_unauthorized_question_pending_and_replacement() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    let valid = status_click(&router, "stop");
    let mut unauthorized = valid.clone();
    unauthorized.authorized = false;
    assert!(router.status_callback(&unauthorized).is_err());
    let mut stale = valid.clone();
    stale.callback.as_mut().unwrap().message_id = "different-card".into();
    assert!(router.status_callback(&stale).is_err());
    router.state.topics[0].pending = Some(Pending::Blocked);
    assert!(router.status_callback(&valid).is_err());
    router.state.topics[0].pending = None;
    harness.lock().agents[0]["question_pending"] = json!(true);
    assert!(router.status_callback(&valid).is_err());
    harness.lock().agents[0]["question_pending"] = json!(false);
    harness.lock().agents[0]["state"] = json!("approval");
    assert!(router.status_callback(&valid).is_err());
    harness.lock().agents[0]["state"] = json!("running");
    let mut replacement = agent("running");
    replacement["process_key"] = json!("replacement");
    replacement["id"] = json!("new-handle");
    harness.lock().after_read = Some(vec![replacement]);
    assert!(router.status_callback(&valid).is_err());
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "interrupt_agent" || name == "send_message")
    );
}

#[test]
fn refresh_remains_available_during_approval_and_uncertain_operations() {
    let (_directory, harness, mut router) = fixture("approval");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    let refresh = status_click(&router, "refresh");
    let token = router.state.topics[0]
        .control
        .as_ref()
        .unwrap()
        .token
        .clone();
    let rendered = harness.lock().status_creates[0].1.to_string();
    assert!(rendered.contains(&format!("s:{token}:refresh")));
    let calls = harness.lock().calls.len();
    router.status_callback(&refresh).unwrap();
    assert_eq!(harness.lock().calls.len(), calls);
    router.state.topics[0].pending = Some(Pending::Interrupt { sequence: 42 });
    router.state.topics[0].question_pending = true;
    router.state.notices.push(NoticeIntent {
        destination: refresh.destination.clone(),
        chunk: 0,
    });
    router.status_callback(&refresh).unwrap();
    assert_eq!(harness.lock().calls.len(), calls);
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Interrupt { sequence: 42 })
    ));
    assert!(!router.status_cache.contains_key("card:0"));
    router.state.topics[0].process_key = "replacement-process".into();
    assert!(router.status_callback(&refresh).is_err());
    assert_eq!(harness.lock().calls.len(), calls);
}

#[test]
fn refresh_is_read_only_and_stop_uses_exact_interrupt() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    let refresh = status_click(&router, "refresh");
    router.status_callback(&refresh).unwrap();
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "interrupt_agent" || name == "send_message")
    );
    let stop = status_click(&router, "stop");
    router.status_callback(&stop).unwrap();
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, args)| name == "interrupt_agent" && args["id"] == "live-a")
    );
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn archived_and_live_cards_use_the_bound_project_category() {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.groups_projects = true;
        h.group_state_path = Some(directory.path().join("state.json"));
    }
    router.tick().unwrap();
    router.state.topics[0].project.clear();
    router.state.topics[0].title.clear();
    router.state.topics[0].closed = true;
    router.status_cache.clear();
    router.sync_status(Some(&[])).unwrap();
    assert_eq!(router.state.topics[0].project, "project");
    let mut relocated: Agent = serde_json::from_value(agent("idle")).unwrap();
    relocated.project = "different live working directory".into();
    router.status_cache.clear();
    router.sync_status(Some(&[relocated])).unwrap();
    assert_eq!(router.state.topics[0].project, "project");
    let h = harness.lock();
    let card = h
        .status_reads
        .iter()
        .rev()
        .find(|(destination, _, _)| destination.thread.is_some())
        .unwrap();
    let text = super::super::discord_components::text_content(&card.2).unwrap();
    assert!(text.contains("project"));
    assert!(!text.contains("different live working directory"));
}

#[test]
fn failed_discovery_never_renders_ready_and_dashboard_receipts_survive_shrink() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    let root = router.transport.status_root().unwrap();
    router.state.dashboard.push(DashboardPage {
        destination: root,
        receipt: StatusReceipt {
            message_id: Some("old-page".into()),
            ..StatusReceipt::default()
        },
    });
    router.status_cache.clear();
    router.next_dashboard = 1;
    harness.lock().fail_discovery = true;
    assert!(router.tick().is_err());
    let h = harness.lock();
    let card = h
        .status_reads
        .iter()
        .rev()
        .find(|(destination, _, _)| destination.thread.is_some())
        .unwrap();
    let encoded = card.2.to_string().to_lowercase();
    assert!(encoded.contains("unknown"));
    assert!(!encoded.contains("ready"));
    assert!(h.status_reads.iter().any(|(_, id, _)| id == "old-page"));
    assert_eq!(router.state.dashboard.len(), 2);
}

#[test]
fn rejected_status_create_persists_full_deadline_and_recovers_after_it() {
    let (directory, harness, mut router) = fixture("idle");
    let delay = Duration::from_secs(8 * 60 * 60) + Duration::from_nanos(1);
    let earliest = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .saturating_add(delay)
        .as_nanos()
        .div_ceil(1_000_000);
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.defer_status_create = Some(delay);
    }
    router.tick().unwrap();
    let receipt = router.state.topics[0].card.as_ref().unwrap();
    assert!(!receipt.creating && receipt.message_id.is_none());
    assert!(receipt.retry_after_ms.unwrap() as u128 >= earliest);
    let deadline = receipt.retry_after_ms;
    let calls = harness.lock().status_creates.len();
    drop(router);
    harness.lock().defer_status_create = None;
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), calls);
    assert_eq!(
        router.state.topics[0].card.as_ref().unwrap().retry_after_ms,
        deadline
    );
    // Advance only the persisted test deadline, not the wall clock.
    router.state.topics[0].card.as_mut().unwrap().retry_after_ms = Some(0);
    for page in &mut router.state.dashboard {
        page.receipt.retry_after_ms = Some(0);
    }
    router.save().unwrap();
    router.status_cache.clear();
    router.tick().unwrap();
    assert!(
        router.state.topics[0]
            .card
            .as_ref()
            .unwrap()
            .message_id
            .is_some()
    );
    assert!(
        router.state.topics[0]
            .card
            .as_ref()
            .unwrap()
            .retry_after_ms
            .is_none()
    );
    assert_eq!(harness.lock().status_creates.len(), calls + 2);
}

#[test]
fn undispatched_status_error_clears_intent_and_is_safely_retryable() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.fail_status_before_dispatch = true;
    }
    router.tick().unwrap();
    let receipt = router.state.topics[0].card.as_ref().unwrap();
    assert!(!receipt.creating && receipt.message_id.is_none());
    assert!(receipt.retry_after_ms.is_some());
    let attempts = harness.lock().status_creates.len();
    router.status_cache.clear();
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    harness.lock().fail_status_before_dispatch = false;
    router.state.topics[0].card.as_mut().unwrap().retry_after_ms = Some(0);
    router.status_cache.clear();
    router.tick().unwrap();
    assert!(
        router.state.topics[0]
            .card
            .as_ref()
            .unwrap()
            .message_id
            .is_some()
    );
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn overflowing_status_retry_deadline_freezes_without_replaying_after_restart() {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.defer_status_create = Some(Duration::MAX);
    }
    router.tick().unwrap();
    assert_eq!(
        router.state.topics[0].card.as_ref().unwrap().retry_after_ms,
        Some(i64::MAX)
    );
    let attempts = harness.lock().status_creates.len();
    drop(router);
    harness.lock().defer_status_create = None;
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().status_creates.len(), attempts);
    assert!(!router.state.topics[0].card.as_ref().unwrap().creating);
}

#[test]
fn status_intents_are_durable_before_io_and_uncertain_interrupt_is_not_repeated() {
    let (directory, harness, mut router) = fixture("running");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.status_state_path = Some(directory.path().join("state.json"));
    }
    router.tick().unwrap();
    let update = status_click(&router, "stop");
    harness.lock().fail_interrupt = true;
    assert!(router.status_callback(&update).is_err());
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Interrupt { sequence: 500 })
    ));
    assert!(router.status_callback(&update).is_err());
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "interrupt_agent")
            .count(),
        1
    );
    drop(router);
    let mut router = reopen(&directory, &harness);
    assert!(router.status_callback(&update).is_err());
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "interrupt_agent")
            .count(),
        1
    );
}

#[test]
fn a_refused_interrupt_settles_and_claims_nothing_was_sent() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    let update = status_click(&router, "stop");
    harness.lock().refuse_interrupt = true;
    let error = router.status_callback(&update).unwrap_err();
    assert!(error.to_string().contains("refused"), "{error}");
    assert!(router.state.topics[0].pending.is_none());
    harness.lock().refuse_interrupt = false;
    router.status_callback(&update).unwrap();
    let interrupts = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "interrupt_agent")
        .count();
    assert_eq!(interrupts, 2, "a refusal leaves no fence");
}

#[test]
fn failed_status_delivery_does_not_block_final_receipts_or_replay_them() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.fail_status_create = true;
    }
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("reply", "confirmed final")], false),
    );
    router.tick().unwrap();
    let final_id = router.state.topics[0].latest_reply.clone().unwrap();
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("finished"));
    assert!(router.state.topics[0].pending.is_none());
    let tracked = harness.lock().tracked.len();
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), tracked);
    assert_eq!(
        router.state.topics[0].latest_reply.as_deref(),
        Some(final_id.as_str())
    );
}

#[test]
fn image_only_final_clears_the_previous_text_link() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    router.state.topics[0].latest_reply = Some("older-text-final".into());
    let mut value = batch("image-finished", &[("image-final", "")], false);
    value["messages"][0]["images"] =
        json!([{"mime_type":"image/png","data":STANDARD.encode(image_bytes())}]);
    value["messages"][0]["final_reference"] =
        json!(final_reference(directory.path(), "image-final"));
    harness
        .lock()
        .batches
        .insert(Some("baseline".into()), value);
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_images.len(), 1);
    assert!(router.state.topics[0].latest_reply.is_none());
}

#[test]
fn retained_dashboard_pages_reconcile_independently_after_restart() {
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    let agents: Vec<Agent> = (0..3)
        .map(|index| {
            let value = project_agent("project", &index.to_string());
            serde_json::from_value(value).unwrap()
        })
        .collect();
    for agent in &agents {
        router.adopt(agent, false).unwrap();
    }
    router.sync_status(Some(&agents)).unwrap();
    let root = router.transport.status_root().unwrap();
    router
        .state
        .dashboard
        .extend((0..2).map(|index| DashboardPage {
            destination: root.clone(),
            receipt: StatusReceipt {
                message_id: Some(format!("retained-page-{index}")),
                ..StatusReceipt::default()
            },
        }));
    router.save().unwrap();
    let pages = router.state.dashboard.len();
    for _ in 1..pages {
        router.sync_status(Some(&agents)).unwrap();
    }
    let ids: Vec<_> = router
        .state
        .dashboard
        .iter()
        .map(|page| page.receipt.message_id.clone().unwrap())
        .collect();
    drop(router);
    let mut router = reopen(&directory, &harness);
    for _ in 0..pages {
        router.sync_status(Some(&agents)).unwrap();
    }
    assert_eq!(
        router
            .state
            .dashboard
            .iter()
            .map(|page| page.receipt.message_id.clone().unwrap())
            .collect::<Vec<_>>(),
        ids
    );
    for id in &ids {
        assert!(
            harness
                .lock()
                .status_reads
                .iter()
                .any(|(_, read_id, _)| read_id == id)
        );
    }
}

#[test]
fn status_shutdown_and_persistence_failure_prevent_remote_mutation() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    let update = status_click(&router, "stop");
    router.stop.store(true, Ordering::Release);
    assert!(router.status_callback(&update).is_err());
    router.stop.store(false, Ordering::Release);
    router.store.broken = true;
    assert!(router.status_callback(&update).is_err());
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "interrupt_agent")
    );
}

fn project_agent(project: &str, identity: &str) -> Value {
    let mut value = agent("idle");
    value["project"] = json!(project);
    value["id"] = json!(format!("live-{identity}"));
    value["process_key"] = json!(format!("process-{identity}"));
    value["conversation_key"] = json!(format!("conversation-{identity}"));
    value["session_id"] = json!(format!("session-{identity}"));
    value
}

fn grouped_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, router) = fixture("idle");
    {
        let mut harness = harness.lock();
        harness.groups_projects = true;
        harness.group_state_path = Some(directory.path().join("state.json"));
    }
    (directory, harness, router)
}

#[test]
fn exact_projects_reuse_categories_without_merging_equal_display_names() {
    let (_directory, harness, mut router) = grouped_fixture();
    // Category display names truncate to 100 characters, not project identities.
    let prefix = "p".repeat(100);
    let first = format!("{prefix}-one");
    let second = format!("{prefix}-two");
    harness.lock().agents = vec![
        project_agent(&first, "a"),
        project_agent(&first, "b"),
        project_agent(&second, "c"),
    ];
    router.tick().unwrap();
    let destinations: Vec<_> = router
        .state
        .topics
        .iter()
        .map(|topic| topic.destination.as_ref().unwrap())
        .collect();
    assert_eq!(destinations[0].group, destinations[1].group);
    assert_ne!(destinations[0].thread, destinations[1].thread);
    assert_ne!(destinations[0].group, destinations[2].group);
    assert_eq!(harness.lock().group_creates, [first, second]);
}

#[test]
fn project_categories_and_conversation_bindings_survive_restart() {
    let (directory, harness, mut router) = grouped_fixture();
    router.tick().unwrap();
    let bound = router.state.topics[0].destination.clone().unwrap();
    router
        .record_history(&HistoryCursor {
            destination: bound.clone(),
            message_id: 42,
        })
        .unwrap();
    router.save().unwrap();
    drop(router);
    {
        let mut harness = harness.lock();
        // The saved binding, not a changed live project, owns this conversation.
        harness.agents[0]["project"] = json!("renamed-project");
        harness.agents.push(project_agent("project", "b"));
    }
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].destination.as_ref(), Some(&bound));
    assert_eq!(
        router.state.topics[1].destination.as_ref().unwrap().group,
        bound.group
    );
    assert_eq!(router.state.history[0].destination, bound);
    assert_eq!(router.state.history[0].message_id, 42);
    assert_eq!(harness.lock().group_creates, ["project"]);
    assert_eq!(harness.lock().creates, 2);
}

#[test]
fn confirmed_category_receipt_survives_shutdown_before_channel_creation() {
    let (directory, harness, mut router) = grouped_fixture();
    harness.lock().stop_after_group = Some(router.stop.clone());
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().creates, 0);
    drop(router);
    harness.lock().stop_after_group = None;
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().group_creates, ["project"]);
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(
        router.state.topics[0]
            .destination
            .as_ref()
            .unwrap()
            .group
            .as_deref(),
        Some("group-1")
    );
}

#[test]
fn uncertain_category_never_replays_and_other_projects_keep_routing() {
    let (directory, harness, mut router) = grouped_fixture();
    {
        let mut harness = harness.lock();
        harness.fail_group = Some("project".into());
        harness.agents.push(project_agent("healthy", "b"));
    }
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().group_creates, ["project", "healthy"]);
    assert_eq!(harness.lock().creates, 1);
    assert!(router.state.projects[0].id.is_none());
    let healthy = router.state.topics[0].destination.clone().unwrap();
    drop(router);
    harness.lock().fail_group = None;
    let mut router = reopen(&directory, &harness);
    harness
        .lock()
        .rich_updates
        .push(historical_update(1, healthy, 5, "healthy input"));
    assert!(router.tick().is_err());
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().group_creates, ["project", "healthy"]);
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn interrupted_category_intent_blocks_its_project_after_restart() {
    let (directory, harness, mut router) = grouped_fixture();
    router.state.projects.push(ProjectGroup {
        project: "project".into(),
        id: None,
    });
    router.save().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    assert!(router.tick().is_err());
    assert!(harness.lock().group_creates.is_empty());
    assert_eq!(harness.lock().creates, 0);
}

#[test]
fn invalid_category_receipts_remain_uncertain_without_creating_channels() {
    for receipt in [
        "".to_owned(),
        "x".repeat(257),
        "bad\nid".to_owned(),
        "group-1".to_owned(),
    ] {
        let (directory, harness, mut router) = grouped_fixture();
        router.tick().unwrap();
        {
            let mut harness = harness.lock();
            harness.group_receipt = Some(receipt);
            harness.agents.push(project_agent("other", "b"));
        }
        assert!(router.tick().is_err());
        assert!(router.state.projects[1].id.is_none());
        drop(router);
        harness.lock().group_receipt = None;
        let mut router = reopen(&directory, &harness);
        assert!(router.tick().is_err());
        assert_eq!(harness.lock().group_creates, ["project", "other"]);
        assert_eq!(harness.lock().creates, 1);
    }
}

#[test]
fn mismatched_channel_group_receipt_is_never_bound_or_replayed() {
    let (directory, harness, mut router) = grouped_fixture();
    harness.lock().destination_group = Some(Some("bogus".into()));
    assert!(router.tick().is_err());
    assert!(router.state.topics[0].destination.is_none());
    drop(router);
    harness.lock().destination_group = None;
    let mut router = reopen(&directory, &harness);
    assert!(router.tick().is_err());
    assert_eq!(harness.lock().group_creates, ["project"]);
    assert_eq!(harness.lock().creates, 1);
}

#[test]
fn grouped_state_rejects_bogus_bindings_and_ungrouped_transports() {
    let (_directory, harness, mut router) = grouped_fixture();
    router.tick().unwrap();
    let valid = serde_json::to_value(&router.state).unwrap();
    let bound = router.state.topics[0].destination.clone().unwrap();
    let mut malformed = Vec::new();
    for group in [Value::Null, json!("unknown")] {
        let mut state = valid.clone();
        state["topics"][0]["destination"]["group"] = group;
        malformed.push(state);
    }
    for registry in [
        json!([{"project":"project","id":null}]),
        json!([{"project":"","id":"group-1"}]),
        json!([{"project":"bad\nproject","id":"group-1"}]),
        json!([{"project":"x".repeat(8193),"id":"group-1"}]),
        json!([{"project":"project","id":"group-1"},{"project":"project","id":"group-2"}]),
        json!([{"project":"project","id":"group-1"},{"project":"other","id":"group-1"}]),
    ] {
        let mut state = valid.clone();
        state["projects"] = registry;
        malformed.push(state);
    }
    let mut root = destination(None);
    root.group = bound.group.clone();
    let mut state = valid.clone();
    state["history"] = json!([{"destination":root,"message_id":1}]);
    malformed.push(state);
    let mut wrong_group = bound.clone();
    wrong_group.group = Some("group-2".into());
    for field in ["history", "notices", "update"] {
        let mut state = valid.clone();
        state["projects"]
            .as_array_mut()
            .unwrap()
            .push(json!({"project":"other","id":"group-2"}));
        state[field] = match field {
            "history" => json!([{"destination":wrong_group,"message_id":1}]),
            "notices" => json!([{"destination":wrong_group,"chunk":0}]),
            _ => {
                state["offset"] = json!(2);
                json!({"destination":wrong_group,"sequence":1})
            }
        };
        malformed.push(state);
    }
    for value in malformed {
        let state: State = serde_json::from_value(value).unwrap();
        assert!(state.validate(router.transport.as_ref()).is_err());
    }
    harness.lock().groups_projects = false;
    assert!(router.state.validate(router.transport.as_ref()).is_err());
    router.state.projects.clear();
    assert!(router.state.validate(router.transport.as_ref()).is_err());
    router.state.topics[0].destination.as_mut().unwrap().group = None;
    router.state.validate(router.transport.as_ref()).unwrap();
}

#[test]
fn incoming_conversation_without_exact_group_cannot_control_the_agent() {
    let (_directory, harness, mut router) = grouped_fixture();
    router.tick().unwrap();
    let bound = router.state.topics[0].destination.clone().unwrap();
    let mut flat = bound.clone();
    flat.group = None;
    let mut wrong = bound.clone();
    wrong.group = Some("unknown".into());
    harness.lock().updates = vec![
        (1, "do not submit flat".into(), flat, true),
        (2, "do not submit wrong".into(), wrong, true),
    ];
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(router.state.update.is_none());
    harness
        .lock()
        .updates
        .push((3, "submit exact".into(), bound, true));
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn external_state_change_prevents_category_creation() {
    let (directory, harness, mut router) = grouped_fixture();
    let path = directory.path().join("state.json");
    fs::write(&path, b"external repair in progress").unwrap();
    assert!(router.tick().is_err());
    assert!(harness.lock().group_creates.is_empty());
    assert_eq!(harness.lock().creates, 0);
    assert_eq!(fs::read(&path).unwrap(), b"external repair in progress");
    assert!(router.tick().is_err());
    assert!(harness.lock().group_creates.is_empty());
}

fn update(
    router: &mut Router,
    harness: &Arc<Mutex<Harness>>,
    sequence: i64,
    text: &str,
    root: bool,
) {
    let destination = if root {
        destination(None)
    } else {
        router.state.topics[0].destination.clone().unwrap()
    };
    harness
        .lock()
        .updates
        .push((sequence, text.into(), destination, true));
}

fn mutations(harness: &Arc<Mutex<Harness>>) -> Vec<(String, Value)> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| {
            matches!(
                name.as_str(),
                "send_message" | "interrupt_agent" | "close_agent"
            )
        })
        .cloned()
        .collect()
}

fn historical_update(
    sequence: i64,
    destination: Destination,
    message_id: u64,
    text: &str,
) -> Incoming {
    let mut update = rich_update(sequence, destination.clone());
    update.message_id = None;
    update.text = Some(text.into());
    update.history = Some(HistoryCursor {
        destination,
        message_id,
    });
    update
}

#[test]
fn history_receipts_deduplicate_after_restart_without_skipping_new_input() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().rich_updates.push(historical_update(
        1,
        destination.clone(),
        101,
        "private first prompt",
    ));
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().rich_updates = vec![historical_update(
        2,
        destination.clone(),
        101,
        "private first prompt",
    )];
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness).len(),
        1,
        "same platform message replayed with a new local sequence"
    );
    harness.lock().rich_updates.push(historical_update(
        3,
        destination,
        102,
        "private second prompt",
    ));
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(
        calls
            .iter()
            .map(|(_, args)| args["text"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["private first prompt", "private second prompt"]
    );
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(
        !checkpoint.contains("private first prompt")
            && !checkpoint.contains("private second prompt")
    );
}

#[test]
fn rejected_history_input_does_not_block_new_prompts_or_replay_after_restart() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().reject_input = true;
    harness.lock().rich_updates.push(historical_update(
        1,
        destination.clone(),
        101,
        "rejected private input",
    ));
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    drop(router);
    harness.lock().reject_input = false;
    harness.lock().rich_updates = vec![
        historical_update(2, destination.clone(), 101, "rejected private input"),
        historical_update(3, destination, 102, "new private input"),
    ];
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(
        calls
            .iter()
            .map(|(_, args)| args["text"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["rejected private input", "new private input"]
    );
    assert!(router.state.topics[0].pending.is_none());
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(
        !checkpoint.contains("rejected private input") && !checkpoint.contains("new private input")
    );
}

#[test]
fn exited_input_process_recovers_without_replay_or_manual_checkpoint_cleanup() {
    let boot = muxscope_protocol::process::boot_id();
    let server = format!("/tmp/recovery.sock,1,1,{}", boot.trim());
    let old_key = muxscope_protocol::process_key(&server, "omp", 41, "1");
    let new_key = muxscope_protocol::process_key(&server, "omp", 42, "2");
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().agents[0]["process_key"] = json!(old_key);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().fail_input = true;
    harness.lock().rich_updates.push(historical_update(
        1,
        destination.clone(),
        101,
        "uncertain private prompt",
    ));
    assert!(router.tick().is_err());
    harness.lock().fail_input = false;
    harness.lock().agents[0]["process_key"] = json!(new_key);
    harness.lock().agents[0]["id"] = json!("resumed-handle");
    let _ = router.tick();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Input { sequence: 1 })
    ));
    assert!(router.state.topics[0].retired_input.is_none());
    // The core proves the old process exited and the replacement is live.
    harness
        .lock()
        .replaced
        .push((old_key.clone(), new_key.clone()));
    let _ = router.tick();
    assert!(router.state.topics[0].pending.is_none());
    router.tick().unwrap();
    let retired = router.state.topics[0].retired_input.as_ref().unwrap();
    assert_eq!(retired.process_key, old_key);
    assert_eq!(retired.sequence, 1);
    assert_eq!(
        router.state.topics[0].destination.as_ref(),
        Some(&destination)
    );
    drop(router);
    harness.lock().rich_updates = vec![
        historical_update(2, destination.clone(), 101, "uncertain private prompt"),
        historical_update(3, destination, 102, "new independent prompt"),
    ];
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1["id"], "resumed-handle");
    assert_eq!(calls[1].1["text"], "new independent prompt");
    assert!(router.state.topics[0].pending.is_none());
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("uncertain private prompt"));
    assert!(!checkpoint.contains("new independent prompt"));
}

#[test]
fn process_replacement_never_retires_shutdown_delivery_or_interrupt_uncertainty() {
    let pid = std::process::id();
    let boot = muxscope_protocol::process::boot_id();
    let server = format!("/tmp/recovery.sock,1,1,{}", boot.trim());
    let previous = muxscope_protocol::process_key(&server, "omp", pid, "1");
    let current = muxscope_protocol::process_key(&server, "omp", pid, "2");
    for pending in [
        Pending::Interrupt { sequence: 1 },
        Pending::Terminate { sequence: 1 },
        Pending::DeleteTopic { sequence: 1 },
        Pending::Reply {
            message_id: "uncertain-final".into(),
            chunk: 0,
            started_ms: Some(chrono::Utc::now().timestamp_millis()),
        },
        Pending::Notice,
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        harness
            .lock()
            .replaced
            .push((previous.clone(), current.clone()));
        harness.lock().agents[0]["process_key"] = json!(previous);
        router.tick().unwrap();
        router.state.offset = Some(2);
        router.state.topics[0].pending = Some(pending.clone());
        router.save().unwrap();
        harness.lock().agents[0]["process_key"] = json!(current);
        update(&mut router, &harness, 2, "must remain blocked", false);
        let _ = router.tick();
        assert!(mutations(&harness).is_empty());
        assert_eq!(
            serde_json::to_value(&router.state.topics[0].pending).unwrap(),
            serde_json::to_value(Some(pending)).unwrap()
        );
        assert!(router.state.topics[0].retired_input.is_none());
    }
}

#[test]
fn uncertain_history_submission_never_replays_or_unblocks_on_restart() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().fail_input = true;
    harness.lock().rich_updates.push(historical_update(
        1,
        destination.clone(),
        101,
        "uncertain private input",
    ));
    assert!(router.tick().is_err());
    assert_eq!(mutations(&harness).len(), 1);
    drop(router);
    harness.lock().fail_input = false;
    harness.lock().rich_updates = vec![
        historical_update(2, destination.clone(), 101, "uncertain private input"),
        historical_update(3, destination, 102, "must not bypass uncertainty"),
    ];
    let mut router = reopen(&directory, &harness);
    assert!(router.tick().is_err());
    assert_eq!(mutations(&harness).len(), 1);
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Input { sequence: 1 })
    ));
}

#[test]
fn claimed_history_message_is_not_replayed_after_interrupted_delivery() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    // Model a crash after the atomic claim save and before a known input receipt.
    router
        .record_history(&HistoryCursor {
            destination: destination.clone(),
            message_id: 101,
        })
        .unwrap();
    router.state.offset = Some(2);
    router.state.update = Some(UpdateClaim {
        sequence: 1,
        destination: destination.clone(),
    });
    router.save().unwrap();
    drop(router);
    harness.lock().rich_updates.push(historical_update(
        2,
        destination,
        101,
        "must never replay interrupted input",
    ));
    let mut router = reopen(&directory, &harness);
    assert!(router.tick().is_err());
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(
        harness
            .lock()
            .sent
            .iter()
            .any(|message| message.to_string().contains("will not be replayed"))
    );
}

#[test]
fn history_baseline_suppresses_existing_messages_without_losing_new_input() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut baseline = historical_update(1, destination.clone(), 100, "");
    baseline.authorized = false;
    baseline.text = None;
    harness.lock().rich_updates.push(baseline);
    router.tick().unwrap();
    harness
        .lock()
        .rich_updates
        .push(historical_update(2, destination.clone(), 99, "old history"));
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    harness
        .lock()
        .rich_updates
        .push(historical_update(3, destination, 101, "new owner message"));
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness)
            .iter()
            .map(|(_, args)| args["text"].clone())
            .collect::<Vec<_>>(),
        vec![json!("new owner message")]
    );
}

#[test]
fn successful_chunk_is_checkpointed_during_cooperative_shutdown() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.batches.insert(
            Some("baseline".into()),
            batch("done", &[("reply", "first|second")], false),
        );
        harness.stop_after_send = Some(router.stop.clone());
    }
    assert!(router.tick().is_err());
    assert_eq!(replies(&harness), ["first"]);
    drop(router);
    harness.lock().stop_after_send = None;
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["first", "second"]);
}

#[test]
fn uncertain_root_notice_does_not_block_other_destinations() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.fail_send_at = Some(harness.send_attempts + 1);
    }
    update(&mut router, &harness, 1, "/help", true);
    assert!(router.tick().is_err());
    let attempts = harness.lock().send_attempts;
    harness.lock().fail_send_at = None;
    update(&mut router, &harness, 2, "Independent worker prompt", false);
    let _ = router.tick();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(
        harness.lock().send_attempts,
        attempts,
        "uncertain notice replayed"
    );
    drop(router);
    let mut router = reopen(&directory, &harness);
    update(
        &mut router,
        &harness,
        3,
        "Still independent after restart",
        false,
    );
    let _ = router.tick();
    assert_eq!(mutations(&harness).len(), 2);
    assert_eq!(harness.lock().send_attempts, attempts);
}

fn replies(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .sent
        .iter()
        .filter(|value| value["markdown"] == true)
        .map(|value| value["text"].as_str().unwrap().into())
        .collect()
}

/// An agent in the project machine `groceries`, as the host worker lists
/// it: wrapped keys, pid 0, no host tmux fields, and `machine`.
fn machine_agent(state: &str, pid: u32) -> Value {
    let process = muxscope_protocol::process_key("boot", "claude", pid, "9");
    let conversation = muxscope_protocol::conversation_key("boot", "claude", 170, "9", "session-m");
    json!({"id":format!("machine-{pid}"),"provider":"claude",
            "conversation_key":muxscope_protocol::machine_key("groceries", &conversation).unwrap(),
            "process_key":muxscope_protocol::machine_key("groceries", &process).unwrap(),
            "session_id":"session-m","project":"groceries","title":"Shopping","state":state,
            "pid":0,"server_key":"","tmux_session_id":"","window":"","pane":"","sessions":[],
            "cwd":"/state/machines/groceries/groceries",
            "machine":{"name":"groceries","state":"running","pid":pid,"pane":"%3","window":"@1",
                "session":"$0","host_pane":null}})
}

fn machine_fixture(state: &str, telegram: bool) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture(state, telegram);
    harness.lock().agents = vec![machine_agent(state, 170)];
    router.pages = directory.path().join("pages");
    router.tick().unwrap();
    (directory, harness, router)
}

const REFUSAL: &str = "machine_unreachable: The machine groceries cannot be reached.";

#[test]
fn a_machine_agents_chat_carries_its_machine() {
    let (_directory, harness, mut router) = machine_fixture("idle", false);
    assert_eq!(router.state.topics.len(), 1);
    let chats = harness.lock().chats.clone().unwrap();
    assert_eq!(
        chats[0].machine,
        Some(crate::app_wire::AgentMachine {
            name: "groceries".into(),
            state: crate::app_wire::MachineState::Running,
        })
    );
    // A listing whose machine this plugin cannot read is not a host agent:
    // discovery refuses it.
    let mut odd = machine_agent("idle", 170);
    odd["machine"]["name"] = json!("Not A Name");
    harness.lock().agents = vec![odd];
    assert!(router.discover().is_err());
}

#[test]
fn a_refused_prompt_is_rejected_with_its_reason_and_the_next_one_goes() {
    let (_directory, harness, mut router) = machine_fixture("idle", false);
    harness.lock().machine_refusal = Some(REFUSAL.into());
    update(&mut router, &harness, 1, "first", false);
    router.tick().unwrap();
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text == "Nothing was submitted. The machine groceries cannot be reached."),
        "{:?}",
        sent_texts(&harness)
    );
    assert!(router.state.topics[0].pending.is_none());
    harness.lock().machine_refusal = None;
    update(&mut router, &harness, 2, "second", false);
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.last().unwrap().1["text"], "second");
    assert_eq!(sent.last().unwrap().1["id"], "machine-170");
}

#[test]
fn a_refused_stop_releases_its_claim_and_says_why() {
    let (_directory, harness, mut router) = machine_fixture("running", false);
    harness.lock().machine_refusal =
        Some("machine_stopped: The machine groceries is stopped.".into());
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text == "Nothing was sent. The machine groceries is stopped."),
        "{:?}",
        sent_texts(&harness)
    );
}

#[test]
fn a_machine_agents_photos_go_as_bytes_and_no_file_is_written_here() {
    let (directory, harness, mut router) = machine_fixture("idle", false);
    harness.lock().photos.insert("image".into(), image_bytes());
    let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    incoming.text = Some("Look".into());
    incoming.photo = Some(super::super::RemotePhoto {
        id: "image".into(),
        unique_id: "unique".into(),
        size: Some(image_bytes().len() as u64),
    });
    harness.lock().rich_updates.push(incoming);
    router.tick().unwrap();
    let sent: Vec<(String, Value)> = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "send_message" | "send_image"))
        .cloned()
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "send_image");
    assert_eq!(sent[0].1["text"], "Look");
    assert!(!directory.path().join("state.media").exists());
}

#[test]
fn photo_reads_a_machine_agents_file_inside_its_machine() {
    let (directory, harness, mut router) = machine_fixture("idle", false);
    // A host file at the same path is never opened.
    let path = directory.path().join("shot.png");
    fs::write(&path, b"not an image").unwrap();
    harness
        .lock()
        .machine_files
        .insert(path.display().to_string(), image_bytes());
    update(
        &mut router,
        &harness,
        1,
        &format!("/photo {}", path.display()),
        false,
    );
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_images[0].1, image_bytes());
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, args)| name == "read_agent_file_image"
                && args["path"] == path.display().to_string())
    );
}

fn machine_reference() -> Value {
    json!({"provider":"claude","session_id":"session-m",
            "conversation":muxscope_protocol::conversation_key("boot", "claude", 170, "9", "session-m"),
            "path":"/agent/.claude/projects/x/session-m.jsonl","record_id":"r1",
            "digest":"a".repeat(64),"offset":0,"device":1,"inode":2,"machine":"groceries"})
}

#[test]
fn a_machine_reply_brings_its_images_and_never_names_a_file_here() {
    let (_directory, harness, mut router) = machine_fixture("idle", false);
    let image = STANDARD.encode(image_bytes());
    harness.lock().batches.insert(
        Some("baseline".into()),
        json!({"cursor":"next","supported":true,"has_more":false,"reset":false,"untrusted":true,
            "local_root":"/home/owner/Pictures",
        "messages":[
            {"id":"r1","text":"Here it is.","images":[{"mime_type":"image/png","data":image}],
             "final_reference":machine_reference()},
            {"id":"r2","text":"Named a file.","image_refs":["/etc/passwd.png"]},
            {"id":"r3","text":"Could not load.","images_error":"too large"},
        ]}),
    );
    router.tick().unwrap();
    assert_eq!(
        replies(&harness),
        ["Here it is.", "Named a file.", "Could not load."]
    );
    assert_eq!(harness.lock().sent_images.len(), 1);
    assert_eq!(harness.lock().sent_images[0].1, image_bytes());
    let loaded = sent_texts(&harness)
        .iter()
        .filter(|text| text.starts_with("Image attachments could not be safely loaded"))
        .count();
    assert_eq!(loaded, 2);
    let reference = router.state.topics[0].final_reference.clone().unwrap();
    assert_eq!(reference.machine.as_deref(), Some("groceries"));
    // A machine reference that names another machine is not this agent's.
    let mut other: muxscope_protocol::FinalReference =
        serde_json::from_value(machine_reference()).unwrap();
    other.machine = Some("other".into());
    let agent: Agent = serde_json::from_value(machine_agent("idle", 170)).unwrap();
    assert!(machines::final_belongs(&reference, &agent));
    assert!(!machines::final_belongs(&other, &agent));
}

#[test]
fn a_machine_replys_pages_are_copied_here_under_its_name() {
    let (directory, harness, mut router) = machine_fixture("idle", false);
    harness
        .lock()
        .machine_pages
        .insert("plan".into(), b"<html>plan</html>".to_vec());
    let host_page = directory.path().join("pages").join("plan.html");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "next",
            &[(
                "r1",
                &format!(
                    "See [the plan](file:///agent/.local/state/muxscope/pages/plan.html), \
                         [mine](file://{}) and [gone](file:///p/missing.html).",
                    host_page.display()
                ),
            )],
            false,
        ),
    );
    router.tick().unwrap();
    let copied = directory.path().join("pages").join("groceries--plan.html");
    assert_eq!(fs::read(&copied).unwrap(), b"<html>plan</html>");
    let reply = replies(&harness).remove(0);
    assert_eq!(
        reply,
        format!(
            "See [the plan](file://{0}), [mine](file://{0}) and gone.",
            copied.display()
        )
    );
    assert!(!reply.contains("missing"));
}

#[test]
fn a_machine_conversation_resumes_by_its_machine_and_a_refusal_leaves_it_open() {
    let (_directory, harness, mut router) = machine_fixture("idle", true);
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    harness.lock().history[0]["id"] = json!("archive-m");
    // The worker blanks a machine entry's folder: it names nothing here.
    harness.lock().history[0]["cwd"] = json!("");
    // Refused: nothing started, and the topic takes the next prompt.
    harness.lock().machine_refusal = Some(REFUSAL.into());
    update(&mut router, &harness, 2, "continue", false);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.ends_with("The machine groceries cannot be reached.")),
        "{:?}",
        sent_texts(&harness)
    );
    let resumed = machine_agent("idle", 171);
    {
        let mut h = harness.lock();
        h.machine_refusal = None;
        h.resume_receipt = Some(json!({"machine":{"name":"groceries","state":"running"},
                "process_key":resumed["process_key"],"conversation_key":resumed["conversation_key"],
                "target":"$0:@1.%3","server_key":"inner-server"}));
        h.resumed_agents = Some(vec![resumed]);
    }
    update(&mut router, &harness, 3, "continue again", false);
    router.tick().unwrap();
    assert!(harness.lock().calls.iter().any(|(name, args)| {
        name == "send_message" && args == &json!({"id":"machine-171","text":"continue again"})
    }));
}

#[test]
fn a_stopped_machines_topic_waits_for_its_transcript_without_failing_ticks() {
    let (_directory, harness, mut router) = machine_fixture("idle", false);
    {
        let mut h = harness.lock();
        let mut exited = h.agents.remove(0);
        exited["exited"] = json!(true);
        h.history.push(exited);
        h.refuse_reads = Some("machine_stopped: The machine groceries is stopped.".into());
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(
        !router.state.topics[0].closed,
        "closed before its transcript was read"
    );
    // Once the machine answers, the topic is closed as any exited agent's.
    harness.lock().refuse_reads = None;
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
}

#[test]
fn a_machine_resume_waits_for_the_process_its_receipt_names() {
    let (_directory, harness, mut router) = machine_fixture("idle", true);
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    harness.lock().history[0]["id"] = json!("archive-m");
    harness.lock().history[0]["cwd"] = json!("");
    let stale = machine_agent("idle", 172);
    let resumed = machine_agent("idle", 171);
    {
        let mut h = harness.lock();
        h.resume_receipt = Some(json!({"machine":{"name":"groceries","state":"running"},
                "process_key":resumed["process_key"],"conversation_key":resumed["conversation_key"]}));
        h.resumed_agents = Some(vec![resumed]);
    }
    update(&mut router, &harness, 2, "continue", false);
    // The machine's listing lags the receipt by a few reads.
    harness.lock().listings_after_resume = (0..4).map(|_| vec![stale.clone()]).collect();
    router.tick().unwrap();
    assert!(harness.lock().calls.iter().any(|(name, args)| {
        name == "send_message" && args == &json!({"id":"machine-171","text":"continue"})
    }));
}

#[test]
fn an_agent_outside_tmux_takes_input_without_a_terminal_to_read() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents[0]["pane"] = json!("");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "owner input", false);
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness),
        [(
            "send_message".to_owned(),
            json!({"id":"live-a","text":"owner input"})
        )]
    );
    update(&mut router, &harness, 2, "/read", false);
    let _ = router.tick();
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn status_answers_for_an_agent_outside_tmux() {
    for (state, block, expected) in [
        ("running", None, "Agent is running.\n"),
        ("idle", None, "Agent is idle."),
        (
            "idle",
            Some("no_terminal"),
            "Remote input is blocked. This agent has no terminal",
        ),
    ] {
        let (_directory, harness, mut router) = fixture(state);
        {
            let mut h = harness.lock();
            h.agents[0]["pane"] = json!("");
            h.readiness_block = block.map(str::to_owned);
        }
        router.tick().unwrap();
        update(&mut router, &harness, 1, "/status", false);
        router.tick().unwrap();
        let sent = sent_texts(&harness);
        assert!(
            sent.iter().any(|text| text.starts_with(expected)),
            "{state} {block:?}: {sent:?}"
        );
        assert!(mutations(&harness).is_empty(), "{state} {block:?}");
    }
}

#[test]
fn stop_works_for_an_agent_outside_tmux() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["pane"] = json!("");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness),
        [("interrupt_agent".to_owned(), json!({"id":"live-a"}))]
    );
    // In the owner's chat /stop ends the process, as for an agent in tmux.
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().agents[0]["pane"] = json!("");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    assert_eq!(harness.lock().lifecycle, ["terminated"]);
    assert!(router.state.topics[0].closed && !router.state.topics[0].deleted);
}

#[test]
fn status_card_controls_work_for_an_agent_outside_tmux() {
    let (_directory, harness, mut router) = fixture("running");
    {
        let mut h = harness.lock();
        h.status_enabled = true;
        h.agents[0]["pane"] = json!("");
    }
    router.tick().unwrap();
    let refresh = status_click(&router, "refresh");
    router.status_callback(&refresh).unwrap();
    assert!(mutations(&harness).is_empty());
    let stop = status_click(&router, "stop");
    // The card's guards hold without a terminal.
    harness.lock().agents[0]["state"] = json!("approval");
    assert!(router.status_callback(&stop).is_err());
    harness.lock().agents[0]["state"] = json!("running");
    harness.lock().agents[0]["question_pending"] = json!(true);
    assert!(router.status_callback(&stop).is_err());
    harness.lock().agents[0]["question_pending"] = json!(false);
    assert!(mutations(&harness).is_empty());
    router.status_callback(&stop).unwrap();
    assert_eq!(
        mutations(&harness),
        [("interrupt_agent".to_owned(), json!({"id":"live-a"}))]
    );
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn input_rechecks_state_and_identity_after_untrusted_read() {
    for race in ["approval", "unknown", "restart", "duplicate"] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let mut changed = agent(if matches!(race, "approval" | "unknown") {
            race
        } else {
            "idle"
        });
        if race == "restart" {
            changed["id"] = json!("replacement");
            changed["process_key"] = json!("new-process");
        }
        let mut agents = vec![changed.clone()];
        if race == "duplicate" {
            changed["id"] = json!("duplicate");
            agents.push(changed);
        }
        harness.lock().after_read = Some(agents);
        update(&mut router, &harness, 1, "owner input", false);
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{race}");
        assert!(
            !harness
                .lock()
                .sent
                .iter()
                .any(|message| message["text"] == "UNTRUSTED TERMINAL DATA")
        );
    }
}

#[test]
fn stop_requires_running_and_never_approves() {
    for state in ["idle", "input", "approval", "unknown", "running"] {
        let (_directory, harness, mut router) = fixture(state);
        router.tick().unwrap();
        update(&mut router, &harness, 1, "/stop", false);
        router.tick().unwrap();
        let calls = mutations(&harness);
        assert_eq!(calls.len(), usize::from(state == "running"), "{state}");
        if state == "running" {
            assert_eq!(calls[0].0, "interrupt_agent");
        }
    }
}

#[test]
fn input_is_deduplicated_across_router_and_control_lifetimes() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    update(&mut router, &harness, 42, "PRIVATE TEST PROMPT", false);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    let raw = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!raw.contains("PRIVATE TEST PROMPT"));
    assert!(!raw.contains("live-a"));
    drop(router);
    harness.lock().agents[0]["id"] = json!("new-control-handle");
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    update(&mut resumed, &harness, 43, "next input", false);
    resumed.tick().unwrap();
    assert_eq!(mutations(&harness)[1].1["id"], "new-control-handle");
}

#[test]
fn uncertain_input_survives_restart_without_replay_or_intent_overwrite() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().fail_input = true;
    update(&mut router, &harness, 1, "at most once", false);
    assert!(router.tick().is_err());
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Input { sequence: 1 })
    ));
    drop(router);
    harness.lock().fail_input = false;
    let mut resumed = reopen(&directory, &harness);
    update(&mut resumed, &harness, 2, "another message", false);
    let _ = resumed.tick();
    assert_eq!(mutations(&harness).len(), 1);
    assert!(matches!(
        resumed.state.topics[0].pending,
        Some(Pending::Input { sequence: 1 })
    ));
}

#[test]
fn baseline_suppresses_history_and_exit_drains_all_final_pages() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().batches.insert(
        None,
        batch("baseline", &[("historical", "OLD REPLY")], false),
    );
    router.tick().unwrap();
    assert!(replies(&harness).is_empty());
    {
        let mut harness = harness.lock();
        harness.agents.clear();
        for page in 0..6 {
            let previous = if page == 0 {
                "baseline".into()
            } else {
                format!("page-{page}")
            };
            harness.batches.insert(
                Some(previous),
                batch(
                    &format!("page-{}", page + 1),
                    &[(&format!("message-{page}"), &format!("final-{page}"))],
                    page < 5,
                ),
            );
        }
    }
    router.tick().unwrap();
    assert_eq!(
        replies(&harness),
        ["final-0", "final-1", "final-2", "final-3"]
    );
    assert!(!router.state.topics[0].closed);
    router.tick().unwrap();
    assert_eq!(
        replies(&harness),
        [
            "final-0", "final-1", "final-2", "final-3", "final-4", "final-5"
        ]
    );
    assert!(router.state.topics[0].closed);
}

#[test]
fn partial_chunk_delivery_resumes_exactly_without_replaying_sent_chunks() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let text = (0..20)
        .map(|index| format!("chunk-{index}"))
        .collect::<Vec<_>>()
        .join("|");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("reply", &text)], false),
    );
    router.tick().unwrap();
    assert_eq!(replies(&harness).len(), CHUNKS_PER_DRAIN);
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert_eq!(
        replies(&harness),
        (0..20)
            .map(|index| format!("chunk-{index}"))
            .collect::<Vec<_>>()
    );
    assert!(resumed.state.topics[0].progress.is_empty());
    assert_eq!(resumed.state.topics[0].cursor.as_deref(), Some("finished"));
}

#[test]
fn uncertain_reply_and_create_are_never_replayed() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("reply", "FINAL TEST REPLY")], false),
        );
        harness.fail_send_at = Some(harness.send_attempts + 1);
    }
    assert!(router.tick().is_err());
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { chunk: 0, .. })
    ));
    let attempts = harness.lock().send_attempts;
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    let _ = resumed.tick();
    assert_eq!(harness.lock().send_attempts, attempts);
    assert!(
        !fs::read_to_string(directory.path().join("state.json"))
            .unwrap()
            .contains("FINAL TEST REPLY")
    );

    let (directory, harness, mut router) = fixture("idle");
    harness.lock().fail_create = true;
    assert!(router.tick().is_err());
    drop(router);
    harness.lock().fail_create = false;
    let mut resumed = reopen(&directory, &harness);
    let _ = resumed.tick();
    assert_eq!(harness.lock().creates, 1);
    assert!(matches!(
        resumed.state.topics[0].pending,
        Some(Pending::Create)
    ));
}

#[test]
fn unidentified_omp_processes_do_not_create_duplicate_topics() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    let mut unidentified = agent("unknown");
    unidentified["id"] = json!("other-process");
    unidentified["process_key"] = json!("process-b");
    unidentified["conversation_key"] = json!("process-b");
    unidentified["session_id"] = json!("");
    harness.lock().agents.push(unidentified);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().creates,
        1,
        "A process without a conversation created a lookalike topic"
    );
    harness.lock().agents = vec![agent("idle")];
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].destination, destination);
    assert!(!router.state.topics[0].closed);

    let mut unresolved = agent("unknown");
    unresolved["session_id"] = json!("");
    unresolved["conversation_key"] = json!("process-a");
    harness.lock().agents = vec![unresolved];
    router.tick().unwrap();
    assert_eq!(
        harness.lock().creates,
        1,
        "Temporary identity loss created a second topic"
    );
    assert!(!router.state.topics[0].closed);
    let mut different_conversation = agent("idle");
    different_conversation["id"] = json!("second-conversation");
    different_conversation["process_key"] = json!("process-b");
    different_conversation["conversation_key"] = json!("conversation-b");
    different_conversation["session_id"] = json!("session-b");
    harness.lock().agents = vec![agent("idle"), different_conversation];
    router.tick().unwrap();
    assert_eq!(
        harness.lock().creates,
        2,
        "Distinct identified conversations must not merge by title"
    );
    assert_eq!(router.state.topics[0].destination, destination);
}

#[test]
fn provisional_identity_upgrades_and_resumed_conversation_reuses_topic_cursor() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut harness = harness.lock();
        harness.agents[0]["session_id"] = json!("");
        harness.agents[0]["conversation_key"] = json!("process-a");
    }
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 0);
    assert!(router.state.topics.is_empty());
    harness.lock().agents = vec![agent("idle")];
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 1);
    let destination = router.state.topics[0].destination.clone();
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    harness.lock().agents.clear();
    router.tick().unwrap();
    let cursor = router.state.topics[0].cursor.clone();
    let mut live = agent("idle");
    live["id"] = json!("resumed");
    live["process_key"] = json!("process-b");
    live["title"] = json!("Resumed worker");
    harness.lock().agents = vec![live];
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].cursor, cursor);
    assert_eq!(router.state.topics[0].destination, destination);
    assert_eq!(harness.lock().creates, 1);
    assert!(!router.state.topics[0].closed);
}

#[test]
fn process_only_provider_identity_still_promotes_in_place() {
    let (_directory, harness, mut router) = fixture("idle");
    let mut provisional = agent("idle");
    provisional["provider"] = json!("opencode");
    provisional["session_id"] = json!("");
    provisional["conversation_key"] = json!("process-a");
    harness.lock().agents = vec![provisional.clone()];
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    provisional["session_id"] = json!("session-a");
    provisional["conversation_key"] = json!("conversation-a");
    harness.lock().agents = vec![provisional];
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    assert_eq!(router.state.topics[0].destination, destination);
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
}

#[test]
fn discovery_failure_and_duplicate_identities_never_close_or_control_topics() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().fail_discovery = true;
    assert!(router.tick().is_err());
    assert!(!router.state.topics[0].closed);
    {
        let mut harness = harness.lock();
        harness.fail_discovery = false;
        let mut duplicate = agent("idle");
        duplicate["id"] = json!("other");
        harness.agents.push(duplicate);
    }
    update(&mut router, &harness, 1, "ambiguous input", false);
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    assert!(!router.state.topics[0].closed);
}

#[test]
fn native_queue_requires_an_authorized_live_omp_topic_without_questions() {
    for blocked in [
        "root",
        "empty",
        "codex",
        "claude",
        "opencode",
        "gemini",
        "aider",
        "approval",
        "unknown",
        "question",
        "native-question",
        "unauthorized",
        "replacement",
    ] {
        let (_directory, harness, mut router) = fixture("running");
        match blocked {
            "codex" | "claude" | "opencode" | "gemini" | "aider" => {
                harness.lock().agents[0]["provider"] = json!(blocked);
            }
            "approval" | "unknown" => harness.lock().agents[0]["state"] = json!(blocked),
            "question" | "native-question" => {
                pending_question(&harness);
                if blocked == "native-question" {
                    harness.lock().agents[0]["question_pending"] = json!(false);
                }
            }
            _ => {}
        }
        router.master_project = "project".into();
        router.tick().unwrap();
        if blocked == "replacement" {
            let mut replacement = agent("running");
            replacement["id"] = json!("replacement");
            replacement["process_key"] = json!("replacement-process");
            harness.lock().after_read = Some(vec![replacement]);
        }
        let text = match blocked {
            "empty" => "/queue   ",
            _ => "/queue private follow-up",
        };
        update(&mut router, &harness, 1, text, blocked == "root");
        if blocked == "unauthorized" {
            harness.lock().updates.last_mut().unwrap().3 = false;
        }
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{blocked}");
        assert!(
            harness
                .lock()
                .calls
                .iter()
                .all(|(name, _)| name != "answer_question"),
            "{blocked}"
        );
    }
    for state in ["idle", "input", "running"] {
        let (_directory, harness, mut router) = fixture(state);
        router.tick().unwrap();
        update(
            &mut router,
            &harness,
            1,
            "/queue Follow up after this turn.\nKeep this line.",
            false,
        );
        router.tick().unwrap();
        let submitted = mutations(&harness);
        assert_eq!(submitted.len(), 1, "{state}");
        assert_eq!(submitted[0].0, "send_message", "{state}");
        assert_eq!(submitted[0].1["id"], "live-a");
        assert_eq!(
            submitted[0].1["text"],
            "/queue Follow up after this turn.\nKeep this line."
        );
        assert!(router.state.topics[0].pending.is_none());
    }
}

#[test]
fn uncertain_native_queue_never_replays_or_persists_the_prompt() {
    let (directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().fail_input = true;
    update(
        &mut router,
        &harness,
        1,
        "/queue private-queued-prompt-sentinel",
        false,
    );
    assert!(router.tick().is_err());
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Input { sequence: 1 })
    ));
    assert!(
        !fs::read_to_string(directory.path().join("state.json"))
            .unwrap()
            .contains("private-queued-prompt-sentinel")
    );
    drop(router);
    harness.lock().fail_input = false;
    let mut resumed = reopen(&directory, &harness);
    update(&mut resumed, &harness, 2, "/queue another prompt", false);
    let _ = resumed.tick();
    assert_eq!(mutations(&harness).len(), 1);
    assert!(matches!(
        resumed.state.topics[0].pending,
        Some(Pending::Input { sequence: 1 })
    ));
}

#[test]
fn commands_work_without_master_and_unknown_providers_are_ignored() {
    let (_directory, harness, mut router) = fixture("idle");
    // Unknown discovery metadata must not poison recognized-agent routing.
    harness
        .lock()
        .agents
        .push(json!({"provider":"unknown-provider"}));
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/agents", true);
    update(&mut router, &harness, 2, "root text", true);
    update(&mut router, &harness, 3, "/read", false);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    let harness = harness.lock();
    assert_eq!(harness.creates, 1);
    assert!(
        harness
            .sent
            .iter()
            .any(|value| value["text"].as_str().unwrap().contains("Worker [omp]"))
    );
    assert!(harness.sent.iter().any(|value| {
        value["text"]
            .as_str()
            .unwrap()
            .contains("There is no Master here")
    }));
    assert!(harness.sent.iter().any(|value| {
        value["text"]
            .as_str()
            .unwrap()
            .starts_with("Terminal snapshot (untrusted; read-only")
    }));
}

#[test]
fn root_master_requires_unique_project_on_both_sides_of_read() {
    let (_directory, harness, mut router) = fixture("idle");
    router.master_project = "project".into();
    router.tick().unwrap();
    update(&mut router, &harness, 1, "first root input", true);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    let mut another = agent("idle");
    another["id"] = json!("second");
    another["conversation_key"] = json!("conversation-b");
    another["process_key"] = json!("process-b");
    harness.lock().after_read = Some(vec![agent("idle"), another]);
    update(&mut router, &harness, 2, "racing root input", true);
    assert!(router.tick().is_err());
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn stop_flag_between_snapshot_and_mutation_prevents_input() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().stop_on_read = Some(router.stop.clone());
    update(&mut router, &harness, 1, "do not send", false);
    assert!(router.tick().is_err());
    assert!(mutations(&harness).is_empty());
}

#[test]
fn corrupt_mismatched_symlink_and_oversized_state_are_preserved() {
    use std::os::unix::fs::symlink;
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let path = directory.path().join("state.json");
    let valid = fs::read(&path).unwrap();
    drop(router);
    for content in [
        b"{broken".to_vec(),
        {
            let mut value: Value = serde_json::from_slice(&valid).unwrap();
            value["owner"] = json!("different-owner");
            serde_json::to_vec(&value).unwrap()
        },
        vec![b' '; MAX_STATE_BYTES as usize + 1],
    ] {
        fs::write(&path, &content).unwrap();
        let result = Router::open(
            path.clone(),
            Backend::script(|_, _| unreachable!()),
            Box::new(FakeTransport(harness.clone())),
            "".into(),
            Arc::new(AtomicBool::new(false)),
            None,
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), content);
    }
    fs::remove_file(&path).unwrap();
    let target = directory.path().join("target");
    fs::write(&target, &valid).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, &path).unwrap();
    assert!(StateFile::open(path).is_err());
    assert_eq!(fs::read(target).unwrap(), valid);
}

#[test]
fn external_state_repair_is_not_overwritten_and_blocks_future_mutations() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let path = directory.path().join("state.json");
    fs::write(&path, b"external repair in progress").unwrap();
    update(&mut router, &harness, 1, "never submit", false);
    assert!(router.tick().is_err());
    assert!(mutations(&harness).is_empty());
    assert_eq!(fs::read(&path).unwrap(), b"external repair in progress");
    assert!(router.tick().is_err());
}

fn image_bytes() -> Vec<u8> {
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=").unwrap()
}

#[test]
fn omp_tool_images_reach_telegram_topic_without_text_or_replay() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    type Request = (String, String, Vec<u8>);
    // A real loopback Bot API captures binary multipart, not Transport calls.
    struct Server {
        endpoint: String,
        requests: Arc<Mutex<Vec<Request>>>,
        stop: Arc<AtomicBool>,
        worker: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            self.worker.take().unwrap().join().unwrap();
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut server = Server {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        requests: Arc::new(Mutex::new(Vec::new())),
        stop: Arc::new(AtomicBool::new(false)),
        worker: None,
    };
    let requests = server.requests.clone();
    let stopping = server.stop.clone();
    server.worker = Some(std::thread::spawn(move || {
        while !stopping.load(Ordering::Acquire) {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            // macOS hands on the listener's nonblocking mode.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
                assert!(header.len() <= 16384);
            }
            let header = String::from_utf8(header).unwrap();
            let path = header
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap();
            let method = path.rsplit('/').next().unwrap().to_owned();
            let length: usize = header
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap_or(0);
            assert!(length <= 1024 * 1024);
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let result = match method.as_str() {
                "getMe" => json!({"id":123,"is_bot":true,"has_topics_enabled":true}),
                "getUpdates" => json!([]),
                "createForumTopic" => json!({"message_thread_id":77,"name":"Worker"}),
                "sendPhoto" => {
                    json!({"message_id":900,"chat":{"id":42},"message_thread_id":77})
                }
                "sendMessage" | "editMessageText" | "editMessageReplyMarkup" => {
                    json!({"message_id":100 + requests.lock().len(),"chat":{"id":42},
                               "message_thread_id":payload["message_thread_id"]})
                }
                "editForumTopic" => json!(true),
                "setMessageReaction" => {
                    assert_eq!(payload["chat_id"], "42");
                    assert_eq!(payload["reaction"], json!([{"type":"emoji","emoji":"👍"}]));
                    assert_eq!(payload["is_big"], false);
                    assert!(payload.get("message_thread_id").is_none());
                    json!(true)
                }
                _ => panic!("Unexpected Bot API call: {method}"),
            };
            requests.lock().push((method, header, body));
            let response = serde_json::to_vec(&json!({"ok":true,"result":result})).unwrap();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len()).unwrap();
            stream.write_all(&response).unwrap();
        }
    }));

    let (directory, _harness, mut fixture_router) = fixture("idle");
    let fallback = std::mem::replace(
        &mut fixture_router.control,
        Backend::script(|_, _| bail!("Unused fixture backend")),
    );
    // The core exports the tool-result image only: the user's image and
    // every tool text stay out of the reply it returns.
    let armed = Arc::new(AtomicBool::new(false));
    let transcript_grew = armed.clone();
    let backend = Backend::script(move |name, args| {
        if name != "read_agent_messages" {
            return fallback.call(name, args);
        }
        let messages = if transcript_grew.load(Ordering::Acquire)
            && args["cursor"].as_str() == Some("before")
        {
            vec![json!({
                "id":"tool-image","text":"",
                "images":[{"mime_type":"image/png","data":STANDARD.encode(image_bytes())}],
                "image_refs":[],"final_reference":null,
            })]
        } else {
            Vec::new()
        };
        let cursor = if transcript_grew.load(Ordering::Acquire) {
            "after"
        } else {
            "before"
        };
        Ok(json!({"id":args["id"],"messages":messages,"cursor":cursor,
                "supported":true,"has_more":false,"reset":false,"untrusted":true}))
    });
    let stop = Arc::new(AtomicBool::new(false));
    let transport = super::super::telegram::Telegram::connect_for_test(
        &super::super::TelegramSettings {
            owner_id: 42,
            token: muxscope_credentials::TokenSource::Env {
                env: "UNUSED_IMAGE_SMOKE_TOKEN".into(),
            },
        },
        stop.clone(),
        &server.endpoint,
        &format!("123:{}", "x".repeat(35)),
    )
    .unwrap();
    let mut router = Router::open(
        directory.path().join("telegram.json"),
        backend,
        Box::new(transport),
        String::new(),
        stop,
        None,
    )
    .unwrap();
    router.tick().unwrap();
    let prior = final_reference(directory.path(), "previous-final");
    router.state.topics[0].final_reference = Some(prior.clone());
    router.state.topics[0].latest_reply = Some("88".into());
    router.save().unwrap();
    let user_image = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    armed.store(true, Ordering::Release);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].latest_reply.as_deref(), Some("88"));
    assert_eq!(router.state.topics[0].final_reference, Some(prior));
    let captured = server.requests.lock();
    let uploads: Vec<_> = captured
        .iter()
        .filter(|(method, _, _)| method == "sendPhoto" || method == "sendDocument")
        .collect();
    assert_eq!(
        uploads.len(),
        1,
        "Tool preview is delivered once; user image is never sent"
    );
    let (method, headers, body) = uploads[0];
    assert_eq!(method, "sendPhoto");
    let boundary = headers
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("content-type").then(|| {
                value
                    .trim()
                    .strip_prefix("multipart/form-data; boundary=")
                    .unwrap()
            })
        })
        .unwrap();
    for (name, value) in [("chat_id", "42"), ("message_thread_id", "77")] {
        let part = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
        assert!(
            body.windows(part.len())
                .any(|window| window == part.as_bytes())
        );
    }
    let image_header = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"image.png\"\r\nContent-Type: image/png\r\n\r\n"
    );
    let start = body
        .windows(image_header.len())
        .position(|part| part == image_header.as_bytes())
        .unwrap()
        + image_header.len();
    let suffix = format!("\r\n--{boundary}--\r\n");
    assert!(body.ends_with(suffix.as_bytes()));
    assert_eq!(&body[start..body.len() - suffix.len()], image_bytes());
    for (_, _, body) in captured.iter() {
        for forbidden in [
            "TOOL_TEXT_MUST_NOT_LEAK",
            "USER_TEXT_MUST_NOT_LEAK",
            user_image,
        ] {
            assert!(
                !body
                    .windows(forbidden.len())
                    .any(|part| part == forbidden.as_bytes())
            );
        }
    }
}

fn pending_question(harness: &Arc<Mutex<Harness>>) {
    let mut harness = harness.lock();
    harness.agents[0]["question_pending"] = json!(true);
    harness.questions.insert("live-a".into(), json!({
            "id":"0123456789abcdef0123456789abcdef",
            "questions":[{"id":"choice","question":"Confidential question sentinel",
                "options":[{"label":"Choice A sentinel"},{"label":"Choice B sentinel"}],"custom":true}],
        }));
}

fn button(harness: &Arc<Mutex<Harness>>, label: &str) -> String {
    let harness = harness.lock();
    harness
        .sent
        .iter()
        .rev()
        .filter_map(|message| message["reply_markup"]["inline_keyboard"].as_array())
        .flat_map(|rows| rows.iter().filter_map(Value::as_array).flatten())
        .find(|button| button["text"] == label)
        .unwrap()["callback_data"]
        .as_str()
        .unwrap()
        .into()
}

fn rich_update(sequence: i64, destination: Destination) -> Incoming {
    Incoming {
        sequence,
        message_id: Some(format!("owner-message-{sequence}")),
        authorized: true,
        ..Incoming::new(destination)
    }
}

fn remote_document(id: &str) -> super::super::RemoteDocument {
    super::super::RemoteDocument {
        id: id.into(),
        unique_id: format!("{id}-unique"),
        size: None,
        file_name: Some("../../private \"file\"\n.zip".into()),
        mime_type: Some("application/zip".into()),
        kept: false,
        video: false,
    }
}

fn document_paths(prompt: &str) -> Vec<PathBuf> {
    prompt
        .lines()
        .filter_map(|line| {
            line.strip_prefix("Private local path (quoted): ")
                .map(|path| serde_json::from_str(path).unwrap())
        })
        .collect()
}

fn album_member(sequence: i64, destination: Destination) -> Incoming {
    let mut update = rich_update(sequence, destination);
    update.message_id = Some(sequence.to_string());
    update.media_group_id = Some("album-group".into());
    update.document = Some(remote_document(&format!("file-{sequence}")));
    update.text = Some(format!("caption-{sequence}"));
    update
}

fn quiet_album(router: &mut Router) {
    for album in &mut router.albums {
        album.last = Instant::now() - Duration::from_secs(3);
    }
}

#[test]
fn album_collection_reports_specific_document_time_and_binding_causes() {
    for (boundary, cause) in [
        ("member", "member is invalid or unsupported"),
        ("documents", "references exceed ten documents"),
        ("document-size", "document exceeds the 20 MiB"),
        ("document-total", "combined 40 MiB"),
        ("deadline", "ten-second deadline"),
        ("binding", "bound when album collection began has changed"),
    ] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=6 {
            let mut member = album_member(sequence, destination.clone());
            if boundary == "member" && sequence == 1 {
                member.album_invalid = true;
            }
            if boundary == "documents" {
                member.reply_document = Some(super::super::ReplyDocument {
                    document: remote_document("reference"),
                    caption: None,
                });
            }
            if boundary == "document-size" {
                member.document.as_mut().unwrap().size =
                    Some(super::super::MAX_DOCUMENT_BYTES as u64 + 1);
            }
            if boundary == "document-total" {
                member.document.as_mut().unwrap().size = Some(8 * 1024 * 1024);
            }
            router.collect_album(&member).unwrap();
        }
        if boundary == "deadline" {
            router.albums[0].first = Instant::now() - Duration::from_secs(11);
        } else {
            quiet_album(&mut router);
        }
        if boundary == "binding" {
            router.state.topics[0].process_key = "replacement-process".into();
        }
        router.finish_albums().unwrap();
        let h = harness.lock();
        assert!(
            h.sent.iter().any(|message| message["text"]
                .as_str()
                .is_some_and(|text| text.contains(cause))),
            "{boundary}"
        );
        assert!(
            !h.calls
                .iter()
                .any(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
        );
        assert_eq!(h.document_downloads, 0, "{boundary}");
    }
}

#[test]
fn album_collection_capacity_rejection_stays_closed_to_late_members() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    for sequence in 1..=129 {
        let mut member = album_member(sequence, destination.clone());
        member.media_group_id = Some(format!("group-{sequence}"));
        router.collect_album(&member).unwrap();
    }
    assert_eq!(router.albums.len(), 128);
    assert!(!router.state.albums[128].collecting);
    let mut late = album_member(130, destination);
    late.media_group_id = Some("group-129".into());
    router.collect_album(&late).unwrap();
    let h = harness.lock();
    for cause in [
        "collection capacity reached",
        "late member was not submitted",
    ] {
        assert!(h.sent.iter().any(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains(cause))
        }));
    }
    assert!(
        !h.calls
            .iter()
            .any(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
    );
    assert_eq!(h.document_downloads, 0);
}

fn photo_album_member(sequence: i64, destination: Destination) -> Incoming {
    let mut member = album_member(sequence, destination);
    member.document = None;
    member.photo = Some(super::super::RemotePhoto {
        id: format!("image-{sequence}"),
        unique_id: format!("unique-{sequence}"),
        size: None,
    });
    member
}

#[test]
fn archived_photo_album_resumes_exactly_once_and_waits_for_approval() {
    for approval in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        prepare_dead_resume(&harness);
        harness.lock().native_images.insert("resumed".into());
        if approval {
            harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
        }
        for sequence in (1..=3).rev() {
            let mut bytes = image_bytes();
            bytes.push(sequence as u8);
            harness
                .lock()
                .photos
                .insert(format!("image-{sequence}"), bytes);
            router
                .collect_album(&photo_album_member(sequence, destination.clone()))
                .unwrap();
        }
        quiet_album(&mut router);
        router.finish_albums().unwrap();
        assert_eq!(resume_calls(&harness), [json!({"id":"archive-a"})]);
        if approval {
            assert!(
                !harness
                    .lock()
                    .calls
                    .iter()
                    .any(|(name, _)| name == "send_image")
            );
            let mut followup = photo_album_member(4, destination.clone());
            followup.media_group_id = Some("following-album".into());
            harness
                .lock()
                .photos
                .insert("image-4".into(), image_bytes());
            router.collect_album(&followup).unwrap();
            quiet_album(&mut router);
            router.finish_albums().unwrap();
            router.retry_held_prompts().unwrap();
            assert_eq!(harness.lock().photo_downloads, 0);
            harness.lock().agents[0]["state"] = json!("idle");
            router.retry_held_prompts().unwrap();
            router.retry_held_prompts().unwrap();
        }
        let sent: Vec<_> = harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "send_image")
            .map(|(_, args)| args.clone())
            .collect();
        let batches = if approval { 2 } else { 1 };
        assert_eq!(sent.len(), batches);
        if approval {
            assert_eq!(sent[1]["id"], "resumed");
            assert_eq!(sent[1]["images"].as_array().unwrap().len(), 1);
            assert_eq!(
                STANDARD
                    .decode(sent[1]["images"][0]["data"].as_str().unwrap())
                    .unwrap(),
                image_bytes()
            );
        }
        assert_eq!(sent[0]["id"], "resumed");
        let actual: Vec<_> = sent[0]["images"]
            .as_array()
            .unwrap()
            .iter()
            .map(|image| STANDARD.decode(image["data"].as_str().unwrap()).unwrap())
            .collect();
        let expected: Vec<_> = (1..=3)
            .map(|sequence| {
                let mut bytes = image_bytes();
                bytes.push(sequence);
                bytes
            })
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(
            router.state.topics[0].destination.as_ref(),
            Some(&destination)
        );
        assert_eq!(harness.lock().creates, 1);
        router.finish_albums().unwrap();
        router.retry_held_prompts().unwrap();
        assert_eq!(resume_calls(&harness).len(), 1);
        assert_eq!(
            harness
                .lock()
                .calls
                .iter()
                .filter(|(name, _)| name == "send_image")
                .count(),
            batches
        );
    }
}

#[test]
fn archived_albums_keep_replacement_uncertainty_and_restart_guards() {
    for boundary in [
        "live-replacement",
        "history-replacement",
        "uncertain-resume",
        "held-replacement",
        "held-restart",
    ] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        prepare_dead_resume(&harness);
        {
            let mut h = harness.lock();
            h.native_images.insert("resumed".into());
            h.photos.insert("image-1".into(), image_bytes());
            match boundary {
                "live-replacement" => h.agents = h.resumed_agents.clone().unwrap(),
                "history-replacement" => h.history[0]["process_key"] = json!("other-process"),
                "uncertain-resume" => h.fail_resume = true,
                _ => h.resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval"),
            }
        }
        let member = photo_album_member(1, destination);
        router.collect_album(&member).unwrap();
        router.state.offset = Some(2);
        quiet_album(&mut router);
        router.finish_albums().unwrap();
        if boundary == "held-replacement" {
            harness.lock().agents[0]["process_key"] = json!("external-replacement");
            harness.lock().agents[0]["state"] = json!("idle");
        } else if boundary == "held-restart" {
            drop(router);
            router = reopen(&directory, &harness);
            harness.lock().agents[0]["state"] = json!("idle");
        }
        router.retry_held_prompts().unwrap();
        router.collect_album(&member).unwrap();
        router.finish_albums().unwrap();
        assert_eq!(
            resume_calls(&harness).len(),
            usize::from(!boundary.ends_with("-replacement") || boundary == "held-replacement"),
            "{boundary}"
        );
        let h = harness.lock();
        assert!(
            !h.calls
                .iter()
                .any(|(name, _)| matches!(name.as_str(), "send_image" | "send_message")),
            "{boundary}"
        );
        assert!(
            !h.acknowledgments
                .iter()
                .any(|(_, _, outcome)| *outcome == InputOutcome::Accepted),
            "{boundary}"
        );
    }
}

#[test]
fn native_photo_albums_preserve_order_and_count_references_in_the_ten_image_limit() {
    for (count, reference, accepted) in [
        (5, false, true),
        (10, false, true),
        (9, true, true),
        (10, true, false),
        (11, false, false),
    ] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        harness.lock().native_images.insert("live-a".into());
        let mut expected = Vec::new();
        if reference {
            let mut bytes = image_bytes();
            bytes.push(0);
            harness
                .lock()
                .photos
                .insert("reference".into(), bytes.clone());
            expected.push(bytes);
        }
        for sequence in 1..=count {
            let mut bytes = image_bytes();
            bytes.push(sequence as u8);
            harness
                .lock()
                .photos
                .insert(format!("image-{sequence}"), bytes.clone());
            expected.push(bytes);
        }
        // Arrival order must not become native attachment or caption order.
        for sequence in (1..=count).rev() {
            let mut member = photo_album_member(sequence, destination.clone());
            if reference && sequence == 1 {
                member.reply_photo = Some(super::super::ReplyPhoto {
                    photo: super::super::RemotePhoto {
                        id: "reference".into(),
                        unique_id: "reference-id".into(),
                        size: None,
                    },
                    caption: Some("reference caption".into()),
                });
            }
            router.collect_album(&member).unwrap();
        }
        assert!(mutations(&harness).is_empty());
        quiet_album(&mut router);
        router.finish_albums().unwrap();
        let h = harness.lock();
        let sent: Vec<_> = h
            .calls
            .iter()
            .filter(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
            .collect();
        assert_eq!(sent.len(), usize::from(accepted), "{count}/{reference}");
        assert_eq!(h.acknowledgments.len(), count as usize);
        assert!(h.acknowledgments.iter().all(|(_, _, outcome)| *outcome
            == if accepted {
                InputOutcome::Accepted
            } else {
                InputOutcome::Rejected
            }));
        if accepted {
            assert_eq!(sent[0].0, "send_image");
            let actual: Vec<_> = sent[0].1["images"]
                .as_array()
                .unwrap()
                .iter()
                .map(|image| STANDARD.decode(image["data"].as_str().unwrap()).unwrap())
                .collect();
            assert_eq!(actual, expected);
            let prompt = sent[0].1["text"].as_str().unwrap();
            for sequence in 1..count {
                assert!(
                    prompt.find(&format!("\"caption-{sequence}\"")).unwrap()
                        < prompt
                            .find(&format!("\"caption-{}\"", sequence + 1))
                            .unwrap()
                );
            }
        } else {
            assert_eq!(h.photo_downloads, 0);
            let cause = if reference {
                "references exceed ten photos"
            } else {
                "exceeds ten members"
            };
            assert!(h.sent.iter().any(|message| {
                message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(cause))
            }));
        }
        let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!state.contains("caption-") && !state.contains("reference caption"));
    }
}

#[test]
fn albums_for_agents_without_native_images_arrive_as_ordered_private_files() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().agents[0]["provider"] = json!("claude");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    for sequence in 1..=3 {
        let mut bytes = image_bytes();
        bytes.push(sequence as u8);
        harness
            .lock()
            .photos
            .insert(format!("image-{sequence}"), bytes);
    }
    for sequence in (1..=3).rev() {
        router
            .collect_album(&photo_album_member(sequence, destination.clone()))
            .unwrap();
    }
    quiet_album(&mut router);
    router.finish_albums().unwrap();
    let h = harness.lock();
    let sent: Vec<_> = h
        .calls
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_message", "never a native batch");
    let prompt = sent[0].1["text"].as_str().unwrap();
    assert_eq!(prompt.matches("private local image file").count(), 3);
    for sequence in 1..3 {
        assert!(
            prompt.find(&format!("\"caption-{sequence}\"")).unwrap()
                < prompt
                    .find(&format!("\"caption-{}\"", sequence + 1))
                    .unwrap()
        );
    }
    assert!(
        h.acknowledgments
            .iter()
            .all(|(_, _, outcome)| *outcome == InputOutcome::Accepted)
    );
}

#[test]
fn photo_album_byte_limits_reject_before_any_native_dispatch() {
    for boundary in [
        "exact-total",
        "total",
        "reported-image",
        "actual-image",
        "download",
    ] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        harness.lock().native_images.insert("live-a".into());
        let count = if boundary == "total" { 3 } else { 2 };
        for sequence in 1..=count {
            let mut member = photo_album_member(sequence, destination.clone());
            let mut bytes = image_bytes();
            if matches!(boundary, "exact-total" | "total") && sequence <= 2 {
                bytes.resize(muxscope_media::MAX_IMAGE_BYTES, 0);
            } else if boundary == "actual-image" && sequence == 2 {
                bytes.resize(muxscope_media::MAX_IMAGE_BYTES + 1, 0);
            }
            if boundary == "reported-image" && sequence == 2 {
                member.photo.as_mut().unwrap().size =
                    Some(muxscope_media::MAX_IMAGE_BYTES as u64 + 1);
            }
            if boundary != "download" || sequence != 2 {
                harness
                    .lock()
                    .photos
                    .insert(format!("image-{sequence}"), bytes);
            }
            router.collect_album(&member).unwrap();
        }
        quiet_album(&mut router);
        router.finish_albums().unwrap();
        let h = harness.lock();
        let sent: Vec<_> = h
            .calls
            .iter()
            .filter(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
            .collect();
        if boundary == "exact-total" {
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].0, "send_image");
            assert_eq!(sent[0].1["images"].as_array().unwrap().len(), 2);
        } else {
            assert!(sent.is_empty(), "{boundary}");
            assert_eq!(h.acknowledgments.len(), count as usize);
            assert!(
                h.acknowledgments
                    .iter()
                    .all(|(_, _, outcome)| *outcome == InputOutcome::Rejected)
            );
            let cause = match boundary {
                "total" => "combined 16 MiB",
                "reported-image" => "exceeds the 8 MiB",
                _ => "could not be downloaded or validated",
            };
            assert!(
                h.sent.iter().any(|message| message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains(cause))),
                "{boundary}"
            );
            assert!(
                !h.sent.iter().any(|message| message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("uncertain outcome"))),
                "{boundary}"
            );
        }
    }
}

#[test]
fn album_rejection_keeps_the_first_known_cause() {
    for invalid_first in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=12 {
            let mut member = photo_album_member(sequence, destination.clone());
            member.album_invalid = sequence == if invalid_first { 2 } else { 12 };
            router.collect_album(&member).unwrap();
        }
        router.albums[0].first = Instant::now() - Duration::from_secs(11);
        router.finish_albums().unwrap();
        let cause = if invalid_first {
            "member is invalid or unsupported"
        } else {
            "exceeds ten members"
        };
        let h = harness.lock();
        assert!(h.sent.iter().any(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains(cause))
        }));
        assert!(
            !h.calls
                .iter()
                .any(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
        );
        assert_eq!(h.photo_downloads, 0);
        assert!(
            h.acknowledgments
                .iter()
                .all(|(_, _, outcome)| *outcome == InputOutcome::Rejected)
        );
    }
}

#[test]
fn albums_wait_for_quiet_and_submit_every_member_once_across_polls() {
    for split in [false, true] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=3 {
            harness
                .lock()
                .documents
                .insert(format!("file-{sequence}"), vec![sequence as u8]);
            harness
                .lock()
                .rich_updates
                .push(album_member(sequence, destination.clone()));
            if split {
                router.tick().unwrap();
                assert!(mutations(&harness).is_empty());
                assert!(harness.lock().acknowledgments.is_empty());
            }
        }
        router.tick().unwrap();
        assert_eq!(harness.lock().document_downloads, 0);
        let mut duplicate = album_member(4, destination.clone());
        duplicate.message_id = Some("2".into());
        harness.lock().rich_updates.push(duplicate);
        let last = router.albums[0].last;
        router.tick().unwrap();
        assert_eq!(router.albums[0].last, last);
        quiet_album(&mut router);
        router.tick().unwrap();
        let calls = mutations(&harness);
        assert_eq!(calls.len(), 1);
        let prompt = calls[0].1["text"].as_str().unwrap();
        let paths = document_paths(prompt);
        assert_eq!(paths.len(), 3);
        for (index, path) in paths.iter().enumerate() {
            assert_eq!(fs::read(path).unwrap(), [index as u8 + 1]);
            assert!(prompt.contains(&format!("caption-{}", index + 1)));
        }
        assert_eq!(
            harness
                .lock()
                .acknowledgments
                .iter()
                .map(|(_, id, outcome)| (id.clone(), *outcome))
                .collect::<Vec<_>>(),
            vec![
                ("1".into(), InputOutcome::Accepted),
                ("2".into(), InputOutcome::Accepted),
                ("3".into(), InputOutcome::Accepted)
            ]
        );
        harness
            .lock()
            .rich_updates
            .push(album_member(5, destination));
        router.tick().unwrap();
        assert_eq!(mutations(&harness).len(), 1);
        assert_eq!(harness.lock().document_downloads, 3);
        assert_eq!(
            harness.lock().acknowledgments.last().unwrap().2,
            InputOutcome::Rejected
        );
        let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(
            !state.contains("file-1")
                && !state.contains("caption-1")
                && !state.contains("private \\\"file")
        );
    }
}

#[test]
fn album_failures_never_submit_siblings() {
    for boundary in [
        "invalid",
        "download",
        "count",
        "image-count",
        "document-size",
        "total-size",
        "deadline",
        "replacement",
    ] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        let count = if matches!(boundary, "count" | "image-count") {
            11
        } else {
            3
        };
        for sequence in 1..=count {
            let mut member = album_member(sequence, destination.clone());
            if boundary != "download" || sequence != 2 {
                harness
                    .lock()
                    .documents
                    .insert(format!("file-{sequence}"), vec![1]);
            }
            if sequence == 2 && boundary == "invalid" {
                member.album_invalid = true;
            }
            if boundary == "image-count" {
                member.document = None;
                member.photo = Some(super::super::RemotePhoto {
                    id: format!("image-{sequence}"),
                    unique_id: format!("unique-{sequence}"),
                    size: None,
                });
            }
            if boundary == "document-size" && sequence == 2 {
                member.document.as_mut().unwrap().size =
                    Some(super::super::MAX_DOCUMENT_BYTES as u64 + 1);
            }
            if boundary == "total-size" {
                member.document.as_mut().unwrap().size =
                    Some(super::super::MAX_DOCUMENT_BYTES as u64);
            }
            harness.lock().rich_updates.push(member);
        }
        router.tick().unwrap();
        if boundary == "deadline" {
            router.albums[0].first = Instant::now() - Duration::from_secs(11);
        } else {
            quiet_album(&mut router);
        }
        if boundary == "replacement" {
            harness.lock().agents[0]["process_key"] = json!("replacement-process");
        }
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{boundary}");
        assert!(
            !harness
                .lock()
                .calls
                .iter()
                .any(|(name, _)| name == "send_image"),
            "{boundary}"
        );
        assert!(
            !harness
                .lock()
                .acknowledgments
                .iter()
                .any(|(_, _, outcome)| *outcome == InputOutcome::Accepted),
            "{boundary}"
        );
    }
}

#[test]
fn interrupted_and_uncertain_albums_are_never_replayed_after_restart() {
    for uncertain in [false, true] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=2 {
            harness
                .lock()
                .documents
                .insert(format!("file-{sequence}"), vec![1]);
            harness
                .lock()
                .rich_updates
                .push(album_member(sequence, destination.clone()));
        }
        router.tick().unwrap();
        if uncertain {
            harness.lock().fail_input = true;
            quiet_album(&mut router);
            let _ = router.tick();
        }
        assert!(harness.lock().acknowledgments.is_empty());
        let count = mutations(&harness).len();
        assert_eq!(count, usize::from(uncertain));
        drop(router);
        let mut router = reopen(&directory, &harness);
        harness
            .lock()
            .rich_updates
            .push(album_member(3, destination));
        let _ = router.tick();
        assert_eq!(mutations(&harness).len(), count);
        assert!(router.albums.is_empty());
    }
}

#[test]
fn pending_album_defers_followups_without_overtaking() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().documents.insert("file-1".into(), vec![1]);
    harness
        .lock()
        .rich_updates
        .push(album_member(1, destination.clone()));
    let mut later = rich_update(2, destination);
    later.text = Some("later prompt".into());
    harness.lock().rich_updates.push(later);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(harness.lock().acknowledgments.is_empty());
    quiet_album(&mut router);
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert!(
        !calls[0].1["text"]
            .as_str()
            .unwrap()
            .contains("later prompt")
    );
    assert_eq!(calls[1].1["text"], "later prompt");
}
#[test]
fn deferred_input_stays_between_albums_and_is_discarded_on_restart() {
    for restart in [false, true] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in [1, 3] {
            harness
                .lock()
                .documents
                .insert(format!("file-{sequence}"), vec![sequence as u8]);
            let mut member = album_member(sequence, destination.clone());
            member.media_group_id = Some(format!("album-{sequence}"));
            harness.lock().rich_updates.push(member);
        }
        let mut later = rich_update(2, destination);
        later.text = Some("between albums".into());
        harness.lock().rich_updates.push(later);
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty());
        if restart {
            drop(router);
            let mut router = reopen(&directory, &harness);
            let _ = router.tick();
            assert!(mutations(&harness).is_empty());
            assert!(router.deferred_inputs.is_empty());
            assert!(
                router
                    .state
                    .albums
                    .iter()
                    .all(|receipt| receipt.deferred_count == 0 && !receipt.collecting)
            );
        } else {
            quiet_album(&mut router);
            router.tick().unwrap();
            let calls = mutations(&harness);
            assert_eq!(calls.len(), 3);
            assert!(calls[0].1["text"].as_str().unwrap().contains("caption-1"));
            assert_eq!(calls[1].1["text"], "between albums");
            assert!(calls[2].1["text"].as_str().unwrap().contains("caption-3"));
        }
    }
}

#[test]
fn album_scope_is_exact_and_ten_documents_remain_supported() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    for sequence in 1..=10 {
        harness
            .lock()
            .documents
            .insert(format!("file-{sequence}"), vec![sequence as u8]);
        harness
            .lock()
            .rich_updates
            .push(album_member(sequence, destination.clone()));
    }
    let mut foreign = album_member(11, destination.clone());
    foreign.authorized = false;
    foreign.album_invalid = true;
    harness.lock().rich_updates.push(foreign);
    router.tick().unwrap();
    quiet_album(&mut router);
    router.tick().unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 1);
    let paths = document_paths(calls[0].1["text"].as_str().unwrap());
    assert_eq!(paths.len(), 10);
    assert_eq!(fs::read(&paths[9]).unwrap(), [10]);
    let other = Destination {
        thread: Some("other-topic".into()),
        ..destination
    };
    let member = album_member(12, other);
    assert!(router.collect_album(&member).unwrap());
    assert_eq!(router.state.albums.len(), 2);
    assert!(router.state.albums[1].collecting);
}

#[test]
fn album_original_bytes_enforce_combined_document_limit() {
    for overflow in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=if overflow { 3 } else { 2 } {
            let size = if sequence == 3 {
                1
            } else {
                super::super::MAX_DOCUMENT_BYTES
            };
            harness
                .lock()
                .documents
                .insert(format!("file-{sequence}"), vec![sequence as u8; size]);
            harness
                .lock()
                .rich_updates
                .push(album_member(sequence, destination.clone()));
        }
        router.tick().unwrap();
        quiet_album(&mut router);
        router.tick().unwrap();
        assert_eq!(mutations(&harness).len(), usize::from(!overflow));
        if !overflow {
            let calls = mutations(&harness);
            let paths = document_paths(calls[0].1["text"].as_str().unwrap());
            assert_eq!(
                fs::metadata(&paths[0]).unwrap().len(),
                super::super::MAX_DOCUMENT_BYTES as u64
            );
            assert_eq!(
                fs::metadata(&paths[1]).unwrap().len(),
                super::super::MAX_DOCUMENT_BYTES as u64
            );
        }
    }
}

#[test]
fn unbound_album_opens_one_wizard_only_after_quiet_and_retains_every_file() {
    let (_directory, harness, mut router) = session_fixture();
    let destination = destination(Some("fresh-topic"));
    for sequence in 1..=3 {
        harness
            .lock()
            .documents
            .insert(format!("file-{sequence}"), vec![sequence as u8]);
        let member = album_member(sequence, destination.clone());
        router.collect_album(&member).unwrap();
    }
    assert!(router.session_wizard.is_none());
    assert!(mutations(&harness).is_empty());
    quiet_album(&mut router);
    router.finish_albums().unwrap();
    assert!(router.session_wizard.is_some());
    assert_eq!(router.initial_sessions.len(), 1);
    for label in ["existing", "OMP", "Existing environment", "Start"] {
        router
            .handle(&wizard_click(&harness, destination.clone(), label))
            .unwrap();
    }
    let mut observed = agent("idle");
    for (key, value) in [
        ("id", "auto-agent"),
        ("process_key", "auto-process"),
        ("conversation_key", "auto-conversation"),
        ("tmux_session_id", "$7"),
        ("window", "@9"),
        ("pane", "%12"),
        ("launch_token", "launch-exact"),
        ("server_key", "server-exact"),
    ] {
        observed[key] = json!(value);
    }
    harness.lock().agents = vec![observed];
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    router
        .handle(&wizard_click(&harness, destination, "Yes"))
        .unwrap();
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 1);
    let paths = document_paths(calls[0].1["text"].as_str().unwrap());
    assert_eq!(paths.len(), 3);
    assert_eq!(fs::read(&paths[2]).unwrap(), [3]);
}

#[test]
fn native_image_album_keeps_member_captions_and_quoted_document_in_one_submission() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().native_images.insert("live-a".into());
    for sequence in 1..=2 {
        let mut member = album_member(sequence, destination.clone());
        member.document = None;
        member.photo = Some(super::super::RemotePhoto {
            id: format!("image-{sequence}"),
            unique_id: format!("image-unique-{sequence}"),
            size: None,
        });
        harness
            .lock()
            .photos
            .insert(format!("image-{sequence}"), image_bytes());
        if sequence == 2 {
            member.reply_document = Some(super::super::ReplyDocument {
                document: remote_document("quoted-file"),
                caption: Some("quoted document context".into()),
            });
            harness
                .lock()
                .documents
                .insert("quoted-file".into(), b"original quoted bytes".to_vec());
        }
        harness.lock().rich_updates.push(member);
    }
    router.tick().unwrap();
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name == "send_image")
    );
    quiet_album(&mut router);
    router.tick().unwrap();
    let calls = harness.lock().calls.clone();
    let sent: Vec<_> = calls
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "send_image" | "send_message"))
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_image");
    let prompt = sent[0].1["text"].as_str().unwrap();
    assert!(
        prompt.contains("caption-1")
            && prompt.contains("caption-2")
            && prompt.contains("quoted document context")
    );
    assert_eq!(
        fs::read(&document_paths(prompt)[0]).unwrap(),
        b"original quoted bytes"
    );
    assert_eq!(sent[0].1["images"].as_array().unwrap().len(), 2);
    for index in 0..2 {
        assert_eq!(
            STANDARD
                .decode(sent[0].1["images"][index]["data"].as_str().unwrap())
                .unwrap(),
            image_bytes()
        );
    }
    assert_eq!(
        harness
            .lock()
            .acknowledgments
            .iter()
            .map(|(_, id, outcome)| (id.clone(), *outcome))
            .collect::<Vec<_>>(),
        vec![
            ("1".into(), InputOutcome::Accepted),
            ("2".into(), InputOutcome::Accepted)
        ]
    );
}

#[test]
fn documents_preserve_exact_bytes_and_quoted_metadata_for_every_provider() {
    for provider in ["omp", "codex", "claude", "opencode", "gemini", "aider"] {
        let (directory, harness, mut router) = fixture("running");
        harness.lock().agents[0]["provider"] = json!(provider);
        router.tick().unwrap();
        let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        update.reply_document = Some(super::super::ReplyDocument {
            document: remote_document("reference"),
            caption: Some("private reference \"caption\"\nnext".into()),
        });
        update.document = Some(remote_document("current"));
        {
            let mut harness = harness.lock();
            harness
                .documents
                .insert("reference".into(), vec![0, 255, 13, 10, 128]);
            harness.documents.insert("current".into(), Vec::new());
            harness.rich_updates.push(update);
        }
        router.tick().unwrap();
        router.tick().unwrap();
        let calls = mutations(&harness);
        assert_eq!(calls.len(), 1, "{provider}");
        assert_eq!(calls[0].0, "send_message");
        let prompt = calls[0].1["text"].as_str().unwrap();
        let paths = document_paths(prompt);
        assert_eq!(paths.len(), 2);
        assert_ne!(paths[0], paths[1]);
        assert_eq!(fs::read(&paths[0]).unwrap(), [0, 255, 13, 10, 128]);
        assert_eq!(fs::read(&paths[1]).unwrap(), Vec::<u8>::new());
        for path in &paths {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert!(
                !path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains("private")
            );
        }
        assert!(prompt.contains(&serde_json::to_string("../../private \"file\"\n.zip").unwrap()));
        assert!(prompt.contains("MIME type (quoted): \"application/zip\""));
        assert!(
            prompt.contains(&serde_json::to_string("private reference \"caption\"\nnext").unwrap())
        );
        assert!(
            prompt.find("Replied-to document").unwrap() < prompt.find("Current document").unwrap()
        );
        let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!state.contains("private reference"));
        assert!(!state.contains(paths[0].to_str().unwrap()));
        assert_eq!(harness.lock().document_downloads, 2);
    }
}

#[test]
fn document_and_native_image_reply_context_submit_together() {
    for reply_image in [false, true] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        let photo = super::super::RemotePhoto {
            id: "image".into(),
            unique_id: "image-id".into(),
            size: None,
        };
        if reply_image {
            update.document = Some(remote_document("file"));
            update.reply_photo = Some(super::super::ReplyPhoto {
                photo,
                caption: Some("reference image caption".into()),
            });
        } else {
            update.photo = Some(photo);
            update.reply_document = Some(super::super::ReplyDocument {
                document: remote_document("file"),
                caption: Some("reference file caption".into()),
            });
        }
        update.text = Some("current caption".into());
        {
            let mut harness = harness.lock();
            harness.native_images.insert("live-a".into());
            harness.photos.insert("image".into(), image_bytes());
            harness
                .documents
                .insert("file".into(), b"exact bytes".to_vec());
            harness.rich_updates.push(update);
        }
        router.tick().unwrap();
        let calls = harness.lock().calls.clone();
        let sent: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name == "send_image" || name == "send_message")
            .collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "send_image");
        let prompt = sent[0].1["text"].as_str().unwrap();
        assert!(prompt.contains(if reply_image {
            "reference image caption"
        } else {
            "reference file caption"
        }));
        assert!(prompt.contains("current caption"));
        assert_eq!(
            fs::read(&document_paths(prompt)[0]).unwrap(),
            b"exact bytes"
        );
        assert_eq!(
            STANDARD
                .decode(sent[0].1["images"][0]["data"].as_str().unwrap())
                .unwrap(),
            image_bytes()
        );
    }
}

#[test]
fn document_failure_and_target_changes_never_submit_partial_context() {
    for boundary in [
        "missing-reference",
        "missing-current",
        "oversized-hint",
        "oversized-body",
        "replacement",
        "approval",
        "question",
        "native-question",
        "slash",
    ] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        update.document = Some(remote_document("current"));
        update.reply_document = Some(super::super::ReplyDocument {
            document: remote_document("reference"),
            caption: Some("reference".into()),
        });
        update.text = Some(
            if boundary == "slash" {
                "/stop"
            } else {
                "current"
            }
            .into(),
        );
        if boundary == "oversized-hint" {
            update.reply_document.as_mut().unwrap().document.size =
                Some(super::super::MAX_DOCUMENT_BYTES as u64 + 1);
        }
        if matches!(boundary, "question" | "native-question") {
            pending_question(&harness);
            if boundary == "native-question" {
                let mut harness = harness.lock();
                harness.agents[0]["question_pending"] = json!(false);
                harness.after_document_question = harness.questions.remove("live-a");
            }
        }
        {
            let mut harness = harness.lock();
            if boundary != "missing-reference" {
                harness.documents.insert(
                    "reference".into(),
                    if boundary == "oversized-body" {
                        vec![0; super::super::MAX_DOCUMENT_BYTES + 1]
                    } else {
                        b"reference".to_vec()
                    },
                );
            }
            if boundary != "missing-current" {
                harness
                    .documents
                    .insert("current".into(), b"current".to_vec());
            }
            if boundary == "replacement" || boundary == "approval" {
                let mut changed = agent(if boundary == "approval" {
                    "approval"
                } else {
                    "running"
                });
                if boundary == "replacement" {
                    changed["process_key"] = json!("replacement");
                }
                harness.after_document = Some(vec![changed]);
            }
            harness.rich_updates.push(update);
        }
        let _ = router.tick();
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{boundary}");
        if matches!(boundary, "slash" | "oversized-hint" | "question") {
            assert_eq!(harness.lock().document_downloads, 0, "{boundary}");
        }
    }
}

#[test]
fn uncertain_document_submission_is_not_replayed_or_persisted_as_text() {
    let (directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    update.document = Some(remote_document("secret-document"));
    update.text = Some("secret document caption".into());
    harness
        .lock()
        .documents
        .insert("secret-document".into(), b"secret bytes".to_vec());
    harness.lock().rich_updates.push(update);
    harness.lock().fail_input = true;
    let _ = router.tick();
    assert_eq!(mutations(&harness).len(), 1);
    let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!state.contains("secret-document"));
    assert!(!state.contains("secret document caption"));
    drop(router);
    let mut router = reopen(&directory, &harness);
    let _ = router.tick();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().document_downloads, 1);
}

fn click(harness: &Arc<Mutex<Harness>>, sequence: i64, destination: Destination, data: &str) {
    let mut update = rich_update(sequence, destination);
    update.message_id = None;
    update.callback = Some(super::super::Callback {
        id: format!("callback-{sequence}"),
        data: data.into(),
        message_id: harness.lock().tracked.last().unwrap().1.clone(),
    });
    harness.lock().rich_updates.push(update);
}

fn native_answers(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "answer_agent_question")
        .map(|(_, args)| args.clone())
        .collect()
}

fn approval_calls(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "answer_agent_approval")
        .map(|(_, args)| args.clone())
        .collect()
}

fn open_approval(harness: &Arc<Mutex<Harness>>, id: &str) {
    let mut harness = harness.lock();
    harness.agents[0]["state"] = json!("approval");
    harness.approval = Some(json!({"id": id, "tool": "Bash",
            "input": {"command": "rm -f /tmp/scratch/archive.zip", "description": "Remove the archive"},
            "full": {"command": "rm -f /tmp/scratch/archive.zip\nls /tmp/scratch"},
            "reason": "rm can delete files"}));
}

#[test]
fn the_app_answers_a_permission_dialog_once_with_buttons_bound_to_it() {
    for allow in [true, false] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().approval_buttons = true;
        router.tick().unwrap();
        open_approval(&harness, &"a".repeat(32));
        router.tick().unwrap();
        let menu = harness.lock().sent.last().unwrap().clone();
        let text = menu["text"].as_str().unwrap_or_default().to_owned();
        assert!(
            text.contains("Approval needed")
                && text.contains("Bash: rm -f /tmp/scratch/archive.zip")
                && text.contains("Remove the archive")
                && text.contains("rm can delete files"),
            "{menu}"
        );
        // The card carries the call whole, beside its text.
        assert_eq!(
            menu["approval"],
            json!({"tool": "Bash", "title": "Remove the archive",
                   "code": "rm -f /tmp/scratch/archive.zip\nls /tmp/scratch",
                   "reason": "rm can delete files"})
        );
        // The buttons replace the notice that sent the owner to the terminal.
        assert!(!harness.lock().sent.iter().any(|sent| {
            sent["text"]
                .as_str()
                .is_some_and(|text| text.contains("approve only in its provider terminal"))
        }));
        // Each look at the same dialog shows it once.
        router.tick().unwrap();
        assert_eq!(harness.lock().tracked.len(), 1);
        let destination = router.state.topics[0].destination.clone().unwrap();
        let data = button(&harness, if allow { "Allow once" } else { "Deny" });
        click(&harness, 1, destination.clone(), &data);
        router.tick().unwrap();
        let calls = approval_calls(&harness);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["approval_id"], "a".repeat(32));
        assert_eq!(calls[0]["allow"], allow);
        assert!(router.state.topics[0].approval.is_none());
        let menus = harness.lock().tracked.clone();
        assert_eq!(harness.lock().cleared_keyboards, menus);
        // The card says how it ended; no notice repeats it.
        let decision = if allow {
            crate::app_wire::ApprovalDecision::Allowed
        } else {
            crate::app_wire::ApprovalDecision::Denied
        };
        assert_eq!(harness.lock().settled, vec![(menus[0].1.clone(), decision)]);
        assert!(!harness.lock().sent.iter().any(|sent| {
            sent["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("You "))
        }));
        // The same press again sends nothing.
        click(&harness, 2, destination, &data);
        router.tick().unwrap();
        assert_eq!(approval_calls(&harness).len(), 1);
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn approval_buttons_go_when_the_dialog_closes_or_changes_and_a_refused_answer_says_so() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().approval_buttons = true;
    router.tick().unwrap();
    open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    let first = harness.lock().tracked.clone();
    // Another dialog replaces the first's buttons.
    open_approval(&harness, &"b".repeat(32));
    router.tick().unwrap();
    assert_eq!(harness.lock().cleared_keyboards, first);
    assert_eq!(harness.lock().tracked.len(), 2);
    // Answered in the terminal: the buttons go, and nothing is sent.
    harness.lock().approval = None;
    harness.lock().agents[0]["state"] = json!("running");
    router.tick().unwrap();
    assert_eq!(harness.lock().cleared_keyboards.len(), 2);
    assert!(
        harness
            .lock()
            .settled
            .iter()
            .all(|(_, decision)| *decision == crate::app_wire::ApprovalDecision::Closed)
    );
    assert!(router.state.topics[0].approval.is_none());
    assert!(approval_calls(&harness).is_empty());
    // A press the agent refuses sends nothing else and says so.
    open_approval(&harness, &"c".repeat(32));
    router.tick().unwrap();
    harness.lock().approval_receipt =
        Some(json!({"id": "live-a", "answered": false, "rejected": true}));
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 1, destination, &button(&harness, "Allow once"));
    router.tick().unwrap();
    assert_eq!(approval_calls(&harness).len(), 1);
    assert!(
        harness
            .lock()
            .callbacks
            .iter()
            .any(|(_, text)| text.contains("Nothing was sent"))
    );
    assert!(!harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("You allowed it"))
    }));
}

#[test]
fn a_chat_service_never_offers_approval_buttons() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    open_approval(&harness, &"a".repeat(32));
    router.tick().unwrap();
    assert!(harness.lock().tracked.is_empty());
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(name, _)| name.contains("approval"))
    );
    assert!(harness.lock().sent.iter().any(|sent| {
        sent["text"]
            .as_str()
            .is_some_and(|text| text.contains("approve only in its provider terminal"))
    }));
}

#[test]
fn question_buttons_bind_to_topic_and_never_become_terminal_input() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let menu_id = harness.lock().send_attempts.to_string();
    // An already-visible menu can lack a saved receipt at worker startup.
    router.state.topics[0].question_menus.clear();
    router.save().unwrap();
    let data = button(&harness, "2");
    click(&harness, 1, super::tests::destination(Some("999")), &data);
    router.tick().unwrap();
    assert!(native_answers(&harness).is_empty());
    click(&harness, 2, destination.clone(), &data);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().cleared_keyboards,
        [(destination.clone(), menu_id)]
    );
    assert_eq!(
        native_answers(&harness)[0]["answers"][0]["selected_options"],
        json!(["Choice B sentinel"])
    );
    let receipts: Vec<_> = harness
        .lock()
        .sent
        .iter()
        .filter(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains("Choice: Choice B sentinel"))
        })
        .cloned()
        .collect();
    assert_eq!(receipts.len(), 1);
    assert!(
        !receipts[0]["text"]
            .as_str()
            .unwrap()
            .contains("Choice A sentinel")
    );
    assert_eq!(receipts[0]["markdown"], false);
    assert!(mutations(&harness).is_empty());
    click(&harness, 3, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("sentinel"));
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn custom_question_replies_require_exact_prompt_and_never_fall_through() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(
        &harness,
        1,
        destination.clone(),
        &button(&harness, "Other / custom"),
    );
    router.tick().unwrap();
    let reply_id = harness.lock().send_attempts.to_string();
    let mut reply = rich_update(2, destination.clone());
    reply.text = Some("private custom sentinel".into());
    reply.reply_to = Some("wrong-prompt".into());
    harness.lock().rich_updates.push(reply.clone());
    router.tick().unwrap();
    assert!(native_answers(&harness).is_empty());
    let menus = harness.lock().tracked.clone();
    reply.sequence = 3;
    reply.reply_to = Some(reply_id);
    harness.lock().rich_updates.push(reply.clone());
    router.tick().unwrap();
    assert_eq!(harness.lock().cleared_keyboards, menus);
    assert_eq!(
        native_answers(&harness)[0]["answers"][0]["custom_input"],
        "private custom sentinel"
    );
    drop(router);
    let mut router = reopen(&directory, &harness);
    reply.sequence = 4;
    harness.lock().rich_updates.push(reply);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert!(mutations(&harness).is_empty());
    assert!(
        !fs::read_to_string(directory.path().join("state.json"))
            .unwrap()
            .contains("sentinel")
    );
}

#[test]
fn desktop_custom_reply_accepts_selected_question_menu_once() {
    let (_directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let menu = harness.lock().tracked.last().unwrap().1.clone();
    click(
        &harness,
        1,
        destination.clone(),
        &button(&harness, "Other / custom"),
    );
    router.tick().unwrap();
    let mut reply = rich_update(2, destination);
    reply.reply_to = Some(menu);
    reply.text = Some("desktop custom sentinel".into());
    harness.lock().rich_updates.push(reply.clone());
    router.tick().unwrap();
    let answers = native_answers(&harness);
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0]["answers"][0]["custom_input"],
        "desktop custom sentinel"
    );
    reply.sequence = 3;
    harness.lock().rich_updates.push(reply);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert!(mutations(&harness).is_empty());
}

#[test]
fn question_menu_receipts_survive_restart_and_clear_on_cancel_or_local_answer() {
    for cancel in [false, true] {
        let (directory, harness, mut router) = fixture("input");
        pending_question(&harness);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        let data = button(&harness, "Cancel");
        let menus = harness.lock().tracked.clone();
        drop(router);
        let mut router = reopen(&directory, &harness);
        if cancel {
            click(&harness, 1, destination, &data);
        } else {
            harness.lock().questions.clear();
            harness.lock().agents[0]["question_pending"] = json!(false);
        }
        router.tick().unwrap();
        assert_eq!(harness.lock().cleared_keyboards, menus);
        assert_eq!(native_answers(&harness).len(), usize::from(cancel));
    }
}

#[test]
fn an_open_question_whose_card_a_restart_lost_is_shown_again_once() {
    // A chat service still shows its card and cannot say; the app's chats
    // after a restart hold none, and one that still holds it shows it.
    for (shown, again) in [(None, false), (Some(false), true), (Some(true), false)] {
        let (directory, harness, mut router) = fixture("input");
        pending_question(&harness);
        router.tick().unwrap();
        let menus = harness.lock().tracked.clone();
        assert_eq!(menus.len(), 1);
        drop(router);
        harness.lock().shown = shown.map(|kept| {
            menus
                .iter()
                .filter(|_| kept)
                .map(|(_, id)| id.clone())
                .collect()
        });
        let mut router = reopen(&directory, &harness);
        router.tick().unwrap();
        router.tick().unwrap();
        let tracked = harness.lock().tracked.len();
        assert_eq!(tracked, if again { 2 } else { 1 }, "{shown:?}");
        assert!(native_answers(&harness).is_empty());
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn uncertain_keyboard_cleanup_never_replays_accepted_answer_or_edit() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "1");
    let menus = harness.lock().tracked.clone();
    harness.lock().fail_edit = true;
    click(&harness, 1, destination.clone(), &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert_eq!(harness.lock().cleared_keyboards, menus);
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().fail_edit = false;
    click(&harness, 2, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    assert_eq!(harness.lock().cleared_keyboards, menus);
    assert!(mutations(&harness).is_empty());
}

#[test]
fn uncertain_answer_receipt_never_resubmits_or_persists_choices() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "1");
    let next_send = harness.lock().send_attempts + 1;
    harness.lock().fail_send_at = Some(next_send);
    click(&harness, 1, destination, &data);
    assert!(router.tick().is_err());
    assert_eq!(native_answers(&harness).len(), 1);
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(router.state.notices.len(), 1);
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("sentinel"));
    let attempts = harness.lock().send_attempts;
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    let _ = resumed.tick();
    assert_eq!(native_answers(&harness).len(), 1);
    assert_eq!(harness.lock().send_attempts, attempts);
}

#[test]
fn uncertain_question_answer_survives_restart_without_replay() {
    let (directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "1");
    harness.lock().fail_input = true;
    click(&harness, 1, destination.clone(), &data);
    assert!(router.tick().is_err());
    assert!(harness.lock().cleared_keyboards.is_empty());
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("Choice: Choice A sentinel"))
    }));
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Input { .. })
    ));
    drop(router);
    harness.lock().fail_input = false;
    let mut router = reopen(&directory, &harness);
    click(&harness, 2, destination, &data);
    assert!(router.tick().is_err());
    assert_eq!(native_answers(&harness).len(), 1);
}

#[test]
fn definite_native_rejection_allows_a_new_explicit_answer_attempt() {
    let (_directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "1");
    harness.lock().reject_answer = true;
    click(&harness, 1, destination.clone(), &data);
    router.tick().unwrap();
    assert!(harness.lock().cleared_keyboards.is_empty());
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("Choice: Choice A sentinel"))
    }));
    assert!(router.state.topics[0].pending.is_none());
    harness.lock().reject_answer = false;
    click(&harness, 2, destination, &data);
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 2);
    assert!(!router.state.topics[0].question_pending);
}

#[test]
fn photo_captions_preserve_text_and_file_delivery_is_private() {
    let (directory, harness, mut router) = fixture("running");
    let mut other = agent("running");
    other["id"] = json!("live-b");
    other["provider"] = json!("claude");
    other["conversation_key"] = json!("conversation-b");
    other["process_key"] = json!("process-b");
    {
        let mut harness = harness.lock();
        harness.agents.push(other);
        harness.native_images.insert("live-a".into());
        harness.photos.insert("image".into(), image_bytes());
    }
    router.tick().unwrap();
    for (sequence, topic) in router.state.topics.iter().enumerate() {
        let mut update = rich_update(sequence as i64, topic.destination.clone().unwrap());
        update.text = Some(
            if topic.provider == "omp" {
                "Explain this photo."
            } else {
                "private photo sentinel"
            }
            .into(),
        );
        update.photo = Some(super::super::RemotePhoto {
            id: "image".into(),
            unique_id: "unique".into(),
            size: Some(image_bytes().len() as u64),
        });
        harness.lock().rich_updates.push(update);
    }
    router.tick().unwrap();
    let harness = harness.lock();
    assert!(
        !harness
            .calls
            .iter()
            .any(|(name, _)| name == "interrupt_agent")
    );
    let native = &harness
        .calls
        .iter()
        .find(|(name, _)| name == "send_image")
        .unwrap()
        .1;
    assert_eq!(native["id"], "live-a");
    assert_eq!(native["text"], "Explain this photo.");
    assert_eq!(
        STANDARD
            .decode(native["images"][0]["data"].as_str().unwrap())
            .unwrap(),
        image_bytes()
    );
    let prompt = &harness
        .calls
        .iter()
        .find(|(name, args)| name == "send_message" && args["id"] == "live-b")
        .unwrap()
        .1["text"];
    let cached = fs::read_dir(directory.path().join("state.media"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(&cached).unwrap(), image_bytes());
    assert_eq!(fs::metadata(&cached).unwrap().mode() & 0o777, 0o600);
    assert!(
        prompt
            .as_str()
            .unwrap()
            .contains(&serde_json::to_string(&cached).unwrap())
    );
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("sentinel") && !checkpoint.contains(cached.to_str().unwrap()));
}

#[test]
fn image_reply_keeps_both_images_and_caption_in_one_submission() {
    for provider in ["omp", "claude"] {
        let (directory, harness, mut router) = fixture("running");
        let current = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC").unwrap();
        {
            let mut state = harness.lock();
            state.agents[0]["provider"] = json!(provider);
            state.native_images.insert("live-a".into());
            state.photos.insert("referenced".into(), image_bytes());
            state.photos.insert("current".into(), current.clone());
        }
        router.tick().unwrap();
        let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        incoming.text = Some("Compare these images.".into());
        incoming.reply_photo = Some(super::super::ReplyPhoto {
            photo: super::super::RemotePhoto {
                id: "referenced".into(),
                unique_id: "original-id".into(),
                size: None,
            },
            caption: Some("private original caption".into()),
        });
        incoming.photo = Some(super::super::RemotePhoto {
            id: "current".into(),
            unique_id: "current-id".into(),
            size: None,
        });
        harness.lock().rich_updates.push(incoming.clone());
        router.tick().unwrap();
        router.tick().unwrap();
        let calls = harness.lock().calls.clone();
        let submissions: Vec<_> = calls
            .iter()
            .filter(|(name, _)| {
                matches!(
                    name.as_str(),
                    "send_image" | "send_message" | "interrupt_agent"
                )
            })
            .collect();
        assert_eq!(submissions.len(), 1);
        let (name, payload) = submissions[0];
        let prompt = payload["text"].as_str().unwrap();
        assert!(
            prompt.contains("private original caption") && prompt.contains("Compare these images.")
        );
        if provider == "omp" {
            assert_eq!(name, "send_image");
            let received: Vec<_> = payload["images"]
                .as_array()
                .unwrap()
                .iter()
                .map(|image| STANDARD.decode(image["data"].as_str().unwrap()).unwrap())
                .collect();
            assert_eq!(received, vec![image_bytes(), current]);
        } else {
            assert_eq!(name, "send_message");
            let files: Vec<_> = fs::read_dir(directory.path().join("state.media"))
                .unwrap()
                .map(|file| file.unwrap().path())
                .collect();
            assert_eq!(files.len(), 2);
            for path in files {
                assert!(prompt.contains(&serde_json::to_string(&path).unwrap()));
                assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
            }
        }
        let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!checkpoint.contains("private original caption"));
        assert!(!checkpoint.contains("original-id"));
        incoming.sequence = 2;
        harness.lock().photos.remove("referenced");
        harness.lock().rich_updates.push(incoming);
        let _ = router.tick();
        assert_eq!(
            harness
                .lock()
                .calls
                .iter()
                .filter(|(name, _)| matches!(
                    name.as_str(),
                    "send_image" | "send_message" | "interrupt_agent"
                ))
                .count(),
            1,
            "Missing reply image must not submit the new image alone"
        );
    }
}

#[test]
fn image_reply_with_voice_uses_the_transcribed_reply_as_native_caption() {
    let (_directory, harness, mut router) =
        voice_fixture("running", "Describe the highlighted area");
    queue_voice(&router, &harness, 1);
    {
        let mut state = harness.lock();
        state.native_images.insert("live-a".into());
        state.photos.insert("referenced".into(), image_bytes());
        state.rich_updates[0].reply_photo = Some(super::super::ReplyPhoto {
            photo: super::super::RemotePhoto {
                id: "referenced".into(),
                unique_id: "original-id".into(),
                size: None,
            },
            caption: Some("Original diagram".into()),
        });
    }
    tick_voice(&mut router).unwrap();
    let state = harness.lock();
    let submissions: Vec<_> = state
        .calls
        .iter()
        .filter(|(name, _)| name == "send_image")
        .collect();
    assert_eq!(submissions.len(), 1);
    let prompt = submissions[0].1["text"].as_str().unwrap();
    assert!(prompt.contains("Original diagram"));
    assert!(prompt.ends_with("Describe the highlighted area"));
    assert_eq!(submissions[0].1["images"].as_array().unwrap().len(), 1);
    assert!(state.sent.iter().any(|message| {
        message["text"].as_str().is_some_and(|text| {
            text.ends_with("\n\nDescribe the highlighted area")
                && !text.contains("Original diagram")
        })
    }));
}

#[test]
fn an_answered_question_whose_status_lags_is_not_announced_unreachable() {
    let (_directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 1, destination, &button(&harness, "2"));
    router.tick().unwrap();
    assert_eq!(native_answers(&harness).len(), 1);
    // The bridge has no question; the provider's status record still says one is open.
    harness.lock().agents[0]["question_pending"] = json!(true);
    harness.lock().agents[0]["state"] = json!("input");
    router.tick().unwrap();
    harness.lock().agents[0]["question_pending"] = json!(false);
    harness.lock().agents[0]["state"] = json!("running");
    router.tick().unwrap();
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("no active native question bridge"))
    }));
}

#[test]
fn unsupported_questions_block_text_and_photos_but_not_normal_input() {
    let (_directory, harness, mut router) = fixture("input");
    harness.lock().agents[0]["provider"] = json!("claude");
    harness.lock().agents[0]["question_pending"] = json!(true);
    router.tick().unwrap();
    update(&mut router, &harness, 1, "not a menu key", false);
    let mut photo = rich_update(2, router.state.topics[0].destination.clone().unwrap());
    photo.photo = Some(super::super::RemotePhoto {
        id: "not-downloaded".into(),
        unique_id: "unique".into(),
        size: None,
    });
    harness.lock().rich_updates.push(photo);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    harness.lock().agents[0]["question_pending"] = json!(false);
    update(&mut router, &harness, 3, "ordinary new prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn final_image_delivery_checkpoints_and_never_replays_uncertain_uploads() {
    for fail in [false, true] {
        let (directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let mut value = batch("image-done", &[("image-message", "one|two")], false);
        value["messages"][0]["images"] =
            json!([{"mime_type":"image/png","data":STANDARD.encode(image_bytes())}]);
        {
            let mut harness = harness.lock();
            harness.batches.insert(Some("baseline".into()), value);
            if fail {
                harness.fail_send_at = Some(harness.send_attempts + 3);
            }
        }
        assert_eq!(router.tick().is_err(), fail);
        assert_eq!(replies(&harness), ["one", "two"]);
        let attempts = harness.lock().send_attempts;
        if !fail {
            assert_eq!(harness.lock().sent_images[0].1, image_bytes());
        }
        drop(router);
        harness.lock().fail_send_at = None;
        let mut router = reopen(&directory, &harness);
        assert_eq!(router.tick().is_err(), fail);
        assert_eq!(harness.lock().send_attempts, attempts);
        assert_eq!(harness.lock().sent_images.len(), usize::from(!fail));
    }
}

#[test]
fn explicit_photo_export_is_read_only_even_during_provider_approval() {
    let (directory, harness, mut router) = fixture("approval");
    let path = directory.path().join("returned image.png");
    fs::write(&path, image_bytes()).unwrap();
    harness.lock().agents[0]["cwd"] = json!(directory.path());
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/photo returned image.png", false);
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_images[0].1, image_bytes());
    assert!(mutations(&harness).is_empty());
}

fn todo_plan(text: &str, status: &str) -> Value {
    json!({"phases":[{"name":"Implementation","items":[{"text":text,"status":status}]}]})
}

#[test]
fn todo_footer_preserves_full_phases_tasks_and_native_order() {
    let phase = format!("  <b>Phase</b>\n{}  ", "😀".repeat(40));
    let task = format!(
        " [literal](https://example.invalid)\n{}\t ",
        "long 😀 ".repeat(100)
    );
    let plan: TodoPlan = serde_json::from_value(json!({"phases":[
        {"name":phase, "items":[
            {"text":"completed", "status":"done"},
            {"text":"pending one", "status":"pending"},
            {"text":"pending two", "status":"pending"},
            {"text":"active task", "status":"in_progress"},
            {"text":task, "status":"blocked"},
            {"text":"stopped", "status":"abandoned"}
        ]},
        {"name":"Empty phase", "items":[]},
        {"name":"Last phase", "items":[{"text":"last task", "status":"pending"}]}
    ]}))
    .unwrap();
    let footer = plan.footer();
    assert_eq!(
        footer.text,
        format!(
            "────────\nTodo — 1/7 done\n\n{phase}\n✓ completed\n○ pending one\n○ pending two\n▶ active task\n⚠ {task}\n⊘ stopped\n\nEmpty phase\n\nLast phase\n○ last task"
        )
    );
    assert!(
        footer
            .text
            .ends_with(plan.full().text.strip_prefix("Todo").unwrap())
    );
}

#[test]
fn todo_pages_grow_shrink_and_reuse_receipts_after_restart() {
    let (directory, harness, mut router) = fixture("running");
    harness.lock().paginate_plain = true;
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    harness.lock().todos = Some(todo_plan("Small plan", "pending"));
    router.tick().unwrap();
    let primary = harness.lock().tracked[0].clone();
    let long = format!("Private plan {}", "😀".repeat(4500));
    harness.lock().todos = Some(todo_plan(&long, "blocked"));
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let receipts = harness.lock().tracked.clone();
    assert_eq!(receipts.len(), 3);
    assert_eq!(receipts[0], primary);
    {
        let h = harness.lock();
        let text = format!(
            "{}{}{}",
            h.edits[0].2["text"].as_str().unwrap(),
            h.sent[h.sent.len() - 2]["text"].as_str().unwrap(),
            h.sent[h.sent.len() - 1]["text"].as_str().unwrap()
        );
        assert!(text.ends_with(&long));
    }
    let running = router.state.topics[0].running.as_ref().unwrap();
    assert_eq!(running.message_id.as_ref(), Some(&primary.1));
    assert_eq!(
        running.additional_message_ids,
        receipts[1..]
            .iter()
            .map(|(_, id)| id.clone())
            .collect::<Vec<_>>()
    );
    harness.lock().todos = Some(todo_plan("Only remaining task", "done"));
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    {
        let h = harness.lock();
        let edits = &h.edits[h.edits.len() - 3..];
        for (edit, receipt) in edits.iter().zip(&receipts) {
            assert_eq!((&edit.0, &edit.1), (&receipt.0, &receipt.1));
        }
        assert!(
            edits[0].2["text"]
                .as_str()
                .unwrap()
                .ends_with("✓ Only remaining task")
        );
        assert!(
            edits[1..]
                .iter()
                .all(|edit| edit.2["text"] == "No additional Todo items.")
        );
    }
    let saved = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!saved.contains("Private plan") && !saved.contains("Only remaining task"));
    let edits = harness.lock().edits.len();
    drop(router);
    let mut router = reopen(&directory, &harness);
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    assert_eq!(harness.lock().edits.len(), edits);
    harness.lock().todos = Some(todo_plan(&long, "in_progress"));
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked, receipts);
    assert_eq!(harness.lock().edits.len(), edits + 3);
    harness.lock().todos = Some(Value::Null);
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let h = harness.lock();
    let edits = &h.edits[h.edits.len() - 3..];
    assert_eq!(edits[0].2["text"], "No current plan.");
    assert!(
        edits[1..]
            .iter()
            .all(|edit| edit.2["text"] == "No additional Todo items.")
    );
    assert_eq!(h.tracked, receipts);
}

#[test]
fn todo_partial_page_mutations_checkpoint_and_never_replay_uncertainty() {
    for operation in ["create", "grow", "edit", "shrink"] {
        let (directory, harness, mut router) = fixture("running");
        harness.lock().paginate_plain = true;
        commentary(&harness, "turn-1", "");
        router.tick().unwrap();
        let long = "Private page task ".repeat(550);
        if operation != "create" {
            harness.lock().todos = Some(todo_plan(
                if operation == "grow" { "Small" } else { &long },
                "pending",
            ));
            router.tick().unwrap();
        }
        {
            let mut h = harness.lock();
            h.todos = Some(todo_plan(
                if operation == "shrink" {
                    "Short"
                } else {
                    &long
                },
                "done",
            ));
            if matches!(operation, "create" | "grow") {
                h.fail_send_at = Some(h.send_attempts + 2);
            } else {
                h.fail_edit_at = Some(h.edits.len() + 2);
            }
        }
        allow_progress_edit(&mut router);
        // A failed progress page never fails the platform.
        router.tick().unwrap();
        let (sends, edits, receipts) = {
            let h = harness.lock();
            (h.send_attempts, h.edits.len(), h.tracked.clone())
        };
        let running = router.state.topics[0].running.as_ref().unwrap();
        assert!(running.uncertain);
        assert_eq!(running.message_id.as_ref(), Some(&receipts[0].1));
        assert_eq!(running.additional_message_ids.len(), receipts.len() - 1);
        assert_eq!(
            receipts.len(),
            match operation {
                "create" => 1,
                "grow" => 2,
                _ => 3,
            }
        );
        // It waits out its backoff before trying again.
        router.tick().unwrap();
        {
            let h = harness.lock();
            assert_eq!((h.send_attempts, h.edits.len()), (sends, edits));
        }
        drop(router);
        {
            let mut h = harness.lock();
            h.fail_send_at = None;
            h.fail_edit_at = None;
        }
        let mut router = reopen(&directory, &harness);
        let running = router.state.topics[0].running.as_ref().unwrap();
        assert!(running.uncertain);
        assert_eq!(running.message_id.as_ref(), Some(&receipts[0].1));
        assert_eq!(
            running.additional_message_ids,
            receipts[1..]
                .iter()
                .map(|(_, id)| id.clone())
                .collect::<Vec<_>>()
        );
        // New progress overwrites the pages it knows and settles the uncertainty.
        commentary(&harness, "turn-1", "New progress settles uncertain pages");
        router.tick().unwrap();
        let running = router.state.topics[0].running.as_ref().unwrap();
        assert!(!running.uncertain, "{operation}");
        assert_eq!(running.message_id.as_ref(), Some(&receipts[0].1));
        let h = harness.lock();
        assert!(h.edits.len() > edits, "{operation}");
        assert_eq!(h.tracked[..receipts.len()], receipts[..]);
        let saved = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!saved.contains("Private page task"));
    }
}

#[test]
fn uncertain_progress_retires_without_replay_once_its_turn_is_over() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    router.state.topics[0].running = Some(RunningMessage {
        process_key: "process-a".into(),
        turn_id: Some("turn-1".into()),
        message_id: Some("progress-1".into()),
        additional_message_ids: Vec::new(),
        uncertain: true,
    });
    router.save().unwrap();
    // Progress goes out as tracked sends and edits; approval notices are plain sends.
    let before = {
        let h = harness.lock();
        (h.tracked.len(), h.edits.len())
    };
    // While the turn runs or waits for approval, the receipt stays uncertain,
    // nothing is replayed without new progress, and the platform stays available.
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("approval");
    let _ = router.tick();
    assert!(router.state.topics[0].running.as_ref().unwrap().uncertain);
    harness.lock().agents[0]["state"] = json!("idle");
    let _ = router.tick();
    assert!(router.state.topics[0].running.is_none());
    router.tick().unwrap();
    let h = harness.lock();
    assert_eq!((h.tracked.len(), h.edits.len()), before);
}

#[test]
fn running_page_receipts_are_additive_bounded_and_unique() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let legacy = json!({
        "process_key":"process-a", "turn_id":"turn-1",
        "message_id":"primary", "uncertain":false
    });
    let running: RunningMessage = serde_json::from_value(legacy.clone()).unwrap();
    assert!(running.additional_message_ids.is_empty());
    router.state.topics[0].running = Some(running);
    assert!(
        router
            .state
            .validate(&FakeTransport(harness.clone()))
            .is_ok()
    );
    for extra in [
        vec!["primary".to_owned()],
        vec!["duplicate".to_owned(), "duplicate".to_owned()],
        vec![String::new()],
        vec!["x".repeat(257)],
    ] {
        router.state.topics[0]
            .running
            .as_mut()
            .unwrap()
            .additional_message_ids = extra;
        assert!(
            router
                .state
                .validate(&FakeTransport(harness.clone()))
                .is_err()
        );
    }
    let running = router.state.topics[0].running.as_mut().unwrap();
    running.additional_message_ids = (1..300).map(|i| format!("page-{i}")).collect();
    assert!(
        router
            .state
            .validate(&FakeTransport(harness.clone()))
            .is_ok()
    );
    let running = router.state.topics[0].running.as_mut().unwrap();
    running.message_id = None;
    running.uncertain = true;
    assert!(router.state.validate(&FakeTransport(harness)).is_err());
}

#[test]
fn todo_full_preserves_original_labels_and_all_statuses() {
    let phase = "  <b>**😀 phase**</b>\nsecond line ";
    let task = format!(
        " \t[click](https://evil.invalid) `code`\n{}\n  ",
        "😀".repeat(4000)
    );
    let plan: TodoPlan = serde_json::from_value(json!({"phases":[{
        "name":phase, "items":[
            {"text":task, "status":"blocked"},
            {"text":"finished", "status":"done"},
            {"text":"stopped", "status":"abandoned"}
        ]
    }]}))
    .unwrap();
    let full = plan.full();
    assert!(full.text.contains(phase));
    assert!(full.text.contains(&task));
    assert!(full.text.contains("⚠ "));
    assert!(full.text.contains("✓ finished"));
    assert!(full.text.contains("⊘ stopped"));
    assert!(!full.text.contains('…'));
}

#[test]
fn todo_only_changes_and_commentary_always_edit_the_bottom_plan() {
    let (directory, harness, mut router) = fixture("running");
    harness.lock().todos = Some(todo_plan("Private task", "pending"));
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    assert!(harness.lock().tracked.is_empty(), "startup must baseline");
    harness.lock().todos = Some(todo_plan("Private task", "in_progress"));
    router.tick().unwrap();
    let receipt = harness.lock().tracked[0].clone();
    commentary(&harness, "turn-1", "Later commentary");
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    {
        let h = harness.lock();
        let edit = h.edits.last().unwrap();
        assert_eq!((&edit.0, &edit.1), (&receipt.0, &receipt.1));
        let text = edit.2["text"].as_str().unwrap();
        assert!(text.find("Later commentary").unwrap() < text.find("Private task").unwrap());
        assert!(text.ends_with("Private task"));
    }
    harness.lock().todos = Some(todo_plan("Private task", "blocked"));
    harness.lock().agents[0]["state"] = json!("input");
    router.tick().unwrap();
    assert!(
        router.live_text["conversation-a"]
            .todos
            .as_ref()
            .unwrap()
            .phases[0]
            .items[0]
            .status
            == TodoStatus::Blocked,
        "final state must not complete tasks"
    );
    {
        let h = harness.lock();
        let text = h.edits.last().unwrap().2["text"].as_str().unwrap();
        let row = text
            .lines()
            .find(|row| row.contains("Private task"))
            .unwrap();
        assert!(row.starts_with("⚠"));
        assert!(!row.contains("✓"));
    }
    harness.lock().todos = Some(Value::Null);
    router.tick().unwrap();
    assert_eq!(
        harness.lock().edits.last().unwrap().2["text"],
        "Later commentary"
    );
    let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!state.contains("Private task"));
}

#[test]
fn todo_uncertain_edit_retries_after_backoff_and_final_remains_independent() {
    let (_directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    harness.lock().todos = Some(todo_plan("Check", "pending"));
    router.tick().unwrap();
    harness.lock().todos = Some(todo_plan("Check", "done"));
    harness.lock().fail_edit = true;
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    assert!(router.state.topics[0].running.as_ref().unwrap().uncertain);
    let attempts = harness.lock().edits.len();
    harness.lock().fail_edit = false;
    router.tick().unwrap();
    assert_eq!(harness.lock().edits.len(), attempts);
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    assert_eq!(harness.lock().edits.len(), attempts + 1);
    assert!(!router.state.topics[0].running.as_ref().unwrap().uncertain);
    harness.lock().agents[0]["state"] = json!("input");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", "Independent final")], false),
    );
    router.tick().unwrap();
    assert!(
        harness
            .lock()
            .sent
            .iter()
            .any(|p| p["text"] == "Independent final")
    );
}

#[test]
fn todo_restart_and_uncertain_send_never_replay_native_plan() {
    for fail in [false, true] {
        let (directory, harness, mut router) = fixture("running");
        commentary(&harness, "turn-1", "");
        router.tick().unwrap();
        harness.lock().todos = Some(todo_plan("Secret", "pending"));
        if fail {
            let mut h = harness.lock();
            h.fail_send_at = Some(h.send_attempts + 1);
        }
        router.tick().unwrap();
        let attempts = harness.lock().send_attempts;
        drop(router);
        harness.lock().fail_send_at = None;
        let mut router = reopen(&directory, &harness);
        commentary(&harness, "turn-1", "");
        router.tick().unwrap();
        assert_eq!(harness.lock().send_attempts, attempts);
        // A send without a receipt is let go; the next change starts a new message.
        assert_eq!(router.state.topics[0].running.is_none(), fail);
        assert!(harness.lock().edits.is_empty());
    }
}

#[test]
fn todo_command_reads_full_plan_when_progress_disabled_without_provider_input() {
    let (_directory, harness, mut router) = fixture("idle");
    router.configure_progress(muxscope_protocol::ProgressContent {
        commentary: false,
        reasoning: false,
        tool_calls: false,
        separate_responses: false,
    });
    let plan = todo_plan(&"Long task 😀".repeat(300), "abandoned");
    harness.lock().todos = Some(plan.clone());
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/todo", false);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(harness.lock().tracked.is_empty());
    let expected = serde_json::from_value::<TodoPlan>(plan)
        .unwrap()
        .full()
        .text;
    assert!(
        harness
            .lock()
            .sent
            .iter()
            .any(|message| message["text"] == expected)
    );
    update(&mut router, &harness, 2, "/todo extra", false);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
}

#[test]
fn todo_invalid_payload_leaves_last_valid_plan_unchanged() {
    let (_directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    harness.lock().todos = Some(todo_plan("Valid", "blocked"));
    router.tick().unwrap();
    for invalid in [
        todo_plan("Invalid", "invented"),
        todo_plan(&"x".repeat(65536), "pending"),
        json!({"phases":[{"name":"Too many","items":vec![
                json!({"text":"task","status":"pending"});257]}]}),
    ] {
        harness.lock().todos = Some(invalid);
        allow_progress_edit(&mut router);
        router.tick().unwrap();
        assert!(harness.lock().edits.is_empty());
    }
    let retained = &router.live_text["conversation-a"]
        .todos
        .as_ref()
        .unwrap()
        .phases[0]
        .items[0];
    assert_eq!(retained.text, "Valid");
    assert!(retained.status == TodoStatus::Blocked);
}

#[test]
fn todo_read_revalidates_process_and_session_before_exposing_plan() {
    for field in ["id", "process_key", "session_id"] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let original: Agent = serde_json::from_value(agent("idle")).unwrap();
        let mut replacement = agent("idle");
        replacement[field] = json!("replacement");
        harness.lock().todos = Some(todo_plan("Wrong identity", "pending"));
        harness.lock().after_todos = Some(vec![replacement]);
        assert!(router.read_todos(&original).is_err(), "{field}");
        assert!(!harness.lock().sent.iter().any(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains("Wrong identity"))
        }));
    }
}

fn commentary(harness: &Arc<Mutex<Harness>>, turn: &str, text: &str) {
    let mut harness = harness.lock();
    let cursor = format!("progress-{}", harness.calls.len());
    harness.commentary.push_back(json!({
        "supported":true,"cursor":cursor,"turn_id":turn,
        "text":if text.is_empty() { String::new() } else { format!("\n\n{text}") },
        "reset":false,
    }));
}

fn allow_progress_edit(router: &mut Router) {
    for live in router.live_text.values_mut() {
        live.next_edit = Some(Instant::now());
        live.retry_at = None;
    }
}
#[test]
fn selected_transcript_progress_edits_once_and_keeps_finals_separate() {
    for commentary in [false, true] {
        for reasoning in [false, true] {
            let (_directory, harness, mut router) = fixture("idle");
            router.configure_progress(muxscope_protocol::ProgressContent {
                commentary,
                reasoning,
                tool_calls: false,
                separate_responses: false,
            });
            router.tick().unwrap();
            harness.lock().agents[0]["state"] = json!("running");
            let mut expected = String::new();
            for number in 1..=2 {
                // What the core derives from the transcript for the selected categories.
                let mut delta = String::new();
                if reasoning {
                    delta.push_str(&format!("\n\n> Reason {number}"));
                }
                if commentary {
                    delta.push_str(&format!("\n\nComment {number}"));
                }
                expected.push_str(&delta);
                harness.lock().commentary.push_back(json!({
                    "supported":true,"cursor":format!("progress-{number}"),
                    "turn_id":"user","text":delta,"reset":false,
                }));
                allow_progress_edit(&mut router);
                router.tick().unwrap();
                let h = harness.lock();
                if commentary || reasoning {
                    assert_eq!(h.tracked.len(), 1);
                    if number == 1 {
                        assert_eq!(h.sent.last().unwrap()["text"], expected.trim_start());
                    } else {
                        assert_eq!(h.edits.last().unwrap().2["text"], expected.trim_start());
                        assert_eq!(h.edits.last().unwrap().0, h.tracked[0].0);
                        assert_eq!(h.edits.last().unwrap().1, h.tracked[0].1);
                    }
                } else {
                    assert!(h.tracked.is_empty());
                    assert!(h.edits.is_empty());
                }
            }
            let before = harness.lock().edits.len();
            let cursor = router.live_text["conversation-a"].cursor.clone();
            harness.lock().commentary.push_back(json!({
                "supported":true,"cursor":"progress-2","turn_id":"user","text":"","reset":false,
            }));
            allow_progress_edit(&mut router);
            router.tick().unwrap();
            assert_eq!(router.live_text["conversation-a"].cursor, cursor);
            assert_eq!(harness.lock().edits.len(), before, "No transcript replay");
            harness.lock().agents[0]["state"] = json!("input");
            harness.lock().batches.insert(
                Some("baseline".into()),
                batch("finished", &[("final", "Final answer")], false),
            );
            router.tick().unwrap();
            assert!(harness.lock().sent.iter().any(|message| {
                message["text"] == "Final answer" && message["markdown"] == true
            }));
            if !commentary && !reasoning {
                assert!(harness.lock().tracked.is_empty());
            }
        }
    }
}

#[test]
fn running_transitions_send_no_notice_and_final_only_turn_needs_no_progress_receipt() {
    for provider in ["omp", "codex", "claude", "opencode", "gemini", "aider"] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().agents[0]["provider"] = json!(provider);
        router.tick().unwrap();
        let before = harness.lock().sent.len();
        harness.lock().agents[0]["state"] = json!("running");
        router.tick().unwrap();
        assert_eq!(harness.lock().sent.len(), before, "{provider}");
        assert!(harness.lock().tracked.is_empty());
        if provider == "omp" {
            harness.lock().agents[0]["state"] = json!("input");
            harness.lock().batches.insert(
                Some("baseline".into()),
                batch("finished", &[("final", "Final without commentary")], false),
            );
            router.tick().unwrap();
            assert!(harness.lock().sent.iter().any(|message| {
                message["text"] == "Final without commentary" && message["markdown"] == true
            }));
            assert!(harness.lock().tracked.is_empty());
        }
    }
}

#[test]
fn delayed_turn_identity_creates_message_only_when_commentary_arrives() {
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().commentary.push_back(json!({
        "supported":true,"cursor":"header-only","turn_id":null,"text":"","reset":false,
    }));
    router.tick().unwrap();
    assert!(harness.lock().tracked.is_empty());
    assert!(router.state.topics[0].running.is_none());
    assert!(harness.lock().sent.is_empty());
    commentary(&harness, "first-turn", "");
    router.tick().unwrap();
    assert!(harness.lock().tracked.is_empty());
    commentary(&harness, "first-turn", "First visible commentary");
    router.tick().unwrap();
    let harness = harness.lock();
    assert_eq!(harness.tracked.len(), 1);
    assert!(harness.edits.is_empty());
    assert_eq!(
        harness.sent.last().unwrap()["text"],
        "First visible commentary"
    );
}

#[test]
fn commentary_edits_original_running_message_then_sends_final_separately() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "Checking the configuration");
    router.tick().unwrap();
    let (destination, running_id) = harness.lock().tracked[0].clone();
    assert!(harness.lock().edits.is_empty(), "edits should be throttled");
    allow_progress_edit(&mut router);
    commentary(&harness, "turn-1", "Found the cause");
    router.tick().unwrap();
    {
        let harness = harness.lock();
        assert_eq!(harness.tracked.len(), 1);
        assert_eq!(harness.edits.len(), 1);
        assert_eq!(harness.edits[0].0, destination);
        assert_eq!(harness.edits[0].1, running_id);
        let text = harness.edits[0].2["text"].as_str().unwrap();
        assert!(text.contains("Checking the configuration") && text.ends_with("Found the cause"));
    }
    commentary(&harness, "turn-1", "Verified the fix");
    harness.lock().agents[0]["state"] = json!("input");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", "Final answer")], false),
    );
    router.tick().unwrap();
    let harness = harness.lock();
    assert_eq!(harness.tracked.len(), 1);
    assert!(
        harness.edits.last().unwrap().2["text"]
            .as_str()
            .unwrap()
            .ends_with("Verified the fix")
    );
    assert!(
        harness
            .edits
            .iter()
            .all(|(_, _, value)| !value["text"].as_str().unwrap().contains("Final answer"))
    );
    assert!(
        harness
            .sent
            .iter()
            .any(|value| value["text"] == "Final answer" && value["markdown"] == true)
    );
    let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!state.contains("Checking the configuration") && !state.contains("Verified the fix"));
}

#[test]
fn new_turn_resets_commentary_even_without_observed_idle_transition() {
    let (_directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "Old turn");
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let old_id = harness.lock().tracked[0].1.clone();
    commentary(&harness, "turn-2", "");
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), 1);
    commentary(&harness, "turn-2", "New turn");
    router.tick().unwrap();
    let harness = harness.lock();
    assert_eq!(harness.tracked.len(), 2);
    assert_ne!(harness.tracked[1].1, old_id);
    assert!(
        harness.sent.last().unwrap()["text"]
            .as_str()
            .unwrap()
            .ends_with("New turn")
    );
    assert!(
        !harness.sent.last().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("Old turn")
    );
}

#[test]
fn restart_baselines_commentary_without_repeating_running_message() {
    let (directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    assert!(harness.lock().tracked.is_empty());
    commentary(&harness, "turn-1", "Before restart");
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let id = harness.lock().tracked[0].1.clone();
    drop(router);
    let mut router = reopen(&directory, &harness);
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "After restart");
    router.tick().unwrap();
    let harness = harness.lock();
    assert_eq!(harness.tracked.len(), 1);
    let (_, edited_id, value) = harness.edits.last().unwrap();
    assert_eq!(edited_id, &id);
    assert!(value["text"].as_str().unwrap().ends_with("After restart"));
    assert!(!value["text"].as_str().unwrap().contains("Before restart"));
}

#[test]
fn uncertain_progress_edit_is_not_replayed_and_does_not_block_final_reply() {
    let (directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "Confirmed commentary");
    router.tick().unwrap();
    harness.lock().fail_edit = true;
    commentary(&harness, "turn-1", "Potentially delivered progress");
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    drop(router);
    harness.lock().fail_edit = false;
    harness.lock().agents[0]["state"] = json!("input");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", "Still deliver the final")], false),
    );
    let mut router = reopen(&directory, &harness);
    // The turn is over: the receipt retires without replay.
    router.tick().unwrap();
    assert!(router.state.topics[0].running.is_none());
    let harness = harness.lock();
    assert_eq!(harness.edits.len(), 1);
    assert_eq!(harness.tracked.len(), 1);
    assert!(
        harness
            .sent
            .iter()
            .any(|value| value["text"] == "Still deliver the final")
    );
}

fn progress_retry_at(router: &Router) -> Instant {
    router.live_text.values().next().unwrap().retry_at.unwrap()
}

#[test]
fn a_lost_first_progress_send_keeps_messaging_available_and_continues_in_a_new_message() {
    let (_directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.fail_send_at = Some(h.send_attempts + 1);
    }
    commentary(&harness, "turn-1", "Lost with its receipt");
    router.tick().unwrap();
    let running = router.state.topics[0].running.as_ref().unwrap();
    assert!(running.uncertain && running.message_id.is_none());
    let attempts = harness.lock().send_attempts;
    commentary(&harness, "turn-1", "Waits out the backoff");
    router.tick().unwrap();
    assert_eq!(harness.lock().send_attempts, attempts);
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let running = router.state.topics[0].running.as_ref().unwrap();
    assert!(!running.uncertain);
    let id = running.message_id.clone().unwrap();
    let h = harness.lock();
    assert_eq!(h.send_attempts, attempts + 1);
    assert_eq!(h.tracked.last().unwrap().1, id);
    assert!(
        h.sent.last().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("Waits out the backoff")
    );
}

#[test]
fn a_refused_progress_send_is_certain_and_waits_its_retry_after() {
    let (_directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.refuse_send_at = Some((h.send_attempts + 1, Some(Duration::from_secs(30))));
    }
    commentary(&harness, "turn-1", "Rate limited");
    router.tick().unwrap();
    assert!(router.state.topics[0].running.is_none());
    assert!(progress_retry_at(&router) >= Instant::now() + Duration::from_secs(29));
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let running = router.state.topics[0].running.as_ref().unwrap();
    assert!(!running.uncertain && running.message_id.is_some());
}

#[test]
fn a_gone_progress_message_continues_in_a_new_one() {
    let (_directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "First");
    router.tick().unwrap();
    let first = router.state.topics[0]
        .running
        .as_ref()
        .unwrap()
        .message_id
        .clone()
        .unwrap();
    harness.lock().edit_failure = Some("gone");
    commentary(&harness, "turn-1", "Second");
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    assert!(router.state.topics[0].running.is_none());
    harness.lock().edit_failure = None;
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let running = router.state.topics[0].running.as_ref().unwrap();
    assert!(!running.uncertain);
    assert_ne!(running.message_id.as_ref(), Some(&first));
    assert_eq!(harness.lock().tracked.len(), 2);
}

#[test]
fn a_rate_limited_progress_edit_stays_certain_and_edits_the_same_message_later() {
    let (_directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "First");
    router.tick().unwrap();
    let id = router.state.topics[0]
        .running
        .as_ref()
        .unwrap()
        .message_id
        .clone()
        .unwrap();
    harness.lock().edit_failure = Some("refused");
    commentary(&harness, "turn-1", "Second");
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    assert!(!router.state.topics[0].running.as_ref().unwrap().uncertain);
    assert!(progress_retry_at(&router) >= Instant::now() + Duration::from_secs(6));
    harness.lock().edit_failure = None;
    let edits = harness.lock().edits.len();
    router.tick().unwrap();
    assert_eq!(harness.lock().edits.len(), edits);
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let h = harness.lock();
    assert_eq!(h.edits.len(), edits + 1);
    assert_eq!(h.edits.last().unwrap().1, id);
    assert_eq!(h.tracked.len(), 1);
}

#[test]
fn an_uncertain_progress_edit_backs_off_then_overwrites_its_message() {
    let (_directory, harness, mut router) = fixture("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "First");
    router.tick().unwrap();
    harness.lock().edit_failure = Some("uncertain");
    for round in 0..3 {
        commentary(&harness, "turn-1", "More");
        allow_progress_edit(&mut router);
        router.tick().unwrap();
        assert!(router.state.topics[0].running.as_ref().unwrap().uncertain);
        // Each failure in a row doubles the wait.
        let wait = progress_retry_at(&router) - Instant::now();
        assert!(wait > Duration::from_secs(1 << round), "{wait:?}");
    }
    harness.lock().edit_failure = None;
    allow_progress_edit(&mut router);
    router.tick().unwrap();
    let running = router.state.topics[0].running.as_ref().unwrap();
    assert!(!running.uncertain);
    assert_eq!(harness.lock().tracked.len(), 1);
    assert!(router.live_text.values().next().unwrap().failures == 0);
}

#[test]
fn private_topic_survives_quit_restart_and_resume_without_lifecycle_rpc() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    let cursor = router.state.topics[0].cursor.clone();
    harness.lock().agents.clear();
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
    assert!(router.state.topics[0].pending.is_none());
    drop(router);
    let mut resumed_agent = agent("idle");
    resumed_agent["id"] = json!("resumed");
    resumed_agent["process_key"] = json!("new-process");
    harness.lock().agents = vec![resumed_agent];
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert!(!router.state.topics[0].closed);
    assert!(!router.state.topics[0].closing);
    assert_eq!(router.state.topics[0].destination, destination);
    assert_eq!(router.state.topics[0].cursor, cursor);
    assert_eq!(harness.lock().creates, 1);
    update(&mut router, &harness, 1, "new prompt after resume", false);
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness),
        vec![(
            "send_message".into(),
            json!({
                "id":"resumed","text":"new prompt after resume"
            })
        )]
    );
}

fn prepare_dead_resume(harness: &Arc<Mutex<Harness>>) {
    let mut h = harness.lock();
    let mut resumed = h.agents[0].clone();
    resumed["id"] = json!("resumed");
    resumed["process_key"] = json!("process-resumed");
    h.history = vec![json!({
        "id":"archive-a", "provider":"omp", "conversation_key":"conversation-a",
        "process_key":"process-a", "session_id":"session-a", "cwd":"/owned",
        "exited":true, "resumed":false, "title":"Worker", "project":"project"
    })];
    h.resumed_agents = Some(vec![resumed]);
    h.agents.clear();
}

fn resume_calls(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "resume_agent")
        .map(|(_, args)| args.clone())
        .collect()
}

#[test]
fn dead_terminal_resume_does_not_export_startup_snapshot() {
    let provider = "opencode";
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents[0]["provider"] = json!(provider);
    harness.lock().agents[0]["updated_ms"] = json!(1);
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    {
        let mut h = harness.lock();
        h.history[0]["provider"] = json!(provider);
        h.resumed_agents.as_mut().unwrap()[0]["updated_ms"] = json!(2);
    }
    // Resuming succeeds but unconfigured transcription rejects the voice
    // prompt. The replacement's existing screen is not a completed turn.
    queue_voice(&router, &harness, 1);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness).len(), 1);
    assert!(mutations(&harness).is_empty());
    let snapshots = || {
        harness
            .lock()
            .sent
            .iter()
            .filter(|message| {
                message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("UNTRUSTED TERMINAL DATA"))
            })
            .count()
    };
    assert_eq!(snapshots(), 0, "{provider} replayed its startup screen");
    harness.lock().agents[0]["updated_ms"] = json!(3);
    router.tick().unwrap();
    assert_eq!(snapshots(), 1, "{provider} lost its observed completion");
    router.tick().unwrap();
    assert_eq!(snapshots(), 1, "{provider} replayed its completion");
}

#[test]
fn dead_prompt_resumes_only_exact_conversation_and_submits_once() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone();
    let cursor = router.state.topics[0].cursor.clone();
    prepare_dead_resume(&harness);
    let mut other = harness.lock().history[0].clone();
    other["id"] = json!("archive-b");
    other["conversation_key"] = json!("conversation-b");
    other["session_id"] = json!("session-b");
    harness.lock().history.push(other);
    harness.lock().resume_state_path = Some(directory.path().join("state.json"));
    router.tick().unwrap();
    assert!(resume_calls(&harness).is_empty());
    update(&mut router, &harness, 1, "original private prompt", false);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness), vec![json!({"id":"archive-a"})]);
    assert_eq!(
        mutations(&harness),
        vec![(
            "send_message".into(),
            json!({"id":"resumed","text":"original private prompt"})
        )]
    );
    assert_eq!(router.state.topics[0].destination, destination);
    assert_eq!(router.state.topics[0].cursor, cursor);
    assert!(
        !fs::read_to_string(directory.path().join("state.json"))
            .unwrap()
            .contains("original private prompt")
    );
}

#[test]
fn resumed_prompt_rejects_same_numeric_target_on_another_physical_server() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["server_key"] = json!("different-server");
    update(
        &mut router,
        &harness,
        1,
        "must not reach a lookalike terminal",
        false,
    );
    let _ = router.tick();
    assert_eq!(resume_calls(&harness).len(), 1);
    assert!(mutations(&harness).is_empty());
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Resume { .. })
    ));
}

#[test]
fn dead_control_root_and_question_buttons_never_restore() {
    let (_directory, harness, mut router) = fixture("input");
    pending_question(&harness);
    router.tick().unwrap();
    let data = button(&harness, "2");
    prepare_dead_resume(&harness);
    router.tick().unwrap();
    for (index, command) in [
        "/help",
        "/agents",
        "/read",
        "/status",
        "/stop",
        "/photo /tmp/no",
    ]
    .iter()
    .enumerate()
    {
        update(&mut router, &harness, index as i64 + 1, command, false);
        let _ = router.tick();
    }
    router.master_project = "project".into();
    update(
        &mut router,
        &harness,
        10,
        "root must not choose archive",
        true,
    );
    let _ = router.tick();
    click(
        &harness,
        11,
        router.state.topics[0].destination.clone().unwrap(),
        &data,
    );
    let _ = router.tick();
    assert!(resume_calls(&harness).is_empty());
    assert!(mutations(&harness).is_empty());
    assert!(native_answers(&harness).is_empty());
}

#[test]
fn uncertain_resume_is_never_relaunched_or_replayed_across_restart() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    harness.lock().fail_resume = true;
    harness.lock().resumed_agents = None;
    update(&mut router, &harness, 1, "consumed original", false);
    let _ = router.tick();
    drop(router);
    let mut router = reopen(&directory, &harness);
    update(&mut router, &harness, 1, "consumed original", false);
    update(&mut router, &harness, 2, "must not relaunch", false);
    let _ = router.tick();
    assert_eq!(resume_calls(&harness).len(), 1);
    assert!(mutations(&harness).is_empty());
    let mut live = agent("idle");
    live["id"] = json!("confirmed");
    live["process_key"] = json!("new-process");
    harness.lock().agents = vec![live];
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    update(&mut router, &harness, 3, "independent future prompt", false);
    let _ = router.tick();
    assert_eq!(
        mutations(&harness),
        vec![(
            "send_message".into(),
            json!({"id":"confirmed","text":"independent future prompt"})
        )]
    );
}

#[test]
fn observed_exact_resume_recovers_after_restart_without_replaying_input() {
    let pid = std::process::id();
    let boot = muxscope_protocol::process::boot_id();
    let server = format!("/tmp/resume-recovery.sock,1,1,{}", boot.trim());
    let current = muxscope_protocol::process_key(&server, "omp", pid, "2");
    for guard in [
        "none",
        "live",
        "socket",
        "unknown",
        "approval",
        "question",
        "ambiguous",
    ] {
        let previous = if guard == "live" {
            current.clone()
        } else {
            muxscope_protocol::process_key(
                &if guard == "socket" {
                    format!("/tmp/other.sock,1,1,{}", boot.trim())
                } else {
                    server.clone()
                },
                "omp",
                pid,
                "1",
            )
        };
        let (directory, harness, mut router) = fixture("idle");
        // The core proves replacement only for a different, exited process
        // of the same provider and socket whose successor is live.
        if !matches!(guard, "live" | "socket") {
            harness
                .lock()
                .replaced
                .push((previous.clone(), current.clone()));
        }
        harness.lock().agents[0]["process_key"] = json!(previous);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        router.state.offset = Some(2);
        router.state.topics[0].closed = true;
        router.state.topics[0].closing = true;
        router.state.topics[0].pending = Some(Pending::Resume {
            sequence: 1,
            previous_process: previous,
        });
        router.save().unwrap();
        drop(router);
        {
            let mut h = harness.lock();
            h.agents[0]["process_key"] = json!(current);
            if matches!(guard, "unknown" | "approval") {
                h.agents[0]["state"] = json!(guard);
            }
            h.agents[0]["question_pending"] = json!(guard == "question");
            if guard == "ambiguous" {
                let mut duplicate = h.agents[0].clone();
                duplicate["id"] = json!("duplicate");
                h.agents.push(duplicate);
            }
        }
        let mut router = reopen(&directory, &harness);
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{guard}");
        assert!(resume_calls(&harness).is_empty(), "{guard}");
        if guard != "none" {
            assert!(
                matches!(router.state.topics[0].pending, Some(Pending::Resume { .. })),
                "{guard}"
            );
            continue;
        }
        assert!(router.state.topics[0].pending.is_none());
        assert!(!router.state.topics[0].closed);
        assert!(!router.state.topics[0].closing);
        assert_eq!(router.state.topics[0].process_key, current);
        assert_eq!(
            router.state.topics[0].destination.as_ref(),
            Some(&destination)
        );
        update(&mut router, &harness, 1, "consumed original", false);
        update(&mut router, &harness, 2, "new independent prompt", false);
        router.tick().unwrap();
        assert_eq!(mutations(&harness).len(), 1);
        assert_eq!(mutations(&harness)[0].1["text"], "new independent prompt");
    }
}

#[test]
fn resume_deadline_unknown_and_approval_never_queue_the_original() {
    for state in [None, Some("unknown"), Some("approval")] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        prepare_dead_resume(&harness);
        if let Some(state) = state {
            harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!(state);
        } else {
            harness.lock().resumed_agents = None;
        }
        router.state.offset = Some(2);
        assert!(router.prompt_target(0, 1, Duration::ZERO, None).is_err());
        assert!(matches!(
            router.state.topics[0].pending,
            Some(Pending::Resume { .. })
        ));
        assert!(router.prompt_target(0, 1, Duration::ZERO, None).is_err());
        assert_eq!(resume_calls(&harness).len(), 1);
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn dead_resume_refuses_ambiguous_missing_deleted_and_uncertain_identities() {
    for guard in [
        "ambiguous",
        "missing",
        "metadata",
        "deleted",
        "superseded",
        "process",
        "pending",
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        prepare_dead_resume(&harness);
        match guard {
            "ambiguous" => {
                let duplicate = harness.lock().history[0].clone();
                harness.lock().history.push(duplicate);
            }
            "missing" => harness.lock().history.clear(),
            "metadata" => harness.lock().history[0]["session_id"] = json!(""),
            "deleted" => router.state.topics[0].deleted = true,
            "superseded" => router.state.topics[0].superseded = true,
            "process" => router.state.topics[0].session_known = false,
            _ => router.state.topics[0].pending = Some(Pending::Interrupt { sequence: 0 }),
        }
        assert!(router.prompt_target(0, 1, Duration::ZERO, None).is_err());
        assert!(resume_calls(&harness).is_empty());
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn a_running_agent_a_listing_briefly_missed_gets_the_prompt_and_is_never_resumed() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        // History lists the conversation running; one discovery lost the
        // agent's session and keyed it by its process.
        let mut keyless = h.agents[0].clone();
        keyless["conversation_key"] = keyless["process_key"].clone();
        keyless["session_id"] = json!("");
        h.listings.push_back(vec![keyless]);
        h.history = vec![json!({
            "id":"live-a", "provider":"omp", "conversation_key":"conversation-a",
            "process_key":"process-a", "session_id":"session-a", "cwd":"/owned",
            "exited":false, "resumed":false, "title":"Worker", "project":"project"
        })];
    }
    let agent = router.prompt_target(0, 1, Duration::ZERO, None).unwrap();
    assert_eq!(agent.conversation_key, "conversation-a");
    assert!(resume_calls(&harness).is_empty());
}

#[test]
fn a_running_agent_discovery_keeps_missing_is_refused_without_resuming() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history = vec![json!({
            "id":"live-a", "provider":"omp", "conversation_key":"conversation-a",
            "process_key":"process-a", "session_id":"session-a", "cwd":"/owned",
            "exited":false, "resumed":false, "title":"Worker", "project":"project"
        })];
    }
    let error = router
        .prompt_target(0, 1, Duration::ZERO, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("running"), "{error}");
    assert!(resume_calls(&harness).is_empty());
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn dead_voice_uses_validated_transcription_after_exact_resume() {
    let (_directory, harness, mut router) = voice_fixture("idle", "literal /stop voice");
    prepare_dead_resume(&harness);
    queue_voice(&router, &harness, 1);
    let _ = tick_voice(&mut router);
    assert_eq!(resume_calls(&harness), vec![json!({"id":"archive-a"})]);
    assert_eq!(
        mutations(&harness),
        vec![(
            "send_message".into(),
            json!({"id":"resumed","text":"literal /stop voice"})
        )]
    );
    assert_eq!(harness.lock().transcriptions, 1);
}

#[test]
fn document_voice_context_and_captionless_resume_preserve_exact_files() {
    for kind in ["voice-reply", "document-reply", "resume", "limit"] {
        let (_directory, harness, mut router) = voice_fixture("idle", "voice context sentinel");
        let mut update = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        if kind == "voice-reply" || kind == "document-reply" {
            queue_voice(&router, &harness, 1);
            update = harness.lock().rich_updates.pop().unwrap();
        }
        if kind == "voice-reply" {
            update.reply_voice = update.voice.take();
            update.document = Some(remote_document("file"));
        } else if kind == "document-reply" {
            update.reply_document = Some(super::super::ReplyDocument {
                document: remote_document("file"),
                caption: Some("document context sentinel".into()),
            });
        } else {
            update.document = Some(remote_document("file"));
            if kind == "resume" {
                prepare_dead_resume(&harness);
            } else {
                update.document.as_mut().unwrap().size =
                    Some(super::super::MAX_DOCUMENT_BYTES as u64);
            }
        }
        let bytes = if kind == "limit" {
            vec![0x9a; super::super::MAX_DOCUMENT_BYTES]
        } else {
            b"exact document".to_vec()
        };
        harness
            .lock()
            .documents
            .insert("file".into(), bytes.clone());
        harness.lock().rich_updates.push(update);
        tick_voice(&mut router).unwrap();
        let calls = mutations(&harness);
        let sent: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name == "send_message")
            .collect();
        assert_eq!(sent.len(), 1, "{kind}");
        let prompt = sent[0].1["text"].as_str().unwrap();
        assert_eq!(fs::read(&document_paths(prompt)[0]).unwrap(), bytes);
        if kind.contains("reply") {
            assert!(prompt.contains("voice context sentinel"));
        }
        if kind == "document-reply" {
            assert!(prompt.contains("document context sentinel"));
        }
        if kind == "resume" {
            assert_eq!(sent[0].1["id"], "resumed");
            assert_eq!(resume_calls(&harness).len(), 1);
        }
    }
}

#[test]
fn dead_photo_keeps_native_bytes_and_literal_caption() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    incoming.text = Some("Explain this photo.".into());
    incoming.photo = Some(super::super::RemotePhoto {
        id: "photo".into(),
        unique_id: "owned-photo".into(),
        size: None,
    });
    {
        let mut h = harness.lock();
        h.photos.insert("photo".into(), image_bytes());
        h.native_images.insert("resumed".into());
        h.rich_updates.push(incoming);
    }
    let _ = router.tick();
    let h = harness.lock();
    let images: Vec<_> = h
        .calls
        .iter()
        .filter(|(name, _)| name == "send_image")
        .collect();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].1["id"], "resumed");
    assert_eq!(images[0].1["text"], "Explain this photo.");
    assert_eq!(
        STANDARD
            .decode(images[0].1["images"][0]["data"].as_str().unwrap())
            .unwrap(),
        image_bytes()
    );
    assert!(!h.calls.iter().any(|(name, _)| name == "interrupt_agent"));
}

#[test]
fn resumed_input_uncertainty_survives_restart_without_resubmission() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    harness.lock().fail_input = true;
    update(&mut router, &harness, 1, "uncertain input", false);
    let _ = router.tick();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Input { sequence: 1 })
    ));
    drop(router);
    harness.lock().fail_input = false;
    let mut router = reopen(&directory, &harness);
    update(&mut router, &harness, 1, "uncertain input", false);
    update(
        &mut router,
        &harness,
        2,
        "cannot bypass uncertain input",
        false,
    );
    let _ = router.tick();
    assert_eq!(resume_calls(&harness).len(), 1);
    assert_eq!(mutations(&harness).len(), 1);
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Input { sequence: 1 })
    ));
}

#[test]
fn dead_input_retirement_requires_exact_proven_exited_process() {
    for exact in [false, true] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        prepare_dead_resume(&harness);
        router.state.offset = Some(3);
        router.state.topics[0].pending = Some(Pending::Input { sequence: 1 });
        if !exact {
            harness.lock().history[0]["process_key"] = json!("different-process");
        }
        let result = router.prompt_target(0, 2, Duration::ZERO, None);
        assert_eq!(result.is_ok(), exact);
        assert_eq!(resume_calls(&harness).len(), usize::from(exact));
        assert_eq!(router.state.topics[0].retired_input.is_some(), exact);
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn resumed_readiness_cancellation_or_identity_race_never_submits() {
    for cancel in [false, true] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        prepare_dead_resume(&harness);
        if cancel {
            harness.lock().stop_on_read = Some(router.stop.clone());
        } else {
            let mut replacement = agent("idle");
            replacement["id"] = json!("other");
            replacement["process_key"] = json!("other-process");
            harness.lock().after_read = Some(vec![replacement]);
        }
        router.state.offset = Some(2);
        assert!(router.prompt_target(0, 1, Duration::ZERO, None).is_err());
        assert!(matches!(
            router.state.topics[0].pending,
            Some(Pending::Resume { .. })
        ));
        assert!(mutations(&harness).is_empty());
    }
}

/// The driver owns this private temporary socket and exactly two synthetic
/// OMP sessions backed by a loopback model. Never point it at a user server.
#[test]
#[ignore = "requires parent-owned real OMP loopback fixtures"]
fn router_resume_owned_control_smoke() {
    let get = |name| std::env::var(name).expect(name);
    let socket = PathBuf::from(get("MUXSCOPE_RESUME_SMOKE_SOCKET"));
    let state_path = PathBuf::from(get("MUXSCOPE_RESUME_SMOKE_STATE"));
    let prompt = get("MUXSCOPE_RESUME_SMOKE_PROMPT");
    let reply = get("MUXSCOPE_RESUME_SMOKE_REPLY");
    let ids: Vec<String> = serde_json::from_str(&get("MUXSCOPE_RESUME_SMOKE_SESSION_IDS")).unwrap();
    let target_id = get("MUXSCOPE_RESUME_SMOKE_TARGET_SESSION_ID");
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert!(ids.contains(&target_id));
    let owned = socket.parent().unwrap().canonicalize().unwrap();
    assert_eq!(owned.parent(), Some(Path::new("/tmp")));
    assert!(
        owned
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("muxscope-message-resume-")
    );
    assert_eq!(state_path.parent().unwrap().canonicalize().unwrap(), owned);
    let metadata = fs::symlink_metadata(&owned).unwrap();
    assert_eq!(metadata.mode() & 0o777, 0o700);
    assert_eq!(metadata.uid(), muxscope_protocol::process::uid());
    let socket_metadata = fs::symlink_metadata(&socket).unwrap();
    assert!(!socket_metadata.file_type().is_symlink());
    assert_eq!(socket_metadata.uid(), metadata.uid());
    assert!(!prompt.is_empty() && !reply.is_empty());
    assert!(
        !state_path.exists(),
        "Smoke needs a fresh owned router checkpoint"
    );
    let backend = lifecycle_smoke::owned_backend();
    let harness = Arc::new(Mutex::new(Harness::default()));
    let make_router = || {
        Router::open(
            state_path.clone(),
            backend.clone(),
            Box::new(FakeTransport(harness.clone())),
            String::new(),
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .unwrap()
    };
    let mut router = make_router();
    let deadline = Instant::now() + Duration::from_secs(60);
    let live = loop {
        let agents = router.discover().unwrap();
        assert!(
            agents.iter().all(|agent| agent.provider == "omp"
                && (agent.session_id.is_empty() || ids.contains(&agent.session_id))),
            "Refusing a socket containing unexpected agents"
        );
        if agents.len() == 2
            && ids.iter().all(|id| {
                agents.iter().any(|agent| {
                    &agent.session_id == id
                        && matches!(agent.state, AgentState::Idle | AgentState::Input)
                })
            })
        {
            break agents;
        }
        assert!(
            Instant::now() < deadline,
            "Owned seeds did not become ready"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    router.tick().unwrap();
    assert_eq!(router.state.topics.len(), 2);
    let target = live
        .iter()
        .find(|agent| agent.session_id == target_id)
        .unwrap();
    let key = target.conversation_key.clone();
    let destination = router
        .state
        .topics
        .iter()
        .find(|topic| topic.conversation_key == key)
        .unwrap()
        .destination
        .clone()
        .unwrap();
    let cursor = router
        .state
        .topics
        .iter()
        .find(|topic| topic.conversation_key == key)
        .unwrap()
        .cursor
        .clone();
    router.call("list_history", json!({})).unwrap();
    println!("RESUME_SMOKE_BOUND_TWO");
    for agent in &live {
        let receipt = router.call("close_agent", json!({"id":agent.id})).unwrap();
        assert_eq!(receipt["terminated"], true);
    }
    assert!(router.discover().unwrap().is_empty());
    router.call("list_history", json!({})).unwrap();
    if get("MUXSCOPE_RESUME_SMOKE_REBOOT") == "1" {
        // The plugin has no tmux access; the driver restarts the owned server.
        fs::write(owned.join("kill-tmux-server"), "now").unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !owned.join("tmux-server-killed").exists() {
            assert!(
                Instant::now() < deadline,
                "Owned tmux server did not shut down"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    drop(router);
    let mut router = make_router();
    router.tick().unwrap();
    assert!(router.discover().unwrap().is_empty());
    for (index, command) in ["/help", "/agents", "/read", "/status"].iter().enumerate() {
        harness.lock().updates.push((
            index as i64 + 1,
            (*command).into(),
            destination.clone(),
            true,
        ));
        let _ = router.tick();
        assert!(router.discover().unwrap().is_empty());
    }
    println!("RESUME_SMOKE_NO_EAGER_RESTORE");
    assert_eq!(
        router
            .state
            .topics
            .iter()
            .find(|topic| topic.conversation_key == key)
            .unwrap()
            .cursor,
        cursor
    );
    harness.lock().sent.clear();
    harness
        .lock()
        .updates
        .push((10, prompt.clone(), destination.clone(), true));
    router.tick().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let agents = router.discover().unwrap();
        assert_eq!(
            agents.len(),
            1,
            "Only the requested conversation may resume"
        );
        assert_eq!(agents[0].session_id, target_id);
        router.tick().unwrap();
        if harness.lock().sent.iter().any(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains(&reply))
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Synthetic final reply was not rendered"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let topic = router
        .state
        .topics
        .iter()
        .find(|topic| topic.conversation_key == key)
        .unwrap();
    assert_eq!(topic.destination.as_ref(), Some(&destination));
    assert!(topic.pending.is_none());
    assert!(router.state.offset.is_some_and(|offset| offset > 10));
    assert!(!fs::read_to_string(&state_path).unwrap().contains(&prompt));
    println!("RESUME_SMOKE_SELECTED_ONLY_PROMPT_AND_FINAL");
    let queued = "Owned Telegram queued follow-up.";
    harness.lock().updates.push((
        11,
        "Start the owned Telegram queue response.".into(),
        destination.clone(),
        true,
    ));
    router.tick().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !owned.join("queue-held").exists() {
        assert!(
            Instant::now() < deadline,
            "Owned queue response did not start"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    harness
        .lock()
        .updates
        .push((12, format!("/queue {queued}"), destination.clone(), true));
    router.tick().unwrap();
    loop {
        let agent = router.target(&key, false).unwrap();
        if router.read_snapshot(&agent).unwrap().contains(queued) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Native OMP queue was not displayed"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    fs::write(owned.join("queue-release"), "ready").unwrap();
    loop {
        router.tick().unwrap();
        if harness.lock().sent.iter().any(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains("OWNED_RESUME_CONFIRMED_5"))
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Queued final reply was not delivered"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!fs::read_to_string(&state_path).unwrap().contains(queued));
    println!("QUEUE_SMOKE_NATIVE_FOLLOW_UP_AND_FINAL");
    let tracked_before = harness.lock().tracked.len();
    harness.lock().updates.push((
        13,
        "Run the owned commentary fixture.".into(),
        destination.clone(),
        true,
    ));
    router.tick().unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    while !owned.join("progress-held").exists() {
        router.tick().unwrap();
        assert!(
            Instant::now() < deadline,
            "Commentary fixture did not start"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), tracked_before);
    fs::write(owned.join("progress-start"), "ready").unwrap();
    loop {
        router.tick().unwrap();
        if harness
            .lock()
            .sent
            .iter()
            .any(|message| message["text"] == "> Owned reasoning 6.\n\nOwned commentary 6.")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "First commentary was not delivered"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(harness.lock().tracked.len(), tracked_before + 1);
    let receipt = harness.lock().tracked.last().unwrap().clone();
    fs::write(owned.join("progress-release-1"), "ready").unwrap();
    loop {
        router.tick().unwrap();
        if harness.lock().edits.iter().any(|(target, id, message)| {
                target == &receipt.0
                    && id == &receipt.1
                    && message["text"] == "> Owned reasoning 6.\n\nOwned commentary 6.\n\n> Owned reasoning 7.\n\nOwned commentary 7."
            }) {
                break;
            }
        assert!(
            Instant::now() < deadline,
            "Second commentary did not edit the receipt"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    harness.lock().updates.push((
        14,
        "Owned Telegram running steer.".into(),
        destination.clone(),
        true,
    ));
    router.tick().unwrap();
    fs::write(owned.join("progress-release-2"), "ready").unwrap();
    loop {
        router.tick().unwrap();
        if harness
            .lock()
            .sent
            .iter()
            .any(|message| message["text"] == "> Owned reasoning 9.\n\nOwned commentary 9.")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Running steer did not create a fresh response bubble"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(harness.lock().tracked.len(), tracked_before + 2);
    let steered_receipt = harness.lock().tracked.last().unwrap().clone();
    assert_eq!(steered_receipt.0, receipt.0);
    assert_ne!(steered_receipt.1, receipt.1);
    fs::write(owned.join("steer-release-1"), "ready").unwrap();
    loop {
        router.tick().unwrap();
        if harness.lock().edits.iter().any(|(target, id, message)| {
                target == &steered_receipt.0
                    && id == &steered_receipt.1
                    && message["text"] == "> Owned reasoning 9.\n\nOwned commentary 9.\n\n> Owned reasoning 10.\n\nOwned commentary 10."
            }) {
                break;
            }
        assert!(
            Instant::now() < deadline,
            "Steering continuation did not edit its new receipt"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    fs::write(owned.join("steer-release-2"), "ready").unwrap();
    loop {
        router.tick().unwrap();
        let finished = {
            let h = harness.lock();
            h.sent.iter().any(|message| {
                message["text"] == "OWNED_RESUME_CONFIRMED_11" && message["markdown"] == true
            }) && h.edits.iter().any(|(target, id, message)| {
                target == &steered_receipt.0
                    && id == &steered_receipt.1
                    && message["text"]
                        .as_str()
                        .unwrap()
                        .contains("Owned final reasoning 11.")
            })
        };
        if finished {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Final reasoning edit and separate answer were not both delivered"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(harness.lock().tracked.len(), tracked_before + 2);
    assert!(harness.lock().edits.iter().any(|(target, id, message)| {
            target == &steered_receipt.0
                && id == &steered_receipt.1
                && message["text"] == "> Owned reasoning 9.\n\nOwned commentary 9.\n\n> Owned reasoning 10.\n\nOwned commentary 10.\n\n> Owned final reasoning 11."
        }));
    assert!(harness.lock().edits.iter().all(|(_, _, message)| {
        !message["text"]
            .as_str()
            .unwrap()
            .contains("OWNED_RESUME_CONFIRMED_11")
    }));
    println!("PROGRESS_SMOKE_LAZY_CREATE_EDIT_AND_SEPARATE_FINAL");
    println!("STEERING_SMOKE_NEW_RECEIPT_EDIT_AND_SEPARATE_FINAL");
    if std::env::var("MUXSCOPE_MASTER_START_SMOKE").as_deref() == Ok("1") {
        router.master_project = "muxscope-owned-master".into();
        router.configure_master_start(true);
        let prior = router.discover().unwrap();
        harness
            .lock()
            .updates
            .push((20, "/status".into(), super::tests::destination(None), true));
        router.tick().unwrap();
        assert!(
            router
                .discover()
                .unwrap()
                .iter()
                .all(|agent| agent.project != router.master_project)
        );
        let mut master_process = None;
        for (sequence, prompt, answer) in [
            (
                21,
                "Owned General Master startup prompt.",
                "OWNED_RESUME_CONFIRMED_13",
            ),
            (
                22,
                "Owned General Master reused prompt.",
                "OWNED_RESUME_CONFIRMED_14",
            ),
        ] {
            harness.lock().updates.push((
                sequence,
                prompt.into(),
                super::tests::destination(None),
                true,
            ));
            router.tick().unwrap();
            if sequence == 21 {
                let deadline = Instant::now() + Duration::from_secs(30);
                loop {
                    router.tick().unwrap();
                    if harness.lock().sent.iter().any(|message| {
                        message["text"] == "> Owned reasoning 12.\n\nOwned commentary 12."
                    }) {
                        break;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "First Master commentary was lost"
                    );
                    std::thread::sleep(Duration::from_millis(100));
                }
                fs::write(owned.join("master-progress-release"), "ready").unwrap();
            }
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                router.tick().unwrap();
                if harness
                    .lock()
                    .sent
                    .iter()
                    .any(|message| message["text"] == answer)
                {
                    break;
                }
                assert!(Instant::now() < deadline, "Master final was not delivered");
                std::thread::sleep(Duration::from_millis(100));
            }
            let agents = router.discover().unwrap();
            let master = router.master(&agents).unwrap();
            assert_eq!(master.cwd, owned.join("master-project"));
            if let Some(process) = &master_process {
                assert_eq!(&master.process_key, process);
            } else {
                master_process = Some(master.process_key.clone());
            }
            assert!(prior.iter().all(|old| {
                agents
                    .iter()
                    .any(|live| live.process_key == old.process_key)
            }));
            assert!(
                prior
                    .iter()
                    .all(|old| old.server_key != master.server_key || old.pane != master.pane)
            );
            assert!(!fs::read_to_string(&state_path).unwrap().contains(prompt));
        }
        println!("MASTER_START_SMOKE_NEW_AND_REUSED");
    }
}

#[test]
fn resumed_prompt_waits_for_readiness_before_original_submission() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    {
        let mut h = harness.lock();
        let ready = h.resumed_agents.clone().unwrap();
        h.resumed_agents.as_mut().unwrap()[0]["state"] = json!("unknown");
        h.after_read = Some(ready);
    }
    update(&mut router, &harness, 1, "one prompt after startup", false);
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness).len(), 1);
    assert_eq!(
        mutations(&harness),
        vec![(
            "send_message".into(),
            json!({"id":"resumed","text":"one prompt after startup"})
        )]
    );
}
fn master_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture("idle");
    let mut ready = agent("idle");
    ready["tmux_session_id"] = json!("$1");
    ready["window"] = json!("@1");
    ready["pane"] = json!("%1");
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.started_agents = Some(vec![ready]);
        h.master_start_state = Some(directory.path().join("state.json"));
    }
    router.master_project = "project".into();
    router.configure_master_start(true);
    (directory, harness, router)
}

fn master_launch_count(harness: &Arc<Mutex<Harness>>) -> usize {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "start_master")
        .count()
}

/// Review (voice, third pass): in the root chat with `master_start` set, a
/// Retry whose Master has ended must start no Master, and send nothing.
#[test]
fn review_root_retry_with_no_live_master_starts_nothing() {
    let (_directory, harness, mut router) = master_fixture();
    {
        // A live Master already; startup checks belong to other tests.
        let mut h = harness.lock();
        h.master_start_state = None;
        h.agents = h.started_agents.take().unwrap();
        h.telegram = true;
        h.fail_transcription = true;
        h.voices.insert(
            "private-voice-file".into(),
            STANDARD
                .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
                .unwrap(),
        );
    }
    router.transcriber = Some(Arc::new(FakeTranscriber {
        harness: harness.clone(),
        text: "heard on retry".into(),
    }));
    router.tick().unwrap();
    let mut incoming = rich_update(1, destination(None));
    incoming.voice = Some(super::super::RemoteVoice {
        id: "private-voice-file".into(),
        unique_id: "private-voice-identity".into(),
        size: None,
        duration: 1,
    });
    harness.lock().rich_updates.push(incoming);
    tick_voice(&mut router).unwrap();
    assert!(mutations(&harness).is_empty());
    let token = retry_button(&harness).expect("a Retry button in the root chat");
    // The Master ends; a fresh one could be started from the root chat.
    {
        let mut h = harness.lock();
        h.fail_transcription = false;
        let master = h.agents.remove(0);
        h.started_agents = Some(vec![master]);
    }
    let _ = router.tick();
    click(&harness, 2, destination(None), &token);
    let _ = tick_voice(&mut router);
    assert_eq!(
        master_launch_count(&harness),
        0,
        "the Retry started a Master"
    );
    assert!(mutations(&harness).is_empty(), "{:?}", mutations(&harness));
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("has been replaced or has ended")),
        "{:#?}",
        sent_texts(&harness)
    );
}

#[test]
fn root_master_start_submits_original_once_and_reuses_live_process() {
    let (directory, harness, mut router) = master_fixture();
    let ready = harness.lock().started_agents.clone().unwrap();
    harness.lock().started_agents.as_mut().unwrap()[0]["state"] = json!("unknown");
    harness.lock().after_read = Some(ready);
    update(&mut router, &harness, 1, "original root prompt", true);
    router.tick().unwrap();
    assert_eq!(master_launch_count(&harness), 1);
    assert_eq!(
        mutations(&harness),
        vec![(
            "send_message".into(),
            json!({"id":"live-a","text":"original root prompt"})
        )]
    );
    assert_eq!(router.state.topics.len(), 1);
    assert!(router.state.topics[0].session_known);
    assert!(
        !fs::read_to_string(directory.path().join("state.json"))
            .unwrap()
            .contains("original root prompt")
    );
    update(&mut router, &harness, 2, "new root prompt", true);
    router.tick().unwrap();
    assert_eq!(master_launch_count(&harness), 1);
    assert_eq!(
        mutations(&harness),
        vec![
            (
                "send_message".into(),
                json!({"id":"live-a","text":"original root prompt"})
            ),
            (
                "send_message".into(),
                json!({"id":"live-a","text":"new root prompt"})
            ),
        ]
    );
}

#[test]
fn root_master_start_retains_process_only_provider_identity() {
    let (_directory, harness, mut router) = master_fixture();
    {
        let mut h = harness.lock();
        let ready = &mut h.started_agents.as_mut().unwrap()[0];
        ready["provider"] = json!("aider");
        ready["session_id"] = json!("");
        ready["conversation_key"] = ready["process_key"].clone();
    }
    update(&mut router, &harness, 1, "process-only Master prompt", true);
    router.tick().unwrap();
    assert_eq!(master_launch_count(&harness), 1);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(router.state.topics.len(), 1);
    let topic = &router.state.topics[0];
    assert_eq!(topic.provider, "aider");
    assert_eq!(topic.conversation_key, topic.process_key);
    assert!(!topic.session_known);
    assert!(topic.pending.is_none());
}

#[test]
fn root_master_start_rejects_ambiguity_and_wrong_pane() {
    for problem in [
        "ambiguous_before",
        "ambiguous_after",
        "wrong_pane",
        "wrong_server",
        "server_race",
        "identity_race",
    ] {
        let (_directory, harness, mut router) = master_fixture();
        {
            let mut h = harness.lock();
            let ready = h.started_agents.clone().unwrap();
            match problem {
                "ambiguous_before" => h.agents = vec![ready[0].clone(), ready[0].clone()],
                "ambiguous_after" => h.started_agents.as_mut().unwrap().push(ready[0].clone()),
                "wrong_pane" => h.started_agents.as_mut().unwrap()[0]["pane"] = json!("%9"),
                "wrong_server" => {
                    h.started_agents.as_mut().unwrap()[0]["server_key"] = json!("different-server")
                }
                "server_race" => {
                    let mut changed = ready;
                    changed[0]["server_key"] = json!("different-server");
                    h.after_read = Some(changed);
                }
                _ => {
                    let mut changed = ready;
                    changed[0]["process_key"] = json!("replacement");
                    h.after_read = Some(changed);
                }
            }
        }
        update(&mut router, &harness, 1, "must not reach any agent", true);
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{problem}");
        assert_eq!(
            master_launch_count(&harness),
            usize::from(problem != "ambiguous_before")
        );
        assert!(
            harness
                .lock()
                .calls
                .iter()
                .all(|(name, _)| name != "confirm_master_start")
        );
    }
}

#[test]
fn root_master_start_requires_ordinary_valid_authorized_prompt() {
    for text in [
        "/status",
        "/read",
        "/help",
        "/agents",
        "/stop",
        "/queue hello",
        "/unknown",
        "",
        "  ",
        "bad\u{0000}text",
        &"x".repeat(65537),
    ] {
        let (_directory, harness, mut router) = master_fixture();
        update(&mut router, &harness, 1, text, true);
        let _ = router.tick();
        assert_eq!(master_launch_count(&harness), 0);
        assert!(mutations(&harness).is_empty());
    }
    for kind in ["unauthorized", "reply", "callback", "disabled"] {
        let (_directory, harness, mut router) = master_fixture();
        let mut incoming = rich_update(1, destination(None));
        incoming.text = Some("not a startup prompt".into());
        match kind {
            "unauthorized" => incoming.authorized = false,
            "reply" => incoming.reply_to = Some("question-message".into()),
            "callback" => {
                incoming.callback = Some(super::super::Callback {
                    id: "question-callback".into(),
                    data: "q:answer".into(),
                    message_id: "question".into(),
                })
            }
            _ => router.configure_master_start(false),
        }
        harness.lock().rich_updates.push(incoming);
        let _ = router.tick();
        assert_eq!(master_launch_count(&harness), 0, "{kind}");
        assert!(mutations(&harness).is_empty());
    }
}

#[test]
fn root_master_failed_start_consumes_prompt_across_restart_but_allows_new_live_input() {
    for blocked in [
        "timeout",
        "unknown_session",
        "unready",
        "approval",
        "question",
        "read_approval",
        "read_question",
        "uncertain",
    ] {
        let (directory, harness, mut router) = master_fixture();
        let ready = harness.lock().started_agents.clone().unwrap();
        {
            let mut h = harness.lock();
            match blocked {
                "timeout" => {
                    h.started_agents = None;
                    router.master_start_timeout = Duration::ZERO;
                }
                "unknown_session" => {
                    let agent = &mut h.started_agents.as_mut().unwrap()[0];
                    agent["session_id"] = json!("");
                    agent["conversation_key"] = agent["process_key"].clone();
                    router.master_start_timeout = Duration::ZERO;
                }
                "unready" => {
                    h.readiness_block = Some("unavailable".into());
                    router.master_start_timeout = Duration::ZERO;
                }
                "approval" => h.started_agents.as_mut().unwrap()[0]["state"] = json!("approval"),
                "question" => {
                    h.started_agents.as_mut().unwrap()[0]["question_pending"] = json!(true)
                }
                "read_approval" => h.readiness_block = Some("approval".into()),
                "read_question" => h.readiness_block = Some("question_pending".into()),
                _ => h.fail_master_start = true,
            }
        }
        update(&mut router, &harness, 1, "never replay this", true);
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{blocked}");
        assert_eq!(master_launch_count(&harness), 1);
        let config = router.master_start;
        drop(router);
        {
            let mut h = harness.lock();
            h.agents = ready;
            h.readiness_block = None;
            h.fail_master_start = false;
        }
        let mut router = open(
            directory.path().join("state.json"),
            harness.clone(),
            "project",
            Arc::new(AtomicBool::new(false)),
        );
        router.configure_master_start(config);
        let _ = router.tick();
        assert!(mutations(&harness).is_empty());
        update(&mut router, &harness, 2, "independent new prompt", true);
        router.tick().unwrap();
        assert_eq!(master_launch_count(&harness), 1);
        assert_eq!(
            mutations(&harness),
            vec![(
                "send_message".into(),
                json!({"id":"live-a","text":"independent new prompt"})
            )]
        );
        assert!(
            !fs::read_to_string(directory.path().join("state.json"))
                .unwrap()
                .contains("never replay this")
        );
    }
}

#[test]
fn root_master_interrupted_wait_never_replays_claim_on_restart() {
    let (directory, harness, mut router) = master_fixture();
    let config = router.master_start;
    harness.lock().stop_on_read = Some(router.stop.clone());
    update(
        &mut router,
        &harness,
        1,
        "interrupted original prompt",
        true,
    );
    assert!(router.tick().is_err());
    assert!(mutations(&harness).is_empty());
    assert!(router.state.update.is_some());
    drop(router);
    harness.lock().stop_on_read = None;
    let mut router = open(
        directory.path().join("state.json"),
        harness.clone(),
        "project",
        Arc::new(AtomicBool::new(false)),
    );
    router.configure_master_start(config);
    let _ = router.tick();
    assert!(router.state.update.is_none());
    assert!(mutations(&harness).is_empty());
    assert_eq!(master_launch_count(&harness), 1);
    update(&mut router, &harness, 2, "fresh after interruption", true);
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness),
        vec![(
            "send_message".into(),
            json!({"id":"live-a","text":"fresh after interruption"})
        )]
    );
    assert_eq!(master_launch_count(&harness), 1);
}

fn session_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    let backend = std::mem::replace(
        &mut router.control,
        Backend::script(|_, _| bail!("backend replaced")),
    );
    let shared = harness.clone();
    let cwd = directory.path().to_owned();
    let state_path = cwd.join("state.json");
    router.control = Backend::script(move |name, args| match name {
        "list_tmux_sessions" if shared.lock().fail_list_sessions => bail!("No host runs"),
        "list_tmux_sessions" => Ok(json!({"sessions":[{
            "id":"exact-local-handle","tmux_session_name":"existing","cwd":cwd,
            "tmux_session_id":"$7","attached_clients":0
        }]})),
        "create_agent" => {
            let state: Value = serde_json::from_slice(&fs::read(&state_path)?)?;
            let launch = state["session_launches"]
                .as_array()
                .unwrap()
                .last()
                .unwrap();
            assert!(launch["placement"].is_null());
            assert_eq!(launch["profile"]["name"], args["session_profile"]["name"]);
            let provider = args["provider"].clone();
            let mut h = shared.lock();
            h.calls.push((name.into(), args));
            ensure!(!h.fail_master_start, "lost launch receipt");
            Ok(
                json!({"target":"$7:@9.%12","tmux_session_id":"$7","window":"@9","pane":"%12","provider":provider,"launch_token":"launch-exact","server_key":"server-exact"}),
            )
        }
        "bind_session_profile" => {
            assert_eq!(args["expected_launch_token"], "launch-exact");
            assert_eq!(args["expected_server_key"], "server-exact");
            shared.lock().calls.push((name.into(), args.clone()));
            Ok(json!({"bound":true,"id":args["id"]}))
        }
        _ => backend.call(name, args),
    });
    (directory, harness, router)
}

fn wizard_click(harness: &Arc<Mutex<Harness>>, destination: Destination, label: &str) -> Incoming {
    let h = harness.lock();
    let data = h
        .sent
        .iter()
        .rev()
        .filter_map(|message| message["reply_markup"]["inline_keyboard"].as_array())
        .flat_map(|rows| rows.iter())
        .filter_map(Value::as_array)
        .flatten()
        .find(|button| button["text"] == label)
        .unwrap()["callback_data"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut update = rich_update(1, destination);
    update.callback = Some(super::super::Callback {
        id: "wizard-click".into(),
        data,
        message_id: h.tracked.last().unwrap().1.clone(),
    });
    update
}

fn wizard_begin(router: &mut Router, destination: Destination) {
    let mut update = rich_update(1, destination);
    update.text = Some("/session".into());
    router.handle(&update).unwrap();
}

#[test]
fn session_wizard_offers_the_workers_providers_and_binds_one_without_profiles() {
    let (directory, harness, mut router) = session_fixture();
    harness.lock().history = vec![json!({"project":"history-project","cwd":directory.path()})];
    router.configure_launch_providers(vec![Provider::Omp, Provider::Codex, Provider::Claude]);
    router.configure_default_provider(Provider::Codex);
    // No terminal host runs: the history's projects are offered alone.
    harness.lock().fail_list_sessions = true;
    let destination = destination(Some("fresh-topic"));
    let mut first = rich_update(1, destination.clone());
    first.text = Some("first prompt".into());
    router.handle(&first).unwrap();
    router
        .handle(&wizard_click(
            &harness,
            destination.clone(),
            "history-project",
        ))
        .unwrap();
    {
        let h = harness.lock();
        let labels: Vec<_> = h.sent.last().unwrap()["reply_markup"]["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row.as_array().unwrap())
            .map(|button| button["text"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(labels[..3], ["Codex", "OMP", "Claude"]);
    }
    // Codex has no session profiles: straight to confirmation.
    for label in ["Codex", "Start"] {
        router
            .handle(&wizard_click(&harness, destination.clone(), label))
            .unwrap();
    }
    let created = harness
        .lock()
        .calls
        .iter()
        .find(|(name, _)| name == "create_agent")
        .unwrap()
        .1
        .clone();
    assert_eq!(created["provider"], "codex");
    assert!(created.get("session_profile").is_none());
    assert!(created.get("placement").is_none());
    let mut observed = agent("idle");
    for (key, value) in [
        ("id", "codex-agent"),
        ("provider", "codex"),
        ("process_key", "codex-process"),
        ("conversation_key", "codex-conversation"),
        ("tmux_session_id", "$7"),
        ("window", "@9"),
        ("pane", "%12"),
        ("server_key", "server-exact"),
    ] {
        observed[key] = json!(value);
    }
    // Another provider in that pane is never bound.
    let mut other = observed.clone();
    other["provider"] = json!("omp");
    other["id"] = json!("omp-agent");
    other["process_key"] = json!("omp-process");
    other["conversation_key"] = json!("omp-conversation");
    harness.lock().agents = vec![other];
    router.tick().unwrap();
    assert!(router.state.session_launches[0].completed.is_none());
    harness.lock().agents = vec![observed];
    if let Err(error) = router.tick() {
        panic!("{error:#}");
    }
    assert_eq!(
        router.state.session_launches[0].completed.as_deref(),
        Some("codex-conversation")
    );
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .all(|(name, _)| name != "bind_session_profile")
    );
    router
        .handle(&wizard_click(&harness, destination, "Yes"))
        .unwrap();
    assert_eq!(
        mutations(&harness),
        vec![(
            "send_message".into(),
            json!({"id":"codex-agent","text":"first prompt"})
        )]
    );
}

#[test]
fn session_picker_excludes_only_the_configured_master_project() {
    for (master, offered) in [("", true), ("exist", true), ("existing", false)] {
        let (_directory, harness, mut router) = session_fixture();
        router.master_project = master.into();
        wizard_begin(&mut router, destination(Some("new-chat")));
        let harness = harness.lock();
        let menu = harness.sent.last().unwrap();
        let buttons = menu["reply_markup"]["inline_keyboard"].as_array().unwrap();
        assert_eq!(
            buttons
                .iter()
                .flat_map(|row| row.as_array().unwrap())
                .any(|button| button["text"] == "existing"),
            offered
        );
        assert!(harness.calls.iter().all(|(name, _)| name != "create_agent"));
    }
}

#[test]
fn idle_session_menu_cancels_without_input_even_when_discovery_or_display_fails() {
    for fail_edit in [false, true] {
        let (_directory, harness, mut router) = session_fixture();
        let dest = destination(Some("idle-menu"));
        let mut message = rich_update(1, dest.clone());
        message.text = Some("held prompt".into());
        router.handle(&message).unwrap();
        let old_cancel = wizard_click(&harness, dest.clone(), "Cancel");
        let nearly_expired = Instant::now() + Duration::from_secs(1);
        router.session_wizard.as_mut().unwrap().expires = nearly_expired;
        router
            .handle(&wizard_click(&harness, dest.clone(), "existing"))
            .unwrap();
        let renewed = router.session_wizard.as_ref().unwrap().expires;
        assert!(renewed > nearly_expired);
        router.handle(&old_cancel).unwrap();
        assert_eq!(router.session_wizard.as_ref().unwrap().expires, renewed);
        let menu_id = wizard_click(&harness, dest.clone(), "Cancel")
            .callback
            .unwrap()
            .message_id;
        router.session_wizard.as_mut().unwrap().expires = Instant::now();
        harness.lock().fail_discovery = true;
        harness.lock().fail_edit = fail_edit;
        assert!(router.tick().is_err());
        assert!(router.state.session_draft.is_none());
        assert!(router.session_wizard.is_none());
        assert!(router.initial_sessions.is_empty());
        assert_eq!(harness.lock().cleared_keyboards, [(dest.clone(), menu_id)]);
        let _ = router.tick();
        assert_eq!(harness.lock().cleared_keyboards.len(), 1);
        harness.lock().fail_discovery = false;
        harness.lock().fail_edit = false;
        message.sequence = 2;
        router.handle(&message).unwrap();
        assert_eq!(router.state.session_draft.as_ref(), Some(&dest));
        assert!(mutations(&harness).is_empty());
        assert!(
            !harness
                .lock()
                .calls
                .iter()
                .any(|(name, _)| name == "create_agent")
        );
    }
}

fn auto_session_launch(router: &mut Router, harness: &Arc<Mutex<Harness>>, starter: &Incoming) {
    router.handle(starter).unwrap();
    assert!(mutations(harness).is_empty());
    for label in ["existing", "OMP", "Existing environment", "Start"] {
        router
            .handle(&wizard_click(harness, starter.destination.clone(), label))
            .unwrap();
    }
    let mut observed = agent("idle");
    observed["id"] = json!("auto-agent");
    observed["process_key"] = json!("auto-process");
    observed["conversation_key"] = json!("auto-conversation");
    observed["tmux_session_id"] = json!("$7");
    observed["window"] = json!("@9");
    observed["pane"] = json!("%12");
    observed["launch_token"] = json!("launch-exact");
    observed["server_key"] = json!("server-exact");
    harness.lock().agents = vec![observed];
}

fn auto_session_ready(router: &mut Router, harness: &Arc<Mutex<Harness>>, starter: &Incoming) {
    auto_session_launch(router, harness, starter);
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 0);
    let topic = router
        .state
        .topics
        .iter()
        .find(|topic| topic.conversation_key == "auto-conversation")
        .unwrap();
    assert_eq!(topic.destination.as_ref(), Some(&starter.destination));
    assert!(topic.pending.is_none());
    assert!(mutations(harness).is_empty());
}

#[test]
fn auto_session_yes_submits_literal_starter_once_and_no_allows_future_prompts() {
    for (prompt, answer, thread) in [
        ("/delete", "Yes", Some("fresh-topic")),
        ("/stop", "Yes", Some("fresh-topic")),
        ("/new", "Yes", Some("fresh-topic")),
        ("private starter", "No", Some("fresh-topic")),
        ("private root starter", "No", None),
    ] {
        let (directory, harness, mut router) = session_fixture();
        let dest = destination(thread);
        let mut starter = rich_update(1, dest.clone());
        starter.text = Some(prompt.into());
        auto_session_ready(&mut router, &harness, &starter);
        let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!state.contains(prompt));
        let click = wizard_click(&harness, dest.clone(), answer);
        router.handle(&click).unwrap();
        router.handle(&click).unwrap();
        if answer == "Yes" {
            assert_eq!(
                mutations(&harness),
                vec![(
                    "send_message".into(),
                    json!({"id":"auto-agent","text":prompt})
                )]
            );
        } else {
            assert!(mutations(&harness).is_empty());
            starter.sequence = 2;
            starter.text = Some("fresh subsequent prompt".into());
            router.handle(&starter).unwrap();
            assert_eq!(
                mutations(&harness),
                vec![(
                    "send_message".into(),
                    json!({"id":"auto-agent","text":"fresh subsequent prompt"})
                )]
            );
        }
        assert!(router.state.session_draft.is_none());
    }
}

#[test]
fn auto_session_confirms_voice_and_voice_reply_once_without_losing_audio() {
    for reply in [false, true] {
        let (directory, harness, mut router) = session_fixture();
        harness.lock().voices.insert(
            "private-voice-file".into(),
            STANDARD
                .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
                .unwrap(),
        );
        router.transcriber = Some(Arc::new(FakeTranscriber {
            harness: harness.clone(),
            text: "owned initial voice transcription".into(),
        }));
        let mut starter = rich_update(1, destination(Some("fresh-topic")));
        let voice = super::super::RemoteVoice {
            id: "private-voice-file".into(),
            unique_id: "private-voice-identity".into(),
            size: None,
            duration: 1,
        };
        if reply {
            starter.reply_voice = Some(voice);
            starter.text = Some(".".into());
        } else {
            starter.voice = Some(voice);
        }
        auto_session_ready(&mut router, &harness, &starter);
        let click = wizard_click(&harness, starter.destination.clone(), "Yes");
        router.handle(&click).unwrap();
        settle_voice(&mut router).unwrap();
        router.handle(&click).unwrap();
        let sent = mutations(&harness);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["id"], "auto-agent");
        let prompt = sent[0].1["text"].as_str().unwrap();
        assert!(prompt.contains("owned initial voice transcription"));
        if reply {
            assert!(prompt.contains("Current message:\n."));
        } else {
            assert_eq!(prompt, "owned initial voice transcription");
        }
        assert!(
            !fs::read_to_string(directory.path().join("state.json"))
                .unwrap()
                .contains("owned initial voice transcription")
        );
    }
}

#[test]
fn auto_session_confirmation_guards_owner_destination_receipt_and_process() {
    for boundary in [
        "owner",
        "thread",
        "receipt",
        "process",
        "conversation",
        "missing",
        "approval",
        "question",
    ] {
        let (_directory, harness, mut router) = session_fixture();
        let mut starter = rich_update(1, destination(Some("fresh-topic")));
        starter.text = Some("private original".into());
        auto_session_ready(&mut router, &harness, &starter);
        let valid = wizard_click(&harness, starter.destination.clone(), "Yes");
        let mut click = valid.clone();
        match boundary {
            "owner" => click.authorized = false,
            "thread" => click.destination.thread = Some("other".into()),
            "receipt" => click.callback.as_mut().unwrap().message_id = "other".into(),
            "process" => harness.lock().agents[0]["process_key"] = json!("replacement"),
            "conversation" => harness.lock().agents[0]["conversation_key"] = json!("replacement"),
            "missing" => harness.lock().agents.clear(),
            "approval" => harness.lock().agents[0]["state"] = json!("approval"),
            "question" => harness.lock().agents[0]["question_pending"] = json!(true),
            _ => unreachable!(),
        }
        let _ = router.handle(&click);
        assert!(mutations(&harness).is_empty(), "{boundary}");
        if matches!(boundary, "owner" | "thread" | "receipt") {
            router.handle(&valid).unwrap();
            assert_eq!(
                mutations(&harness),
                vec![(
                    "send_message".into(),
                    json!({"id":"auto-agent","text":"private original"})
                )]
            );
        }
    }
}

#[test]
fn auto_session_restart_and_uncertain_submission_never_replay() {
    for boundary in ["restart", "uncertain-input", "rejected-input", "expired"] {
        let (directory, harness, mut router) = session_fixture();
        let mut starter = rich_update(1, destination(Some("fresh-topic")));
        starter.text = Some("private unreplayable original".into());
        auto_session_ready(&mut router, &harness, &starter);
        let click = wizard_click(&harness, starter.destination.clone(), "Yes");
        if boundary == "expired" {
            router.initial_sessions[0].expires = Instant::now();
        }
        if boundary != "restart" {
            harness.lock().fail_input = boundary == "uncertain-input";
            harness.lock().reject_input = boundary == "rejected-input";
            let _ = router.handle(&click);
        }
        if boundary == "expired" {
            assert!(mutations(&harness).is_empty());
            starter.sequence = 2;
            starter.text = Some("new prompt after expiry".into());
            router.handle(&starter).unwrap();
            assert_eq!(
                mutations(&harness),
                vec![(
                    "send_message".into(),
                    json!({"id":"auto-agent","text":"new prompt after expiry"})
                )]
            );
        }
        let before = mutations(&harness);
        drop(router);
        let mut router = reopen(&directory, &harness);
        router.handle(&click).unwrap();
        assert_eq!(mutations(&harness), before);
        assert!(
            !fs::read_to_string(directory.path().join("state.json"))
                .unwrap()
                .contains("private unreplayable original")
        );
    }
}

#[test]
fn auto_session_preserves_configured_master_root_and_tombstones() {
    let (_directory, harness, mut router) = session_fixture();
    router.master_project = "project".into();
    router.tick().unwrap();
    let mut root = rich_update(1, destination(None));
    root.text = Some("master prompt".into());
    router.handle(&root).unwrap();
    assert!(router.session_wizard.is_none());
    assert_eq!(
        mutations(&harness),
        vec![(
            "send_message".into(),
            json!({"id":"live-a","text":"master prompt"})
        )]
    );
    let mut deleted = rich_update(2, router.state.topics[0].destination.clone().unwrap());
    deleted.text = Some("do not resurrect".into());
    router.state.topics[0].deleted = true;
    router.handle(&deleted).unwrap();
    assert!(router.session_wizard.is_none());
    assert_eq!(mutations(&harness).len(), 1);
    let mut callback = rich_update(3, destination(Some("never-bound")));
    callback.callback = Some(super::super::Callback {
        id: "provider".into(),
        data: "q:stale".into(),
        message_id: "stale".into(),
    });
    let _ = router.handle(&callback);
    assert!(router.session_wizard.is_none());
    assert_eq!(mutations(&harness).len(), 1);
}

#[test]
fn auto_session_lost_confirmation_receipt_and_lost_original_fail_closed() {
    for boundary in ["lost-receipt", "lost-original"] {
        let (directory, harness, mut router) = session_fixture();
        let mut starter = rich_update(1, destination(Some("fresh-topic")));
        starter.text = Some("private retained original".into());
        auto_session_launch(&mut router, &harness, &starter);
        if boundary == "lost-receipt" {
            let next = harness.lock().send_attempts + 1;
            harness.lock().fail_send_at = Some(next);
            assert!(router.tick().is_err());
            assert!(router.notice_pending(&starter.destination));
            harness.lock().fail_send_at = None;
            let attempts = harness.lock().send_attempts;
            let _ = router.tick();
            assert_eq!(harness.lock().send_attempts, attempts);
        } else {
            // Model restart loss without replacing the synthetic launch backend.
            router.initial_sessions.clear();
            router.tick().unwrap();
            assert!(harness.lock().sent.iter().any(|message| {
                message["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("lost on restart"))
            }));
            starter.sequence = 2;
            starter.text = Some("new prompt after expired original".into());
            router.handle(&starter).unwrap();
            assert_eq!(
                mutations(&harness),
                vec![(
                    "send_message".into(),
                    json!({"id":"auto-agent","text":"new prompt after expired original"})
                )]
            );
        }
        assert!(
            !fs::read_to_string(directory.path().join("state.json"))
                .unwrap()
                .contains("private retained original")
        );
        assert!(
            !harness
                .lock()
                .calls
                .iter()
                .any(|(name, args)| name == "send_message"
                    && args["text"] == "private retained original")
        );
    }
}

#[test]
fn auto_session_voice_and_reply_media_wait_for_yes_and_exact_target() {
    for media in [
        "voice",
        "reply-voice",
        "photo",
        "reply-photo",
        "document",
        "reply-document",
    ] {
        for boundary in ["yes", "no", "replaced", "approval"] {
            let (directory, harness, mut router) = session_fixture();
            let mut starter = rich_update(1, destination(Some("fresh-topic")));
            let voice = super::super::RemoteVoice {
                id: "private-voice-file".into(),
                unique_id: "voice-private-id".into(),
                size: None,
                duration: 1,
            };
            let photo = super::super::RemotePhoto {
                id: "private-photo-file".into(),
                unique_id: "photo-private-id".into(),
                size: None,
            };
            match media {
                "voice" => starter.voice = Some(voice),
                "reply-voice" => {
                    starter.reply_voice = Some(voice);
                    starter.text = Some("Explain this recording".into());
                }
                "photo" => starter.photo = Some(photo),
                "reply-photo" => {
                    starter.text = Some("Explain this picture".into());
                    starter.reply_to = Some("original-bot-image".into());
                    starter.reply_photo = Some(super::super::ReplyPhoto {
                        photo,
                        caption: Some("private quoted caption".into()),
                    });
                }
                "document" => starter.document = Some(remote_document("first")),
                "reply-document" => {
                    starter.text = Some("Explain this file".into());
                    starter.reply_document = Some(super::super::ReplyDocument {
                        document: remote_document("first"),
                        caption: Some("private document caption".into()),
                    });
                }
                _ => unreachable!(),
            }
            router.transcriber = Some(Arc::new(FakeTranscriber {
                harness: harness.clone(),
                text: "private transcript".into(),
            }));
            harness.lock().voices.insert(
                "private-voice-file".into(),
                STANDARD
                    .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
                    .unwrap(),
            );
            harness
                .lock()
                .photos
                .insert("private-photo-file".into(), image_bytes());
            harness.lock().native_images.insert("auto-agent".into());
            harness
                .lock()
                .documents
                .insert("first".into(), b"private document bytes".to_vec());
            auto_session_ready(&mut router, &harness, &starter);
            assert_eq!(harness.lock().voice_downloads, 0);
            assert_eq!(harness.lock().photo_downloads, 0);
            assert_eq!(harness.lock().document_downloads, 0);
            assert_eq!(harness.lock().transcriptions, 0);
            let click = wizard_click(
                &harness,
                starter.destination.clone(),
                if boundary == "no" { "No" } else { "Yes" },
            );
            if boundary == "replaced" {
                harness.lock().agents[0]["process_key"] = json!("replacement");
            }
            if boundary == "approval" {
                harness.lock().agents[0]["state"] = json!("approval");
            }
            let result = router.handle(&click).and(settle_voice(&mut router));
            if boundary == "yes" {
                result.unwrap();
                let calls = harness.lock().calls.clone();
                let sent: Vec<_> = calls
                    .iter()
                    .filter(|(name, _)| name == "send_message" || name == "send_image")
                    .collect();
                assert_eq!(sent.len(), 1, "{media}");
                assert_eq!(sent[0].1["id"], "auto-agent");
                if media.contains("voice") {
                    assert!(
                        sent[0].1["text"]
                            .as_str()
                            .unwrap()
                            .contains("private transcript")
                    );
                } else if media.contains("document") {
                    assert_eq!(sent[0].0, "send_message");
                    let prompt = sent[0].1["text"].as_str().unwrap();
                    let path = document_paths(prompt).pop().unwrap();
                    assert_eq!(fs::read(path).unwrap(), b"private document bytes");
                } else {
                    assert_eq!(sent[0].0, "send_image");
                    assert_eq!(sent[0].1["images"].as_array().unwrap().len(), 1);
                }
            } else {
                assert_eq!(harness.lock().voice_downloads, 0, "{media}/{boundary}");
                assert_eq!(harness.lock().photo_downloads, 0, "{media}/{boundary}");
                assert_eq!(harness.lock().document_downloads, 0, "{media}/{boundary}");
                assert!(mutations(&harness).is_empty());
            }
            let state = fs::read_to_string(directory.path().join("state.json")).unwrap();
            for secret in [
                "private-voice-file",
                "private-photo-file",
                "private transcript",
                "private quoted caption",
            ] {
                assert!(!state.contains(secret), "{media}/{boundary}: {secret}");
            }
        }
    }
}

#[test]
fn session_wizard_exact_receipts_owner_destination_stale_and_cancel() {
    let (_directory, harness, mut router) = session_fixture();
    let dest = destination(None);
    wizard_begin(&mut router, dest.clone());
    let project = wizard_click(&harness, dest.clone(), "existing");
    for attack in ["owner", "destination", "receipt"] {
        let mut forged = project.clone();
        match attack {
            "owner" => forged.authorized = false,
            "destination" => forged.destination = destination(Some("unrelated")),
            _ => forged.callback.as_mut().unwrap().message_id = "wrong-message".into(),
        }
        router.handle(&forged).unwrap();
    }
    assert!(
        !harness
            .lock()
            .sent
            .iter()
            .any(|v| v["text"].as_str().unwrap().contains("Choose launch-time"))
    );
    router.handle(&project).unwrap();
    let menu_count = harness.lock().sent.len();
    router.handle(&project).unwrap();
    assert_eq!(harness.lock().sent.len(), menu_count);
    router
        .handle(&wizard_click(&harness, dest, "Cancel"))
        .unwrap();
    assert!(router.session_wizard.is_none());
    assert!(router.state.session_draft.is_none());
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(n, _)| n == "create_agent")
    );
    assert!(harness.lock().acknowledgments.is_empty());
}

#[test]
fn session_wizard_freepath_profile_separate_topic_and_duplicate_start() {
    let (directory, harness, mut router) = session_fixture();
    router.tick().unwrap();
    let original = router.state.topics[0].destination.clone().unwrap();
    let old_key = router.state.topics[0].conversation_key.clone();
    router.configure_sessions(serde_json::from_value(json!({"profiles":[{
            "name":"reader","description":"Read only","tools":["read"],"skills":[],"model":"fixture/model"
        }]})).unwrap());
    wizard_begin(&mut router, original.clone());
    router
        .handle(&wizard_click(
            &harness,
            original.clone(),
            "Type project/path",
        ))
        .unwrap();
    let mut text = rich_update(2, original.clone());
    text.text = Some("relative/path".into());
    router.handle(&text).unwrap();
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(n, _)| n == "send_message")
    );
    text.text = Some(directory.path().to_str().unwrap().into());
    router.handle(&text).unwrap();
    router
        .handle(&wizard_click(&harness, original.clone(), "OMP"))
        .unwrap();
    router
        .handle(&wizard_click(&harness, original.clone(), "reader"))
        .unwrap();
    let start = wizard_click(&harness, original, "Start");
    router.handle(&start).unwrap();
    router.handle(&start).unwrap();
    let calls = harness.lock().calls.clone();
    let launches: Vec<_> = calls.iter().filter(|(n, _)| n == "create_agent").collect();
    assert_eq!(launches.len(), 1);
    let args = &launches[0].1;
    assert_eq!(args["cwd"], directory.path().to_str().unwrap());
    assert_eq!(args["session_profile"]["tools"], json!(["read"]));
    assert_eq!(args["session_profile"]["skills"], json!([]));
    let mut new_agent = agent("idle");
    new_agent["id"] = json!("new-agent");
    new_agent["conversation_key"] = json!("new-process");
    new_agent["process_key"] = json!("new-process");
    new_agent["session_id"] = json!("");
    new_agent["tmux_session_id"] = json!("$7");
    new_agent["window"] = json!("@9");
    new_agent["pane"] = json!("%12");
    new_agent["launch_token"] = json!("launch-exact");
    new_agent["server_key"] = json!("server-exact");
    harness.lock().agents.push(new_agent);
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    harness.lock().agents[1]["session_id"] = json!("known-new-session");
    harness.lock().agents[1]["conversation_key"] = json!("new-conversation");
    harness.lock().agents[1]["question_pending"] = json!(true);
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 1);
    let dest = destination(None);
    wizard_begin(&mut router, dest.clone());
    for label in ["existing", "OMP", "reader", "Start"] {
        router
            .handle(&wizard_click(&harness, dest.clone(), label))
            .unwrap();
    }
    harness.lock().agents[1]["question_pending"] = json!(false);
    router.tick().unwrap();
    assert_eq!(harness.lock().creates, 2);
    assert_eq!(router.state.topics[0].conversation_key, old_key);
    assert_ne!(
        router.state.topics[0].destination,
        router.state.topics[1].destination
    );
    assert!(router.state.topics[1].cursor.is_some());
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(n, a)| n == "bind_session_profile" && a["id"] == "new-agent")
    );
    assert!(harness.lock().acknowledgments.is_empty());
}

#[test]
fn session_wizard_unknown_launch_and_restart_never_replay() {
    let (directory, harness, mut router) = session_fixture();
    let dest = destination(None);
    wizard_begin(&mut router, dest.clone());
    router
        .handle(&wizard_click(&harness, dest.clone(), "existing"))
        .unwrap();
    router
        .handle(&wizard_click(&harness, dest.clone(), "OMP"))
        .unwrap();
    router
        .handle(&wizard_click(
            &harness,
            dest.clone(),
            "Existing environment",
        ))
        .unwrap();
    let start = wizard_click(&harness, dest.clone(), "Start");
    harness.lock().fail_master_start = true;
    assert!(router.handle(&start).is_err());
    router.handle(&start).unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.handle(&start).unwrap();
    wizard_begin(&mut router, dest);
    router.tick().unwrap();
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(n, _)| n == "create_agent")
            .count(),
        1
    );
    assert!(
        serde_json::to_value(&router.state.session_launches).unwrap()[0]["placement"].is_null()
    );
}

#[test]
fn expired_session_drafts_cancel_and_accept_new_messages_without_commands() {
    for timeout in [false, true] {
        for cancel_first in [false, true] {
            let (_directory, harness, mut router) = session_fixture();
            let destination = destination(Some("new-chat"));
            let mut message = rich_update(1, destination.clone());
            message.text = Some("old retained prompt".into());
            router.handle(&message).unwrap();
            let old_cancel = wizard_click(&harness, destination.clone(), "Cancel");
            if timeout {
                router.session_wizard.as_mut().unwrap().expires = Instant::now();
            } else {
                // Restart preserves the durable draft, not its menu or private input.
                router.session_wizard = None;
                router.initial_sessions.clear();
            }
            if cancel_first {
                router.handle(&old_cancel).unwrap();
                assert!(router.state.session_draft.is_none());
                assert!(router.initial_sessions.is_empty());
            }
            message.sequence = 2;
            message.text = Some("new retained prompt".into());
            router.handle(&message).unwrap();
            assert_eq!(router.state.session_draft.as_ref(), Some(&destination));
            assert_eq!(router.initial_sessions.len(), 1);
            // An old control must not cancel the newly opened menu.
            router.handle(&old_cancel).unwrap();
            assert_eq!(router.state.session_draft.as_ref(), Some(&destination));
            for label in ["existing", "OMP", "Existing environment", "Start"] {
                router
                    .handle(&wizard_click(&harness, destination.clone(), label))
                    .unwrap();
            }
            assert_eq!(
                harness
                    .lock()
                    .calls
                    .iter()
                    .filter(|(name, _)| name == "create_agent")
                    .count(),
                1
            );
            assert!(mutations(&harness).is_empty());
        }
    }
}

#[test]
fn session_wizard_restart_draft_and_retired_replies_never_become_prompts() {
    let (directory, harness, mut router) = session_fixture();
    let dest = destination(None);
    wizard_begin(&mut router, dest.clone());
    router
        .handle(&wizard_click(&harness, dest.clone(), "Type project/path"))
        .unwrap();
    let reply = harness.lock().send_attempts.to_string();
    let control = std::mem::replace(
        &mut router.control,
        Backend::script(|_, _| bail!("replaced")),
    );
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.control = control;
    let mut text = rich_update(2, dest);
    text.text = Some(directory.path().to_str().unwrap().into());
    router.handle(&text).unwrap();
    text.text = Some("/cancel".into());
    router.handle(&text).unwrap();
    text.text = Some("stale project reply".into());
    text.reply_to = Some(reply);
    router.handle(&text).unwrap();
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(n, _)| matches!(n.as_str(), "create_agent" | "send_message" | "start_master"))
    );
    assert!(harness.lock().acknowledgments.is_empty());
}

#[test]
fn session_wizard_paginated_projects_and_snapshot_survive_launch_restart() {
    let (directory, harness, mut router) = session_fixture();
    router.configure_sessions(serde_json::from_value(json!({
            "profiles": [{"name":"pinned","description":"Original capabilities","tools":["read"],"skills":[]}]
        })).unwrap());
    let backend = std::mem::replace(
        &mut router.control,
        Backend::script(|_, _| bail!("backend replaced")),
    );
    let cwd = directory.path().to_owned();
    router.control = Backend::script(move |name, args| {
        if name == "list_tmux_sessions" {
            Ok(json!({"sessions": (0..8).map(|i| json!({
                    "id":format!("running-handle-{i}"),"tmux_session_name":format!("project-{i}"),"cwd":cwd
                })).collect::<Vec<_>>()}))
        } else {
            backend.call(name, args)
        }
    });
    let dest = destination(None);
    wizard_begin(&mut router, dest.clone());
    router
        .handle(&wizard_click(&harness, dest.clone(), "Next"))
        .unwrap();
    router
        .handle(&wizard_click(&harness, dest.clone(), "project-7"))
        .unwrap();
    router
        .handle(&wizard_click(&harness, dest.clone(), "OMP"))
        .unwrap();
    router
        .handle(&wizard_click(&harness, dest.clone(), "pinned"))
        .unwrap();
    router.configure_sessions(muxscope_protocol::SessionSettings::default());
    router
        .handle(&wizard_click(&harness, dest, "Start"))
        .unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    let shared = harness.clone();
    let backend = std::mem::replace(
        &mut router.control,
        Backend::script(|_, _| bail!("backend replaced")),
    );
    router.control = Backend::script(move |name, args| {
        if name != "bind_session_profile" {
            return backend.call(name, args);
        }
        assert_eq!(args["session_profile"]["name"], "pinned");
        assert_eq!(args["session_profile"]["tools"], json!(["read"]));
        shared.lock().calls.push((name.into(), args.clone()));
        Ok(json!({"bound":true,"id":args["id"]}))
    });
    let mut observed = agent("idle");
    observed["id"] = json!("exact-new-handle");
    observed["process_key"] = json!("exact-new-process");
    observed["conversation_key"] = json!("exact-new-conversation");
    observed["tmux_session_id"] = json!("$7");
    observed["window"] = json!("@9");
    observed["pane"] = json!("%99");
    observed["launch_token"] = json!("launch-exact");
    observed["server_key"] = json!("server-exact");
    let mut discovered = observed.clone();
    discovered["pane"] = json!("%12");
    harness.lock().agents = vec![discovered];
    let mut observed: Agent = serde_json::from_value(observed).unwrap();
    router
        .complete_session_launches(&[observed.clone()])
        .unwrap();
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(n, _)| n == "bind_session_profile")
    );
    observed.pane = "%12".into();
    router
        .complete_session_launches(&[observed.clone()])
        .unwrap();
    router.complete_session_launches(&[observed]).unwrap();
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(n, _)| n == "bind_session_profile")
            .count(),
        1
    );
    assert_eq!(
        harness
            .lock()
            .calls
            .iter()
            .filter(|(n, _)| n == "create_agent")
            .count(),
        1
    );
}

#[test]
fn session_wizard_media_and_uncertain_menu_delivery_fail_closed() {
    let (_directory, harness, mut router) = session_fixture();
    let dest = destination(None);
    wizard_begin(&mut router, dest.clone());
    router
        .handle(&wizard_click(&harness, dest.clone(), "Type project/path"))
        .unwrap();
    let mut media = rich_update(2, dest.clone());
    media.photo = Some(super::super::RemotePhoto {
        id: "image".into(),
        unique_id: "image-key".into(),
        size: None,
    });
    media.text = Some("/tmp".into());
    router.handle(&media).unwrap();
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(n, _)| matches!(n.as_str(), "send_message" | "send_image" | "create_agent"))
    );
    router
        .handle(&wizard_click(&harness, dest.clone(), "Cancel"))
        .unwrap();
    let fail_at = harness.lock().send_attempts + 1;
    harness.lock().fail_send_at = Some(fail_at);
    let mut start = rich_update(3, dest.clone());
    start.text = Some("/session".into());
    assert!(router.handle(&start).is_err());
    let attempts = harness.lock().send_attempts;
    assert!(router.handle(&start).is_err());
    assert_eq!(harness.lock().send_attempts, attempts);
    assert!(router.notice_pending(&dest));
    assert!(harness.lock().acknowledgments.is_empty());
}

#[test]
fn session_wizard_replacements_and_bind_races_do_not_block_other_topics() {
    for mismatch in ["process", "server", "bind-race", "bad-receipt"] {
        let (_directory, harness, mut router) = session_fixture();
        router.tick().unwrap();
        let dest = destination(None);
        wizard_begin(&mut router, dest.clone());
        for choice in ["existing", "OMP", "Existing environment", "Start"] {
            router
                .handle(&wizard_click(&harness, dest.clone(), choice))
                .unwrap();
        }
        let mut replacement = agent("idle");
        replacement["id"] = json!("replacement");
        replacement["process_key"] = json!("replacement-process");
        replacement["conversation_key"] = json!("replacement-conversation");
        replacement["session_id"] = json!("replacement-session");
        replacement["tmux_session_id"] = json!("$7");
        replacement["window"] = json!("@9");
        replacement["pane"] = json!("%12");
        replacement["launch_token"] = json!(if mismatch == "process" {
            "replacement-token"
        } else {
            "launch-exact"
        });
        replacement["server_key"] = json!(if mismatch == "server" {
            "replacement-server"
        } else {
            "server-exact"
        });
        let mut unrelated = agent("idle");
        unrelated["id"] = json!("unrelated");
        unrelated["process_key"] = json!("unrelated-process");
        unrelated["conversation_key"] = json!("unrelated-conversation");
        unrelated["session_id"] = json!("unrelated-session");
        unrelated["tmux_session_id"] = json!("$20");
        unrelated["window"] = json!("@20");
        unrelated["pane"] = json!("%20");
        harness.lock().agents.extend([replacement, unrelated]);
        if matches!(mismatch, "bind-race" | "bad-receipt") {
            let backend = std::mem::replace(
                &mut router.control,
                Backend::script(|_, _| bail!("backend replaced")),
            );
            router.control = Backend::script(move |name, args| {
                if name == "bind_session_profile" {
                    if mismatch == "bind-race" {
                        bail!("launch replaced after discovery");
                    }
                    return Ok(json!({"bound":true,"id":"different-process"}));
                }
                backend.call(name, args)
            });
        }
        router.tick().unwrap();
        assert!(
            router
                .state
                .topics
                .iter()
                .any(|t| t.conversation_key == "unrelated-conversation")
        );
        // Even if ordinary discovery adopts the replacement, it is not our launch.
        assert!(
            serde_json::to_value(&router.state.session_launches).unwrap()[0]["completed"].is_null()
        );
        wizard_begin(&mut router, dest);
        assert!(router.session_wizard.is_none());
        assert_eq!(
            harness
                .lock()
                .calls
                .iter()
                .filter(|(n, _)| n == "create_agent")
                .count(),
            1
        );
        if matches!(mismatch, "process" | "server") {
            assert!(
                !harness
                    .lock()
                    .calls
                    .iter()
                    .any(|(n, _)| n == "bind_session_profile")
            );
        }
    }
}

#[test]
fn session_wizard_full_receipt_history_remains_usable_and_evicted_replies_fail_closed() {
    let (directory, harness, mut router) = session_fixture();
    router.tick().unwrap();
    let dest = router.state.topics[0].destination.clone().unwrap();
    router.state.session_receipts = serde_json::from_value(json!(
        (0..4096)
            .map(|i| json!({"destination":dest,"id":format!("retired-{i}")}))
            .collect::<Vec<_>>()
    ))
    .unwrap();
    wizard_begin(&mut router, dest.clone());
    let stale_menu = wizard_click(&harness, dest.clone(), "existing");
    for _ in 0..32 {
        router
            .handle(&wizard_click(&harness, dest.clone(), "Type project/path"))
            .unwrap();
        router
            .handle(&wizard_click(&harness, dest.clone(), "Back"))
            .unwrap();
    }
    router.handle(&stale_menu).unwrap();
    router
        .handle(&wizard_click(&harness, dest.clone(), "existing"))
        .unwrap();
    router
        .handle(&wizard_click(&harness, dest.clone(), "OMP"))
        .unwrap();
    router
        .handle(&wizard_click(
            &harness,
            dest.clone(),
            "Existing environment",
        ))
        .unwrap();
    router
        .handle(&wizard_click(&harness, dest.clone(), "Cancel"))
        .unwrap();
    assert_eq!(router.state.session_receipts.len(), 4096);
    assert!(
        !serde_json::to_value(&router.state.session_receipts)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "retired-0")
    );
    drop(router);
    let mut router = reopen(&directory, &harness);
    for target in [dest, destination(None)] {
        let mut stale = rich_update(5, target);
        stale.text = Some("evicted wizard reply must not become a prompt".into());
        stale.reply_to = Some("retired-0".into());
        router.handle(&stale).unwrap();
    }
    assert!(
        !harness
            .lock()
            .calls
            .iter()
            .any(|(n, _)| matches!(n.as_str(), "create_agent" | "send_message" | "start_master"))
    );
}

fn call_names(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .calls
        .iter()
        .map(|(name, _)| name.clone())
        .collect()
}

#[test]
fn a_reply_reaches_its_chat_at_the_next_tick_however_many_chats_there_are() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut harness = harness.lock();
        for n in 0..30 {
            let mut extra = agent("idle");
            extra["id"] = json!(format!("live-{n}"));
            extra["conversation_key"] = json!(format!("conversation-{n}"));
            extra["process_key"] = json!(format!("process-{n}"));
            extra["session_id"] = json!(format!("session-{n}"));
            extra["pane"] = json!(format!("%{}", n + 10));
            harness.agents.push(extra);
        }
    }
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..20 {
        router.tick().unwrap();
    }
    let count = router.state.topics.len();
    assert!(count > 2 * TOPICS_PER_TICK, "{count} chats");
    // Other agents keep changing; their agents events must not bury a reply.
    for _ in 0..3 {
        inbox.push(muxscope_protocol::Event::Agents);
        router.tick().unwrap();
    }
    // The chat the rotation reaches last.
    let far = (router.next_topic + count - 1) % count;
    let key = router.state.topics[far].conversation_key.clone();
    let (process, id) = {
        let harness = harness.lock();
        let agent = harness
            .agents
            .iter()
            .find(|agent| agent["conversation_key"] == key.as_str())
            .unwrap();
        (
            agent["process_key"].as_str().unwrap().to_owned(),
            agent["id"].clone(),
        )
    };
    harness.lock().calls.clear();
    inbox.push(muxscope_protocol::Event::Transcript {
        process_key: process,
    });
    inbox.push(muxscope_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(
        harness
            .lock()
            .calls
            .iter()
            .any(|(name, args)| name == "read_agent_messages" && args["id"] == id),
        "the chat whose agent wrote was not read this tick"
    );
}

/// A router with 31 chats, ticked until each has been synced, and the
/// chat its rotation reaches last.
fn many_chats() -> (
    tempfile::TempDir,
    Arc<Mutex<Harness>>,
    Router,
    Arc<crate::inbox::Inbox>,
    usize,
) {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut harness = harness.lock();
        for n in 0..30 {
            let mut extra = agent("idle");
            extra["id"] = json!(format!("live-{n}"));
            extra["conversation_key"] = json!(format!("conversation-{n}"));
            extra["process_key"] = json!(format!("process-{n}"));
            extra["session_id"] = json!(format!("session-{n}"));
            extra["pane"] = json!(format!("%{}", n + 10));
            harness.agents.push(extra);
        }
    }
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..20 {
        router.tick().unwrap();
    }
    let count = router.state.topics.len();
    assert!(count > 2 * TOPICS_PER_TICK, "{count} chats");
    let far = (router.next_topic + count - 1) % count;
    (directory, harness, router, inbox, far)
}

#[test]
fn a_renamed_agent_s_chat_is_retitled_at_the_next_tick_however_many_chats_there_are() {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    let key = router.state.topics[far].conversation_key.clone();
    {
        let mut harness = harness.lock();
        let agent = harness
            .agents
            .iter_mut()
            .find(|agent| agent["conversation_key"] == key.as_str())
            .unwrap();
        agent["title"] = json!("Owner name");
    }
    // A prompt sent right after the rename resolves the agent anew.
    if let Some(handle) = router.handles.get_mut(&key) {
        handle.title = "Owner name".into();
    }
    inbox.push(muxscope_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(
        router.state.topics[far].name.ends_with("/ Owner name"),
        "{}",
        router.state.topics[far].name
    );
}

#[test]
fn a_renamed_exited_conversation_s_chat_is_retitled_at_the_next_tick() {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    let key = router.state.topics[far].conversation_key.clone();
    harness
        .lock()
        .agents
        .retain(|agent| agent["conversation_key"] != key.as_str());
    inbox.push(muxscope_protocol::Event::Agents);
    harness.lock().history = vec![json!({
        "conversation_key": key, "named": true, "title": "Owner name",
        "state": "exited", "provider": "omp"
    })];
    inbox.push(muxscope_protocol::Event::History);
    router.tick().unwrap();
    assert!(
        router.state.topics[far].name.ends_with("/ Owner name"),
        "{}",
        router.state.topics[far].name
    );
}

/// An exited chat renamed to `name` is put first once, then never again
/// until the next rename, whatever its platform makes of the name.
fn exited_rename_settles(name: &str, discord: bool) {
    let (_directory, harness, mut router, inbox, far) = many_chats();
    let key = router.state.topics[far].conversation_key.clone();
    harness
        .lock()
        .agents
        .retain(|agent| agent["conversation_key"] != key.as_str());
    harness.lock().status_enabled = discord;
    inbox.push(muxscope_protocol::Event::Agents);
    // Archived once under its own name first.
    for _ in 0..8 {
        router.tick().unwrap();
    }
    harness.lock().history = vec![json!({
        "conversation_key": key, "named": true, "title": name,
        "state": "exited", "provider": "omp"
    })];
    inbox.push(muxscope_protocol::Event::History);
    let all: Vec<usize> = (0..router.state.topics.len()).collect();
    let agents = router.discover_observed().unwrap();
    assert!(
        router.renamed_topics(&agents, &all, &[]).contains(&far),
        "not put first"
    );
    harness.lock().renamed.clear();
    router.tick().unwrap();
    let renames = harness.lock().renamed.len();
    assert!(renames <= 1, "{renames} renames");
    for _ in 0..3 {
        let agents = router.discover_observed().unwrap();
        assert!(
            !router.renamed_topics(&agents, &all, &[]).contains(&far),
            "put first again: {}",
            router.state.topics[far].name
        );
        router.tick().unwrap();
    }
    assert_eq!(harness.lock().renamed.len(), renames, "renamed again");
    // The next rename puts it first again.
    harness.lock().history[0]["title"] = json!("Another name");
    inbox.push(muxscope_protocol::Event::History);
    let agents = router.discover_observed().unwrap();
    assert!(
        router.renamed_topics(&agents, &all, &[]).contains(&far),
        "next rename"
    );
}

#[test]
fn an_exited_chat_with_a_long_owner_name_is_put_first_once() {
    exited_rename_settles(&"Long name ".repeat(20), false);
}

#[test]
fn an_exited_chat_whose_owner_name_holds_a_control_character_is_put_first_once() {
    exited_rename_settles("Owner\u{7}name", false);
}

#[test]
fn an_exited_discord_chat_whose_name_stays_is_put_first_once() {
    exited_rename_settles("Owner name", true);
}

#[test]
fn an_exited_omp_chat_with_an_omp_styled_owner_name_is_put_first_once() {
    exited_rename_settles("π Owner name", false);
}

#[test]
fn a_chat_reports_each_listing_it_shows_once_it_read_what_the_agent_wrote() {
    let reports = |harness: &Arc<Mutex<Harness>>| {
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "report_shown")
            .map(|(_, args)| args.clone())
            .collect::<Vec<_>>()
    };
    let (_directory, harness, mut router) = fixture("running");
    harness.lock().agents[0]["updated_ms"] = json!(1);
    router.configure_alert_hold(true);
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(reports(&harness).is_empty(), "a running agent was reported");
    // The turn ends with a reply.
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("reply", "done")], false),
    );
    {
        let mut harness = harness.lock();
        harness.agents[0]["state"] = json!("idle");
        harness.agents[0]["updated_ms"] = json!(2);
    }
    inbox.push(muxscope_protocol::Event::Agents);
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["done"]);
    assert_eq!(
        reports(&harness),
        [json!({"conversation_key": "conversation-a", "updated_ms": 2})]
    );
    // Each listing once, however often the chat rereads it.
    inbox.push(muxscope_protocol::Event::Transcript {
        process_key: "process-a".into(),
    });
    router.tick().unwrap();
    assert_eq!(reports(&harness).len(), 1);
    harness.lock().agents[0]["updated_ms"] = json!(3);
    inbox.push(muxscope_protocol::Event::Agents);
    router.tick().unwrap();
    assert_eq!(reports(&harness).len(), 2);
    // Without the worker's hold, nothing is reported.
    let (_directory, harness, mut router) = fixture("idle");
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(reports(&harness).is_empty());
}

#[test]
fn an_agents_event_rereads_only_the_agents_whose_listing_changed() {
    let (_directory, harness, mut router) = fixture("idle");
    {
        let mut harness = harness.lock();
        let mut other = agent("idle");
        other["id"] = json!("live-b");
        other["conversation_key"] = json!("conversation-b");
        other["process_key"] = json!("process-b");
        other["session_id"] = json!("session-b");
        other["pane"] = json!("%2");
        harness.agents.push(other);
    }
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..4 {
        router.tick().unwrap();
    }
    harness.lock().calls.clear();
    harness.lock().agents[1]["title"] = json!("Renamed");
    inbox.push(muxscope_protocol::Event::Agents);
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let read: Vec<Value> = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "read_agent_messages")
        .map(|(_, args)| args["id"].clone())
        .collect();
    assert!(read.contains(&json!("live-b")), "{read:?}");
    assert!(!read.contains(&json!("live-a")), "{read:?}");
}

#[test]
fn an_agents_event_asks_about_inactivity_only_for_agents_whose_listing_changed() {
    let asked = |harness: &Arc<Mutex<Harness>>| -> Vec<Value> {
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "idle_agent_status")
            .map(|(_, args)| args["id"].clone())
            .collect()
    };
    // Inactivity applies to owner chats, such as Telegram's.
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    {
        let mut harness = harness.lock();
        let mut other = agent("idle");
        other["id"] = json!("live-b");
        other["conversation_key"] = json!("conversation-b");
        other["process_key"] = json!("process-b");
        other["session_id"] = json!("session-b");
        other["pane"] = json!("%2");
        harness.agents.push(other);
    }
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    for _ in 0..4 {
        router.tick().unwrap();
    }
    let first = asked(&harness);
    assert!(
        first.contains(&json!("live-a")) && first.contains(&json!("live-b")),
        "{first:?}"
    );
    harness.lock().calls.clear();
    harness.lock().agents[1]["title"] = json!("Renamed");
    inbox.push(muxscope_protocol::Event::Agents);
    router.tick().unwrap();
    assert_eq!(asked(&harness), [json!("live-b")]);
    // An agent its listing shows running is not asked at all.
    harness.lock().calls.clear();
    harness.lock().agents[0]["state"] = json!("running");
    inbox.push(muxscope_protocol::Event::Agents);
    router.tick().unwrap();
    assert!(asked(&harness).is_empty(), "{:?}", asked(&harness));
    // A resync forgets every inspection.
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().calls.clear();
    inbox.push(muxscope_protocol::Event::Resync);
    router.tick().unwrap();
    let resynced = asked(&harness);
    assert!(
        resynced.contains(&json!("live-a")) && resynced.contains(&json!("live-b")),
        "{resynced:?}"
    );
}

#[test]
fn events_skip_unchanged_core_reads_and_resume_exactly_on_change() {
    let (_directory, harness, mut router) = fixture("idle");
    let inbox = Arc::new(crate::inbox::Inbox::default());
    router.set_inbox(inbox.clone());
    router.tick().unwrap();
    router.tick().unwrap();
    harness.lock().calls.clear();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(
        call_names(&harness).is_empty(),
        "{:?}",
        call_names(&harness)
    );

    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("reply", "hello")], false),
    );
    router.tick().unwrap();
    assert!(replies(&harness).is_empty());
    inbox.push(muxscope_protocol::Event::Transcript {
        process_key: "other-process".into(),
    });
    router.tick().unwrap();
    assert!(replies(&harness).is_empty());
    inbox.push(muxscope_protocol::Event::Transcript {
        process_key: "process-a".into(),
    });
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["hello"]);
    // Delivery revalidates its exact target; that read is never cached.
    assert!(call_names(&harness).contains(&"read_agent_messages".to_owned()));
    harness.lock().calls.clear();
    router.tick().unwrap();
    assert!(
        call_names(&harness).is_empty(),
        "{:?}",
        call_names(&harness)
    );

    harness.lock().calls.clear();
    harness.lock().agents[0]["title"] = json!("Renamed");
    router.tick().unwrap();
    assert!(call_names(&harness).is_empty());
    inbox.push(muxscope_protocol::Event::Agents);
    router.tick().unwrap();
    let names = call_names(&harness);
    assert!(names.contains(&"list_agents".to_owned()), "{names:?}");
    assert!(
        names.contains(&"read_agent_messages".to_owned()),
        "{names:?}"
    );
    assert_eq!(replies(&harness), ["hello"]);

    harness.lock().calls.clear();
    inbox.push(muxscope_protocol::Event::Resync);
    router.tick().unwrap();
    assert!(call_names(&harness).contains(&"list_agents".to_owned()));
}

#[test]
fn failed_or_unchanged_reads_without_events_keep_today_s_per_tick_behavior() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().calls.clear();
    router.tick().unwrap();
    let names = call_names(&harness);
    assert!(names.contains(&"list_agents".to_owned()));
    assert!(names.contains(&"read_agent_messages".to_owned()));
}

fn backdate_fences(router: &mut Router) {
    let past = Instant::now()
        .checked_sub(fence_expiry::FENCE_TIMEOUT)
        .unwrap();
    for first in router.fence_seen.values_mut() {
        *first = past;
    }
}

fn sent_text(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness
        .lock()
        .sent
        .iter()
        .filter_map(|value| value["text"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn uncertain_topic_deletion_expires_as_deleted_without_another_request() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.topics[0].pending = Some(Pending::DeleteTopic { sequence: 0 });
    router.save().unwrap();
    assert!(router.tick().is_err());
    assert!(router.state.topics[0].pending.is_some());
    backdate_fences(&mut router);
    router.tick().unwrap();
    let topic = &router.state.topics[0];
    assert!(topic.deleted && topic.closed && topic.pending.is_none());
    assert_eq!(topic.retired_operations.len(), 1);
    assert!(harness.lock().deleted_topics.is_empty());
    assert!(
        !sent_text(&harness)
            .iter()
            .any(|text| text.contains("could not be confirmed"))
    );
    let persisted: Value =
        serde_json::from_slice(&fs::read(directory.path().join("state.json")).unwrap()).unwrap();
    assert_eq!(
        persisted["topics"][0]["retired_operations"][0]["disposition"],
        "expired"
    );
    // The checkpoint stays valid for the next process.
    drop(router);
    reopen(&directory, &harness);
}

#[test]
fn uncertain_input_expires_once_with_a_notice_and_is_never_resent() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.topics[0].pending = Some(Pending::Input { sequence: 0 });
    router.save().unwrap();
    assert!(router.tick().is_err());
    assert!(router.tick().is_err());
    assert!(router.state.topics[0].pending.is_some());
    assert!(
        !sent_text(&harness)
            .iter()
            .any(|text| text.contains("could not be confirmed"))
    );
    backdate_fences(&mut router);
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    let notices: Vec<_> = sent_text(&harness)
        .into_iter()
        .filter(|text| text.contains("prompt delivery here could not be confirmed"))
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(mutations(&harness).is_empty());
}

#[test]
fn uncertain_notice_intents_expire_without_resending() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    router.state.notices.push(NoticeIntent {
        destination: destination.clone(),
        chunk: 0,
    });
    router.save().unwrap();
    router.tick().ok();
    assert!(router.notice_pending(&destination));
    let sent = harness.lock().sent.len();
    backdate_fences(&mut router);
    router.tick().unwrap();
    assert!(router.state.notices.is_empty());
    assert_eq!(harness.lock().sent.len(), sent);
}

include!("../router_slash_tests.rs");
include!("../app_router_tests.rs");
include!("../chats_tests.rs");
