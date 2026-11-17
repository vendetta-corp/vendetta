//! Todo plans in progress: full plans, partial pages, and uncertain edits.

use super::*;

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
    router.configure_progress(vendetta_protocol::ProgressContent {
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
