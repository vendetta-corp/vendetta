//! Resuming exited conversations on a message, and the owned resume smoke.

use super::*;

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

#[test]
fn dead_terminal_resume_does_not_export_startup_snapshot() {
    let provider = "agy";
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

/// Another worker's agent is known by the pane it has there.
#[test]
fn a_prompt_to_an_ended_conversation_of_another_worker_is_given_once() {
    for (target, given) in [("$1:@1.%1", true), ("$1:@1.%2", false)] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        prepare_dead_resume(&harness);
        resume_elsewhere(&harness, target);
        update(&mut router, &harness, 1, "continue there", false);
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert_eq!(resume_calls(&harness).len(), 1, "{target}");
        let sent = (
            "send_message".to_owned(),
            json!({"id":"resumed","text":"continue there"}),
        );
        let expected = if given { vec![sent] } else { vec![] };
        assert_eq!(mutations(&harness), expected, "{target}");
        let texts = sent_texts(&harness);
        let refused = texts
            .iter()
            .any(|text| text.starts_with("Nothing was submitted"));
        assert_eq!(refused, !given, "{target}: {texts:?}");
    }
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
    configure_master(&harness, &mut router);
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
    // What waited for that launch goes to the agent it brought, once.
    update(&mut router, &harness, 3, "independent future prompt", false);
    let _ = router.tick();
    let sent = |text| {
        (
            "send_message".to_owned(),
            json!({"id":"confirmed","text":text}),
        )
    };
    assert_eq!(
        mutations(&harness),
        [sent("must not relaunch"), sent("independent future prompt")]
    );
    assert_eq!(resume_calls(&harness).len(), 1);
}

#[test]
fn observed_exact_resume_recovers_after_restart_without_replaying_input() {
    let pid = std::process::id();
    let boot = vendetta_protocol_rt::process::boot_id();
    let server = format!("/tmp/resume-recovery.sock,1,1,{}", boot.trim());
    let current = vendetta_protocol::process_key(&server, "omp", pid, "2");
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
            vendetta_protocol::process_key(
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
        router.persist().unwrap();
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
        // The agent that launch brought is never launched beside.
        let again = router.prompt_target(0, 1, Duration::ZERO, None);
        assert_eq!(again.is_ok(), state.is_some());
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
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(mutations(&harness)[0].1["text"], "hello");
    assert!(sent_texts(&harness).is_empty());
    assert!(resume_calls(&harness).is_empty());
}

#[test]
fn a_prompt_waits_for_a_running_agent_that_discovery_keeps_missing() {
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
    update(&mut router, &harness, 1, "hello", false);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(mutations(&harness).is_empty());
    assert!(resume_calls(&harness).is_empty());
    assert!(router.state.topics[0].pending.is_none());
    assert!(
        !sent_texts(&harness)
            .iter()
            .any(|text| text.contains("replayed"))
    );
    harness.lock().agents = vec![agent("idle")];
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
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
            update.reply_document = Some(super::super::super::ReplyDocument {
                document: remote_document("file"),
                caption: Some("document context sentinel".into()),
            });
        } else {
            update.document = Some(remote_document("file"));
            if kind == "resume" {
                prepare_dead_resume(&harness);
            } else {
                update.document.as_mut().unwrap().size =
                    Some(vendetta_media::MAX_DOCUMENT_BYTES as u64);
            }
        }
        let bytes = if kind == "limit" {
            vec![0x9a; vendetta_media::MAX_DOCUMENT_BYTES]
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
    incoming.photo = Some(vendetta_media::RemotePhoto {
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
fn resumed_input_uncertainty_is_never_resent_and_never_blocks_the_next() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    harness.lock().fail_input = true;
    update(&mut router, &harness, 1, "uncertain input", false);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    drop(router);
    harness.lock().fail_input = false;
    let mut router = reopen(&directory, &harness);
    update(&mut router, &harness, 1, "uncertain input", false);
    update(&mut router, &harness, 2, "the next message", false);
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness).len(), 1);
    let calls = mutations(&harness);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].1["text"], "the next message");
    assert!(router.state.topics[0].pending.is_none());
}

#[test]
fn an_earlier_unconfirmed_input_never_blocks_a_resume() {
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
        assert!(result.is_ok(), "{exact}");
        assert_eq!(resume_calls(&harness).len(), 1);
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
    let get = |name| vendetta_instance::var(name).expect(name);
    let socket = PathBuf::from(get("VENDETTA_RESUME_SMOKE_SOCKET"));
    let state_path = PathBuf::from(get("VENDETTA_RESUME_SMOKE_STATE"));
    let prompt = get("VENDETTA_RESUME_SMOKE_PROMPT");
    let reply = get("VENDETTA_RESUME_SMOKE_REPLY");
    let ids: Vec<String> = serde_json::from_str(&get("VENDETTA_RESUME_SMOKE_SESSION_IDS")).unwrap();
    let target_id = get("VENDETTA_RESUME_SMOKE_TARGET_SESSION_ID");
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
            .starts_with("vt-mr-")
    );
    assert_eq!(state_path.parent().unwrap().canonicalize().unwrap(), owned);
    let metadata = fs::symlink_metadata(&owned).unwrap();
    assert_eq!(metadata.mode() & 0o777, 0o700);
    assert_eq!(metadata.uid(), vendetta_protocol_rt::process::uid());
    let socket_metadata = fs::symlink_metadata(&socket).unwrap();
    assert!(!socket_metadata.file_type().is_symlink());
    assert_eq!(socket_metadata.uid(), metadata.uid());
    assert!(!prompt.is_empty() && !reply.is_empty());
    assert!(
        !state_path.exists(),
        "Smoke needs a fresh owned router checkpoint"
    );
    let backend = Backend::client(Arc::new(
        vendetta_protocol_rt::Client::from_env("telegram").unwrap(),
    ));
    let harness = Arc::new(Mutex::new(Harness::default()));
    let make_router = || {
        Router::open(
            state_path.clone(),
            backend.clone(),
            Box::new(FakeTransport(harness.clone())),
            false,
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
    if get("VENDETTA_RESUME_SMOKE_REBOOT") == "1" {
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
    // The chat read its exited agent's transcript to the end. What omp wrote
    // past the cursor as it closed holds no answer, so none was passed untold,
    // and those from before the chat are not told now.
    let cursor_of = |router: &Router| {
        let topics = &router.state.topics;
        let topic = topics.iter().find(|topic| topic.conversation_key == key);
        topic.unwrap().cursor.clone()
    };
    let history = router
        .call("list_history", json!({"conversation_key": key}))
        .unwrap();
    let exited = history["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["conversation_key"] == key.as_str())
        .unwrap();
    let passed = router
        .call(
            "read_agent_messages",
            json!({"id": exited["id"], "cursor": cursor}),
        )
        .unwrap();
    // A reset would skip to the end, over any answer on the way.
    assert_eq!(passed["reset"], false);
    assert_eq!(passed["messages"], json!([]));
    assert_eq!(passed["has_more"], false);
    let ended = cursor_of(&router);
    assert_eq!(passed["cursor"].as_str(), ended.as_deref());
    // Another restart reads nothing more.
    drop(router);
    let mut router = make_router();
    router.tick().unwrap();
    assert_eq!(cursor_of(&router), ended);
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("OWNED_RESUME_CONFIRMED_"))
    }));
    println!("RESUME_SMOKE_NO_ANSWER_PASSED_UNTOLD");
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
        if Instant::now() >= deadline {
            let h = harness.lock();
            let texts = |messages: Vec<&Value>| -> Vec<String> {
                messages
                    .iter()
                    .map(|message| message["text"].as_str().unwrap_or_default().to_owned())
                    .collect()
            };
            panic!(
                "Final reasoning edit and separate answer were not both delivered; sent {:?}; the receipt's edits {:?}",
                texts(h.sent.iter().rev().take(4).collect()),
                texts(
                    h.edits
                        .iter()
                        .filter(|(target, id, _)| target == &steered_receipt.0
                            && id == &steered_receipt.1)
                        .map(|(_, _, message)| message)
                        .collect()
                ),
            );
        }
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
    if vendetta_instance::var("VENDETTA_MASTER_START_SMOKE").as_deref() == Ok("1") {
        router.has_master = true;
        router.configure_master_start(true);
        let prior = router.discover().unwrap();
        harness.lock().updates.push((
            20,
            "/status".into(),
            super::super::tests::destination(None),
            true,
        ));
        router.tick().unwrap();
        assert!(router.discover().unwrap().iter().all(|agent| !agent.master));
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
                super::super::tests::destination(None),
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
            assert_eq!(
                Path::new(&master.cwd),
                vendetta_protocol_rt::master_directory()
            );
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
