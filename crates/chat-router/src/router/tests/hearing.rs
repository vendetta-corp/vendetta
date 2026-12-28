//! Voice notes that the agent's worker saves before they are transcribed.

use super::{voice_notes::gated, *};
use crate::app_wire::Receipt;
use vendetta_protocol::rpc::conversation::Recording;

const VOICE: &str = "voice:1:private-voice-file";

/// An agent whose worker saves voice, and a voice note to it as message 1, saved as `request-1`.
fn saved(
    transcriber: Option<Arc<dyn vendetta_transcription::Transcriber>>,
) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = voice_fixture("idle", "unused");
    router.transcriber = transcriber;
    {
        let mut h = harness.lock();
        h.holds_behind_questions = true;
        h.agents[0]["saves_messages"] = json!(true);
        h.agents[0]["saves_voice"] = json!(true);
        h.input_receipt = Some(waiting("transcribing"));
        h.prompts = vec![listed(json!([VOICE]))];
    }
    router.tick().unwrap();
    queue_voice(&router, &harness, 1);
    {
        let mut h = harness.lock();
        let voice = h.rich_updates.last_mut().unwrap();
        (voice.message_id, voice.request) = (Some("1".into()), Some("request-1".into()));
    }
    until(&mut router, &harness, |h| !h.sent_as.is_empty());
    until(&mut router, &harness, |h| {
        h.input_deliveries
            .contains(&("1".into(), Some(Receipt::Waiting)))
    });
    (directory, harness, router)
}

fn waiting(why: &str) -> Value {
    json!({"id": "live-a", "submitted": true, "prompt": "request-1", "delivery": "waiting", "reason": why})
}

fn listed(recordings: Value) -> Value {
    json!({"prompt": "request-1", "delivery": "waiting", "why": "transcribing", "recordings": recordings})
}

fn until(router: &mut Router, harness: &Arc<Mutex<Harness>>, done: impl Fn(&Harness) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        router.tick().unwrap();
        if done(&harness.lock()) {
            return;
        }
        assert!(Instant::now() < end, "{:?}", harness.lock().heard);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn words(h: &Harness) -> bool {
    h.heard.iter().any(|came| came["words"].is_array())
}

/// It goes to the worker unheard, and what follows it does not wait here.
#[test]
fn a_voice_note_is_saved_before_it_is_transcribed_and_then_has_its_words() {
    let (gate, limits, transcriber) = gated("spoken words", 1, false);
    let (_directory, harness, mut router) = saved(Some(transcriber));
    {
        let h = harness.lock();
        let (_, sent) = h
            .calls
            .iter()
            .find(|(name, _)| name == "send_message")
            .unwrap();
        assert_eq!(sent["text"], "");
        assert_eq!(sent["recordings"], json!([{"id": VOICE, "at": 0}]));
        assert_eq!(h.recordings["1"], ["private-voice-file"]);
    }
    assert!(router.spoken.is_empty());
    let mut typed = rich_update(2, router.state.topics[0].destination.clone().unwrap());
    (typed.text, typed.request) = (Some("typed".into()), Some("request-2".into()));
    harness.lock().rich_updates.push(typed);
    until(&mut router, &harness, |h| h.sent_as.len() == 2);
    assert!(!words(&harness.lock()));
    gate.store(true, Ordering::SeqCst);
    until(&mut router, &harness, words);
    let h = harness.lock();
    assert_eq!(h.heard.last(), Some(&json!({"words": ["spoken words"]})));
    assert_eq!(*limits.lock(), [router.voice_max_seconds]);
    assert!(h.recordings.is_empty(), "it has its words");
}

/// A restart goes on from the row alone.
#[test]
fn a_restart_goes_on_transcribing_what_waits() {
    let (_gate, _, never) = gated("unused", 1, false);
    let (directory, harness, router) = saved(Some(never));
    drop(router);
    let mut router = reopen(&directory, &harness);
    let (gate, _, transcriber) = gated("after all", 1, false);
    gate.store(true, Ordering::SeqCst);
    router.transcriber = Some(transcriber);
    until(&mut router, &harness, words);
    assert_eq!(harness.lock().sent_as, ["request-1"]);
    let said = sent_text(&harness);
    assert!(
        !said.iter().any(|said| said.contains("send it again")),
        "{said:?}"
    );
}

/// Without speech it waits, its recording kept, and goes once speech is back.
#[test]
fn a_voice_note_waits_for_speech() {
    let (_directory, harness, mut router) = saved(None);
    until(&mut router, &harness, |h| h.heard.contains(&json!("away")));
    assert_eq!(harness.lock().recordings.len(), 1);
    let (gate, _, transcriber) = gated("late words", 1, false);
    gate.store(true, Ordering::SeqCst);
    router.transcriber = Some(transcriber);
    router.hearing.try_now();
    // An answer that is lost loses no words.
    harness.lock().fail_hearing = true;
    until(&mut router, &harness, words);
    assert_eq!(harness.lock().recordings.len(), 1);
    harness.lock().heard.clear();
    harness.lock().fail_hearing = false;
    router.hearing.try_now();
    until(&mut router, &harness, words);
    assert!(harness.lock().recordings.is_empty());
}

/// A recording is let go with its message: cancelled, or gone with its chat.
#[test]
fn a_recording_goes_with_a_message_that_never_gets_its_words() {
    for ends in [
        vec![json!({"prompt": "request-1", "delivery": "cancelled"})],
        Vec::new(),
    ] {
        let (_gate, _, never) = gated("unused", 1, false);
        let (_directory, harness, mut router) = saved(Some(never));
        // Its worker does not answer: nothing is known, and nothing let go.
        {
            let mut h = harness.lock();
            (h.prompts, h.unanswered) = (Vec::new(), vec!["request-1"]);
        }
        router.receipts.due = true;
        router.tick().unwrap();
        assert_eq!(harness.lock().recordings.len(), 1);
        {
            let mut h = harness.lock();
            (h.prompts, h.unanswered) = (ends, Vec::new());
        }
        router.receipts.due = true;
        until(&mut router, &harness, |h| h.recordings.is_empty());
        assert!(!words(&harness.lock()));
    }
}

/// One in which nothing can be made out is refused, and says why.
#[test]
fn a_silent_recording_is_refused() {
    let (_directory, harness, mut router) = saved(Some(command("cat >/dev/null")));
    until(&mut router, &harness, |h| {
        h.heard.contains(&json!("failed"))
    });
    assert!(!harness.lock().heard.contains(&json!("away")));
    assert!(harness.lock().recordings.is_empty());
    let said = sent_text(&harness);
    assert!(
        said.iter().any(|said| said.contains("send it again")),
        "{said:?}"
    );
}

/// A service that fails may work again: the note waits, and its chat says once what is wrong.
#[test]
fn a_failing_service_is_tried_again() {
    let failing = command("cat >/dev/null; exit 1");
    let (_directory, harness, mut router) = saved(Some(failing));
    let aways = |h: &Harness| h.heard.iter().filter(|came| **came == "away").count();
    for tries in 1..=3 {
        router.hearing.try_now();
        until(&mut router, &harness, |h| aways(h) >= tries);
    }
    assert!(!harness.lock().heard.contains(&json!("failed")));
    assert_eq!(harness.lock().recordings.len(), 1);
    let said = sent_text(&harness);
    let why = said
        .iter()
        .filter(|said| said.contains("Transcription command failed"));
    assert_eq!(why.count(), 1, "{said:?}");
}

/// The real provider that runs `script`.
fn command(script: &str) -> Arc<dyn vendetta_transcription::Transcriber> {
    let settings = json!({"provider": "command", "command": ["sh", "-c", script]});
    let settings = serde_json::from_value(settings).unwrap();
    vendetta_transcription::create(&settings).unwrap().into()
}

/// A worker that does not know recordings gets the words, as ever, and any worker a chat service's.
#[test]
fn a_worker_that_saves_no_voice_gets_it_transcribed() {
    gets_the_words(false);
    gets_the_words(true);
}

fn gets_the_words(service: bool) {
    let (gate, _, transcriber) = gated("spoken", 1, false);
    gate.store(true, Ordering::SeqCst);
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    router.transcriber = Some(transcriber);
    harness.lock().agents[0]["saves_messages"] = json!(true);
    harness.lock().agents[0]["saves_voice"] = json!(service);
    harness.lock().gives_again = service;
    queue_voice(&router, &harness, 1);
    harness.lock().rich_updates[0].request = Some("request-1".into());
    until(&mut router, &harness, |h| {
        h.calls.iter().any(|(name, _)| name == "send_message")
    });
    let h = harness.lock();
    let (_, sent) = h
        .calls
        .iter()
        .find(|(name, _)| name == "send_message")
        .unwrap();
    assert_eq!(
        (&sent["text"], &sent["recordings"]),
        (&json!("spoken"), &Value::Null)
    );
}

/// Transcribed before or after it is saved, an agent reads the same.
#[test]
fn a_message_saved_unheard_reads_as_one_transcribed_first() {
    const WORDS: &str = "say \"so\"\nand so";
    type Shape = (&'static str, fn(&mut Incoming), usize);
    let shapes: [Shape; 5] = [
        ("a text answers a voice note", answers, 1),
        (
            "a voice note answers one",
            |update| {
                update.voice = Some(recording("private-voice-file"));
                update.text = None;
                answers(update);
            },
            2,
        ),
        ("a mark's note", |_| (), 1),
        (
            "a mark's note and a text",
            |update| update.text = Some("typed".into()),
            1,
        ),
        (
            "a mark's note and a spoken message",
            |update| {
                let clips = &mut update.marks.as_mut().unwrap().clips;
                clips.push(crate::marks::Clip {
                    mark: None,
                    voice: recording("spoken-clip"),
                });
            },
            2,
        ),
    ];
    for (shape, make, voices) in shapes {
        let reads = |saves_voice: bool| {
            let (gate, _, transcriber) = gated(WORDS, 1, false);
            gate.store(true, Ordering::SeqCst);
            let (_directory, harness, mut router) = voice_fixture("idle", "unused");
            router.transcriber = Some(transcriber);
            harness.lock().agents[0]["saves_messages"] = json!(true);
            harness.lock().agents[0]["saves_voice"] = json!(saves_voice);
            // The recordings' files.
            queue_voice(&router, &harness, 1);
            harness.lock().rich_updates.clear();
            idle::spoken_marked(&router, &harness, 1, None);
            {
                let mut h = harness.lock();
                let update = &mut h.rich_updates[0];
                update.request = Some("request-1".into());
                make(update);
            }
            let sent = |h: &Harness| {
                let mut calls = h.calls.iter();
                calls.find_map(|(name, args)| (name == "send_message").then(|| args.clone()))
            };
            until(&mut router, &harness, |h| sent(h).is_some());
            let sent = sent(&harness.lock()).unwrap();
            let unheard: Vec<Recording> =
                serde_json::from_value(sent["recordings"].clone()).unwrap_or_default();
            assert_eq!(
                unheard.len(),
                if saves_voice { voices } else { 0 },
                "{shape}"
            );
            let words = vec![WORDS.to_owned(); unheard.len()];
            Recording::fill(sent["text"].as_str().unwrap(), &unheard, &words).unwrap()
        };
        let first = reads(false);
        assert!(first.contains("and so"), "{shape}: {first}");
        assert_eq!(reads(true), first, "{shape}");
    }
}

fn recording(id: &str) -> vendetta_media::RemoteVoice {
    let id = id.to_owned();
    vendetta_media::RemoteVoice {
        unique_id: id.clone(),
        id,
        size: None,
        duration: 1,
    }
}

/// Makes `update` an answer to a voice note, with no marks.
fn answers(update: &mut Incoming) {
    update.marks = None;
    update.reply_voice = Some(recording("private-voice-file"));
    if update.voice.is_none() {
        update.text = Some("typed".into());
    }
}
