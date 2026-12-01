//! Delivering replies and history: checkpoints, chunks, baselines, and uncertain sends.

use super::*;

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
fn a_prompt_whose_answer_a_lost_link_took_is_asked_once_more_under_its_request_id() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().lose_answer = Some("send_message");
    harness
        .lock()
        .rich_updates
        .push(historical_update(1, destination, 101, "private prompt"));
    router.tick().unwrap();
    // The worker ran it once and answered the re-ask from its record.
    assert_eq!(mutations(&harness).len(), 1);
    let asked: Vec<_> = harness
        .lock()
        .request_ids
        .iter()
        .filter(|(method, _)| method == "send_message")
        .map(|(_, id)| id.clone())
        .collect();
    assert_eq!(asked.len(), 2, "one re-ask, never more");
    assert_eq!(asked[0], asked[1]);
    assert!(router.state.topics[0].pending.is_none());
    // A later prompt gets an ID of its own.
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness
        .lock()
        .rich_updates
        .push(historical_update(2, destination, 102, "next prompt"));
    router.tick().unwrap();
    let ids = harness.lock().request_ids.clone();
    assert_eq!(ids.len(), 3);
    assert_ne!(ids[2].1, ids[0].1);
}

#[test]
fn exited_input_process_recovers_without_replay_or_manual_checkpoint_cleanup() {
    let boot = vendetta_protocol::process::boot_id();
    let server = format!("/tmp/recovery.sock,1,1,{}", boot.trim());
    let old_key = vendetta_protocol::process_key(&server, "omp", 41, "1");
    let new_key = vendetta_protocol::process_key(&server, "omp", 42, "2");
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
    let boot = vendetta_protocol::process::boot_id();
    let server = format!("/tmp/recovery.sock,1,1,{}", boot.trim());
    let previous = vendetta_protocol::process_key(&server, "omp", pid, "1");
    let current = vendetta_protocol::process_key(&server, "omp", pid, "2");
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
    // Refused in its own chat; messaging stays available.
    router.tick().unwrap();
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
