//! The idle timeout: pausing inactive agents and resuming them on a message.

use super::*;

fn idle_fixture() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    harness.lock().idle_eligible = true;
    harness.lock().agents[0]["cwd"] = json!("/owned");
    router.configure_idle_timeout(super::super::super::IdleTimeoutSettings {
        enabled: true,
        timeout_secs: 10,
    });
    router.tick().unwrap();
    (directory, harness, router)
}

fn age_idle(router: &mut Router) {
    router
        .state
        .idle_observations
        .get_mut("conversation-a")
        .unwrap()
        .since_ms = chrono::Utc::now().timestamp_millis() - 11_000;
}

fn idle_close_calls(harness: &Arc<Mutex<Harness>>) -> Vec<Value> {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, _)| name == "close_idle_agent")
        .map(|(_, args)| args.clone())
        .collect()
}

#[test]
fn idle_timeout_skips_manager_while_team_works() {
    let (_directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    // One that only waits for the owner keeps its manager too.
    harness.lock().agents[0]["team_member"] =
        json!({"state": "approval", "text": "Worker needs a sign-in"});
    router.check_idle_timeouts().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
    assert!(router.state.idle_observations.is_empty());
    harness.lock().agents[0]["team_member"] = json!(null);
    router.check_idle_timeouts().unwrap();
    age_idle(&mut router);
    router.check_idle_timeouts().unwrap();
    assert_eq!(idle_close_calls(&harness).len(), 1);
}

#[test]
fn idle_timeout_disabled_and_reenabled_start_a_full_observation_grace() {
    let (_directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    router.configure_idle_timeout(super::super::super::IdleTimeoutSettings {
        enabled: false,
        timeout_secs: 10,
    });
    router.check_idle_timeouts().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
    assert!(router.state.idle_observations.is_empty());
    router.configure_idle_timeout(super::super::super::IdleTimeoutSettings {
        enabled: true,
        timeout_secs: 10,
    });
    router.check_idle_timeouts().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
    age_idle(&mut router);
    // Reapplying unchanged configuration must not turn polling into a heartbeat.
    router.configure_idle_timeout(super::super::super::IdleTimeoutSettings {
        enabled: true,
        timeout_secs: 10,
    });
    router.check_idle_timeouts().unwrap();
    assert_eq!(idle_close_calls(&harness).len(), 1);
}

#[test]
fn idle_timeout_true_activity_resets_but_status_heartbeat_does_not() {
    let (directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    harness.lock().idle_activity = Some("new owner turn".into());
    router.check_idle_timeouts().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
    age_idle(&mut router);
    harness.lock().agents[0]["updated_ms"] = json!(i64::MAX);
    harness.lock().idle_state_path = Some(directory.path().join("state.json"));
    router.check_idle_timeouts().unwrap();
    assert_eq!(
        idle_close_calls(&harness),
        [json!({"id":"live-a","activity_key":"new owner turn"})]
    );
}

#[test]
fn idle_timeout_unrelated_pending_reply_does_not_reset_elapsed_grace() {
    let (_directory, harness, mut router) = idle_fixture();
    let mut stale: Topic =
        serde_json::from_value(serde_json::to_value(&router.state.topics[0]).unwrap()).unwrap();
    stale.conversation_key = "stale-conversation".into();
    stale.process_key = "stale-process".into();
    stale.destination.as_mut().unwrap().thread = Some("999".into());
    stale.pending = Some(Pending::Reply {
        message_id: "uncertain-reply".into(),
        chunk: 0,
        started_ms: Some(chrono::Utc::now().timestamp_millis()),
    });
    router.state.topics.push(stale);
    age_idle(&mut router);
    router.tick().unwrap();
    assert_eq!(idle_close_calls(&harness).len(), 1);
    assert!(matches!(
        router.state.topics[1].pending,
        Some(Pending::Reply { .. })
    ));
}

#[test]
fn idle_timeout_uncertain_running_delivery_blocks_only_its_conversation() {
    let (_directory, harness, mut router) = idle_fixture();
    router.state.topics[0].running = Some(RunningMessage {
        process_key: "process-a".into(),
        turn_id: None,
        message_id: None,
        additional_message_ids: Vec::new(),
        uncertain: true,
    });
    age_idle(&mut router);
    router.check_idle_timeouts().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
    assert!(
        !router
            .state
            .idle_observations
            .contains_key("conversation-a")
    );
}

#[test]
fn idle_timeout_excludes_protected_unbound_unsafe_and_uncertain_conversations() {
    for guard in [
        "master",
        "discord",
        "unbound",
        "provisional",
        "unsafe",
        "question",
        "pending",
    ] {
        let (_directory, harness, mut router) = idle_fixture();
        age_idle(&mut router);
        match guard {
            "master" => configure_master(&harness, &mut router),
            "discord" => harness.lock().telegram = false,
            "unbound" => router.state.topics[0].destination = None,
            "provisional" => router.state.topics[0].session_known = false,
            "unsafe" => harness.lock().idle_eligible = false,
            "question" => harness.lock().agents[0]["question_pending"] = json!(true),
            "pending" => router.state.topics[0].pending = Some(Pending::Input { sequence: 0 }),
            _ => unreachable!(),
        }
        router.check_idle_timeouts().unwrap();
        assert!(idle_close_calls(&harness).is_empty(), "{guard}");
        assert!(router.state.idle_observations.is_empty(), "{guard}");
    }
}

#[test]
fn idle_timeout_unsafe_observation_discards_previously_elapsed_grace() {
    let (_directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    harness.lock().idle_eligible = false;
    router.check_idle_timeouts().unwrap();
    harness.lock().idle_eligible = true;
    router.check_idle_timeouts().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
}

fn reopen_idle(directory: &TempDir, harness: &Arc<Mutex<Harness>>) -> Router {
    let mut router = reopen(directory, harness);
    router.configure_idle_timeout(super::super::super::IdleTimeoutSettings {
        enabled: true,
        timeout_secs: 10,
    });
    router
}

#[test]
fn idle_timeout_restart_keeps_elapsed_inactivity() {
    let (directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    router.persist().unwrap();
    drop(router);
    let mut router = reopen_idle(&directory, &harness);
    router.check_idle_timeouts().unwrap();
    assert_eq!(
        idle_close_calls(&harness),
        [json!({"id":"live-a","activity_key":"baseline"})]
    );
}

#[test]
fn idle_timeout_activity_or_a_new_process_during_downtime_restarts_grace() {
    for change in ["activity", "process", "clock"] {
        let (directory, harness, mut router) = idle_fixture();
        age_idle(&mut router);
        if change == "clock" {
            router
                .state
                .idle_observations
                .get_mut("conversation-a")
                .unwrap()
                .since_ms = i64::MAX;
        }
        router.persist().unwrap();
        drop(router);
        match change {
            "activity" => harness.lock().idle_activity = Some("turn while stopped".into()),
            "process" => harness.lock().agents[0]["process_key"] = json!("process-b"),
            _ => {}
        }
        let mut router = reopen_idle(&directory, &harness);
        if change == "process" {
            // Process promotion rebinds the topic; the observation keeps the old process.
            router.state.topics[0].process_key = "process-b".into();
        }
        router.check_idle_timeouts().unwrap();
        assert!(idle_close_calls(&harness).is_empty(), "{change}");
        let since = router.state.idle_observations["conversation-a"].since_ms;
        assert!(
            chrono::Utc::now().timestamp_millis() - since < 5_000,
            "{change}"
        );
    }
}

#[test]
fn idle_timeout_owner_input_wins_over_same_tick_expiry_and_duplicate_update() {
    let (_directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    update(
        &mut router,
        &harness,
        1,
        "owner reached deadline first",
        false,
    );
    update(
        &mut router,
        &harness,
        1,
        "owner reached deadline first",
        false,
    );
    router.tick().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
    assert_eq!(
        mutations(&harness),
        [(
            "send_message".into(),
            json!({"id":"live-a","text":"owner reached deadline first"})
        )]
    );
}

#[test]
fn idle_timeout_rejection_and_persistence_failure_never_repeat_shutdown() {
    let (directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    harness.lock().reject_close = true;
    router.check_idle_timeouts().unwrap();
    assert!(router.state.idle_stops.is_empty());
    harness.lock().reject_close = false;
    router.check_idle_timeouts().unwrap();
    age_idle(&mut router);
    fs::write(directory.path().join("state.json"), b"external repair").unwrap();
    assert!(router.check_idle_timeouts().is_err());
    assert_eq!(idle_close_calls(&harness).len(), 1);
}

#[test]
fn idle_timeout_uncertain_signal_survives_restart_without_resignaling() {
    let (directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    harness.lock().fail_close = true;
    assert!(router.check_idle_timeouts().is_err());
    assert!(router.idle_exit_unconfirmed("conversation-a", "process-a"));
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().fail_close = false;
    router.check_idle_timeouts().unwrap();
    assert_eq!(idle_close_calls(&harness).len(), 1);
    assert!(router.idle_exit_unconfirmed("conversation-a", "process-a"));
    // Missing discovery alone is not exit proof; only exact saved lifetime is.
    let mut entry = harness.lock().agents[0].clone();
    harness.lock().agents.clear();
    entry["exited"] = json!(false);
    harness.lock().history = vec![entry.clone()];
    router.check_idle_timeouts().unwrap();
    assert!(router.idle_exit_unconfirmed("conversation-a", "process-a"));
    entry["exited"] = json!(true);
    harness.lock().history = vec![entry];
    router.check_idle_timeouts().unwrap();
    router.check_idle_timeouts().unwrap();
    assert_eq!(idle_close_calls(&harness).len(), 1);
    assert!(!router.idle_exit_unconfirmed("conversation-a", "process-a"));
}

#[test]
fn idle_timeout_is_invisible_through_archive_and_restart() {
    let (directory, harness, mut router) = idle_fixture();
    let name = router.state.topics[0].name.clone();
    let destination = router.state.topics[0].destination.clone();
    let sent = harness.lock().sent.clone();
    let renamed = harness.lock().renamed.clone();
    let attempts = harness.lock().send_attempts;
    harness.lock().fail_send_at = Some(attempts + 1);
    age_idle(&mut router);
    router.check_idle_timeouts().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].closed);
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().sent, sent);
    assert_eq!(harness.lock().renamed, renamed);
    assert_eq!(harness.lock().send_attempts, attempts);
    assert_eq!(idle_close_calls(&harness).len(), 1);
    assert_eq!(router.state.topics[0].name, name);
    assert_eq!(router.state.topics[0].destination, destination);
}

#[test]
fn idle_timeout_stop_restart_normal_prompts_resume_same_conversation_once_in_order() {
    let (directory, harness, mut router) = idle_fixture();
    let destination = router.state.topics[0].destination.clone();
    let mut resumed = harness.lock().agents[0].clone();
    resumed["id"] = json!("resumed");
    resumed["process_key"] = json!("process-resumed");
    age_idle(&mut router);
    router.check_idle_timeouts().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().resumed_agents = Some(vec![resumed]);
    update(&mut router, &harness, 1, "original after timeout", false);
    update(&mut router, &harness, 1, "original after timeout", false);
    update(&mut router, &harness, 2, "ordered next prompt", false);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness).len(), 1);
    assert_eq!(
        mutations(&harness),
        [
            (
                "send_message".into(),
                json!({"id":"resumed","text":"original after timeout"})
            ),
            (
                "send_message".into(),
                json!({"id":"resumed","text":"ordered next prompt"})
            ),
        ]
    );
    assert_eq!(router.state.topics[0].conversation_key, "conversation-a");
    assert_eq!(router.state.topics[0].destination, destination);
}

#[test]
fn idle_timeout_blocked_resume_holds_original_and_concurrent_prompt_in_order() {
    let (directory, harness, mut router) = idle_fixture();
    prepare_dead_resume(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
    update(&mut router, &harness, 1, "private original held", false);
    update(&mut router, &harness, 2, "private second held", false);
    update(&mut router, &harness, 2, "private second held", false);
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    assert_eq!(resume_calls(&harness).len(), 1);
    let stored = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!stored.contains("private original held") && !stored.contains("private second held"));
    harness.lock().agents[0]["state"] = json!("idle");
    let _ = router.tick();
    let _ = router.tick();
    let _ = router.tick();
    assert_eq!(resume_calls(&harness).len(), 1);
    assert_eq!(
        mutations(&harness),
        [
            (
                "send_message".into(),
                json!({"id":"resumed","text":"private original held"})
            ),
            (
                "send_message".into(),
                json!({"id":"resumed","text":"private second held"})
            ),
        ]
    );
    assert!(router.state.held_inputs.is_empty());
}

#[test]
fn idle_timeout_held_prompts_lost_on_restart_are_explained_not_replayed() {
    let (directory, harness, mut router) = idle_fixture();
    prepare_dead_resume(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
    update(&mut router, &harness, 1, "held original", false);
    update(&mut router, &harness, 2, "held second", false);
    let _ = router.tick();
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().agents[0]["state"] = json!("idle");
    let _ = router.tick();
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    assert_eq!(resume_calls(&harness).len(), 1);
    assert!(harness.lock().sent.iter().any(|part| {
        part["text"]
            .as_str()
            .is_some_and(|text| text.contains("2 unsent prompt(s)"))
    }));
    update(
        &mut router,
        &harness,
        3,
        "owner retries after restart",
        false,
    );
    let _ = router.tick();
    assert_eq!(
        mutations(&harness),
        [(
            "send_message".into(),
            json!({"id":"resumed","text":"owner retries after restart"})
        )]
    );
    assert!(router.state.held_inputs.is_empty());
}

#[test]
fn idle_timeout_unconfirmed_held_submission_never_blocks_later_queued_input() {
    let (_directory, harness, mut router) = idle_fixture();
    prepare_dead_resume(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
    update(&mut router, &harness, 1, "uncertain first", false);
    update(&mut router, &harness, 2, "must stay held", false);
    let _ = router.tick();
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().fail_input = true;
    let _ = router.tick();
    harness.lock().fail_input = false;
    let _ = router.tick();
    let _ = router.tick();
    // The unconfirmed one is never resent; the held one after it goes.
    assert_eq!(
        mutations(&harness),
        [
            (
                "send_message".into(),
                json!({"id":"resumed","text":"uncertain first"})
            ),
            (
                "send_message".into(),
                json!({"id":"resumed","text":"must stay held"})
            )
        ]
    );
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn idle_timeout_held_queue_rejects_only_overflow_and_never_duplicates() {
    let (_directory, harness, mut router) = idle_fixture();
    prepare_dead_resume(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
    for sequence in 1..=17 {
        update(
            &mut router,
            &harness,
            sequence,
            &format!("queued-{sequence}"),
            false,
        );
    }
    let _ = router.tick();
    let _ = router.tick();
    let metadata = serde_json::to_value(&router.state).unwrap();
    assert_eq!(
        metadata["held_inputs"][0]["sequences"],
        json!((1..=16).collect::<Vec<_>>())
    );
    assert!(
        harness
            .lock()
            .acknowledgments
            .iter()
            .any(|(_, id, outcome)| id == "owner-message-17" && *outcome == InputOutcome::Rejected)
    );
    harness.lock().agents[0]["state"] = json!("idle");
    for _ in 0..18 {
        let _ = router.tick();
    }
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 16);
    for (index, (name, args)) in sent.iter().enumerate() {
        assert_eq!(name, "send_message");
        assert_eq!(args["text"], format!("queued-{}", index + 1));
    }
    assert_eq!(resume_calls(&harness).len(), 1);
}

#[test]
fn idle_timeout_held_prompt_never_retargets_a_replaced_process() {
    let (_directory, harness, mut router) = idle_fixture();
    prepare_dead_resume(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
    update(
        &mut router,
        &harness,
        1,
        "bound to first resumed lifetime",
        false,
    );
    let _ = router.tick();
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().agents[0]["process_key"] = json!("unrelated-lifetime");
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    assert_eq!(resume_calls(&harness).len(), 1);
    assert!(router.held_prompts.is_empty());
    assert!(harness.lock().sent.iter().any(|part| {
        part["text"]
            .as_str()
            .is_some_and(|text| text.contains("another now runs its conversation"))
    }));
}

#[test]
fn idle_timeout_discovery_absence_cannot_publish_an_unconfirmed_stop() {
    let (_directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    harness.lock().fail_close = true;
    assert!(router.check_idle_timeouts().is_err());
    harness.lock().agents.clear();
    harness.lock().sent.clear();
    let _ = router.tick();
    assert_eq!(idle_close_calls(&harness).len(), 1);
    assert!(harness.lock().sent.is_empty());
    assert!(!router.state.topics[0].closed);
}

#[test]
fn idle_timeout_input_backlog_postpones_expiry_until_queued_owner_prompt_is_claimed() {
    let (_directory, harness, mut router) = idle_fixture();
    age_idle(&mut router);
    let destination = router.state.topics[0].destination.clone().unwrap();
    for sequence in 1..=16 {
        harness
            .lock()
            .updates
            .push((sequence, "unauthorized".into(), destination.clone(), false));
    }
    update(
        &mut router,
        &harness,
        17,
        "owner behind bounded poll",
        false,
    );
    router.tick().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
    router.tick().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
    assert_eq!(
        mutations(&harness),
        [(
            "send_message".into(),
            json!({"id":"live-a","text":"owner behind bounded poll"})
        )]
    );
}

/// A marked send with one spoken note, for the generic harness.
pub(super) fn spoken_marked(
    router: &Router,
    harness: &Arc<Mutex<Harness>>,
    sequence: i64,
    text: Option<&str>,
) {
    const VIDEO: &str = "m-3f2a9c0d4b1e8f7a6c5d4e3f2a1b0c9d";
    harness
        .lock()
        .voices
        .insert("spoken-clip".into(), tagged_wav(1));
    let mut update = rich_update(
        sequence,
        router.state.topics[0].destination.clone().unwrap(),
    );
    update.text = text.map(str::to_owned);
    update.marks = Some(crate::marks::Pending {
        marks: vec![crate::app_wire::Mark {
            number: 1,
            blob: VIDEO.into(),
            note: String::new(),
            at_ms: Some(1),
            start_ms: None,
            end_ms: None,
            rect: None,
            track: None,
            cue: None,
            cue_edit: None,
            suggest: None,
            stroke: None,
        }],
        items: vec![crate::marks::Item {
            id: VIDEO.into(),
            media: crate::marks::Media {
                kind: crate::marks::MediaKind::Video,
                width: 2,
                height: 2,
                duration_ms: Some(10),
            },
            name: "a.mp4".into(),
            sent_from: "/owned/a.mp4".into(),
            pinned: format!("kept by Vendetta, not readable in your sandbox ({VIDEO})"),
            tracks: Vec::new(),
        }],
        pictures: Vec::new(),
        clips: vec![crate::marks::Clip {
            mark: Some(1),
            voice: vendetta_media::RemoteVoice {
                id: "spoken-clip".into(),
                unique_id: "spoken-clip".into(),
                size: None,
                duration: 1,
            },
        }],
        heard: None,
    });
    harness.lock().rich_updates.push(update);
}

/// A scripted transcriber that says "slow down" once the gate opens.
fn gated_transcriber(router: &mut Router) -> (Arc<AtomicBool>, Arc<Mutex<HashSet<String>>>) {
    let gate = Arc::new(AtomicBool::new(false));
    let threads = Arc::new(Mutex::new(HashSet::new()));
    router.transcriber = Some(Arc::new(Scripted {
        says: HashMap::from([(1, Some("slow down"))]),
        waits: vec![1],
        gate: gate.clone(),
        running: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        most: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        threads: threads.clone(),
    }));
    (gate, threads)
}

#[test]
fn a_held_spoken_send_keeps_its_place_among_held_prompts() {
    let (_directory, harness, mut router) = idle_fixture();
    let (gate, _) = gated_transcriber(&mut router);
    prepare_dead_resume(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
    // A resumes the conversation and waits for it; B and C wait behind A.
    spoken_marked(&router, &harness, 1, None);
    update(&mut router, &harness, 2, "second B", false);
    update(&mut router, &harness, 3, "third C", false);
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    harness.lock().agents[0]["state"] = json!("idle");
    // Ready: A's clip is heard while B and C keep waiting, across ticks.
    for _ in 0..4 {
        let _ = router.tick();
    }
    assert!(mutations(&harness).is_empty(), "{:?}", mutations(&harness));
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    let started = Instant::now();
    while mutations(&harness).len() < 3 {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "{:?} {:?}",
            mutations(&harness),
            harness.lock().sent
        );
        let _ = router.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    let sent: Vec<String> = mutations(&harness)
        .iter()
        .map(|(_, args)| args["text"].as_str().unwrap().to_owned())
        .collect();
    assert!(sent[0].contains("Spoken note: \"slow down\""), "{sent:?}");
    assert_eq!(sent[1..], ["second B", "third C"]);
    assert!(!harness.lock().sent.iter().any(|part| {
        part["text"]
            .as_str()
            .is_some_and(|text| text.contains("could not be completed"))
    }));
    assert!(router.state.held_inputs.is_empty());
}

#[test]
fn a_message_behind_a_spoken_send_is_cancelled_and_never_sent() {
    let sent = cancelled_while_transcribed(2);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[0].contains("Spoken note: \"slow down\""), "{sent:?}");
    assert_eq!(sent[1], "third C");
}

#[test]
fn a_spoken_send_cancelled_while_transcribed_is_never_sent() {
    assert_eq!(cancelled_while_transcribed(1), ["second B", "third C"]);
}

/// What the agent gets once the owner cancels their message `on`: the first is
/// being transcribed, and two wait behind it.
fn cancelled_while_transcribed(on: i64) -> Vec<String> {
    let (_directory, harness, mut router) = idle_fixture();
    harness.lock().holds_behind_questions = true;
    let (gate, _) = gated_transcriber(&mut router);
    let destination = router.state.topics[0].destination.clone().unwrap();
    spoken_marked(&router, &harness, 1, None);
    let _ = router.tick();
    update(&mut router, &harness, 2, "second B", false);
    update(&mut router, &harness, 3, "third C", false);
    let _ = router.tick();
    let message = format!("owner-message-{on}");
    super::outcomes::cancel(&harness, 4, destination.clone(), &message);
    let _ = router.tick();
    assert_eq!(
        super::question_menus::last_delivery(&harness, on),
        Some(crate::app_wire::Receipt::Cancelled)
    );
    // Pressed again, it is not said to be on its way.
    super::outcomes::cancel(&harness, 5, destination, &message);
    let _ = router.tick();
    let told = harness.lock().callbacks.last().unwrap().1.clone();
    assert_eq!(told, "That message is no longer waiting.");
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    let started = Instant::now();
    while !router.spoken.is_empty() {
        assert!(started.elapsed() < Duration::from_secs(30));
        let _ = router.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(router.state.held_inputs.is_empty() && router.state.spoken.is_empty());
    mutations(&harness)
        .iter()
        .map(|(_, args)| args["text"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_spoken_send_with_a_command_is_refused_before_transcription() {
    let (_directory, harness, mut router) = idle_fixture();
    let (gate, threads) = gated_transcriber(&mut router);
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    spoken_marked(&router, &harness, 1, Some("/stop now"));
    let _ = router.tick();
    let _ = router.tick();
    assert!(threads.lock().is_empty(), "transcribed before refusing");
    assert!(mutations(&harness).is_empty());
    assert!(
        harness.lock().sent.iter().any(|part| part["text"]
            .as_str()
            .is_some_and(|text| text.contains("Nothing was sent"))),
        "{:?}",
        harness.lock().sent
    );
}

#[test]
fn a_settled_spoken_send_to_a_gone_chat_keeps_the_input_behind_it() {
    for gone in ["deleted", "notice"] {
        let (_directory, harness, mut router) = idle_fixture();
        let (gate, _) = gated_transcriber(&mut router);
        router.transcriber = Some(Arc::new(Scripted {
            says: HashMap::from([(1, None)]),
            waits: vec![1],
            gate: gate.clone(),
            running: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            most: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            threads: Arc::new(Mutex::new(HashSet::new())),
        }));
        spoken_marked(&router, &harness, 1, None);
        let _ = router.tick();
        update(&mut router, &harness, 2, "held behind", false);
        let _ = router.tick();
        match gone {
            "deleted" => router.state.topics[0].deleted = true,
            _ => {
                let mut harness = harness.lock();
                harness.fail_send_at = Some(harness.send_attempts + 1);
            }
        }
        let sent = harness.lock().sent.len();
        gate.store(true, std::sync::atomic::Ordering::SeqCst);
        let started = Instant::now();
        while harness.lock().acknowledgments.len() < 2 {
            if started.elapsed() > Duration::from_secs(5) {
                let acknowledged = harness.lock().acknowledgments.clone();
                panic!("{gone}: {acknowledged:?}");
            }
            let _ = router.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        // Both have their outcome. A deleted chat is told nothing; a lost notice
        // keeps neither the reason nor the message behind it back.
        let went = match gone {
            "deleted" => InputOutcome::Rejected,
            _ => InputOutcome::Accepted,
        };
        let acknowledged: Vec<(String, InputOutcome)> = harness
            .lock()
            .acknowledgments
            .iter()
            .map(|(_, id, outcome)| (id.clone(), *outcome))
            .collect();
        assert_eq!(
            acknowledged,
            [
                ("owner-message-1".to_owned(), InputOutcome::Rejected),
                ("owner-message-2".to_owned(), went)
            ],
            "{gone}"
        );
        let after = harness.lock().sent.clone();
        let through = usize::from(gone == "notice");
        assert_eq!(after.len(), sent, "{gone}: {after:?}");
        assert_eq!(mutations(&harness).len(), through, "{gone}");
        assert!(router.spoken.is_empty());
    }
}

#[test]
fn a_spoken_send_a_restart_interrupts_is_rejected_and_its_held_input_reported() {
    let (directory, harness, mut router) = idle_fixture();
    let _ = gated_transcriber(&mut router);
    spoken_marked(&router, &harness, 1, None);
    let _ = router.tick();
    update(&mut router, &harness, 2, "held behind", false);
    let _ = router.tick();
    // The record keeps neither audio nor transcripts.
    let stored = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(
        stored.contains("\"spoken\"") && !stored.contains("slow down"),
        "{stored}"
    );
    // The router is rebuilt, as on a worker or plugin restart.
    drop(router);
    let mut router = reopen(&directory, &harness);
    let _ = router.tick();
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    let acknowledged: Vec<(String, InputOutcome)> = harness
        .lock()
        .acknowledgments
        .iter()
        .map(|(_, id, outcome)| (id.clone(), *outcome))
        .collect();
    assert_eq!(
        acknowledged,
        [("owner-message-1".to_owned(), InputOutcome::Rejected)]
    );
    let sent: Vec<String> = harness
        .lock()
        .sent
        .iter()
        .filter_map(|part| part["text"].as_str().map(str::to_owned))
        .collect();
    assert!(
        sent.iter()
            .any(|text| text.starts_with("Vendetta restarted while it transcribed")),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|text| text.contains("1 unsent prompt(s)")),
        "{sent:?}"
    );
    let stored = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!stored.contains("\"spoken\""), "{stored}");
}

#[test]
fn input_behind_a_settled_spoken_send_goes_within_a_budget_a_tick_in_order() {
    let (_directory, harness, mut router) = idle_fixture();
    let (gate, _) = gated_transcriber(&mut router);
    router.spoken_flush_budget = Duration::ZERO;
    spoken_marked(&router, &harness, 1, None);
    let _ = router.tick();
    for (sequence, text) in [(2, "B"), (3, "C"), (4, "D")] {
        update(&mut router, &harness, sequence, text, false);
    }
    let _ = router.tick();
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    let started = Instant::now();
    while mutations(&harness).is_empty() {
        assert!(started.elapsed() < Duration::from_secs(30));
        let _ = router.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    let texts = |harness: &Arc<Mutex<Harness>>| -> Vec<String> {
        mutations(harness)
            .iter()
            .map(|(_, args)| args["text"].as_str().unwrap().to_owned())
            .collect()
    };
    // The send and one held message in its tick; the rest a tick each, and
    // what comes meanwhile after them.
    assert_eq!(texts(&harness).len(), 2, "{:?}", texts(&harness));
    update(&mut router, &harness, 5, "E", false);
    let _ = router.tick();
    assert_eq!(texts(&harness)[1..], ["B", "C"]);
    let _ = router.tick();
    let _ = router.tick();
    assert_eq!(texts(&harness)[1..], ["B", "C", "D", "E"]);
    assert!(router.spoken.is_empty() && router.state.held_inputs.is_empty());
}

#[test]
fn a_spoken_send_whose_threads_cannot_start_fails_with_its_outcome() {
    let (_directory, harness, mut router) = idle_fixture();
    let _ = gated_transcriber(&mut router);
    spoken_marked(&router, &harness, 1, None);
    {
        let mut harness = harness.lock();
        let pending = harness.rich_updates[0].marks.as_mut().unwrap();
        let mut message = pending.clips[0].clone();
        message.mark = None;
        pending.clips.push(message);
    }
    crate::spoken::FAIL_SECOND_THREAD.with(|fail| fail.set(true));
    let _ = router.tick();
    crate::spoken::FAIL_SECOND_THREAD.with(|fail| fail.set(false));
    let acknowledged: Vec<(String, InputOutcome)> = harness
        .lock()
        .acknowledgments
        .iter()
        .map(|(_, id, outcome)| (id.clone(), *outcome))
        .collect();
    assert_eq!(
        acknowledged,
        [("owner-message-1".to_owned(), InputOutcome::Rejected)]
    );
    let sent: Vec<String> = harness
        .lock()
        .sent
        .iter()
        .filter_map(|part| part["text"].as_str().map(str::to_owned))
        .collect();
    assert!(
        sent.iter()
            .any(|text| text.starts_with("Could not start transcribing")),
        "{sent:?}"
    );
    assert!(router.spoken.is_empty() && router.state.spoken.is_empty());
    assert!(mutations(&harness).is_empty());
}

#[test]
fn idle_timeout_stops_a_claude_whose_mod_went_quiet_longer_ago_than_the_timeout() {
    let (_directory, harness, mut router) = idle_fixture();
    harness.lock().agents[0]["state"] = json!("unknown");
    router.check_idle_timeouts().unwrap();
    assert!(router.state.idle_observations.is_empty());
    // Its Mod stopped reporting a moment ago: watched, never yet stopped.
    let now = chrono::Utc::now().timestamp_millis();
    harness.lock().agents[0]["bridge_stale_ms"] = json!(now - 1_000);
    router.check_idle_timeouts().unwrap();
    age_idle(&mut router);
    router.check_idle_timeouts().unwrap();
    assert!(idle_close_calls(&harness).is_empty());
    // Quiet longer than the timeout, it stops once the worker agrees.
    harness.lock().agents[0]["bridge_stale_ms"] = json!(now - 11_000);
    age_idle(&mut router);
    router.check_idle_timeouts().unwrap();
    assert_eq!(idle_close_calls(&harness).len(), 1);
}
