//! Starting the Master for a root-chat prompt.

use super::*;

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
    incoming.voice = Some(vendetta_media::RemoteVoice {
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
        ready["provider"] = json!("agy");
        ready["session_id"] = json!("");
        ready["conversation_key"] = ready["process_key"].clone();
    }
    update(&mut router, &harness, 1, "process-only Master prompt", true);
    router.tick().unwrap();
    assert_eq!(master_launch_count(&harness), 1);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(router.state.topics.len(), 1);
    let topic = &router.state.topics[0];
    assert_eq!(topic.provider, "agy");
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
                incoming.callback = Some(super::super::super::Callback {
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
        let config = router.starts_master();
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
            true,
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
    let config = router.starts_master();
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
        true,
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

/// Whether the Master's worker is there is asked by the one that ran last, though it ended.
#[test]
fn the_master_that_ran_last_is_known_after_it_ended() {
    let (_directory, harness, mut router) = master_fixture();
    assert!(router.last_master_ran().is_none());
    let master = {
        let mut h = harness.lock();
        h.master_start_state = None;
        h.agents = h.started_agents.take().unwrap();
        h.agents[0].clone()
    };
    router.tick().unwrap();
    harness.lock().agents.clear();
    router.tick().unwrap();
    let last = router.last_master_ran().unwrap();
    assert_eq!(master["process_key"], last.process.as_str());
    assert_eq!(master["conversation_key"], last.conversation.as_str());
}

#[test]
fn a_worker_without_a_harness_only_keeps_a_stopped_master_from_its_message() {
    let (_directory, harness, mut router) = master_fixture();
    let options = without_harness(&mut router);
    // The fixture's check is of a start by the first update.
    harness.lock().master_start_state = None;
    update(&mut router, &harness, 1, "sent to nobody", true);
    router.tick().unwrap();
    assert_eq!(master_launch_count(&harness), 0);
    assert!(mutations(&harness).is_empty());
    assert!(router.state.update.is_none());

    *options.lock() = Some(json!({"master_start": true, "providers": []}));
    update(&mut router, &harness, 2, "starts the master", true);
    router.tick().unwrap();
    assert_eq!(master_launch_count(&harness), 1);
    let sent = |text: &str| {
        (
            "send_message".to_owned(),
            json!({"id":"live-a","text":text}),
        )
    };
    assert_eq!(mutations(&harness), [sent("starts the master")]);

    // One that runs has its messages whatever the worker says.
    *options.lock() = None;
    router.launch = None;
    update(&mut router, &harness, 3, "to the running master", true);
    router.tick().unwrap();
    assert_eq!(
        mutations(&harness),
        [sent("starts the master"), sent("to the running master")]
    );
}
