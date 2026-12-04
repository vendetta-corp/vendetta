//! Running-turn progress: commentary, edits, retries, and finals kept separate.

use super::*;

#[test]
fn selected_transcript_progress_edits_once_and_keeps_finals_separate() {
    for commentary in [false, true] {
        for reasoning in [false, true] {
            let (_directory, harness, mut router) = fixture("idle");
            router.configure_progress(vendetta_protocol::ProgressContent {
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
    for provider in ["omp", "codex", "claude", "opencode", "gemini"] {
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
fn progress_held_back_by_pacing_shows_before_the_final_reply_ends_the_turn() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("running");
    commentary(&harness, "turn-1", "");
    router.tick().unwrap();
    commentary(&harness, "turn-1", "Checking the configuration");
    router.tick().unwrap();
    let (_, running_id) = harness.lock().tracked[0].clone();
    // Read as still running, its last reasoning waits for the next paced
    // edit while its final reply is already written.
    commentary(&harness, "turn-1", "Final reasoning");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("finished", &[("final", "Final answer")], false),
    );
    router.tick().unwrap();
    // The next read is another turn's.
    harness.lock().agents[0]["state"] = json!("input");
    commentary(&harness, "turn-2", "");
    router.tick().unwrap();
    let harness = harness.lock();
    assert!(
        harness.edits.iter().any(|(_, id, value)| id == &running_id
            && value["text"].as_str().unwrap().ends_with("Final reasoning")),
        "{:?}",
        harness.edits
    );
    assert!(
        harness
            .sent
            .iter()
            .any(|value| value["text"] == "Final answer" && value["markdown"] == true)
    );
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
