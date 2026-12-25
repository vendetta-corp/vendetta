//! Slash commands and the references they read.

use super::*;

#[test]
fn slash_commands_preserve_literal_arguments_and_only_strip_own_bot() {
    for (input, expected) in [
        (
            "  /native\t exact  args\nlast  ",
            "  /native\t exact  args\nlast  ",
        ),
        ("/native@OWNED_BOT  exact\targs", "/native  exact\targs"),
        ("/q first\n  second", "/queue first\n  second"),
        ("/queueing task", "/queueing task"),
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        update(&mut router, &harness, 1, input, false);
        router.tick().unwrap();
        assert_eq!(
            mutations(&harness),
            vec![(
                "send_message".into(),
                json!({"id":"live-a","text":expected})
            )]
        );
    }
}

#[test]
fn slash_invalid_other_bot_and_native_guards_never_submit_or_answer() {
    for (input, state, question) in [
        ("/native@another_bot args", "idle", false),
        ("/status unexpected", "idle", false),
        ("/photo", "idle", false),
        ("/q\t ", "idle", false),
        ("/native args", "approval", false),
        ("/native args", "idle", true),
    ] {
        let (_directory, harness, mut router) = fixture(state);
        if question {
            pending_question(&harness);
        }
        router.tick().unwrap();
        update(&mut router, &harness, 1, input, false);
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{input}");
        assert!(
            harness
                .lock()
                .calls
                .iter()
                .all(|(name, _)| name != "answer_question")
        );
    }
}

#[test]
fn delivered_final_reference_waits_for_every_chunk_and_survives_restart() {
    for fail in [false, true] {
        let (directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let previous = final_reference(directory.path(), "previous");
        let reference = final_reference(directory.path(), "multipart");
        router.state.topics[0].final_reference = Some(previous.clone());
        router.persist().unwrap();
        let mut value = batch("complete", &[("multipart", "one|two|three")], false);
        value["messages"][0]["final_reference"] = json!(reference);
        {
            let mut harness = harness.lock();
            harness.batches.insert(Some("baseline".into()), value);
            if fail {
                harness.fail_send_at = Some(harness.send_attempts + 3);
            }
        }
        router.tick().unwrap();
        let expected = if fail { &previous } else { &reference };
        assert_eq!(
            router.state.topics[0].final_reference.as_ref(),
            Some(expected)
        );
        drop(router);
        let mut router = reopen(&directory, &harness);
        assert_eq!(
            router.state.topics[0].final_reference.as_ref(),
            Some(expected)
        );
        let attempts = harness.lock().send_attempts;
        harness.lock().fail_send_at = None;
        let _ = router.tick();
        assert_eq!(harness.lock().send_attempts, attempts);
    }
}

#[test]
fn slash_captions_and_replies_are_rejected_without_download_or_prose_wrapping() {
    for context in ["photo", "reply-photo", "reply-voice", "reply-to"] {
        for command in ["/stop", "/native exact args"] {
            let (_directory, harness, mut router) = fixture("running");
            router.tick().unwrap();
            let mut incoming = rich_update(1, router.state.topics[0].destination.clone().unwrap());
            incoming.text = Some(command.into());
            match context {
                "photo" => {
                    incoming.photo = Some(vendetta_media::RemotePhoto {
                        id: "never-downloaded".into(),
                        unique_id: "image".into(),
                        size: None,
                    })
                }
                "reply-photo" => {
                    incoming.reply_photo = Some(super::super::super::ReplyPhoto {
                        photo: vendetta_media::RemotePhoto {
                            id: "never-downloaded".into(),
                            unique_id: "image".into(),
                            size: None,
                        },
                        caption: Some("untrusted caption".into()),
                    })
                }
                "reply-voice" => {
                    incoming.reply_voice = Some(vendetta_media::RemoteVoice {
                        id: "never-downloaded".into(),
                        unique_id: "voice".into(),
                        size: None,
                        duration: 1,
                    })
                }
                _ => incoming.reply_to = Some("previous-message".into()),
            }
            harness.lock().rich_updates.push(incoming);
            router.tick().unwrap();
            assert!(mutations(&harness).is_empty());
            assert_eq!(harness.lock().voice_downloads, 0);
            assert_eq!(harness.lock().transcriptions, 0);
            assert!(
                harness
                    .lock()
                    .calls
                    .iter()
                    .all(|(name, _)| name != "send_image" && name != "answer_question")
            );
        }
    }
}

#[test]
fn a_checkpoint_from_before_read_aloud_uploads_were_removed_still_opens() {
    let (directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    drop(router);
    let path = directory.path().join("state.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["topics"][0]["speech_intent"] = Value::Null;
    fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    let mut router = reopen(&directory, &harness);
    assert_eq!(router.state.topics.len(), 1);
    router.persist().unwrap();
    let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(saved["topics"][0].get("speech_intent").is_none());
}

#[test]
fn usage_and_its_aliases_answer_in_the_chat_and_never_reach_the_agent() {
    for input in ["/usage", "/cost", "/stats", "/context"] {
        let (_directory, harness, mut router) = fixture("running");
        harness.lock().info = Some(json!({
            "provider": "claude", "supported": true,
            "model": {"id": "claude-opus-5-5", "name": "Opus 5.5", "effort": null},
            "context": {"used": 500, "window": 1000},
            "session": null, "limits": [], "plan": null, "credits": null,
        }));
        router.tick().unwrap();
        update(&mut router, &harness, 1, input, false);
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty(), "{input}");
        let key = router.state.topics[0].conversation_key.clone();
        assert!(
            harness.lock().calls.iter().any(
                |(name, args)| name == "agent_info" && args["conversation_key"] == key.as_str()
            ),
            "{input}"
        );
        let sent: Vec<String> = harness
            .lock()
            .sent
            .iter()
            .filter_map(|payload| payload["text"].as_str().map(str::to_owned))
            .collect();
        assert!(
            sent.last()
                .is_some_and(|text| text.contains("Model: Opus 5.5")
                    && text.contains("Context: 500 of 1k tokens · 50%")),
            "{input}: {sent:?}"
        );
    }
}

#[test]
fn a_panel_closed_so_a_message_could_go_is_one_line_in_the_chat() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().input_receipt = Some(json!({"id":"live-a","submitted":true,"completed":false,
        "closed_panel":"/mcp"}));
    router.tick().unwrap();
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    let texts: Vec<String> = harness
        .lock()
        .sent
        .iter()
        .filter_map(|payload| payload["text"].as_str().map(str::to_owned))
        .collect();
    assert!(
        texts
            .iter()
            .any(|text| text == "Closed /mcp's panel in the terminal."),
        "{texts:?}"
    );
}

#[test]
fn a_command_the_bridge_answered_or_refused_shows_its_words_in_the_chat() {
    let texts = |harness: &Arc<Mutex<Harness>>| -> Vec<String> {
        harness
            .lock()
            .sent
            .iter()
            .filter_map(|payload| payload["text"].as_str().map(str::to_owned))
            .collect()
    };
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().input_receipt = Some(json!({"id":"live-a","submitted":true,"completed":true,
        "output":"MCP servers (1):\n• github (user): connected"}));
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/mcp", false);
    router.tick().unwrap();
    assert_eq!(
        texts(&harness).last().map(String::as_str),
        Some("MCP servers (1):\n• github (user): connected")
    );
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().input_receipt = Some(json!({"id":"live-a","submitted":false,"rejected":true,
        "reason":"terminal_only","message":"/config opens a panel in Claude's terminal; run it there."}));
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/config", false);
    router.tick().unwrap();
    assert!(
        texts(&harness).iter().any(|text| text
            == "Nothing was submitted. /config opens a panel in Claude's terminal; run it there."),
        "{:?}",
        texts(&harness)
    );
}

#[test]
fn a_message_refused_after_escape_in_the_terminal_says_what_was_stopped_and_that_it_was_not_sent() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().input_receipt =
        Some(json!({"id":"live-a","submitted":false,"rejected":true,"reason":"stopped"}));
    router.tick().unwrap();
    update(&mut router, &harness, 1, "go on", false);
    router.tick().unwrap();
    let texts = sent_texts(&harness);
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with("Nothing was submitted. ")
                && text.contains("command was stopped with Escape in this agent's terminal")
                && text.contains("not sent")),
        "{texts:?}"
    );
}
