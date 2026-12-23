//! The session chooser in unbound chats and its confirmations.

use super::*;

fn wizard_begin(router: &mut Router, destination: Destination) {
    let mut update = rich_update(1, destination);
    update.text = Some("/session".into());
    router.handle(&update).unwrap();
}

#[test]
fn session_wizard_offers_the_workers_providers_and_binds_one_without_profiles() {
    let (directory, harness, mut router) = session_fixture();
    harness.lock().history = vec![json!({"project":"history-project","cwd":directory.path()})];
    router.configure_launch_providers(
        ["omp", "codex", "claude"]
            .map(|id| ProviderId::new(id).unwrap())
            .into(),
    );
    router.configure_default_provider(ProviderId::new("codex").ok());
    // No terminal runs: the history's projects are offered alone.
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

fn menu_labels(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    harness.lock().sent.last().unwrap()["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .map(|button| button["text"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn session_picker_offers_a_new_chat_then_chats_first_never_the_masters_folder() {
    let (directory, harness, mut router) = session_fixture();
    let chat = directory.path().join("chat");
    fs::create_dir(&chat).unwrap();
    harness.lock().history = vec![
        json!({"project":"history-project","cwd":directory.path()}),
        json!({"project":vendetta_protocol::CHATS,"cwd":directory.path(),"master":true}),
        json!({"project":vendetta_protocol::CHATS,"cwd":chat}),
    ];
    router.configure_launch_providers(vec![ProviderId::new("codex").unwrap()]);
    let destination = destination(Some("new-chat"));
    wizard_begin(&mut router, destination.clone());
    assert_eq!(
        menu_labels(&harness),
        [
            "New chat",
            "Chats",
            "history-project",
            "existing",
            "Type project/path",
            "Cancel"
        ]
    );
    // Chats is a chat's folder, never the Master's.
    for label in ["Chats", "Codex"] {
        router
            .handle(&wizard_click(&harness, destination.clone(), label))
            .unwrap();
    }
    assert!(
        sent_text(&harness)
            .last()
            .unwrap()
            .contains(&format!("Project: Chats\nDirectory: {}\n", chat.display()))
    );
    for label in ["Back", "Back", "New chat", "Codex"] {
        router
            .handle(&wizard_click(&harness, destination.clone(), label))
            .unwrap();
    }
    assert!(
        sent_text(&harness)
            .last()
            .unwrap()
            .contains("Project: Chats\nDirectory: a new folder")
    );
    router
        .handle(&wizard_click(&harness, destination, "Start"))
        .unwrap();
    // Neither project nor folder: the worker makes the chat's folder in Chats.
    let created = harness
        .lock()
        .calls
        .iter()
        .find(|(name, _)| name == "create_agent")
        .unwrap()
        .1
        .clone();
    assert_eq!(created, json!({"provider":"codex"}));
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
        let voice = vendetta_media::RemoteVoice {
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
fn auto_session_confirmation_guards_owner_destination_token_and_process() {
    for boundary in [
        "owner",
        "thread",
        "token",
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
            "token" => click.callback.as_mut().unwrap().data = "i:other:yes".into(),
            "process" => harness.lock().agents[0]["process_key"] = json!("replacement"),
            "conversation" => harness.lock().agents[0]["conversation_key"] = json!("replacement"),
            "missing" => harness.lock().agents.clear(),
            "approval" => harness.lock().agents[0]["state"] = json!("approval"),
            "question" => harness.lock().agents[0]["question_pending"] = json!(true),
            _ => unreachable!(),
        }
        let _ = router.handle(&click);
        assert!(mutations(&harness).is_empty(), "{boundary}");
        if matches!(boundary, "owner" | "thread" | "token") {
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
    configure_master(&harness, &mut router);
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
    callback.callback = Some(super::super::super::Callback {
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
            router.tick().unwrap();
            harness.lock().fail_send_at = None;
            let attempts = harness.lock().send_attempts;
            router.tick().unwrap();
            assert_eq!(harness.lock().send_attempts, attempts, "not at once");
            router.notices_due();
            router.tick().unwrap();
            // The same question: the copy that may have arrived answers it too.
            let sent = harness.lock().sent.last().cloned().unwrap();
            let lost = harness.lock().lost.last().cloned().unwrap();
            assert_eq!(sent, lost);
            let attempts = harness.lock().send_attempts;
            router.tick().unwrap();
            assert_eq!(harness.lock().send_attempts, attempts, "confirmed");
            assert!(mutations(&harness).is_empty());
            let mut press = wizard_click(&harness, starter.destination.clone(), "No");
            press.callback.as_mut().unwrap().message_id = "lost-copy".into();
            router.handle(&press).unwrap();
            assert_eq!(harness.lock().refusals, ["No prompt sent."]);
            assert!(router.initial_sessions.is_empty());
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
            let voice = vendetta_media::RemoteVoice {
                id: "private-voice-file".into(),
                unique_id: "voice-private-id".into(),
                size: None,
                duration: 1,
            };
            let photo = vendetta_media::RemotePhoto {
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
                    starter.reply_photo = Some(super::super::super::ReplyPhoto {
                        photo,
                        caption: Some("private quoted caption".into()),
                    });
                }
                "document" => starter.document = Some(remote_document("first")),
                "reply-document" => {
                    starter.text = Some("Explain this file".into());
                    starter.reply_document = Some(super::super::super::ReplyDocument {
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
            "name":"reader","provider":"omp","description":"Read only","tools":["read"],"skills":[],"model":"fixture/model"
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
    // The tick that handled it ends with its commit.
    router.commit().unwrap();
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
            "profiles": [{"name":"pinned","provider":"omp","description":"Original capabilities","tools":["read"],"skills":[]}]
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
    router.configure_sessions(vendetta_protocol::SessionSettings::default());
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
    media.photo = Some(vendetta_media::RemotePhoto {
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
    router.handle(&start).unwrap();
    // Its buttons count wherever it did arrive, and it is shown again.
    let lost = harness.lock().lost.last().cloned().unwrap();
    let attempts = harness.lock().send_attempts;
    router.show_session_again().unwrap();
    assert_eq!(harness.lock().send_attempts, attempts, "not at once");
    router.notices_due();
    router.show_session_again().unwrap();
    assert_eq!(harness.lock().sent.last(), Some(&lost));
    router.show_session_again().unwrap();
    assert_eq!(harness.lock().send_attempts, attempts + 1, "confirmed");
    assert!(harness.lock().acknowledgments.is_empty());
    let mut press = wizard_click(&harness, dest.clone(), "New chat");
    press.callback.as_mut().unwrap().message_id = "lost-copy".into();
    router.handle(&press).unwrap();
    assert_eq!(harness.lock().callbacks.last().unwrap().1, "Updated.");
}

/// The prompt for a project's name: a reply to the copy that arrived counts,
/// and it is asked again only while the menu waits for it.
#[test]
fn an_unconfirmed_prompt_for_a_project_takes_its_reply_and_goes_with_the_menu() {
    for answered in [true, false] {
        let (directory, harness, mut router) = session_fixture();
        let dest = destination(None);
        wizard_begin(&mut router, dest.clone());
        let mut press = wizard_click(&harness, dest.clone(), "Type project/path");
        press.sequence = 2;
        // The menu arrives, its prompt and the notice in its place are lost.
        let attempts = harness.lock().send_attempts;
        harness.lock().fail_sends = vec![attempts + 2, attempts + 3];
        router.handle(&press).unwrap();
        assert_eq!(router.owed.len(), 1);
        if answered {
            let mut name = rich_update(3, dest.clone());
            name.text = Some(directory.path().to_str().unwrap().into());
            // One it knows is no prompt.
            name.reply_to = router
                .state
                .session_receipts
                .last()
                .map(|menu| menu.id.clone());
            router.handle(&name).unwrap();
            assert!(
                !sent_texts(&harness)
                    .iter()
                    .any(|text| text.starts_with("Choose the native"))
            );
            name.reply_to = Some("lost-prompt".into());
            router.handle(&name).unwrap();
            assert!(
                sent_texts(&harness)
                    .iter()
                    .any(|text| text.starts_with("Choose the native"))
            );
        } else {
            router
                .handle(&wizard_click(&harness, dest.clone(), "Cancel"))
                .unwrap();
        }
        let sent = harness.lock().sent.len();
        router.notices_due();
        router.show_owed().unwrap();
        assert_eq!(harness.lock().sent.len(), sent, "{answered}");
        assert!(router.owed.is_empty() && router.state.notices.is_empty());
    }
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
    router.commit().unwrap();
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

#[test]
fn checkpoint_reopens_with_a_completed_launch_whose_profile_names_no_harness() {
    let (directory, harness, mut router) = session_fixture();
    // A profile recorded before profiles named their harness.
    let launch = |completed: Option<&str>| {
        serde_json::from_value::<session_wizard::Launch>(json!({
            "destination": destination(Some("launched-topic")),
            "profile": {"name":"reader","description":"","skills":null,"tools":null,"model":null},
            "before": [],
            "placement": ["$7","@9","%12"],
            "launch_token": "token",
            "server_key": "server-exact",
            "auto_bind": true,
            "initial_claimed": true,
            "completed": completed,
        }))
        .unwrap()
    };
    router.state.session_launches = vec![launch(Some("launched-conversation"))];
    router.persist().unwrap();
    drop(router);
    let router = reopen(&directory, &harness);
    assert!(router.state.root_session_binding(
        &destination(Some("launched-topic")),
        "launched-conversation"
    ));
    let mut router = router;
    // A pending launch is still checked as a profile the worker takes.
    router.state.session_launches = vec![launch(None)];
    router.persist().unwrap();
    drop(router);
    let reopened = Router::open(
        directory.path().join("state.json"),
        Backend::script(|_, _| unreachable!()),
        Box::new(FakeTransport(harness.clone())),
        false,
        Arc::new(AtomicBool::new(false)),
        None,
    );
    assert!(reopened.is_err());
}
