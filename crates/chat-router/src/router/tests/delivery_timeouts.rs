//! Uncertain deliveries that time out without replay.

use super::*;

fn uncertain_delivery_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.batches.insert(
            Some("baseline".into()),
            batch(
                "finished",
                &[
                    ("reply", "first|uncertain|remainder"),
                    ("later", "NEXT REPLY"),
                ],
                false,
            ),
        );
        h.fail_send_at = Some(h.send_attempts + 2);
    }
    // The uncertain chunk holds back only its chat.
    router.tick().unwrap();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { chunk: 1, .. })
    ));
    harness.lock().fail_send_at = None;
    (directory, harness, router)
}

fn age_pending_delivery(router: &mut Router) {
    let Some(Pending::Reply { started_ms, .. }) = &mut router.state.topics[0].pending else {
        panic!("missing pending reply");
    };
    *started_ms = Some(chrono::Utc::now().timestamp_millis() - 900_001);
    router.save().unwrap();
}

#[test]
fn pending_delivery_timeout_skips_uncertain_remainder_and_delivers_next_reply() {
    let (_directory, harness, mut router) = uncertain_delivery_fixture();
    let attempts = harness.lock().send_attempts;
    router.tick().unwrap();
    assert_eq!(harness.lock().send_attempts, attempts);
    age_pending_delivery(&mut router);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(replies(&harness), ["first", "NEXT REPLY"]);
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("finished"));
}

#[test]
fn pending_delivery_timeout_survives_restart_without_replaying_partial_reply() {
    let (directory, harness, mut router) = uncertain_delivery_fixture();
    age_pending_delivery(&mut router);
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert_eq!(replies(&harness), ["first", "NEXT REPLY"]);
    drop(resumed);
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert_eq!(replies(&harness), ["first", "NEXT REPLY"]);
}

#[test]
fn pending_delivery_timeout_initializes_undated_receipt_once() {
    let (directory, harness, mut router) = uncertain_delivery_fixture();
    let Some(Pending::Reply { started_ms, .. }) = &mut router.state.topics[0].pending else {
        unreachable!()
    };
    *started_ms = None;
    router.save().unwrap();
    let attempts = harness.lock().send_attempts;
    router.tick().unwrap();
    let Some(Pending::Reply {
        started_ms: Some(start),
        ..
    }) = router.state.topics[0].pending
    else {
        panic!("undated delivery must receive a durable start time");
    };
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert!(
        matches!(resumed.state.topics[0].pending, Some(Pending::Reply { started_ms: Some(saved), .. }) if saved == start)
    );
    assert_eq!(harness.lock().send_attempts, attempts);
}

#[test]
fn pending_delivery_timeout_failed_checkpoint_disables_further_sends() {
    let (directory, harness, mut router) = uncertain_delivery_fixture();
    age_pending_delivery(&mut router);
    fs::write(directory.path().join("state.json"), b"external repair").unwrap();
    let attempts = harness.lock().send_attempts;
    assert!(router.tick().is_err());
    assert!(router.tick().is_err());
    assert!(router.store.broken);
    assert_eq!(harness.lock().send_attempts, attempts);
}

#[test]
fn pending_delivery_timeout_boundary_persists_skip_before_next_send() {
    let (directory, harness, mut router) = uncertain_delivery_fixture();
    let Some(Pending::Reply { started_ms, .. }) = &mut router.state.topics[0].pending else {
        unreachable!()
    };
    *started_ms = Some(1000);
    router.save().unwrap();
    let attempts = harness.lock().send_attempts;
    router.expire_pending_deliveries(900_999).unwrap();
    assert!(router.state.topics[0].pending.is_some());
    router.expire_pending_deliveries(901_000).unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(harness.lock().send_attempts, attempts);
    drop(router);
    // Restart between retirement and sending the next reply. Changed rendering
    // of the consumed reply must not block subsequent delivery or replay it.
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "finished",
            &[("reply", "changed text"), ("later", "NEXT REPLY")],
            false,
        ),
    );
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert_eq!(replies(&harness), ["first", "NEXT REPLY"]);
}

#[test]
fn pending_delivery_timeout_allows_transcript_reset_and_future_replies_after_restart() {
    let (directory, harness, mut router) = uncertain_delivery_fixture();
    age_pending_delivery(&mut router);
    let mut reset = batch("rewritten", &[], false);
    reset["reset"] = json!(true);
    harness
        .lock()
        .batches
        .insert(Some("baseline".into()), reset);
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["first"]);
    assert!(router.state.topics[0].progress.is_empty());
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("rewritten"));
    drop(router);
    harness.lock().batches.insert(
        Some("rewritten".into()),
        batch("finished", &[("new", "AFTER REWRITE")], false),
    );
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    resumed.tick().unwrap();
    assert_eq!(replies(&harness), ["first", "AFTER REWRITE"]);
}

#[test]
fn pending_delivery_timeout_allows_consumed_record_to_disappear_from_batch() {
    let (_directory, harness, mut router) = uncertain_delivery_fixture();
    age_pending_delivery(&mut router);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("later", "NEXT REPLY")], false),
    );
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["first", "NEXT REPLY"]);
    assert!(router.state.topics[0].progress.is_empty());
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("finished"));
}

#[test]
fn transcript_reset_still_preserves_incomplete_delivery_checkpoint() {
    let (directory, harness, mut router) = uncertain_delivery_fixture();
    // A partial checkpoint without an uncertain in-flight send is still not
    // safe to discard when its source transcript has changed.
    router.state.topics[0].pending = None;
    router.save().unwrap();
    let mut reset = batch("rewritten", &[], false);
    reset["reset"] = json!(true);
    harness
        .lock()
        .batches
        .insert(Some("baseline".into()), reset);
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    // That conversation keeps its checkpoint and is troubled; messaging stays available.
    resumed.tick().unwrap();
    let key = resumed.state.topics[0].conversation_key.clone();
    assert!(
        resumed.troubled.contains_key(&key),
        "{:?}",
        resumed.troubled
    );
    assert_eq!(replies(&harness), ["first"]);
    assert_eq!(resumed.state.topics[0].cursor.as_deref(), Some("baseline"));
    assert_eq!(resumed.state.topics[0].progress[0].chunks, 1);
}

#[test]
fn pending_delivery_timeout_never_retires_agent_mutations() {
    for pending in [
        Pending::Create,
        Pending::Input { sequence: 1 },
        Pending::Resume {
            sequence: 1,
            previous_process: "process-a".into(),
        },
        Pending::Interrupt { sequence: 1 },
        Pending::Terminate { sequence: 1 },
        Pending::DeleteTopic { sequence: 1 },
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let expected = serde_json::to_value(&pending).unwrap();
        router.state.topics[0].pending = Some(pending);
        router.expire_pending_deliveries(i64::MAX).unwrap();
        assert_eq!(
            serde_json::to_value(&router.state.topics[0].pending).unwrap(),
            expected
        );
        assert!(mutations(&harness).is_empty());
    }
}

fn refused_delivery_fixture(
    retry_after: Option<Duration>,
) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.batches.insert(
            Some("baseline".into()),
            batch(
                "finished",
                &[
                    ("reply", "first|refused|remainder"),
                    ("later", "NEXT REPLY"),
                ],
                false,
            ),
        );
        h.refuse_send_at = Some((h.send_attempts + 2, retry_after));
    }
    (directory, harness, router)
}

#[test]
fn rate_limited_reply_waits_then_sends_without_uncertainty() {
    let (_directory, harness, mut router) = refused_delivery_fixture(Some(Duration::from_secs(60)));
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(replies(&harness), ["first"]);
    // Within the platform's delay nothing is attempted.
    let attempts = harness.lock().send_attempts;
    router.tick().unwrap();
    assert_eq!(harness.lock().send_attempts, attempts);
    for until in router.reply_retry.values_mut() {
        *until = Instant::now();
    }
    router.tick().unwrap();
    assert_eq!(
        replies(&harness),
        ["first", "refused", "remainder", "NEXT REPLY"]
    );
    assert!(router.state.notices.is_empty());
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("finished"));
}

#[test]
fn refused_chunk_is_skipped_once_and_later_replies_continue() {
    let (directory, harness, mut router) = refused_delivery_fixture(None);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(replies(&harness), ["first", "remainder", "NEXT REPLY"]);
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    resumed.tick().unwrap();
    assert_eq!(replies(&harness), ["first", "remainder", "NEXT REPLY"]);
}

#[test]
fn unconfirmed_tool_image_does_not_hold_back_the_final_reply() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        let mut tool = batch("finished", &[("final", "DONE")], false);
        tool["messages"].as_array_mut().unwrap().insert(
            0,
            json!({"id":"tool-image","text":"",
                "images":[{"mime_type":"image/png","data":STANDARD.encode(image_bytes())},
                          {"mime_type":"image/png","data":STANDARD.encode(image_bytes())}]}),
        );
        h.batches.insert(Some("baseline".into()), tool);
        // The fake renders the empty text as one part; fail the first image.
        h.fail_send_at = Some(h.send_attempts + 2);
    }
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    let h = harness.lock();
    // Neither the unconfirmed image nor the rest of its message is replayed.
    assert!(h.sent_images.is_empty());
    drop(h);
    assert_eq!(replies(&harness), ["", "DONE"]);
    router.tick().unwrap();
    assert!(harness.lock().sent_images.is_empty());
    assert_eq!(replies(&harness), ["", "DONE"]);
}

#[test]
fn unconfirmed_final_text_still_pauses_without_replay() {
    let (_directory, harness, mut router) = uncertain_delivery_fixture();
    let attempts = harness.lock().send_attempts;
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_some());
    assert_eq!(harness.lock().send_attempts, attempts);
}

#[test]
fn an_unconfirmed_reply_holds_back_only_its_chat() {
    let (_directory, harness, mut router) = uncertain_delivery_fixture();
    let sends = harness.lock().send_attempts;
    // Its reply is never resent, and messaging stays available.
    router.tick().unwrap();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { chunk: 1, .. })
    ));
    assert_eq!(harness.lock().send_attempts, sends);
    // Any other uncertain operation still keeps messaging from saying so.
    router.state.topics[0].pending = Some(Pending::Blocked);
    router.save().unwrap();
    let error = router.tick().unwrap_err().to_string();
    assert!(
        error.contains("1 topics with a pending operation"),
        "{error}"
    );
}
