//! Voice notes: transcription off the router thread, retries, limits, revalidation, and echoes.

use super::*;

/// Hears a recording only once its gate opens, reporting the limit asked.
pub(super) struct GatedTranscriber {
    gate: Arc<AtomicBool>,
    text: String,
    heard: u32,
    cut: bool,
    limits: Arc<Mutex<Vec<u32>>>,
}

impl vendetta_transcription::Transcriber for GatedTranscriber {
    fn transcribe(
        &self,
        audio: vendetta_transcription::Audio,
        stop: &AtomicBool,
    ) -> Result<String> {
        Ok(self.transcribe_up_to(audio, 1800, stop)?.text)
    }

    fn transcribe_up_to(
        &self,
        _audio: vendetta_transcription::Audio,
        max_seconds: u32,
        stop: &AtomicBool,
    ) -> Result<vendetta_transcription::Transcript> {
        // An unopened gate gives up after a minute, so a test of what
        // happens meanwhile fails rather than hangs.
        let opened = Instant::now();
        while !self.gate.load(Ordering::SeqCst) {
            ensure!(!stop.load(Ordering::SeqCst), "Transcription cancelled");
            ensure!(
                opened.elapsed() < Duration::from_secs(60),
                "Gate never opened"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        self.limits.lock().push(max_seconds);
        Ok(vendetta_transcription::Transcript {
            text: self.text.clone(),
            seconds: self.heard.min(max_seconds),
            cut: self.cut,
        })
    }
}

pub(super) fn gated(
    text: &str,
    heard: u32,
    cut: bool,
) -> (Arc<AtomicBool>, Arc<Mutex<Vec<u32>>>, Arc<GatedTranscriber>) {
    let gate = Arc::new(AtomicBool::new(false));
    let limits = Arc::new(Mutex::new(Vec::new()));
    let transcriber = Arc::new(GatedTranscriber {
        gate: gate.clone(),
        text: text.into(),
        heard,
        cut,
        limits: limits.clone(),
    });
    (gate, limits, transcriber)
}

#[test]
fn voice_is_heard_off_the_router_thread_and_later_input_keeps_its_place() {
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    let (gate, limits, transcriber) = gated("spoken first", 10, false);
    router.transcriber = Some(transcriber);
    router.configure_voice(crate::VoiceSettings { max_seconds: 600 });
    queue_voice(&router, &harness, 1);
    update(&mut router, &harness, 2, "typed second", false);
    // The router keeps ticking while the voice is heard; what came after
    // it in the chat waits behind it.
    // Heard on the router thread, the first tick would wait out the
    // gate's minute: 10 s tells them apart on any host.
    let started = Instant::now();
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(mutations(&harness).is_empty());
    gate.store(true, Ordering::SeqCst);
    settle_voice(&mut router).unwrap();
    let prompts: Vec<_> = mutations(&harness)
        .iter()
        .map(|(_, args)| args["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(prompts, ["spoken first", "typed second"]);
    assert_eq!(*limits.lock(), [600]);
}

#[test]
fn a_voice_note_past_the_limit_is_cut_and_the_owner_told() {
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    let (gate, _limits, transcriber) = gated("the first fifteen minutes", 900, true);
    gate.store(true, Ordering::SeqCst);
    router.transcriber = Some(transcriber);
    queue_voice(&router, &harness, 1);
    harness
        .lock()
        .rich_updates
        .last_mut()
        .unwrap()
        .voice
        .as_mut()
        .unwrap()
        .duration = 1290;
    tick_voice(&mut router).unwrap();
    assert_eq!(
        mutations(&harness)[0].1["text"],
        "the first fifteen minutes"
    );
    assert!(sent_texts(&harness).iter().any(|text| text
            == "Your voice note ran 21:30; the first 15:00 was transcribed and sent. The rest was not."));
}

#[test]
fn a_failed_voice_note_offers_retry_that_fetches_it_again_once() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().telegram = true;
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    assert!(mutations(&harness).is_empty());
    let token = retry_button(&harness).expect("a Retry button");
    assert!(token.starts_with("vr:") && token.len() <= 64);
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("Transcribing your voice note failed"))
    );
    assert_eq!(harness.lock().voice_downloads, 1);
    harness.lock().fail_transcription = false;
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 2, destination.clone(), &token);
    tick_voice(&mut router).unwrap();
    assert_eq!(harness.lock().voice_downloads, 2);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(mutations(&harness)[0].1["text"], "heard on retry");
    assert!(!harness.lock().cleared_keyboards.is_empty());
    // Spent: a second press does nothing but say so.
    let mut again = rich_update(3, destination);
    again.message_id = None;
    let message_id = {
        let harness = harness.lock();
        harness.cleared_keyboards[0].1.clone()
    };
    again.callback = Some(super::super::super::Callback {
        id: "callback-3".into(),
        data: token,
        message_id,
    });
    harness.lock().rich_updates.push(again);
    tick_voice(&mut router).unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().voice_downloads, 2);
    assert!(
        harness
            .lock()
            .callbacks
            .iter()
            .any(|(_, text)| text.contains("expired"))
    );
}

/// Review (voice): CONTRACT-voice.md 3.6 binds a Retry to the target
/// agent's process and conversation keys. A press after the topic's agent
/// was replaced must not submit the old voice note to the replacement.
#[test]
fn review_retry_never_reaches_a_replacement_agent() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().telegram = true;
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    let token = retry_button(&harness).expect("a Retry button");
    harness.lock().fail_transcription = false;
    // The conversation now runs in another process.
    {
        let mut harness = harness.lock();
        harness.agents[0]["id"] = json!("live-b");
        harness.agents[0]["process_key"] = json!("process-b");
        harness.agents[0]["pane"] = json!("%2");
    }
    let _ = router.tick();
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 2, destination, &token);
    let _ = tick_voice(&mut router);
    let sent = mutations(&harness);
    assert!(
        sent.iter()
            .all(|(_, args)| args["process_key"] != "process-b" && args["id"] != "live-b"),
        "the retry went to the replacement: {sent:?}"
    );
    assert!(sent.is_empty(), "{sent:?}");
    assert!(sent_texts(&harness).iter().any(|text| {
        text.contains("The agent this voice note was for has been replaced or has ended")
    }));
}

#[test]
fn input_behind_a_voice_note_is_described_truly_when_full_and_after_a_restart() {
    let (directory, harness, mut router) = voice_fixture("idle", "unused");
    let (_gate, _limits, transcriber) = gated("never heard", 10, false);
    router.transcriber = Some(transcriber);
    queue_voice(&router, &harness, 1);
    router.tick().unwrap();
    for sequence in 0..=crate::spoken::MAX_HELD as i64 {
        update(&mut router, &harness, 2 + sequence, "typed behind", false);
    }
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert!(sent_texts(&harness).iter().any(|text| {
        text.starts_with("Vendetta is still transcribing your voice note, and 16 more messages")
    }));
    // A restart reports what waited behind the voice note as unsent.
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    let _ = resumed.tick();
    let texts = sent_texts(&harness);
    let notice = texts
        .iter()
        .find(|text| text.starts_with("Action needed:"))
        .unwrap_or_else(|| panic!("{texts:#?}"));
    assert!(
        notice.contains("a voice message being transcribed"),
        "{notice}"
    );
    assert!(mutations(&harness).is_empty());
}

#[test]
fn a_retry_goes_after_input_already_held_in_its_chat() {
    let (directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().telegram = true;
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    let token = retry_button(&harness).expect("a Retry button");
    harness.lock().fail_transcription = false;
    // A later prompt waits in memory for the conversation's terminal.
    let destination = router.state.topics[0].destination.clone().unwrap();
    let key = router.state.topics[0].conversation_key.clone();
    let process = router.state.topics[0].process_key.clone();
    let mut later = rich_update(5, destination.clone());
    later.text = Some("typed later".into());
    router.hold_resume_prompt(&later, &key, process).unwrap();
    click(&harness, 6, destination, &token);
    let _ = tick_voice(&mut router);
    assert!(
        !sent_texts(&harness)
            .iter()
            .any(|text| text.contains("could not be completed")),
        "{:#?}",
        sent_texts(&harness)
    );
    let checkpoint: Value =
        serde_json::from_str(&fs::read_to_string(directory.path().join("state.json")).unwrap())
            .unwrap();
    let held = checkpoint["held_inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|receipt| receipt["conversation_key"] == key.as_str())
        .map(|receipt| receipt["sequences"].clone());
    // The earlier prompt may have gone meanwhile; the Retry waits after it.
    assert!(
        held.as_ref()
            .and_then(Value::as_array)
            .is_some_and(|held| held.last() == Some(&json!(6))),
        "{checkpoint}"
    );
    assert!(
        mutations(&harness)
            .iter()
            .all(|(_, args)| args["text"] == "typed later")
    );
}

/// Review (voice, second pass): a Retry whose agent has ended must not
/// resume its conversation to then refuse the voice: the press is bound
/// to that exact process, so nothing should be launched for it.
#[test]
fn review_retry_for_an_ended_agent_launches_nothing() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().telegram = true;
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    let token = retry_button(&harness).expect("a Retry button");
    harness.lock().fail_transcription = false;
    prepare_dead_resume(&harness);
    let _ = router.tick();
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 2, destination, &token);
    let _ = tick_voice(&mut router);
    assert!(mutations(&harness).is_empty(), "{:?}", mutations(&harness));
    assert_eq!(
        resume_calls(&harness),
        Vec::<Value>::new(),
        "the Retry resumed the ended conversation"
    );
}

#[test]
fn a_voice_note_whose_agent_changed_meanwhile_gets_no_retry() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard");
    harness.lock().telegram = true;
    let mut replaced = harness.lock().agents.clone();
    replaced[0]["id"] = json!("live-b");
    replaced[0]["process_key"] = json!("process-b");
    harness.lock().after_transcription = Some(replaced);
    queue_voice(&router, &harness, 1);
    let _ = tick_voice(&mut router);
    assert!(mutations(&harness).is_empty());
    assert!(retry_button(&harness).is_none());
    assert!(sent_texts(&harness).iter().any(|text| text.contains(
            "The agent changed while your voice note was transcribed. The voice prompt was not submitted; send it again."
        )));
}

/// Review (voice, third pass): the same agent, now awaiting an approval,
/// has not changed. Its notice must not say it did: the note waits for the
/// owner's answer, with nothing to retry.
#[test]
fn review_same_agent_awaiting_approval_is_not_told_as_changed() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard");
    harness.lock().telegram = true;
    let mut waiting = harness.lock().agents.clone();
    waiting[0]["state"] = json!("approval");
    harness.lock().after_transcription = Some(waiting);
    queue_voice(&router, &harness, 1);
    let _ = tick_voice(&mut router);
    assert!(mutations(&harness).is_empty());
    let texts = sent_texts(&harness);
    assert!(
        !texts.iter().any(|text| text.contains("The agent changed")),
        "{texts:#?}"
    );
    assert!(retry_button(&harness).is_none(), "{texts:#?}");
    assert!(router.held_prompts.contains_key("conversation-a"));
}

#[test]
fn oversized_voice_and_the_app_get_no_retry() {
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    harness.lock().telegram = true;
    harness.lock().oversized_voice = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    assert!(retry_button(&harness).is_none());
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("over 20 MB"))
    );
    // The app sends again from the device instead.
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    assert!(retry_button(&harness).is_none());
    assert!(mutations(&harness).is_empty());
}

#[test]
fn voice_reply_includes_transcription_and_literal_current_message_once() {
    let (directory, harness, mut router) =
        voice_fixture("running", "private quoted voice sentinel");
    queue_voice(&router, &harness, 1);
    {
        let mut harness = harness.lock();
        let update = &mut harness.rich_updates[0];
        update.reply_voice = update.voice.take();
        update.text = Some("Explain this reply.".into());
    }
    router.tick().unwrap();
    router.tick().unwrap();
    settle_voice(&mut router).unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "send_message");
    let prompt = sent[0].1["text"].as_str().unwrap();
    assert!(prompt.contains("private quoted voice sentinel"));
    assert!(prompt.ends_with("Explain this reply."));
    assert_eq!(harness.lock().transcriptions, 1);
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("private quoted voice sentinel"));
    assert!(!checkpoint.contains("private-voice-file"));
}

#[test]
fn voice_reply_photo_keeps_quoted_context_in_the_native_caption() {
    let (_directory, harness, mut router) =
        voice_fixture("running", "Voice describing the picture");
    queue_voice(&router, &harness, 1);
    {
        let mut harness = harness.lock();
        harness.native_images.insert("live-a".into());
        harness.photos.insert("image".into(), image_bytes());
        let update = &mut harness.rich_updates[0];
        update.reply_voice = update.voice.take();
        update.text = Some("Compare this image.".into());
        update.photo = Some(vendetta_media::RemotePhoto {
            id: "image".into(),
            unique_id: "unique".into(),
            size: None,
        });
    }
    tick_voice(&mut router).unwrap();
    let harness = harness.lock();
    let images: Vec<_> = harness
        .calls
        .iter()
        .filter(|(name, _)| name == "send_image")
        .collect();
    assert_eq!(images.len(), 1);
    let caption = images[0].1["text"].as_str().unwrap();
    assert!(caption.contains("Voice describing the picture"));
    assert!(caption.ends_with("Compare this image."));
    assert_eq!(
        STANDARD
            .decode(images[0].1["images"][0]["data"].as_str().unwrap())
            .unwrap(),
        image_bytes()
    );
}

#[test]
fn voice_reply_failures_never_send_the_current_message_without_context() {
    for failure in ["transcription", "replacement", "combined-limit"] {
        let transcript = if failure == "combined-limit" {
            "x".repeat(65520)
        } else {
            "Original voice".into()
        };
        let (_directory, harness, mut router) = voice_fixture("running", &transcript);
        queue_voice(&router, &harness, 1);
        {
            let mut harness = harness.lock();
            let update = &mut harness.rich_updates[0];
            update.reply_voice = update.voice.take();
            update.text = Some("Reply referring to the voice".into());
            harness.fail_transcription = failure == "transcription";
            if failure == "replacement" {
                let mut replacement = agent("running");
                replacement["conversation_key"] = json!("replacement");
                harness.after_transcription = Some(vec![replacement]);
            }
        }
        let _ = router.tick();
        let _ = router.tick();
        let _ = settle_voice(&mut router);
        assert!(mutations(&harness).is_empty(), "{failure}");
        assert_eq!(harness.lock().transcriptions, 1, "{failure}");
    }
}

#[test]
fn voice_prompts_target_topics_or_unique_master_without_command_parsing() {
    for root in [false, true] {
        let (_directory, harness, mut router) = voice_fixture("idle", "/stop");
        queue_voice(&router, &harness, 1);
        if root {
            configure_master(&harness, &mut router);
            harness.lock().rich_updates[0].destination = destination(None);
        }
        router.tick().unwrap();
        router.tick().unwrap();
        settle_voice(&mut router).unwrap();
        assert_eq!(
            mutations(&harness),
            vec![(
                "send_message".into(),
                json!({
                    "id":"live-a", "text":"/stop"
                })
            )]
        );
        assert_eq!(harness.lock().voice_downloads, 1);
        assert_eq!(harness.lock().transcriptions, 1);
        let echoes: Vec<_> = harness
            .lock()
            .sent
            .iter()
            .filter(|message| {
                message["text"]
                    .as_str()
                    .is_some_and(|text| text.ends_with("\n\n/stop"))
            })
            .cloned()
            .collect();
        assert_eq!(echoes.len(), 1);
        assert_eq!(echoes[0]["markdown"], false);
    }
}

#[test]
fn voice_accepts_running_transition_and_subsequent_running_prompts() {
    let (_directory, harness, mut router) =
        voice_fixture("idle", "Continue with this voice instruction");
    harness.lock().after_transcription = Some(vec![agent("running")]);
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    queue_voice(&router, &harness, 2);
    tick_voice(&mut router).unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 2);
    assert!(sent.iter().all(|(name, args)| name == "send_message"
        && args["text"] == "Continue with this voice instruction"));
    assert_eq!(harness.lock().transcriptions, 2);
    assert_eq!(
        harness
            .lock()
            .sent
            .iter()
            .filter(|message| message["text"]
                .as_str()
                .is_some_and(|text| text.ends_with("\n\nContinue with this voice instruction")))
            .count(),
        2
    );
}

#[test]
fn rejected_voice_never_downloads_or_transcribes_private_audio() {
    for boundary in [
        "disabled",
        "unauthorized",
        "mixed",
        "approval",
        "unknown",
        "question",
        "stale-question",
    ] {
        let state = if matches!(boundary, "approval" | "unknown") {
            boundary
        } else {
            "idle"
        };
        let (_directory, harness, mut router) = voice_fixture(state, "private voice prompt");
        queue_voice(&router, &harness, 1);
        match boundary {
            "disabled" => router.transcriber = None,
            "unauthorized" => harness.lock().rich_updates[0].authorized = false,
            "mixed" => harness.lock().rich_updates[0].text = Some("/stop".into()),
            "question" => pending_question(&harness),
            "stale-question" => {
                harness.lock().rich_updates[0].reply_to = Some("old-question".into())
            }
            _ => {}
        }
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{boundary}");
        assert_eq!(harness.lock().voice_downloads, 0, "{boundary}");
        assert_eq!(harness.lock().transcriptions, 0, "{boundary}");
    }
}

#[test]
fn voice_revalidates_process_conversation_and_native_question_after_transcription() {
    for race in [
        "restart",
        "conversation",
        "unknown",
        "approval",
        "question",
        "native-question",
        "duplicate",
    ] {
        let (_directory, harness, mut router) = voice_fixture("idle", "must not be submitted");
        queue_voice(&router, &harness, 1);
        let mut changed = agent("idle");
        match race {
            "restart" => {
                changed["id"] = json!("replacement");
                changed["process_key"] = json!("replacement-process");
            }
            "conversation" => {
                changed["conversation_key"] = json!("replacement-conversation");
                changed["session_id"] = json!("replacement-session");
            }
            "unknown" | "approval" => changed["state"] = json!(race),
            "question" => changed["question_pending"] = json!(true),
            "native-question" => {
                pending_question(&harness);
                let mut state = harness.lock();
                state.agents[0]["question_pending"] = json!(false);
                state.after_transcription_question = state.questions.remove("live-a");
            }
            _ => {}
        }
        harness.lock().after_transcription = Some(if race == "duplicate" {
            vec![changed.clone(), changed]
        } else {
            vec![changed]
        });
        let _ = router.tick();
        let _ = settle_voice(&mut router);
        assert_eq!(harness.lock().transcriptions, 1, "{race}");
        assert!(mutations(&harness).is_empty(), "{race}");
    }
}

#[test]
fn a_voice_note_an_approval_overtakes_waits_and_goes_once() {
    let (_directory, harness, mut router) = voice_fixture("idle", "spoken sentinel");
    queue_voice(&router, &harness, 1);
    harness.lock().after_transcription = Some(vec![agent("approval")]);
    router.tick().unwrap();
    settle_voice(&mut router).unwrap();
    assert!(mutations(&harness).is_empty());
    harness.lock().agents = vec![agent("idle")];
    for _ in 0..3 {
        router.tick().unwrap();
        settle_voice(&mut router).unwrap();
    }
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].1.to_string().contains("spoken sentinel"));
}

#[test]
fn failed_or_invalid_voice_transcription_never_submits_or_replays() {
    for failure in ["download", "service", "empty", "oversized", "control"] {
        let text = match failure {
            "empty" => " \n ".into(),
            "oversized" => "x".repeat(65537),
            "control" => "unsafe\u{1b}[31m".into(),
            _ => "private transcript sentinel".into(),
        };
        let (_directory, harness, mut router) = voice_fixture("idle", &text);
        queue_voice(&router, &harness, 1);
        if failure == "download" {
            harness.lock().voices.clear();
        }
        harness.lock().fail_transcription = failure == "service";
        router.tick().unwrap();
        router.tick().unwrap();
        settle_voice(&mut router).unwrap();
        assert!(mutations(&harness).is_empty(), "{failure}");
        assert_eq!(harness.lock().voice_downloads, 1, "{failure}");
        assert_eq!(
            harness.lock().transcriptions,
            usize::from(failure != "download"),
            "{failure}"
        );
    }
}

#[test]
fn uncertain_voice_echo_never_resubmits_or_persists_the_transcript() {
    let (directory, harness, mut router) = voice_fixture("idle", "private echo **literal**");
    tick_voice(&mut router).unwrap();
    let next_send = harness.lock().send_attempts + 1;
    harness.lock().fail_send_at = Some(next_send);
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert!(router.state.topics[0].pending.is_none());
    let attempts = harness.lock().send_attempts;
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("private echo"));
    drop(router);
    let mut resumed = reopen(&directory, &harness);
    let _ = tick_voice(&mut resumed);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().send_attempts, attempts);
    assert_eq!(harness.lock().transcriptions, 1);
}

/// As for a typed message: nothing went, so nothing is called uncertain.
#[test]
fn a_voice_note_whose_agent_cannot_be_checked_says_nothing_was_sent() {
    let (_directory, harness, mut router) = voice_fixture("idle", "hello");
    router.state.topics[0].cursor = None;
    harness.lock().fail_messages = true;
    queue_voice(&router, &harness, 1);
    let _ = tick_voice(&mut router);
    assert!(mutations(&harness).is_empty());
    let said = sent_texts(&harness);
    let told = said
        .iter()
        .filter(|text| text.starts_with("Nothing was sent: "));
    assert_eq!(told.count(), 1, "{said:?}");
    assert!(
        !said.iter().any(|text| text.contains("uncertain")),
        "{said:?}"
    );
}

#[test]
fn unconfirmed_voice_input_keeps_no_audio_or_text_and_is_never_replayed() {
    let (directory, harness, mut router) = voice_fixture("idle", "private transcript sentinel");
    queue_voice(&router, &harness, 1);
    harness.lock().fail_input = true;
    tick_voice(&mut router).unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(!harness.lock().sent.iter().any(|message| {
        message["text"]
            .as_str()
            .is_some_and(|text| text.contains("private transcript sentinel"))
    }));
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    for private in [
        "private transcript sentinel",
        "private-voice-file",
        "private-voice-identity",
    ] {
        assert!(!checkpoint.contains(private));
    }
    drop(router);
    harness.lock().fail_input = false;
    let mut resumed = reopen(&directory, &harness);
    resumed.transcriber = Some(Arc::new(FakeTranscriber {
        harness: harness.clone(),
        text: "must not replay".into(),
    }));
    let _ = tick_voice(&mut resumed);
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(harness.lock().transcriptions, 1);
    assert!(resumed.state.topics[0].pending.is_none());
}
