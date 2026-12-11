use super::*;
use crate::{frontend::Input, kept::Kept};
use std::sync::{atomic::AtomicUsize, mpsc::Sender};

struct FakeRecorder {
    started: bool,
    fail_stop: Option<&'static str>,
    segment_limit: Duration,
    /// Segments cut so far, which a test may stop the recording on.
    segments: Arc<AtomicUsize>,
}

impl Recorder for FakeRecorder {
    fn start(&mut self) -> Result<String> {
        self.started = true;
        Ok("fake".into())
    }
    fn segment(&mut self) -> Result<Option<Vec<u8>>> {
        self.segments.fetch_add(1, Ordering::AcqRel);
        crate::recorder::wav(&[1_000; 2_400], 24_000).map(Some)
    }
    fn segment_limit(&self) -> Duration {
        self.segment_limit
    }
    fn stop(&mut self) -> Result<Option<Vec<u8>>> {
        self.started = false;
        match self.fail_stop {
            Some(error) => Err(anyhow!(error)),
            None => crate::recorder::wav(&[1_000; 2_400], 24_000).map(Some),
        }
    }
    fn cancel(&mut self) {
        self.started = false;
    }
    fn level(&self) -> u16 {
        if self.started { 500 } else { 0 }
    }
}

struct FakeTranscriber {
    text: Result<&'static str, &'static str>,
    delay: Duration,
}

impl Transcriber for FakeTranscriber {
    fn transcribe(&self, _audio: Audio, stop: &AtomicBool) -> Result<String> {
        let deadline = Instant::now() + self.delay;
        while Instant::now() < deadline {
            if stop.load(Ordering::Acquire) {
                bail!("cancelled");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.text.map(str::to_owned).map_err(|error| anyhow!(error))
    }
}

/// Each call's text says which it was; past `ok` calls it fails.
struct Numbered {
    word: &'static str,
    ok: usize,
    calls: AtomicUsize,
}

impl Numbered {
    fn new(word: &'static str, ok: usize) -> Arc<Self> {
        Arc::new(Self {
            word,
            ok,
            calls: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Transcriber for Numbered {
    fn transcribe(&self, _audio: Audio, _stop: &AtomicBool) -> Result<String> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call > self.ok {
            bail!("HTTP 500");
        }
        Ok(format!(" {} {call} ", self.word))
    }
}

/// A frontend that answers requests as `respond` says and records lines.
struct Frontend {
    lines: Vec<serde_json::Value>,
    messages: Sender<Message>,
    respond: fn(&Request) -> Option<Message>,
}

fn store() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("dictation")).unwrap();
    (root, store)
}

const FAILED_LISTENING: &str = "Transcription failed; the recording will be kept to send again";

/// One session from `source`, its frontend answering as `respond` says
/// and given `controls` over time, and `toggle_on`'s control that long
/// after a listening event first shows its message; its lines.
fn session(
    source: Source<'_>,
    recipient: &mut dyn Recipient,
    respond: fn(&Request) -> Option<Message>,
    transcriber: Arc<dyn Transcriber>,
    controls: Vec<(Duration, Control)>,
    mut toggle_on: Option<(&'static str, Duration, Control)>,
    toggle_at: Option<(Arc<AtomicUsize>, usize)>,
) -> (Result<Ended>, Vec<serde_json::Value>) {
    let (messages, inputs) = mpsc::channel();
    // A frontend reports focus as it starts.
    messages.send(Message::Focus(4242)).unwrap();
    // A toggle once the recorder has cut that many segments, however long
    // keeping each (with fsync) or a busy host takes.
    if let Some((cut, count)) = toggle_at {
        let messages = messages.clone();
        vendetta_instance::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(30);
            while cut.load(Ordering::Acquire) < count && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = messages.send(Message::Control(Control::Toggle));
        });
    }
    for (after, control) in controls {
        let messages = messages.clone();
        vendetta_instance::spawn(move || {
            // sleep-ok: the scripted control comes that long into the session; the time is the scenario.
            std::thread::sleep(after);
            let _ = messages.send(Message::Control(control));
        });
    }
    let mut frontend = Frontend {
        lines: Vec::new(),
        messages,
        respond,
    };
    let status = Mutex::new(Status::default());
    let mut output = |line: Output| -> Result<()> {
        // While a transcript is on its way, the plugin's status says so.
        if let Output::Event {
            event: Event::Sending { .. },
        } = &line
        {
            assert_eq!(status.lock().unwrap().phase, Phase::Sending);
        }
        if let Output::Event {
            event:
                Event::Listening {
                    message: Some(message),
                    ..
                },
        } = &line
            && toggle_on.is_some_and(|(wanted, _, _)| message == wanted)
            && let Some((_, after, control)) = toggle_on.take()
        {
            let messages = frontend.messages.clone();
            vendetta_instance::spawn(move || {
                // sleep-ok: the scripted control comes that long after its message; the time is the scenario.
                std::thread::sleep(after);
                let _ = messages.send(Message::Control(control));
            });
        }
        frontend.lines.push(serde_json::to_value(&line)?);
        if let Output::Request { id, request } = &line
            && let Some(mut reply) = (frontend.respond)(request)
        {
            if let Message::Response { id: answer, .. } = &mut reply {
                *answer = *id;
            }
            frontend.messages.send(reply).unwrap();
        }
        Ok(())
    };
    let ended = Session {
        source,
        transcriber,
        recipient,
        output: &mut output,
        inputs: &inputs,
        status: &status,
    }
    .run();
    assert_eq!(*status.lock().unwrap(), Status::default());
    (ended, frontend.lines)
}

fn run(
    respond: fn(&Request) -> Option<Message>,
    transcriber: FakeTranscriber,
    fail_stop: Option<&'static str>,
    controls: Vec<(Duration, Control)>,
) -> (Result<Ended>, Vec<serde_json::Value>, Vec<Kept>) {
    let (_root, store) = store();
    let (ended, lines) = run_to(
        &store,
        &mut Paste,
        respond,
        transcriber,
        fail_stop,
        controls,
    );
    (ended, lines, store.list().unwrap())
}

fn run_to(
    store: &Store,
    recipient: &mut dyn Recipient,
    respond: fn(&Request) -> Option<Message>,
    transcriber: FakeTranscriber,
    fail_stop: Option<&'static str>,
    controls: Vec<(Duration, Control)>,
) -> (Result<Ended>, Vec<serde_json::Value>) {
    let (ended, lines, _) = run_with(
        recipient,
        respond,
        Arc::new(transcriber),
        Duration::from_secs(3_600),
        fail_stop,
        controls,
        Some(store),
        None,
    );
    (ended, lines)
}

/// A recording whose recorder cuts a segment every `segment_limit`; also
/// how many segments it cut.
#[allow(clippy::too_many_arguments)]
fn run_with(
    recipient: &mut dyn Recipient,
    respond: fn(&Request) -> Option<Message>,
    transcriber: Arc<dyn Transcriber>,
    segment_limit: Duration,
    fail_stop: Option<&'static str>,
    controls: Vec<(Duration, Control)>,
    store: Option<&Store>,
    toggle_on: Option<(&'static str, Duration, Control)>,
) -> (Result<Ended>, Vec<serde_json::Value>, usize) {
    record(
        recipient,
        respond,
        transcriber,
        segment_limit,
        fail_stop,
        controls,
        store,
        toggle_on,
        None,
    )
}

/// A recording kept in `store`, toggled off once the recorder has cut
/// `segments` segments.
fn run_for_segments(
    recipient: &mut dyn Recipient,
    transcriber: Arc<dyn Transcriber>,
    segment_limit: Duration,
    store: &Store,
    segments: usize,
) -> (Result<Ended>, Vec<serde_json::Value>, usize) {
    record(
        recipient,
        answer,
        transcriber,
        segment_limit,
        None,
        Vec::new(),
        Some(store),
        None,
        Some(segments),
    )
}

#[allow(clippy::too_many_arguments)]
fn record(
    recipient: &mut dyn Recipient,
    respond: fn(&Request) -> Option<Message>,
    transcriber: Arc<dyn Transcriber>,
    segment_limit: Duration,
    fail_stop: Option<&'static str>,
    controls: Vec<(Duration, Control)>,
    store: Option<&Store>,
    toggle_on: Option<(&'static str, Duration, Control)>,
    toggle_at: Option<usize>,
) -> (Result<Ended>, Vec<serde_json::Value>, usize) {
    let recording = Recording::default();
    let cut = Arc::new(AtomicUsize::new(0));
    let mut recorder = FakeRecorder {
        started: false,
        fail_stop,
        segment_limit,
        segments: cut.clone(),
    };
    let source = Source::Microphone {
        recording: &recording,
        recorder: &mut recorder,
        store,
    };
    let toggle_at = toggle_at.map(|count| (cut.clone(), count));
    let (ended, lines) = session(
        source,
        recipient,
        respond,
        transcriber,
        controls,
        toggle_on,
        toggle_at,
    );
    assert!(!recorder.started);
    (ended, lines, cut.load(Ordering::Acquire))
}

/// Replay the newest kept recording.
fn replay(
    store: &Store,
    recipient: &mut dyn Recipient,
    respond: fn(&Request) -> Option<Message>,
    transcriber: Arc<dyn Transcriber>,
    controls: Vec<(Duration, Control)>,
) -> (Result<Ended>, Vec<serde_json::Value>) {
    let item = store.claim(None).unwrap();
    session(
        Source::Kept(Box::new(item)),
        recipient,
        respond,
        transcriber,
        controls,
        None,
        None,
    )
}

fn answer(request: &Request) -> Option<Message> {
    Some(Message::Response {
        id: 0,
        ok: true,
        outcome: matches!(request, Request::Deliver { .. }).then_some(Outcome::Pasted),
        error: None,
    })
}

fn phases(lines: &[serde_json::Value]) -> Vec<String> {
    let mut phases: Vec<String> = lines
        .iter()
        .map(|line| match line["type"].as_str().unwrap() {
            "event" => line["event"]["phase"].as_str().unwrap().to_owned(),
            "request" => line["request"]["kind"].as_str().unwrap().to_owned(),
            other => other.to_owned(),
        })
        .collect();
    phases.dedup();
    phases
}

fn event<'a>(lines: &'a [serde_json::Value], phase: &str) -> &'a serde_json::Value {
    &lines
        .iter()
        .find(|line| line["event"]["phase"] == phase)
        .unwrap_or_else(|| panic!("no {phase} in {lines:?}"))["event"]
}

fn delivered(lines: &[serde_json::Value]) -> &serde_json::Value {
    &lines
        .iter()
        .find(|line| line["request"]["kind"] == "deliver")
        .unwrap()["request"]
}

const QUICK: FakeTranscriber = FakeTranscriber {
    text: Ok("hello there"),
    delay: Duration::ZERO,
};

#[test]
fn a_long_recording_goes_in_segments_joined_in_order() {
    let (_root, store) = store();
    let (ended, lines, segments) = run_for_segments(
        &mut Paste,
        Numbered::new("part", usize::MAX),
        Duration::from_millis(120),
        &store,
        3,
    );
    assert_eq!(ended.unwrap(), Ended::Delivered(Outcome::Pasted));
    assert!(segments >= 3, "{segments} segments");
    // The rest of the recording, at its stop, is the last part.
    let expected: Vec<_> = (1..=segments + 1).map(|n| format!("part {n}")).collect();
    assert_eq!(delivered(&lines)["transcript"], expected.join(" "));
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn a_failed_segment_ends_an_unkept_recording_at_once() {
    let started = Instant::now();
    let (ended, _, _) = run_with(
        &mut Paste,
        answer,
        Numbered::new("part", 0),
        Duration::from_millis(50),
        None,
        vec![(Duration::from_secs(10), Control::Toggle)],
        None,
        None,
    );
    assert_eq!(
        ended.unwrap(),
        Ended::Failed("Transcription failed: HTTP 500".into())
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_failed_segment_keeps_listening_and_keeps_the_whole_recording() {
    let (_root, store) = store();
    let transcriber = Numbered::new("part", 1);
    let (ended, lines, segments) = run_with(
        &mut Paste,
        answer,
        transcriber.clone(),
        Duration::from_millis(80),
        None,
        Vec::new(),
        Some(&store),
        // Recording goes on after the failure until the shortcut.
        Some((
            FAILED_LISTENING,
            Duration::from_millis(400),
            Control::Toggle,
        )),
    );
    assert_eq!(
        ended.unwrap(),
        Ended::Failed("Transcription failed: HTTP 500; kept the recording to send again".into())
    );
    // Recording went on until the shortcut, and said why.
    assert!(segments >= 3, "{segments} segments");
    assert!(
        lines
            .iter()
            .any(|line| line["event"]["message"] == FAILED_LISTENING)
    );
    // Nothing more was sent to transcribe after the failure.
    assert_eq!(transcriber.calls(), 2);
    let kept = store.list().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].failure, "Transcription failed: HTTP 500");
    assert_eq!(event(&lines, "error")["kept"], kept[0].id.as_str());
    let item = store.claim(None).unwrap();
    // Every segment and the rest at the stop; the first one's text.
    assert_eq!(item.segments(), segments + 1);
    assert_eq!(item.texts().unwrap(), [" part 1 "]);
}

#[test]
fn a_stopped_recording_is_transcribed_and_pasted_into_the_captured_window() {
    let (ended, lines, kept) = run(
        answer,
        QUICK,
        None,
        vec![(Duration::from_millis(100), Control::Toggle)],
    );
    assert_eq!(ended.unwrap(), Ended::Delivered(Outcome::Pasted));
    assert_eq!(
        phases(&lines),
        [
            "listening",
            "transcribing",
            "release_keyboard",
            "deliver",
            "completed",
            "finished"
        ]
    );
    let deliver = delivered(&lines);
    assert_eq!(deliver["transcript"], "hello there");
    assert_eq!(deliver["intent"], "captured_target");
    assert_eq!(lines.last().unwrap()["ok"], true);
    // Delivered, nothing is kept.
    assert!(kept.is_empty());
}

#[test]
fn a_stop_during_startup_is_kept_and_a_cancel_discards_the_recording() {
    let (ended, _, _) = run(answer, QUICK, None, vec![(Duration::ZERO, Control::Stop)]);
    assert_eq!(ended.unwrap(), Ended::Delivered(Outcome::Pasted));
    let (ended, lines, kept) = run(
        answer,
        QUICK,
        None,
        vec![(Duration::from_millis(50), Control::Cancel)],
    );
    assert_eq!(ended.unwrap(), Ended::Canceled);
    assert_eq!(phases(&lines), ["listening", "canceled", "finished"]);
    assert!(kept.is_empty());
}

#[test]
fn a_kept_keyboard_means_clipboard_only_and_cancel_stops_transcription() {
    fn silent(request: &Request) -> Option<Message> {
        matches!(request, Request::Deliver { .. }).then(|| Message::Response {
            id: 0,
            ok: true,
            outcome: Some(Outcome::Copied),
            error: None,
        })
    }
    let (ended, lines, _) = run(silent, QUICK, None, vec![(Duration::ZERO, Control::Stop)]);
    assert_eq!(ended.unwrap(), Ended::Delivered(Outcome::Copied));
    assert_eq!(delivered(&lines)["intent"], "clipboard_only");
    let slow = FakeTranscriber {
        text: Ok("never shown"),
        delay: Duration::from_secs(5),
    };
    let started = Instant::now();
    let (ended, lines, kept) = run(
        answer,
        slow,
        None,
        vec![
            (Duration::ZERO, Control::Stop),
            (Duration::from_millis(300), Control::Cancel),
        ],
    );
    assert_eq!(ended.unwrap(), Ended::Canceled);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(
        !lines
            .iter()
            .any(|line| line["request"]["kind"] == "deliver")
    );
    // The owner discarded it.
    assert!(kept.is_empty());
}

#[test]
fn failures_are_shown_end_the_session_and_keep_what_was_recorded() {
    let (ended, lines, kept) = run(
        answer,
        QUICK,
        Some("No microphone signal was detected"),
        vec![(Duration::ZERO, Control::Stop)],
    );
    assert_eq!(
        ended.unwrap(),
        Ended::Failed("No microphone signal was detected".into())
    );
    assert_eq!(phases(&lines), ["listening", "error", "finished"]);
    assert_eq!(lines.last().unwrap()["ok"], false);
    // Nothing was recorded, so nothing is kept.
    assert!(kept.is_empty());
    assert!(event(&lines, "error").get("kept").is_none());
    let failing = FakeTranscriber {
        text: Err("HTTP 401"),
        delay: Duration::ZERO,
    };
    let (ended, lines, kept) = run(answer, failing, None, vec![(Duration::ZERO, Control::Stop)]);
    assert_eq!(
        ended.unwrap(),
        Ended::Failed("Transcription failed: HTTP 401; kept the recording to send again".into())
    );
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (
            kept[0].failure.as_str(),
            &kept[0].destination,
            kept[0].uncertain
        ),
        ("Transcription failed: HTTP 401", &Destination::Paste, false)
    );
    assert_eq!(event(&lines, "error")["kept"], kept[0].id.as_str());
}

/// Picks the agent in the window of process 4242.
#[derive(Default)]
struct FakeRecipient {
    focus: Option<u32>,
    refuse: bool,
    busy: bool,
    unconfirmed: bool,
    submitted: Vec<String>,
}

impl Recipient for FakeRecipient {
    fn focused(&mut self, pid: u32) {
        self.focus = Some(pid);
    }

    fn picked(&mut self) -> Option<Result<String, String>> {
        self.pick().transpose()
    }

    fn pick(&mut self) -> Result<Option<String>, String> {
        match self.focus {
            Some(4242) if self.refuse => Err("Master is not running".into()),
            Some(4242) => Ok(Some("Master".into())),
            _ => Ok(None),
        }
    }

    fn submit(&mut self, text: &str) -> Result<Taken> {
        self.submitted.push(text.into());
        if self.unconfirmed {
            return Err(vendetta_protocol::Uncertain("timed out".into()).into());
        }
        Ok(if self.busy { Taken::Queued } else { Taken::Now })
    }

    fn destination(&mut self) -> Destination {
        Destination::Master
    }
}

#[test]
fn a_picked_agent_gets_the_transcript_as_a_prompt_and_the_clipboard_a_copy() {
    let (_root, store) = store();
    let mut recipient = FakeRecipient::default();
    let (ended, lines) = run_to(
        &store,
        &mut recipient,
        answer,
        QUICK,
        None,
        vec![(Duration::from_millis(100), Control::Toggle)],
    );
    assert_eq!(ended.unwrap(), Ended::Submitted);
    assert_eq!(recipient.submitted, ["hello there"]);
    assert!(
        lines
            .iter()
            .any(|line| line["event"]["message"] == "Press the shortcut again to send to Master")
    );
    assert_eq!(delivered(&lines)["intent"], "clipboard_only");
    let completed = event(&lines, "completed");
    assert_eq!(completed["title"], "Sent");
    assert_eq!(
        completed["message"],
        "Sent the transcript to Master and copied it"
    );
    // Where it goes shows until the agent has it; the copy goes beside it.
    assert_eq!(
        phases(&lines)[1..],
        [
            "transcribing",
            "release_keyboard",
            "sending",
            "deliver",
            "completed",
            "finished"
        ]
    );
    assert_eq!(event(&lines, "sending")["agent"], "Master");
    assert!(store.list().unwrap().is_empty());

    // A working agent reads it once its current step ends, and says so.
    let mut busy = FakeRecipient {
        busy: true,
        ..FakeRecipient::default()
    };
    let (ended, lines) = run_to(
        &store,
        &mut busy,
        answer,
        QUICK,
        None,
        vec![(Duration::from_millis(100), Control::Toggle)],
    );
    assert_eq!(ended.unwrap(), Ended::Submitted);
    let completed = event(&lines, "completed");
    assert_eq!(completed["title"], "Sent");
    assert_eq!(
        completed["message"],
        "Sent the transcript to Master and copied it; it is working and reads it after its current step"
    );
}

#[test]
fn an_agent_that_cannot_take_it_keeps_the_recording_for_it() {
    let (_root, store) = store();
    let mut refusing = FakeRecipient {
        refuse: true,
        ..FakeRecipient::default()
    };
    let (ended, lines) = run_to(
        &store,
        &mut refusing,
        answer,
        QUICK,
        None,
        vec![(Duration::from_millis(100), Control::Toggle)],
    );
    assert_eq!(
        ended.unwrap(),
        Ended::Failed(
            "Master is not running; it is on the clipboard; kept the recording to send again"
                .into()
        )
    );
    assert!(refusing.submitted.is_empty());
    assert_eq!(
        phases(&lines),
        [
            "listening",
            "transcribing",
            "release_keyboard",
            "deliver",
            "error",
            "finished"
        ]
    );
    let kept = store.list().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        (&kept[0].destination, kept[0].uncertain),
        (&Destination::Master, false)
    );
    // Its text is kept with it, so sending it again needs no transcription.
    let mut agent = FakeRecipient::default();
    agent.focused(4242);
    let transcriber = Numbered::new("again", usize::MAX);
    let (ended, _) = replay(&store, &mut agent, answer, transcriber.clone(), vec![]);
    assert_eq!(ended.unwrap(), Ended::Submitted);
    assert_eq!(agent.submitted, ["hello there"]);
    assert_eq!(transcriber.calls(), 0);
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn an_unconfirmed_submission_is_kept_as_possibly_arrived() {
    let (_root, store) = store();
    let mut unconfirmed = FakeRecipient {
        unconfirmed: true,
        ..FakeRecipient::default()
    };
    let (ended, _) = run_to(
        &store,
        &mut unconfirmed,
        answer,
        QUICK,
        None,
        vec![(Duration::from_millis(100), Control::Toggle)],
    );
    assert_eq!(
        ended.unwrap(),
        Ended::Failed(
            "The worker did not confirm that Master got the transcript, so it may have \
                 arrived; it is on the clipboard; kept the recording to send again"
                .into()
        )
    );
    assert!(store.list().unwrap()[0].uncertain);
}

#[test]
fn a_replay_transcribes_only_what_was_not_and_sends_it_where_it_was_meant() {
    let (_root, store) = store();
    let mut recipient = FakeRecipient::default();
    let (ended, _, segments) = run_for_segments(
        &mut recipient,
        Numbered::new("part", 1),
        Duration::from_millis(80),
        &store,
        3,
    );
    assert!(matches!(ended.unwrap(), Ended::Failed(_)));
    assert!(recipient.submitted.is_empty());
    let recorded = segments + 1;

    // A replay that fails again keeps what it transcribed.
    let again = Numbered::new("again", 1);
    let (ended, lines) = replay(&store, &mut recipient, answer, again.clone(), vec![]);
    assert_eq!(
        ended.unwrap(),
        Ended::Failed("Transcription failed: HTTP 500; kept the recording to send again".into())
    );
    assert_eq!(again.calls(), 2);
    assert_eq!(phases(&lines), ["transcribing", "error", "finished"]);
    assert!(recipient.submitted.is_empty());

    // The next transcribes only the rest, and the agent gets all of it.
    let rest = Numbered::new("rest", usize::MAX);
    let (ended, lines) = replay(&store, &mut recipient, answer, rest.clone(), vec![]);
    assert_eq!(ended.unwrap(), Ended::Submitted);
    assert_eq!(rest.calls(), recorded - 2);
    let mut expected = vec!["part 1".to_owned(), "again 1".to_owned()];
    expected.extend((1..=recorded - 2).map(|n| format!("rest {n}")));
    assert_eq!(recipient.submitted, [expected.join(" ")]);
    // Nothing listens or takes the keyboard; the clipboard gets a copy.
    assert_eq!(
        phases(&lines),
        [
            "transcribing",
            "sending",
            "deliver",
            "completed",
            "finished"
        ]
    );
    assert_eq!(delivered(&lines)["intent"], "clipboard_only");
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn a_pasted_recording_replays_to_the_clipboard_and_a_canceled_replay_stays_kept() {
    let (_root, store) = store();
    let failing = FakeTranscriber {
        text: Err("offline"),
        delay: Duration::ZERO,
    };
    let (ended, _) = run_to(
        &store,
        &mut Paste,
        answer,
        failing,
        None,
        vec![(Duration::ZERO, Control::Stop)],
    );
    assert!(matches!(ended.unwrap(), Ended::Failed(_)));
    let slow = Arc::new(FakeTranscriber {
        text: Ok("never shown"),
        delay: Duration::from_secs(5),
    });
    let (ended, lines) = replay(
        &store,
        &mut Paste,
        answer,
        slow,
        vec![(Duration::from_millis(100), Control::Cancel)],
    );
    assert_eq!(
        ended.unwrap(),
        Ended::Failed("Replay canceled; kept the recording to send again".into())
    );
    assert!(event(&lines, "error")["kept"].is_string());
    assert_eq!(store.list().unwrap()[0].failure, "Replay canceled");

    fn copy(request: &Request) -> Option<Message> {
        Some(Message::Response {
            id: 0,
            ok: true,
            outcome: matches!(request, Request::Deliver { .. }).then_some(Outcome::Copied),
            error: None,
        })
    }
    let (ended, lines) = replay(&store, &mut Paste, copy, Arc::new(QUICK), vec![]);
    assert_eq!(ended.unwrap(), Ended::Delivered(Outcome::Copied));
    let deliver = delivered(&lines);
    assert_eq!(
        (&deliver["transcript"], &deliver["intent"]),
        (&"hello there".into(), &"clipboard_only".into())
    );
    assert_eq!(
        event(&lines, "completed")["message"],
        "Transcript copied to the clipboard"
    );
    assert!(store.list().unwrap().is_empty());
}

#[test]
fn nothing_heard_is_said_and_neither_sent_nor_copied() {
    let (_root, store) = store();
    let mut recipient = FakeRecipient::default();
    let quiet = FakeTranscriber {
        text: Ok("  "),
        delay: Duration::ZERO,
    };
    let (ended, lines) = run_to(
        &store,
        &mut recipient,
        answer,
        quiet,
        None,
        vec![(Duration::from_millis(100), Control::Toggle)],
    );
    assert!(matches!(
        ended.unwrap(),
        Ended::Failed(message) if message.starts_with("Nothing was heard; speak closer to the microphone")
    ));
    assert!(recipient.submitted.is_empty());
    assert!(
        !lines
            .iter()
            .any(|line| line["request"]["kind"] == "deliver")
    );
}

#[test]
fn a_closed_frontend_ends_the_session_and_keeps_the_recording() {
    fn closed(_: &Request) -> Option<Message> {
        Some(Message::Closed)
    }
    let (ended, lines, kept) = run(closed, QUICK, None, vec![(Duration::ZERO, Control::Stop)]);
    assert!(ended.is_err());
    assert!(
        !lines
            .iter()
            .any(|line| line["request"]["kind"] == "deliver")
    );
    // A display beside the frontend still hears the ending.
    assert_eq!(kept.len(), 1);
    let error = event(&lines, "error");
    assert_eq!(error["kept"], kept[0].id.as_str());
    assert_eq!(
        error["message"],
        "The dictation frontend closed during a request; kept the recording to send again"
    );
    // Frontend lines decode as the protocol's inputs.
    let _: Input = serde_json::from_str(r#"{"type":"control","control":"stop"}"#).unwrap();
}
