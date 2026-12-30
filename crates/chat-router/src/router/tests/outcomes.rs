//! Input outcomes: receipts and reactions on the owner's message, never replayed.

use super::*;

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

/// Another worker's agent: while that worker does not answer, its prompt still
/// waits, and its fate shows once it answers again.
#[test]
fn a_prompt_whose_worker_does_not_answer_still_waits() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    let id = "00112233aabbccdd/5f-1";
    harness.lock().input_receipt =
        Some(json!({"id":"live-a","submitted":true,"prompt":id,"delivery":"waiting"}));
    harness.lock().unanswered = vec![id];
    update(&mut router, &harness, 42, "held prompt", false);
    router.tick().unwrap();
    router.receipts.due = true;
    router.tick().unwrap();
    let shown = |harness: &Arc<Mutex<Harness>>| harness.lock().input_deliveries.clone();
    let waiting = Some(crate::app_wire::Receipt::Waiting);
    assert_eq!(shown(&harness), [("owner-message-42".into(), waiting)]);
    // It asks for what it follows, no more.
    let asked = |harness: &Arc<Mutex<Harness>>| {
        let calls = &harness.lock().calls;
        let asked = calls.iter().filter(|(name, _)| name == "prompts");
        asked.map(|(_, args)| args.clone()).collect::<Vec<_>>()
    };
    assert_eq!(asked(&harness).last(), Some(&json!({"prompts": [id]})));
    // Not on every tick while nothing says it is back.
    let times = asked(&harness).len();
    router.tick().unwrap();
    assert_eq!(asked(&harness).len(), times);
    harness.lock().unanswered.clear();
    harness.lock().prompts = vec![json!({"prompt":id,"delivery":"read"})];
    router.receipts.due = true;
    router.tick().unwrap();
    let read = Some(crate::app_wire::Receipt::Read);
    assert_eq!(
        shown(&harness).last(),
        Some(&("owner-message-42".into(), read))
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
        // Not a clean refusal: unconfirmed, marked on its message, never resent.
        router.tick().unwrap();
        assert!(router.state.topics[0].pending.is_none(), "{receipt}");
        let marked = vec![(
            router.state.topics[0].destination.clone().unwrap(),
            "owner-message-42".to_owned(),
            InputOutcome::Rejected,
        )];
        assert_eq!(harness.lock().acknowledgments, marked, "{receipt}");
        assert!(
            sent_text(&harness)
                .iter()
                .any(|text| text == crate::router::input::UNCONFIRMED),
            "{receipt}"
        );
        drop(router);
        let mut router = reopen(&directory, &harness);
        let _ = router.tick();
        assert_eq!(mutations(&harness).len(), 1, "{receipt}");
        assert_eq!(harness.lock().acknowledgments, marked, "{receipt}");
    }
}

#[test]
fn confirmed_preflight_refusals_react_without_submitting() {
    for refusal in [
        "invalid",
        "oversized",
        "blocked",
        "identity",
        "photo",
        "voice-unconfigured",
        "voice-download",
        "transcription",
        "empty-transcription",
        "question-mismatch",
        "stale-reply",
        "empty-queue",
    ] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        if refusal == "question-mismatch" {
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
                harness.lock().change_before_send = Some((2, vec![changed]));
            }
            "photo" => {
                incoming.photo = Some(vendetta_media::RemotePhoto {
                    id: "missing-photo".into(),
                    unique_id: "photo".into(),
                    size: None,
                })
            }
            "voice-unconfigured" | "voice-download" | "transcription" | "empty-transcription" => {
                incoming.text = None;
                incoming.voice = Some(vendetta_media::RemoteVoice {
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
        "unknown",
        "rejected",
        "uncertain",
        "shutdown",
        "save-failure",
    ] {
        let (directory, harness, mut router) = platform_fixture(
            if boundary == "unknown" {
                "unknown"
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
                incoming.callback = Some(super::super::super::Callback {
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
            matches!(boundary, "shutdown" | "save-failure"),
            "{boundary}"
        );
        // An unconfirmed delivery marks its message, never resent.
        let expected = if matches!(boundary, "rejected" | "uncertain") {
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
                incoming.photo = Some(vendetta_media::RemotePhoto {
                    id: "photo".into(),
                    unique_id: "private-photo".into(),
                    size: None,
                });
            }
            harness.lock().rich_updates.push(incoming);
        }
        router.tick().unwrap();
        router.tick().unwrap();
        settle_voice(&mut router).unwrap();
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
        // An unconfirmed answer marks its message and never blocks the chat.
        router.tick().unwrap();
        assert_eq!(native_answers(&harness).len(), 1, "{outcome}");
        let expected = if matches!(outcome, "accepted" | "rejected" | "uncertain" | "wrong-id") {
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

fn send_now(harness: &Arc<Mutex<Harness>>, sequence: i64, destination: Destination, message: &str) {
    let mut press = rich_update(sequence, destination);
    press.message_id = None;
    press.callback = Some(crate::Callback {
        id: format!("callback-{sequence}"),
        data: crate::SEND_NOW.into(),
        message_id: message.into(),
    });
    harness.lock().rich_updates.push(press);
}

pub(super) fn cancel(
    harness: &Arc<Mutex<Harness>>,
    sequence: i64,
    destination: Destination,
    message: &str,
) {
    let mut press = rich_update(sequence, destination);
    press.message_id = None;
    press.callback = Some(crate::Callback {
        id: format!("callback-{sequence}"),
        data: crate::CANCEL_WAITING.into(),
        message_id: message.into(),
    });
    harness.lock().rich_updates.push(press);
}

fn cancels(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "cancel_prompt")
        .map(|(_, args)| args.clone())
        .collect()
}

fn told(harness: &Arc<Mutex<Harness>>, text: &str) -> bool {
    harness
        .lock()
        .callbacks
        .iter()
        .any(|(_, said)| said.contains(text))
}

#[test]
fn cancel_withdraws_a_prompt_the_worker_holds_and_marks_it_cancelled() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().input_receipt =
        Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
    harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"waiting","cancellable":true})];
    update(&mut router, &harness, 42, "waiting prompt", false);
    router.tick().unwrap();
    // The worker can still withdraw it: Cancel is offered, once.
    router.receipts.due = true;
    router.tick().unwrap();
    assert_eq!(harness.lock().cancellables, ["owner-message-42"]);
    // One nothing here follows cancels nothing.
    cancel(&harness, 43, destination.clone(), "owner-message-7");
    router.tick().unwrap();
    assert!(cancels(&harness).is_empty());
    assert!(!told(&harness, "no longer waiting"));
    cancel(&harness, 44, destination.clone(), "owner-message-42");
    router.tick().unwrap();
    assert_eq!(cancels(&harness), [json!({"prompt":"p1"})]);
    assert!(told(&harness, "Cancelled. It will not be sent."));
    assert_eq!(
        harness.lock().input_deliveries.last(),
        Some(&(
            "owner-message-42".into(),
            Some(crate::app_wire::Receipt::Cancelled)
        ))
    );
    // It waits no more: a second press asks nothing of the worker.
    cancel(&harness, 45, destination, "owner-message-42");
    router.tick().unwrap();
    assert_eq!(cancels(&harness).len(), 1);
    assert!(told(&harness, "no longer waiting"));
}

/// Issue 879: the message shows waiting, and nothing here follows it.
#[test]
fn cancel_on_a_prompt_no_longer_followed_ends_its_wait() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    cancel(&harness, 43, destination, "owner-message-42");
    router.tick().unwrap();
    // Lost track of, it may still go: nothing says that it doesn't wait.
    assert!(told(&harness, "may still be delivered"));
    assert!(!told(&harness, "no longer waiting"));
    assert!(cancels(&harness).is_empty());
    assert_eq!(
        harness.lock().input_deliveries,
        [("owner-message-42".into(), None)]
    );
}

/// What waited is followed over a restart by its ID, its text never saved.
#[test]
fn a_restarted_router_follows_what_waits_and_says_what_nobody_knows() {
    let (directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    for (sequence, id) in [(42, "p1"), (43, "p2"), (44, "p3")] {
        harness.lock().input_receipt =
            Some(json!({"id":"live-a","submitted":true,"prompt":id,"delivery":"waiting"}));
        harness
            .lock()
            .prompts
            .push(json!({"prompt":id,"delivery":"waiting","cancellable":true}));
        update(&mut router, &harness, sequence, "a private prompt", false);
        router.tick().unwrap();
    }
    drop(router);
    let saved = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(saved.contains("p1") && !saved.contains("a private prompt"));
    // Meanwhile the agent took one, and the worker forgot another.
    harness.lock().prompts = vec![
        json!({"prompt":"p1","delivery":"waiting","cancellable":true}),
        json!({"prompt":"p2","delivery":"read"}),
    ];
    harness.lock().input_deliveries.clear();
    harness.lock().cancellables.clear();
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    use crate::app_wire::Receipt;
    assert_eq!(
        harness.lock().input_deliveries,
        [
            ("owner-message-42".into(), Some(Receipt::Waiting)),
            ("owner-message-43".into(), Some(Receipt::Read)),
            ("owner-message-44".into(), None),
        ]
    );
    assert_eq!(harness.lock().cancellables, ["owner-message-42"]);
    let said = |harness: &Arc<Mutex<Harness>>| {
        let sent = &harness.lock().sent;
        let told = sent.iter().filter_map(|value| value["text"].as_str());
        told.filter(|text| text.contains("may still be delivered"))
            .count()
    };
    assert_eq!(said(&harness), 1);
    // Its worker may have left, or its sandbox gone: that is all that is known.
    let restarted = |value: &Value| value["text"].to_string().contains("restarted");
    assert!(!harness.lock().sent.iter().any(restarted));
    cancel(&harness, 45, destination, "owner-message-42");
    router.tick().unwrap();
    assert_eq!(cancels(&harness), [json!({"prompt":"p1"})]);
    // Settled, each is told once: another restart says nothing more.
    let shown = harness.lock().input_deliveries.len();
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().input_deliveries.len(), shown);
    assert_eq!(said(&harness), 1);
    let harness = harness.lock();
    let sends = harness.calls.iter().filter(|(to, _)| to == "send_message");
    assert_eq!(sends.count(), 3, "nothing is sent again");
}

#[test]
fn cancel_too_late_leaves_the_prompt_as_it_went() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().input_receipt =
        Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
    harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"waiting"})];
    update(&mut router, &harness, 42, "waiting prompt", false);
    router.tick().unwrap();
    // Not one the worker can withdraw: no Cancel offered.
    assert!(harness.lock().cancellables.is_empty());
    // A stale press: the agent took it meanwhile, and the worker refuses.
    harness.lock().cancel_reply = Some(json!({"prompt":"p1","cancelled":false,"reason":"read"}));
    cancel(&harness, 43, destination, "owner-message-42");
    router.tick().unwrap();
    assert!(told(&harness, "already went to the agent"));
    assert!(
        !harness
            .lock()
            .input_deliveries
            .iter()
            .any(|(_, delivery)| *delivery == Some(crate::app_wire::Receipt::Cancelled))
    );
    // Its real fate shows as the worker reports it.
    harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"read"})];
    router.tick().unwrap();
    assert_eq!(
        harness.lock().input_deliveries.last(),
        Some(&(
            "owner-message-42".into(),
            Some(crate::app_wire::Receipt::Read)
        ))
    );
}

#[test]
fn a_cancel_that_did_nothing_says_what_became_of_the_prompt() {
    let cases = [
        (
            json!({"reason": "delivered"}),
            "It already went to the agent.",
        ),
        (json!({"reason": "cancelled"}), "It was already cancelled."),
        (json!({"reason": "dropped"}), "the agent dropped it"),
        (
            json!({"reason": "gone"}),
            "The agent it waited for has ended.",
        ),
        (
            json!({"reason": "not_cancellable"}),
            "Vendetta can't take it back",
        ),
        (
            json!({"reason": "unknown"}),
            "no longer knows what became of it",
        ),
        (json!({}), "no longer knows what became of it"),
    ];
    for (mut reply, said) in cases {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        harness.lock().holds_behind_questions = true;
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        harness.lock().input_receipt =
            Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
        harness.lock().prompts =
            vec![json!({"prompt":"p1","delivery":"waiting","cancellable":true})];
        update(&mut router, &harness, 42, "waiting prompt", false);
        router.tick().unwrap();
        reply["prompt"] = json!("p1");
        reply["cancelled"] = json!(false);
        harness.lock().cancel_reply = Some(reply);
        cancel(&harness, 43, destination, "owner-message-42");
        router.tick().unwrap();
        assert!(
            told(&harness, said),
            "{said}: {:?}",
            harness.lock().callbacks
        );
        assert!(!told(&harness, "It will not be sent"));
    }
}

fn interrupts(harness: &Arc<Mutex<Harness>>) -> usize {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "interrupt_agent")
        .count()
}

#[test]
fn send_now_stops_the_turn_for_a_waiting_prompt_only() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().input_receipt =
        Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
    harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"waiting"})];
    update(&mut router, &harness, 42, "waiting prompt", false);
    router.tick().unwrap();
    // A message that never waited, or another chat's, stops nothing.
    send_now(&harness, 43, destination.clone(), "owner-message-7");
    router.tick().unwrap();
    assert!(told(&harness, "can't send it sooner"));
    assert_eq!(interrupts(&harness), 0);
    // The waiting one stops the running turn, once, so it goes next.
    send_now(&harness, 44, destination.clone(), "owner-message-42");
    router.tick().unwrap();
    assert_eq!(interrupts(&harness), 1);
    assert!(
        harness
            .lock()
            .callbacks
            .iter()
            .any(|(_, text)| text.contains("your message goes next"))
    );
    assert!(router.state.topics[0].pending.is_none());
    // Read: it waits no more, and a late press stops nothing.
    harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"read"})];
    router.receipts.due = true;
    router.tick().unwrap();
    send_now(&harness, 45, destination, "owner-message-42");
    router.tick().unwrap();
    assert_eq!(interrupts(&harness), 1);
}

/// Without a terminal a harness that does it in none sends what waits, through its keeper.
#[test]
fn an_agent_without_a_terminal_takes_send_now_whatever_its_harness_does_in_one() {
    for headless in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        {
            let mut harness = harness.lock();
            harness.agents[0]["provider"] = json!("agy");
            harness.agents[0]["headless"] = json!(headless);
            harness.input_receipt =
                Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
            harness.prompts = vec![json!({"prompt":"p1","delivery":"waiting"})];
        }
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        update(&mut router, &harness, 42, "waiting prompt", false);
        router.tick().unwrap();
        send_now(&harness, 43, destination, "owner-message-42");
        router.tick().unwrap();
        assert_eq!(interrupts(&harness), usize::from(headless));
        assert_eq!(told(&harness, "cannot be sent sooner"), !headless);
    }
}

/// The owner's message joins the running turn between their Send now press
/// and the interrupt reaching the agent: the turn that took it goes on, as
/// stopping it would leave the message unanswered (issue 518's 10 silent
/// minutes).
#[test]
fn send_now_leaves_running_the_turn_that_already_took_the_message() {
    // The pressed message joined the turn; or an earlier one did, and the
    // pressed one still waits for the turn's end.
    for (reason, said) in [
        ("taken", "already has your message"),
        (
            "after_turn",
            "already took an earlier message; this one goes when it ends",
        ),
        (
            "transcribing",
            "is being transcribed. Your message still waits",
        ),
    ] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        harness.lock().input_receipt =
            Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
        harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"waiting"})];
        update(&mut router, &harness, 42, "waiting prompt", false);
        router.tick().unwrap();
        harness.lock().send_now_refused = Some(reason);
        send_now(&harness, 43, destination, "owner-message-42");
        router.tick().unwrap();
        let asked: Vec<Value> = harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "interrupt_agent")
            .map(|(_, args)| args.clone())
            .collect();
        // The pressed prompt is named, so the agent's bridge tells which.
        assert_eq!(asked, [json!({"id":"live-a","held":"p1"})]);
        assert!(told(&harness, said), "{reason}");
        assert!(!told(&harness, "your message goes next"));
        // Nothing is left unresolved: the chat goes on as before.
        assert!(router.state.topics[0].pending.is_none());
    }
}

#[test]
fn send_now_stops_nothing_while_the_agent_is_not_mid_turn() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().input_receipt =
        Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
    harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"waiting"})];
    update(&mut router, &harness, 42, "waiting prompt", false);
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("idle");
    send_now(&harness, 43, destination, "owner-message-42");
    router.tick().unwrap();
    assert_eq!(interrupts(&harness), 0);
    assert!(
        harness
            .lock()
            .callbacks
            .iter()
            .any(|(_, text)| text.contains("not mid-turn"))
    );
}

#[test]
fn send_now_whose_interrupt_fails_releases_the_chat_when_the_turn_ends() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness.lock().input_receipt =
        Some(json!({"id":"live-a","submitted":true,"prompt":"p1","delivery":"waiting"}));
    harness.lock().prompts = vec![json!({"prompt":"p1","delivery":"waiting"})];
    update(&mut router, &harness, 42, "waiting prompt", false);
    router.tick().unwrap();
    // The worker's interrupt errors: whether it reached the agent is unknown.
    harness.lock().fail_interrupt = true;
    send_now(&harness, 43, destination, "owner-message-42");
    router.tick().unwrap();
    assert_eq!(interrupts(&harness), 1);
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Interrupt { sequence: 43 })
    ));
    // Still mid-turn: the fence holds its own chat, and messaging stays available.
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_some());
    // The turn ends: the interrupt can do nothing more, so the chat is free
    // at once, its turn end delivered, and nothing is sent again.
    harness.lock().agents[0]["state"] = json!("idle");
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.topics[0].running.is_none());
    assert_eq!(interrupts(&harness), 1);
}

/// The chat bound to `conversation-b`, beside `conversation-a`'s.
fn second_chat(router: &mut Router, harness: &Arc<Mutex<Harness>>) -> Destination {
    let mut other = project_agent("project", "b");
    other["provider"] = json!("omp");
    harness.lock().agents.push(other);
    router.tick().unwrap();
    router
        .state
        .topics
        .iter()
        .find(|topic| topic.conversation_key == "conversation-b")
        .and_then(|topic| topic.destination.clone())
        .unwrap()
}

/// An uncertain interrupt, as on 2026-11-29: the worker's call errored.
fn uncertain_interrupt(router: &mut Router, harness: &Arc<Mutex<Harness>>) {
    harness.lock().fail_interrupt = true;
    update(router, harness, 42, "/stop", false);
    // That update's own tick reports it failed.
    assert!(router.tick().is_err());
    harness.lock().fail_interrupt = false;
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Interrupt { sequence: 42 })
    ));
}

#[test]
fn an_uncertain_interrupt_holds_back_only_its_own_chat() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    let other = second_chat(&mut router, &harness);
    uncertain_interrupt(&mut router, &harness);
    // Every tick stays healthy while the turn runs on, and another chat's
    // prompt goes to its agent.
    harness
        .lock()
        .updates
        .push((43, "for the other agent".into(), other, true));
    router.tick().unwrap();
    router.tick().unwrap();
    let sent: Vec<Value> = harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "send_message")
        .map(|(_, args)| args.clone())
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["id"], "live-b");
    assert!(router.state.topics[0].pending.is_some());
}

#[test]
fn the_owners_stop_supersedes_an_uncertain_interrupt() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    uncertain_interrupt(&mut router, &harness);
    assert_eq!(interrupts(&harness), 1);
    // Pressed again, /stop is sent again rather than refused, and settles.
    update(&mut router, &harness, 43, "/stop", false);
    router.tick().unwrap();
    assert_eq!(interrupts(&harness), 2);
    assert!(router.state.topics[0].pending.is_none());
    assert!(harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("Interrupt sent"))
    }));
}

#[test]
fn an_uncertain_interrupt_settles_once_its_process_exited() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    uncertain_interrupt(&mut router, &harness);
    // Gone from the list without word of its exit: the fence holds.
    let gone = harness.lock().agents.remove(0);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_some());
    // History says that exact process exited, as after the app's Stop.
    let mut exited = gone;
    exited["exited"] = json!(true);
    harness.lock().history.push(exited);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(interrupts(&harness), 1, "never sent again");
}

#[test]
fn delivery_diagnostics_tell_a_refusal_from_a_reaction_lost_after_acceptance() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    harness.lock().fail_acknowledgment = true;
    let records = delivery_diagnostics::capture(|| {
        update(&mut router, &harness, 42, "PRIVATE_REFUSED\u{1}", false);
        router.tick().unwrap();
        update(&mut router, &harness, 43, "PRIVATE_ACCEPTED", false);
        router.tick().unwrap();
    });
    let events = |sequence: i64| -> Vec<&str> {
        records
            .iter()
            .filter(|record| record["sequence"] == sequence)
            .map(|record| record["event"].as_str().unwrap())
            .collect()
    };
    assert_eq!(
        events(42),
        ["received", "rejected", "reaction_failed", "handled"]
    );
    assert_eq!(
        events(43),
        [
            "received",
            "dispatching",
            "accepted",
            "reaction_failed",
            "handled"
        ]
    );
    assert_eq!(mutations(&harness).len(), 1, "The refused prompt was sent");
    let written = serde_json::to_string(&records).unwrap();
    assert!(!written.contains("PRIVATE_"));
}
