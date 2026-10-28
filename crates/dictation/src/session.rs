//! One dictation: record until stopped, take back the frontend's keyboard,
//! transcribe, and submit the text to the picked agent or have the frontend
//! paste it. A long recording is transcribed in segments, cut at pauses,
//! while it goes on. Controls arrive from the trigger and the frontend alike, at any
//! point, including while the microphone is still opening.
use crate::{
    Recording,
    frontend::{Control, Event, Intent, Outcome, Output, Request},
    recorder::Recorder,
};
use anyhow::{Result, anyhow, bail};
use muxscope_transcription::{Audio, Transcriber};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

/// How often a listening frontend hears the time and level.
const TICK: Duration = Duration::from_millis(33);
/// Past this, the keyboard is still the overlay's: the transcript only goes
/// onto the clipboard.
const RELEASE: Duration = Duration::from_millis(500);
/// Copying and pasting run desktop tools with their own short deadlines.
const DELIVER: Duration = Duration::from_secs(15);
/// An input level below this is a pause, where a segment can end.
const QUIET: u16 = 60;

/// What reaches a running session.
pub enum Message {
    Control(Control),
    Response {
        id: u64,
        ok: bool,
        outcome: Option<Outcome>,
        error: Option<String>,
    },
    /// The process of the window that had focus as recording began.
    Focus(u32),
    /// The frontend's side of the conversation ended.
    Closed,
}

/// Where a transcript goes instead of being pasted: an agent, picked as the
/// recording starts and given the transcript as a prompt.
pub trait Recipient {
    /// The process of the window that had focus as recording began.
    fn focused(&mut self, pid: u32);
    /// The agent picked so far, or why the wanted one cannot have the
    /// transcript, without waiting.
    fn picked(&mut self) -> Option<Result<String, String>>;
    /// The agent to submit to, once a pick in progress ends: `None` pastes
    /// instead, and an error means the wanted agent cannot have it.
    fn pick(&mut self) -> Result<Option<String>, String>;
    fn submit(&mut self, text: &str) -> Result<Taken>;
}

/// How the agent took a transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    /// It was free, so it has the prompt now.
    Now,
    /// It was working, so it reads the prompt once its current step ends.
    Queued,
}

/// Always paste.
pub struct Paste;

impl Recipient for Paste {
    fn focused(&mut self, _pid: u32) {}

    fn picked(&mut self) -> Option<Result<String, String>> {
        None
    }

    fn pick(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn submit(&mut self, _text: &str) -> Result<Taken> {
        bail!("This dictation pastes; it has no agent")
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Idle,
    Listening,
    Transcribing,
    /// The transcript is on its way to an agent.
    Sending,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    pub recording_ms: u64,
    pub input_level: u16,
}

/// How a session ended. Every ending has already been shown to the frontend.
#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    Delivered(Outcome),
    /// The picked agent accepted the transcript as a prompt.
    Submitted,
    Canceled,
    Failed(String),
}

pub struct Session<'a> {
    pub recording: &'a Recording,
    pub recorder: &'a mut dyn Recorder,
    pub transcriber: Arc<dyn Transcriber>,
    pub recipient: &'a mut dyn Recipient,
    /// Writes one line to the frontend.
    pub output: &'a mut dyn FnMut(Output) -> Result<()>,
    pub inputs: &'a Receiver<Message>,
    pub status: &'a Mutex<Status>,
}

enum Reply {
    Answer {
        ok: bool,
        outcome: Option<Outcome>,
        error: Option<String>,
    },
    TimedOut,
    Canceled,
}

impl Session<'_> {
    /// Run to the end. An error means the frontend went away mid-session.
    pub fn run(mut self) -> Result<Ended> {
        let result = self.record();
        self.recorder.cancel();
        *self.status.lock().unwrap() = Status::default();
        result
    }

    fn record(&mut self) -> Result<Ended> {
        if let Err(error) = self.recorder.start() {
            return self.fail(format!("{error:#}"));
        }
        let started = Instant::now();
        let limit = Duration::from_secs(self.recording.max_seconds);
        let mut segments = Segments::start(self.transcriber.clone())?;
        let mut segment_started = started;
        loop {
            let elapsed = started.elapsed();
            let status = Status {
                phase: Phase::Listening,
                recording_ms: millis(elapsed),
                input_level: self.recorder.level(),
            };
            let message = self.recipient.picked().map(|picked| match picked {
                Ok(agent) => format!("Press the shortcut again to send to {agent}"),
                Err(error) => format!("{error}; the transcript will stay on the clipboard"),
            });
            self.emit(Event::Listening {
                recording_ms: status.recording_ms,
                input_level: status.input_level,
                message,
            })?;
            *self.status.lock().unwrap() = status;
            if elapsed >= limit {
                break;
            }
            // Each transcription stays within the services' limits: past three
            // quarters of a segment it ends at a pause, else at its limit.
            let held = segment_started.elapsed();
            let most = self.recorder.segment_limit();
            if held >= most || held >= most * 3 / 4 && self.recorder.level() < QUIET {
                match self.recorder.segment() {
                    Ok(Some(wav)) => segments.push(wav),
                    Ok(None) => {}
                    Err(error) => return self.fail(format!("{error:#}")),
                }
                segment_started = Instant::now();
            }
            if let Err(error) = segments.collect() {
                return self.fail(format!("Transcription failed: {error:#}"));
            }
            match self.inputs.recv_timeout(TICK.min(limit - elapsed)) {
                Ok(Message::Control(Control::Stop | Control::Toggle)) => break,
                Ok(Message::Control(Control::Cancel)) => return self.canceled(),
                Ok(Message::Focus(pid)) => self.recipient.focused(pid),
                Ok(Message::Control(Control::Start) | Message::Response { .. })
                | Err(RecvTimeoutError::Timeout) => {}
                Ok(Message::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    bail!("The dictation frontend closed while listening")
                }
            }
        }
        match self.recorder.stop() {
            Ok(Some(wav)) => segments.push(wav),
            Ok(None) => {}
            Err(error) => return self.fail(format!("{error:#}")),
        }
        if segments.pushed == 0 {
            return self.fail("No microphone signal was detected".into());
        }
        *self.status.lock().unwrap() = Status {
            phase: Phase::Transcribing,
            ..Status::default()
        };
        self.emit(Event::Transcribing)?;
        // Transcription goes on; the keyboard decides only where the text goes.
        let intent = match self.request(Request::ReleaseKeyboard, RELEASE, true) {
            Ok(Reply::Answer { ok: true, .. }) => Intent::CapturedTarget,
            Ok(Reply::Answer { .. } | Reply::TimedOut) => Intent::ClipboardOnly,
            Ok(Reply::Canceled) => return self.canceled(),
            Err(error) => return Err(error),
        };
        let text = loop {
            match segments.wait(TICK) {
                Ok(Some(text)) => break Ok(text),
                Ok(None) => match self.inputs.try_recv() {
                    Ok(Message::Control(Control::Cancel)) => return self.canceled(),
                    Ok(Message::Closed) => {
                        bail!("The dictation frontend closed while transcribing");
                    }
                    Ok(Message::Focus(pid)) => self.recipient.focused(pid),
                    _ => {}
                },
                Err(error) => break Err(error),
            }
        };
        let text = match text {
            Ok(text) => text,
            Err(error) => return self.fail(format!("Transcription failed: {error:#}")),
        };
        // Too quiet to make out: nothing to send, paste, or copy.
        if text.trim().is_empty() {
            return self.fail("Nothing was heard; speak closer to the microphone".into());
        }
        // The text exists now; a late cancel cannot take it back from the clipboard.
        match self.recipient.pick() {
            Ok(None) => {}
            Ok(Some(agent)) => return self.submit(Ok(agent), text),
            Err(error) => return self.submit(Err(error), text),
        }
        let request = Request::Deliver {
            transcript: text,
            intent,
        };
        match self.request(request, DELIVER, false)? {
            Reply::Answer {
                ok: true,
                outcome: Some(outcome),
                ..
            } => {
                let (title, message) = completed(outcome, intent);
                self.emit(Event::Completed {
                    title: title.into(),
                    message: message.into(),
                })?;
                self.finish(true)?;
                Ok(Ended::Delivered(outcome))
            }
            Reply::Answer { error, .. } => {
                self.fail(error.unwrap_or_else(|| "The transcript could not be delivered".into()))
            }
            Reply::TimedOut | Reply::Canceled => {
                self.fail("The transcript was not delivered in time".into())
            }
        }
    }

    /// Copy the transcript, then submit it to `agent`, showing where it goes
    /// until the agent has it.
    fn submit(&mut self, agent: Result<String, String>, text: String) -> Result<Ended> {
        if let Ok(agent) = &agent {
            *self.status.lock().unwrap() = Status {
                phase: Phase::Sending,
                ..Status::default()
            };
            self.emit(Event::Sending {
                agent: agent.clone(),
            })?;
        }
        let copy = Request::Deliver {
            transcript: text.clone(),
            intent: Intent::ClipboardOnly,
        };
        let copied = matches!(
            self.request(copy, DELIVER, false)?,
            Reply::Answer { ok: true, .. }
        );
        let sent = agent.and_then(|agent| {
            self.recipient
                .submit(&text)
                .map(|taken| (agent.clone(), taken))
                .map_err(|error| format!("{agent} did not get the transcript: {error:#}"))
        });
        match sent {
            Ok((agent, taken)) => {
                let copied = if copied { " and copied it" } else { "" };
                let (title, message) = match taken {
                    Taken::Now => ("Sent", format!("Sent the transcript to {agent}{copied}")),
                    Taken::Queued => (
                        "Queued",
                        format!(
                            "Queued the transcript for {agent}{copied}; \
                             it reads it once its current step ends"
                        ),
                    ),
                };
                self.emit(Event::Completed {
                    title: title.into(),
                    message,
                })?;
                self.finish(true)?;
                Ok(Ended::Submitted)
            }
            Err(error) if copied => self.fail(format!("{error}; it is on the clipboard")),
            Err(error) => self.fail(error),
        }
    }

    /// Send `request` and wait for its answer, a cancel when `cancellable`,
    /// or the deadline.
    fn request(&mut self, request: Request, timeout: Duration, cancellable: bool) -> Result<Reply> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        (self.output)(Output::Request { id, request })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.inputs.recv_timeout(left) {
                Ok(Message::Response {
                    id: answered,
                    ok,
                    outcome,
                    error,
                }) if answered == id => return Ok(Reply::Answer { ok, outcome, error }),
                Ok(Message::Control(Control::Cancel)) if cancellable => return Ok(Reply::Canceled),
                Ok(Message::Focus(pid)) => self.recipient.focused(pid),
                Ok(Message::Control(_) | Message::Response { .. }) => {}
                Err(RecvTimeoutError::Timeout) => return Ok(Reply::TimedOut),
                Ok(Message::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!("The dictation frontend closed during a request"));
                }
            }
        }
    }

    fn emit(&mut self, event: Event) -> Result<()> {
        (self.output)(Output::Event { event })
    }

    fn finish(&mut self, ok: bool) -> Result<()> {
        (self.output)(Output::Finished { ok })
    }

    fn canceled(&mut self) -> Result<Ended> {
        self.recorder.cancel();
        self.emit(Event::Canceled)?;
        self.finish(true)?;
        Ok(Ended::Canceled)
    }

    fn fail(&mut self, message: String) -> Result<Ended> {
        self.recorder.cancel();
        self.emit(Event::Error {
            message: message.clone(),
        })?;
        self.finish(false)?;
        Ok(Ended::Failed(message))
    }
}

/// A recording's segments, transcribed one after another on a thread of
/// their own while the recording goes on. Dropping them stops the work.
struct Segments {
    queue: Option<mpsc::Sender<Vec<u8>>>,
    results: Receiver<Result<String>>,
    stop: Arc<AtomicBool>,
    pushed: usize,
    texts: Vec<String>,
}

impl Segments {
    fn start(transcriber: Arc<dyn Transcriber>) -> Result<Self> {
        let (queue, segments) = mpsc::channel::<Vec<u8>>();
        let (done, results) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        {
            let stop = stop.clone();
            thread::Builder::new()
                .name("dictation-transcription".into())
                .spawn(move || {
                    for wav in segments {
                        let text = Audio::from_bytes(wav)
                            .and_then(|audio| transcriber.transcribe(audio, &stop));
                        let failed = text.is_err();
                        if done.send(text).is_err() || failed {
                            return;
                        }
                    }
                })?;
        }
        Ok(Self {
            queue: Some(queue),
            results,
            stop,
            pushed: 0,
            texts: Vec::new(),
        })
    }

    fn push(&mut self, wav: Vec<u8>) {
        if let Some(queue) = &self.queue
            && queue.send(wav).is_ok()
        {
            self.pushed += 1;
        }
    }

    /// Keep the texts done so far; the first failure ends the recording.
    fn collect(&mut self) -> Result<()> {
        while let Ok(text) = self.results.try_recv() {
            self.texts.push(text?);
        }
        Ok(())
    }

    /// No more segments come: the whole text once every segment is done,
    /// `None` while some still are.
    fn wait(&mut self, timeout: Duration) -> Result<Option<String>> {
        self.queue = None;
        if self.texts.len() < self.pushed {
            match self.results.recv_timeout(timeout) {
                Ok(text) => self.texts.push(text?),
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("The transcription stopped unexpectedly")
                }
            }
        }
        if self.texts.len() < self.pushed {
            return Ok(None);
        }
        Ok(Some(
            self.texts
                .iter()
                .map(|text| text.trim())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        ))
    }
}

impl Drop for Segments {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis().try_into().unwrap_or(u64::MAX)
}

fn completed(outcome: Outcome, intent: Intent) -> (&'static str, &'static str) {
    match outcome {
        Outcome::Pasted => ("Pasted", "Transcript pasted in the captured window"),
        Outcome::Copied if intent == Intent::ClipboardOnly => (
            "Copied",
            "The overlay kept the keyboard, so the transcript stayed on the clipboard",
        ),
        Outcome::Copied => ("Copied", "Transcript copied to the clipboard"),
        Outcome::FocusChanged => (
            "Copied",
            "Focus changed, so the transcript stayed on the clipboard",
        ),
        Outcome::Multiline => (
            "Copied",
            "Multiline transcript copied; automatic paste is disabled",
        ),
        Outcome::Blocked => (
            "Copied",
            "Protected application; the transcript stayed on the clipboard",
        ),
        Outcome::TargetUnavailable => (
            "Copied",
            "The captured window was unavailable; the transcript stayed on the clipboard",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::Input;
    use std::sync::mpsc::Sender;

    struct FakeRecorder {
        started: bool,
        fail_stop: Option<&'static str>,
        segment_limit: Duration,
        segments: usize,
    }

    impl Recorder for FakeRecorder {
        fn start(&mut self) -> Result<String> {
            self.started = true;
            Ok("fake".into())
        }
        fn segment(&mut self) -> Result<Option<Vec<u8>>> {
            self.segments += 1;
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
                thread::sleep(Duration::from_millis(5));
            }
            self.text.map(str::to_owned).map_err(|error| anyhow!(error))
        }
    }

    /// A frontend that answers requests as `respond` says and records lines.
    struct Frontend {
        lines: Vec<serde_json::Value>,
        messages: Sender<Message>,
        respond: fn(&Request) -> Option<Message>,
    }

    fn run(
        respond: fn(&Request) -> Option<Message>,
        transcriber: FakeTranscriber,
        fail_stop: Option<&'static str>,
        controls: Vec<(Duration, Control)>,
    ) -> (Result<Ended>, Vec<serde_json::Value>) {
        run_to(&mut Paste, respond, transcriber, fail_stop, controls)
    }

    fn run_to(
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
        );
        (ended, lines)
    }

    /// A session whose recorder cuts a segment every `segment_limit`; also
    /// how many segments it cut.
    fn run_with(
        recipient: &mut dyn Recipient,
        respond: fn(&Request) -> Option<Message>,
        transcriber: Arc<dyn Transcriber>,
        segment_limit: Duration,
        fail_stop: Option<&'static str>,
        controls: Vec<(Duration, Control)>,
    ) -> (Result<Ended>, Vec<serde_json::Value>, usize) {
        let (messages, inputs) = mpsc::channel();
        // A frontend reports focus as it starts.
        messages.send(Message::Focus(4242)).unwrap();
        for (after, control) in controls {
            let messages = messages.clone();
            thread::spawn(move || {
                thread::sleep(after);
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
        let recording = Recording::default();
        let mut recorder = FakeRecorder {
            started: false,
            fail_stop,
            segment_limit,
            segments: 0,
        };
        let ended = Session {
            recording: &recording,
            recorder: &mut recorder,
            transcriber,
            recipient,
            output: &mut output,
            inputs: &inputs,
            status: &status,
        }
        .run();
        assert_eq!(*status.lock().unwrap(), Status::default());
        assert!(!recorder.started);
        (ended, frontend.lines, recorder.segments)
    }

    /// Each call's text says which segment it was.
    struct Numbered(std::sync::atomic::AtomicUsize);

    impl Transcriber for Numbered {
        fn transcribe(&self, _audio: Audio, _stop: &AtomicBool) -> Result<String> {
            Ok(format!(
                " part {} ",
                self.0.fetch_add(1, Ordering::SeqCst) + 1
            ))
        }
    }

    #[test]
    fn a_long_recording_goes_in_segments_joined_in_order() {
        let (ended, lines, segments) = run_with(
            &mut Paste,
            answer,
            Arc::new(Numbered(0.into())),
            Duration::from_millis(120),
            None,
            vec![(Duration::from_millis(600), Control::Toggle)],
        );
        assert_eq!(ended.unwrap(), Ended::Delivered(Outcome::Pasted));
        assert!(segments >= 2, "{segments} segments");
        let deliver = lines
            .iter()
            .find(|line| line["request"]["kind"] == "deliver")
            .unwrap();
        // The rest of the recording, at its stop, is the last part.
        let expected: Vec<_> = (1..=segments + 1).map(|n| format!("part {n}")).collect();
        assert_eq!(deliver["request"]["transcript"], expected.join(" "));
    }

    #[test]
    fn a_failed_segment_ends_the_recording_at_once() {
        let started = Instant::now();
        let (ended, _, _) = run_with(
            &mut Paste,
            answer,
            Arc::new(FakeTranscriber {
                text: Err("offline"),
                delay: Duration::ZERO,
            }),
            Duration::from_millis(50),
            None,
            vec![(Duration::from_secs(10), Control::Toggle)],
        );
        assert_eq!(
            ended.unwrap(),
            Ended::Failed("Transcription failed: offline".into())
        );
        assert!(started.elapsed() < Duration::from_secs(5));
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

    const QUICK: FakeTranscriber = FakeTranscriber {
        text: Ok("hello there"),
        delay: Duration::ZERO,
    };

    #[test]
    fn a_stopped_recording_is_transcribed_and_pasted_into_the_captured_window() {
        let (ended, lines) = run(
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
        let deliver = lines
            .iter()
            .find(|line| line["request"]["kind"] == "deliver")
            .unwrap();
        assert_eq!(deliver["request"]["transcript"], "hello there");
        assert_eq!(deliver["request"]["intent"], "captured_target");
        assert_eq!(lines.last().unwrap()["ok"], true);
    }

    #[test]
    fn a_stop_during_startup_is_kept_and_a_cancel_discards_the_recording() {
        let (ended, _) = run(answer, QUICK, None, vec![(Duration::ZERO, Control::Stop)]);
        assert_eq!(ended.unwrap(), Ended::Delivered(Outcome::Pasted));
        let (ended, lines) = run(
            answer,
            QUICK,
            None,
            vec![(Duration::from_millis(50), Control::Cancel)],
        );
        assert_eq!(ended.unwrap(), Ended::Canceled);
        assert_eq!(phases(&lines), ["listening", "canceled", "finished"]);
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
        let (ended, lines) = run(silent, QUICK, None, vec![(Duration::ZERO, Control::Stop)]);
        assert_eq!(ended.unwrap(), Ended::Delivered(Outcome::Copied));
        let deliver = lines
            .iter()
            .find(|line| line["request"]["kind"] == "deliver")
            .unwrap();
        assert_eq!(deliver["request"]["intent"], "clipboard_only");
        let slow = FakeTranscriber {
            text: Ok("never shown"),
            delay: Duration::from_secs(5),
        };
        let started = Instant::now();
        let (ended, lines) = run(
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
    }

    #[test]
    fn failures_are_shown_and_end_the_session() {
        let (ended, lines) = run(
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
        let failing = FakeTranscriber {
            text: Err("HTTP 401"),
            delay: Duration::ZERO,
        };
        let (ended, _) = run(answer, failing, None, vec![(Duration::ZERO, Control::Stop)]);
        assert_eq!(
            ended.unwrap(),
            Ended::Failed("Transcription failed: HTTP 401".into())
        );
    }

    /// Picks the agent in the window of process 4242.
    #[derive(Default)]
    struct FakeRecipient {
        focus: Option<u32>,
        refuse: bool,
        busy: bool,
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
            Ok(if self.busy { Taken::Queued } else { Taken::Now })
        }
    }

    #[test]
    fn a_picked_agent_gets_the_transcript_as_a_prompt_and_the_clipboard_a_copy() {
        let mut recipient = FakeRecipient::default();
        let (ended, lines) = run_to(
            &mut recipient,
            answer,
            QUICK,
            None,
            vec![(Duration::from_millis(100), Control::Toggle)],
        );
        assert_eq!(ended.unwrap(), Ended::Submitted);
        assert_eq!(recipient.submitted, ["hello there"]);
        assert!(
            lines.iter().any(
                |line| line["event"]["message"] == "Press the shortcut again to send to Master"
            )
        );
        let deliver = lines
            .iter()
            .find(|line| line["request"]["kind"] == "deliver")
            .unwrap();
        assert_eq!(deliver["request"]["intent"], "clipboard_only");
        let completed = lines
            .iter()
            .find(|line| line["event"]["phase"] == "completed")
            .unwrap();
        assert_eq!(completed["event"]["title"], "Sent");
        assert_eq!(
            completed["event"]["message"],
            "Sent the transcript to Master and copied it"
        );
        // Where it goes shows until the agent has it.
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
        let sending = lines
            .iter()
            .find(|line| line["event"]["phase"] == "sending")
            .unwrap();
        assert_eq!(sending["event"]["agent"], "Master");

        // A working agent reads it once its current step ends, and says so.
        let mut busy = FakeRecipient {
            busy: true,
            ..FakeRecipient::default()
        };
        let (ended, lines) = run_to(
            &mut busy,
            answer,
            QUICK,
            None,
            vec![(Duration::from_millis(100), Control::Toggle)],
        );
        assert_eq!(ended.unwrap(), Ended::Submitted);
        let completed = lines
            .iter()
            .find(|line| line["event"]["phase"] == "completed")
            .unwrap();
        assert_eq!(completed["event"]["title"], "Queued");
        assert_eq!(
            completed["event"]["message"],
            "Queued the transcript for Master and copied it; it reads it once its current step ends"
        );

        let mut refusing = FakeRecipient {
            refuse: true,
            ..FakeRecipient::default()
        };
        let (ended, lines) = run_to(
            &mut refusing,
            answer,
            QUICK,
            None,
            vec![(Duration::from_millis(100), Control::Toggle)],
        );
        assert_eq!(
            ended.unwrap(),
            Ended::Failed("Master is not running; it is on the clipboard".into())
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
    }

    #[test]
    fn nothing_heard_is_said_and_neither_sent_nor_copied() {
        let mut recipient = FakeRecipient::default();
        let quiet = FakeTranscriber {
            text: Ok("  "),
            delay: Duration::ZERO,
        };
        let (ended, lines) = run_to(
            &mut recipient,
            answer,
            quiet,
            None,
            vec![(Duration::from_millis(100), Control::Toggle)],
        );
        assert_eq!(
            ended.unwrap(),
            Ended::Failed("Nothing was heard; speak closer to the microphone".into())
        );
        assert!(recipient.submitted.is_empty());
        assert!(
            !lines
                .iter()
                .any(|line| line["request"]["kind"] == "deliver")
        );
    }

    #[test]
    fn a_closed_frontend_ends_the_session_without_delivery() {
        fn closed(_: &Request) -> Option<Message> {
            Some(Message::Closed)
        }
        let (ended, lines) = run(closed, QUICK, None, vec![(Duration::ZERO, Control::Stop)]);
        assert!(ended.is_err());
        assert!(
            !lines
                .iter()
                .any(|line| line["request"]["kind"] == "deliver")
        );
        // Frontend lines decode as the protocol's inputs.
        let _: Input = serde_json::from_str(r#"{"type":"control","control":"stop"}"#).unwrap();
    }
}
