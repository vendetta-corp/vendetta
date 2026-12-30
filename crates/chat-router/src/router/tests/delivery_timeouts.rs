//! Uncertain deliveries that time out without replay.

use super::question_menus::sent_prompts;
use super::*;

fn uncertain_delivery_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture("idle");
    uncertain_delivery(&harness, &mut router);
    (directory, harness, router)
}

/// Leaves the second of a reply's three parts unconfirmed.
fn uncertain_delivery(harness: &Arc<Mutex<Harness>>, router: &mut Router) {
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
}

pub(super) fn age_pending_delivery(router: &mut Router) {
    let Some(Pending::Reply { started_ms, .. }) = &mut router.state.topics[0].pending else {
        panic!("missing pending reply");
    };
    *started_ms = Some(chrono::Utc::now().timestamp_millis() - 900_001);
    router.persist().unwrap();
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

/// The router that posted a reply ended before it was confirmed: the next one gives the
/// reply up at its first look, never sends it again, and takes the owner's message at once.
#[test]
fn a_reply_cut_off_by_a_restart_never_holds_its_chat() {
    for (platform, from_memory) in [("telegram", false), ("discord", false), ("app", true)] {
        let (directory, harness, router) = platform_fixture("idle", platform == "telegram");
        drop(router);
        {
            let mut h = harness.lock();
            h.discord = platform == "discord";
            h.shows_from_memory = from_memory;
        }
        let mut router = reopen(&directory, &harness);
        uncertain_delivery(&harness, &mut router);
        // Its own router still waits: what it sent may have arrived.
        router.tick().unwrap();
        assert!(router.state.topics[0].pending.is_some());
        let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        incoming.message_id = Some("1".into());
        incoming.text = Some("go on".into());
        drop(router);
        harness.lock().rich_updates.push(incoming);
        for _ in 0..2 {
            let mut resumed = reopen(&directory, &harness);
            resumed.tick().unwrap();
            assert!(resumed.state.topics[0].pending.is_none(), "{platform}");
            assert_eq!(sent_prompts(&harness), ["go on"], "{platform}");
            let sent = sent_text(&harness);
            assert!(!sent.iter().any(|text| text.contains("Nothing was sent")));
            for (text, times) in [
                ("first", 1),
                ("uncertain", 0),
                ("remainder", 0),
                ("NEXT REPLY", 1),
            ] {
                let told = sent.iter().filter(|sent| *sent == text).count();
                assert_eq!(told, times, "{platform} {text}");
            }
            assert_eq!(resumed.state.topics[0].cursor.as_deref(), Some("finished"));
        }
    }
}

#[test]
fn pending_delivery_timeout_initializes_undated_receipt_once() {
    let (_directory, harness, mut router) = uncertain_delivery_fixture();
    let Some(Pending::Reply { started_ms, .. }) = &mut router.state.topics[0].pending else {
        unreachable!()
    };
    *started_ms = None;
    router.persist().unwrap();
    let attempts = harness.lock().send_attempts;
    router.tick().unwrap();
    let Some(Pending::Reply {
        started_ms: Some(start),
        ..
    }) = router.state.topics[0].pending
    else {
        panic!("undated delivery must receive a durable start time");
    };
    router.tick().unwrap();
    assert!(
        matches!(router.state.topics[0].pending, Some(Pending::Reply { started_ms: Some(saved), .. }) if saved == start)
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
    router.persist().unwrap();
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
    router.persist().unwrap();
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
        Pending::Terminate {
            sequence: 1,
            delete: false,
            kept: false,
        },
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
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("finished"));
}

#[test]
fn a_reply_told_to_wait_longer_than_the_clock_counts_waits() {
    let (_directory, harness, mut router) = refused_delivery_fixture(Some(Duration::MAX));
    for _ in 0..2 {
        router.tick().unwrap();
        assert_eq!(replies(&harness), ["first"]);
    }
}

#[test]
fn reply_a_stop_left_unsent_is_sent_once_by_the_next_run() {
    for discord in [false, true] {
        let (directory, harness, mut router) = refused_delivery_fixture(Some(Duration::ZERO));
        harness.lock().discord = discord;
        router.tick().unwrap();
        assert!(router.state.topics[0].pending.is_none(), "{discord}");
        assert_eq!(replies(&harness), ["first"]);
        drop(router);
        harness.lock().discord = false;
        let mut resumed = reopen(&directory, &harness);
        resumed.tick().unwrap();
        assert_eq!(
            replies(&harness),
            ["first", "refused", "remainder", "NEXT REPLY"]
        );
    }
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
    // Nor does any other uncertain operation mark messaging unavailable: only its chat waits.
    router.state.topics[0].pending = Some(Pending::Blocked);
    router.persist().unwrap();
    router.tick().unwrap();
}

/// The agent exits, and its history entry names it.
fn exit_agent(harness: &Arc<Mutex<Harness>>) {
    let mut harness = harness.lock();
    let mut entry = harness.agents.remove(0);
    entry["id"] = json!("archive-a");
    entry["exited"] = json!(true);
    harness.history = vec![entry];
}

/// The router stops after telling an exited agent's answer and before saving
/// the cursor past it: the saved receipt keeps the answer from a second telling.
#[test]
fn an_exited_agents_answer_told_before_its_cursor_was_saved_is_told_once() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    // The first answer fills the tick, so it is told while the cursor waits.
    let chunks: Vec<_> = (0..CHUNKS_PER_DRAIN).map(|n| format!("a{n}")).collect();
    exit_agent(&harness);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "finished",
            &[("told", &chunks.join("|")), ("last", "LAST")],
            false,
        ),
    );
    router.tick().unwrap();
    assert_eq!(replies(&harness), chunks);
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("baseline"));
    let mut told = chunks;
    told.push("LAST".into());
    // The second restart is one after the cursor was saved.
    for _ in 0..2 {
        drop(router);
        router = reopen(&directory, &harness);
        router.tick().unwrap();
        assert_eq!(replies(&harness), told);
        assert_eq!(router.state.topics[0].cursor.as_deref(), Some("finished"));
        assert!(router.state.topics[0].closed);
    }
}

/// An exited agent's answer is cut off: the cursor stays before it and the chat
/// open until the delivery is given up, by a restart here. The rest of that
/// answer is dropped then, and the answers after it are told.
#[test]
fn an_exited_agents_answer_cut_off_keeps_its_cursor_and_chat_until_given_up() {
    let (directory, harness, mut router) = uncertain_delivery_fixture();
    exit_agent(&harness);
    router.tick().unwrap();
    assert_eq!(replies(&harness), ["first"]);
    assert_eq!(router.state.topics[0].cursor.as_deref(), Some("baseline"));
    assert!(!router.state.topics[0].closed);
    for _ in 0..2 {
        drop(router);
        router = reopen(&directory, &harness);
        router.tick().unwrap();
        assert_eq!(replies(&harness), ["first", "NEXT REPLY"]);
        assert_eq!(router.state.topics[0].cursor.as_deref(), Some("finished"));
        assert!(router.state.topics[0].closed);
    }
}
