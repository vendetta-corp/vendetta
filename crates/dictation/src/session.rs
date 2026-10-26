//! One dictation: record until stopped, take back the frontend's keyboard,
//! transcribe, and have the frontend deliver the text. Controls arrive from
//! the trigger and the frontend alike, at any point, including while the
//! microphone is still opening.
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

/// What reaches a running session.
pub enum Message {
    Control(Control),
    Response {
        id: u64,
        ok: bool,
        outcome: Option<Outcome>,
        error: Option<String>,
    },
    /// The frontend's side of the conversation ended.
    Closed,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Idle,
    Listening,
    Transcribing,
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
    Canceled,
    Failed(String),
}

pub struct Session<'a> {
    pub recording: &'a Recording,
    pub recorder: &'a mut dyn Recorder,
    pub transcriber: Arc<dyn Transcriber>,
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
        loop {
            let elapsed = started.elapsed();
            let status = Status {
                phase: Phase::Listening,
                recording_ms: millis(elapsed),
                input_level: self.recorder.level(),
            };
            self.emit(Event::Listening {
                recording_ms: status.recording_ms,
                input_level: status.input_level,
                message: None,
            })?;
            *self.status.lock().unwrap() = status;
            if elapsed >= limit {
                break;
            }
            match self.inputs.recv_timeout(TICK.min(limit - elapsed)) {
                Ok(Message::Control(Control::Stop | Control::Toggle)) => break,
                Ok(Message::Control(Control::Cancel)) => return self.canceled(),
                Ok(Message::Control(Control::Start) | Message::Response { .. })
                | Err(RecvTimeoutError::Timeout) => {}
                Ok(Message::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    bail!("The dictation frontend closed while listening")
                }
            }
        }
        let wav = match self.recorder.stop() {
            Ok(wav) => wav,
            Err(error) => return self.fail(format!("{error:#}")),
        };
        *self.status.lock().unwrap() = Status {
            phase: Phase::Transcribing,
            ..Status::default()
        };
        self.emit(Event::Transcribing)?;
        // Transcription starts at once; the keyboard decides only where the text goes.
        let stop = Arc::new(AtomicBool::new(false));
        let (done, transcript) = mpsc::channel();
        {
            let (transcriber, stop) = (self.transcriber.clone(), stop.clone());
            thread::Builder::new()
                .name("dictation-transcription".into())
                .spawn(move || {
                    let text = Audio::from_bytes(wav)
                        .and_then(|audio| transcriber.transcribe(audio, &stop));
                    let _ = done.send(text);
                })?;
        }
        let intent = match self.request(Request::ReleaseKeyboard, RELEASE, true) {
            Ok(Reply::Answer { ok: true, .. }) => Intent::CapturedTarget,
            Ok(Reply::Answer { .. } | Reply::TimedOut) => Intent::ClipboardOnly,
            Ok(Reply::Canceled) => {
                stop.store(true, Ordering::Release);
                return self.canceled();
            }
            Err(error) => {
                stop.store(true, Ordering::Release);
                return Err(error);
            }
        };
        let text = loop {
            match transcript.recv_timeout(TICK) {
                Ok(text) => break text,
                Err(RecvTimeoutError::Timeout) => match self.inputs.try_recv() {
                    Ok(Message::Control(Control::Cancel)) => {
                        stop.store(true, Ordering::Release);
                        return self.canceled();
                    }
                    Ok(Message::Closed) => {
                        stop.store(true, Ordering::Release);
                        bail!("The dictation frontend closed while transcribing");
                    }
                    _ => {}
                },
                Err(RecvTimeoutError::Disconnected) => {
                    return self.fail("The transcription stopped unexpectedly".into());
                }
            }
        };
        let text = match text {
            Ok(text) => text,
            Err(error) => return self.fail(format!("Transcription failed: {error:#}")),
        };
        // The text exists now; a late cancel cannot take it back from the clipboard.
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
    }

    impl Recorder for FakeRecorder {
        fn start(&mut self) -> Result<String> {
            self.started = true;
            Ok("fake".into())
        }
        fn stop(&mut self) -> Result<Vec<u8>> {
            self.started = false;
            match self.fail_stop {
                Some(error) => Err(anyhow!(error)),
                None => crate::recorder::wav(&[1_000; 2_400], 24_000),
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
        let (messages, inputs) = mpsc::channel();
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
        let mut output = |line: Output| -> Result<()> {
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
        };
        let status = Mutex::new(Status::default());
        let ended = Session {
            recording: &recording,
            recorder: &mut recorder,
            transcriber: Arc::new(transcriber),
            output: &mut output,
            inputs: &inputs,
            status: &status,
        }
        .run();
        assert_eq!(*status.lock().unwrap(), Status::default());
        assert!(!recorder.started);
        (ended, frontend.lines)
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
