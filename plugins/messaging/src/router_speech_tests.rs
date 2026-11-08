struct TestAudioSender(Arc<Mutex<Harness>>);
impl super::super::AudioSender for TestAudioSender {
    fn send(&mut self, destination: &Destination, audio: &crate::speech::Audio) -> Result<()> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.audio_state_path {
            let state: State = serde_json::from_slice(&fs::read(path)?)?;
            assert!(state.topics.iter().any(|topic| topic.speech_intent.as_ref().is_some_and(|intent| &intent.destination == destination)));
        }
        harness.audio_uploads.push((destination.clone(), audio.bytes.clone()));
        ensure!(!harness.fail_audio, "synthetic uncertain upload");
        Ok(())
    }
}

struct TestSynthesizer {
    inputs: Arc<Mutex<Vec<String>>>,
    release: Arc<AtomicBool>,
}
impl crate::speech::Synthesizer for TestSynthesizer {
    fn synthesize(&mut self, text: &str, stop: &AtomicBool) -> Result<crate::speech::Audio> {
        self.inputs.lock().push(text.to_owned());
        while !self.release.load(Ordering::Acquire) {
            ensure!(!stop.load(Ordering::Acquire), "cancelled");
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(crate::speech::Audio { bytes: vec![1, 2, 3] })
    }
}

/// A reference the core could have issued; its text is what `read_final` returns.
fn final_reference(directory: &Path, name: &str) -> muxscope_protocol::FinalReference {
    muxscope_protocol::FinalReference {
        provider: "omp".into(),
        session_id: "session-a".into(),
        conversation: "conversation-a".into(),
        path: directory.join(format!("{name}.jsonl")),
        record_id: name.into(),
        digest: "0".repeat(64),
        offset: 0,
        device: 0,
        inode: 0,
        machine: None,
        peer: None,
    }
}

fn speech_reference(
    harness: &Arc<Mutex<Harness>>,
    directory: &Path,
    name: &str,
    text: &str,
) -> muxscope_protocol::FinalReference {
    harness.lock().finals.insert(name.into(), text.into());
    final_reference(directory, name)
}

fn await_speech(router: &mut Router) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while router.speech_job.is_some() {
        assert!(Instant::now() < deadline, "speech worker did not complete");
        router.poll_speech().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn slash_commands_preserve_literal_arguments_and_only_strip_own_bot() {
    for (input, expected) in [
        ("  /native\t exact  args\nlast  ", "  /native\t exact  args\nlast  "),
        ("/native@OWNED_BOT  exact\targs", "/native  exact\targs"),
        ("/q first\n  second", "/queue first\n  second"),
        ("/queueing task", "/queueing task"),
    ] {
        let (_directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        update(&mut router, &harness, 1, input, false);
        router.tick().unwrap();
        assert_eq!(mutations(&harness), vec![("send_message".into(), json!({"id":"live-a","text":expected}))]);
    }
}

#[test]
fn slash_invalid_other_bot_and_native_guards_never_submit_or_answer() {
    for (input, state, question) in [
        ("/native@another_bot args", "idle", false),
        ("/status unexpected", "idle", false),
        ("/photo", "idle", false),
        ("/transcribe unexpected", "idle", false),
        ("/q\t ", "idle", false),
        ("/native args", "approval", false),
        ("/native args", "idle", true),
    ] {
        let (_directory, harness, mut router) = fixture(state);
        if question { pending_question(&harness); }
        router.tick().unwrap();
        update(&mut router, &harness, 1, input, false);
        let _ = router.tick();
        assert!(mutations(&harness).is_empty(), "{input}");
        assert!(harness.lock().calls.iter().all(|(name, _)| name != "answer_question"));
    }
}

#[test]
fn speech_upload_is_durable_and_uncertainty_does_not_block_input_or_replay() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let reference = speech_reference(&harness, directory.path(), "final", "Exact complete final\nwith formatting.");
    router.state.topics[0].final_reference = Some(reference.clone());
    router.save().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let inputs = Arc::new(Mutex::new(Vec::new()));
    router.configure_speech(Some(Box::new(TestSynthesizer { inputs: inputs.clone(), release: Arc::new(AtomicBool::new(true)) })));
    harness.lock().audio_state_path = Some(directory.path().join("state.json"));
    harness.lock().fail_audio = true;
    router.queue_speech(0, &destination).unwrap();
    await_speech(&mut router);
    assert_eq!(*inputs.lock(), vec!["Exact complete final\nwith formatting."]);
    assert_eq!(harness.lock().audio_uploads.len(), 1);
    assert!(router.state.topics[0].speech_intent.is_some());
    assert!(router.state.topics[0].pending.is_none());
    update(&mut router, &harness, 1, "normal prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    drop(router);
    let mut router = open(directory.path().join("state.json"), harness.clone(), "", Arc::new(AtomicBool::new(false)));
    assert_eq!(router.state.topics[0].final_reference.as_ref(), Some(&reference));
    router.configure_speech(Some(Box::new(TestSynthesizer { inputs, release: Arc::new(AtomicBool::new(true)) })));
    router.queue_speech(0, &destination).unwrap();
    assert!(router.speech_job.is_none());
    assert_eq!(harness.lock().audio_uploads.len(), 1);
}

#[test]
fn speech_busy_and_stale_results_never_upload_or_switch_input() {
    for stale in ["new-final", "deleted", "superseded", "unbound"] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        router.state.topics[0].final_reference = Some(speech_reference(&harness, directory.path(), "old", "Captured exact final"));
        let destination = router.state.topics[0].destination.clone().unwrap();
        let inputs = Arc::new(Mutex::new(Vec::new()));
        let release = Arc::new(AtomicBool::new(false));
        router.configure_speech(Some(Box::new(TestSynthesizer { inputs: inputs.clone(), release: release.clone() })));
        router.queue_speech(0, &destination).unwrap();
        router.queue_speech(0, &destination).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while inputs.lock().is_empty() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        match stale {
            "new-final" => router.state.topics[0].final_reference = Some(speech_reference(&harness, directory.path(), "new", "Newer final")),
            "deleted" => router.state.topics[0].deleted = true,
            "superseded" => router.state.topics[0].superseded = true,
            _ => router.state.topics[0].destination = None,
        }
        release.store(true, Ordering::Release);
        await_speech(&mut router);
        assert_eq!(*inputs.lock(), vec!["Captured exact final"]);
        assert!(harness.lock().audio_uploads.is_empty());
        assert!(router.synthesizer.is_some());
        assert!(router.state.topics[0].speech_intent.is_none());
    }
}

#[test]
fn speech_archived_conversation_reads_without_restoring_and_drop_cancels() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.topics[0].final_reference = Some(speech_reference(&harness, directory.path(), "archived", "Archived final"));
    router.state.topics[0].closed = true;
    harness.lock().agents.clear();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let inputs = Arc::new(Mutex::new(Vec::new()));
    router.configure_speech(Some(Box::new(TestSynthesizer { inputs: inputs.clone(), release: Arc::new(AtomicBool::new(false)) })));
    router.queue_speech(0, &destination).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while inputs.lock().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    drop(router);
    assert_eq!(*inputs.lock(), vec!["Archived final"]);
    assert!(resume_calls(&harness).is_empty());
    assert!(harness.lock().audio_uploads.is_empty());
}

#[test]
fn delivered_final_reference_waits_for_every_chunk_and_survives_restart() {
    for fail in [false, true] {
        let (directory, harness, mut router) = fixture("idle");
        router.tick().unwrap();
        let previous = speech_reference(&harness, directory.path(), "previous", "Earlier delivered final");
        let reference = speech_reference(&harness, directory.path(), "multipart", "one|two|three");
        router.state.topics[0].final_reference = Some(previous.clone());
        router.save().unwrap();
        let mut value = batch("complete", &[("multipart", "one|two|three")], false);
        value["messages"][0]["final_reference"] = json!(reference);
        {
            let mut harness = harness.lock();
            harness.batches.insert(Some("baseline".into()), value);
            if fail { harness.fail_send_at = Some(harness.send_attempts + 3); }
        }
        assert_eq!(router.tick().is_err(), fail);
        let expected = if fail { &previous } else { &reference };
        assert_eq!(router.state.topics[0].final_reference.as_ref(), Some(expected));
        drop(router);
        let mut router = open(directory.path().join("state.json"), harness.clone(), "", Arc::new(AtomicBool::new(false)));
        assert_eq!(router.state.topics[0].final_reference.as_ref(), Some(expected));
        let attempts = harness.lock().send_attempts;
        harness.lock().fail_send_at = None;
        let _ = router.tick();
        assert_eq!(harness.lock().send_attempts, attempts);
    }
}

#[test]
fn speech_success_clears_only_its_upload_intent_and_preserves_binding() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let reference = speech_reference(&harness, directory.path(), "successful", "Exact successful final");
    router.state.topics[0].final_reference = Some(reference.clone());
    let destination = router.state.topics[0].destination.clone().unwrap();
    router.configure_speech(Some(Box::new(TestSynthesizer {
        inputs: Arc::new(Mutex::new(Vec::new())), release: Arc::new(AtomicBool::new(true)),
    })));
    harness.lock().audio_state_path = Some(directory.path().join("state.json"));
    router.queue_speech(0, &destination).unwrap();
    await_speech(&mut router);
    assert_eq!(harness.lock().audio_uploads, vec![(destination, vec![1, 2, 3])]);
    assert!(router.state.topics[0].speech_intent.is_none());
    assert_eq!(router.state.topics[0].final_reference.as_ref(), Some(&reference));
    assert!(router.synthesizer.is_some());
}

#[test]
fn speech_missing_or_oversized_full_final_never_synthesizes_a_fragment() {
    for missing in [false, true] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        let reference = speech_reference(&harness, directory.path(), "oversized", &"x".repeat(32769));
        if missing { harness.lock().finals.remove("oversized"); }
        router.state.topics[0].final_reference = Some(reference);
        let destination = router.state.topics[0].destination.clone().unwrap();
        let inputs = Arc::new(Mutex::new(Vec::new()));
        router.configure_speech(Some(Box::new(TestSynthesizer {
            inputs: inputs.clone(), release: Arc::new(AtomicBool::new(true)),
        })));
        router.queue_speech(0, &destination).unwrap();
        await_speech(&mut router);
        assert!(inputs.lock().is_empty());
        assert!(harness.lock().audio_uploads.is_empty());
        assert!(router.state.topics[0].speech_intent.is_none());
        assert!(router.synthesizer.is_some());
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
                "photo" => incoming.photo = Some(super::super::RemotePhoto {
                    id: "never-downloaded".into(), unique_id: "image".into(), size: None,
                }),
                "reply-photo" => incoming.reply_photo = Some(super::super::ReplyPhoto {
                    photo: super::super::RemotePhoto {
                        id: "never-downloaded".into(), unique_id: "image".into(), size: None,
                    },
                    caption: Some("untrusted caption".into()),
                }),
                "reply-voice" => incoming.reply_voice = Some(super::super::RemoteVoice {
                    id: "never-downloaded".into(), unique_id: "voice".into(), size: None, duration: 1,
                }),
                _ => incoming.reply_to = Some("previous-message".into()),
            }
            harness.lock().rich_updates.push(incoming);
            router.tick().unwrap();
            assert!(mutations(&harness).is_empty());
            assert_eq!(harness.lock().voice_downloads, 0);
            assert_eq!(harness.lock().transcriptions, 0);
            assert!(harness.lock().calls.iter().all(|(name, _)| name != "send_image" && name != "answer_question"));
        }
    }
}

#[test]
fn speech_checkpoint_failure_never_starts_upload() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.topics[0].final_reference = Some(speech_reference(&harness, directory.path(), "atomic", "Checkpoint before upload"));
    let destination = router.state.topics[0].destination.clone().unwrap();
    router.configure_speech(Some(Box::new(TestSynthesizer {
        inputs: Arc::new(Mutex::new(Vec::new())), release: Arc::new(AtomicBool::new(true)),
    })));
    router.queue_speech(0, &destination).unwrap();
    router.store.broken = true;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        assert!(Instant::now() < deadline);
        if router.poll_speech().is_err() { break; }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(harness.lock().audio_uploads.is_empty());
    assert!(router.speech_job.is_none());
    assert!(router.synthesizer.is_some());
}
