//! Voice notes that the agent's worker saves before they are transcribed.

use super::{voice_notes::gated, *};
use crate::app_wire::Receipt;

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
    for _ in 0..20 {
        router.tick().unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(harness.lock().recordings.len(), 1);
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
    let (gate, _, transcriber) = gated(" ", 1, false);
    gate.store(true, Ordering::SeqCst);
    let (_directory, harness, mut router) = saved(Some(transcriber));
    until(&mut router, &harness, |h| {
        h.heard.contains(&json!("failed"))
    });
    assert!(harness.lock().recordings.is_empty());
    let said = sent_text(&harness);
    assert!(
        said.iter().any(|said| said.contains("send it again")),
        "{said:?}"
    );
}

/// A worker that does not know recordings gets the words, as ever.
#[test]
fn a_worker_that_saves_no_voice_gets_it_transcribed() {
    let (gate, _, transcriber) = gated("spoken", 1, false);
    gate.store(true, Ordering::SeqCst);
    let (_directory, harness, mut router) = voice_fixture("idle", "unused");
    router.transcriber = Some(transcriber);
    harness.lock().agents[0]["saves_messages"] = json!(true);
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
