//! One dictation: record until stopped, take back the frontend's keyboard,
//! transcribe, and submit the text to the picked agent or have the frontend
//! paste it. A long recording is transcribed in segments, cut at pauses,
//! while it goes on. Controls arrive from the trigger and the frontend alike, at any
//! point, including while the microphone is still opening.
//!
//! Each segment's audio is kept in the [`Store`] as it is cut, until the
//! text is delivered; on any failure the recording stays there, with the
//! text of the segments already transcribed. A replay transcribes the rest
//! and delivers the text where it was meant to go.
use crate::{
    Recording,
    frontend::{Control, Event, Intent, Outcome, Output, Request},
    kept::{Destination, Item, Store},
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
    /// End now, keeping the recording, for this reason: the plugin stops.
    Keep(String),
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
    /// An error the worker may have acted on is
    /// [`muxscope_protocol::Uncertain`].
    fn submit(&mut self, text: &str) -> Result<Taken>;
    /// Where the text is meant to go, kept with a recording that fails.
    fn destination(&mut self) -> Destination;
    /// The text is being transcribed: what [`Recipient::submit`] needs to
    /// know of the agent can be read now, rather than holding up the submission.
    fn transcribing(&mut self) {}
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

    fn destination(&mut self) -> Destination {
        Destination::Paste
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

/// What a session's text comes from.
pub enum Source<'a> {
    /// The microphone, each segment kept in `store` until the text is delivered.
    Microphone {
        recording: &'a Recording,
        recorder: &'a mut (dyn Recorder + 'static),
        store: Option<&'a Store>,
    },
    /// A kept recording, replayed: its text goes to the clipboard unless it
    /// was meant for an agent, the `recipient`.
    Kept(Box<Item>),
}

pub struct Session<'a> {
    pub source: Source<'a>,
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
    /// Run to the end. An error means the frontend went away, or the
    /// session was told to keep the recording, while it waited on the
    /// frontend; the recording is kept, and the ending still offered to `output`.
    pub fn run(self) -> Result<Ended> {
        let Session {
            source,
            transcriber,
            recipient,
            output,
            inputs,
            status,
        } = self;
        let mut run = Run {
            segments: Segments::start(transcriber, Vec::new())?,
            recipient,
            output,
            inputs,
            status,
            item: None,
            unkept: None,
            recorded: 0,
            ended: false,
            replaying: false,
        };
        let result = match source {
            Source::Microphone {
                recording,
                recorder,
                store,
            } => {
                match store.map(Store::begin) {
                    Some(Ok(item)) => run.item = Some(item),
                    Some(Err(error)) => run.unkept = Some(format!("{error:#}")),
                    None => {}
                }
                let result = run.record(recording, recorder);
                recorder.cancel();
                result
            }
            Source::Kept(item) => run.replay(*item),
        };
        *run.status.lock().unwrap() = Status::default();
        if let Err(error) = &result
            && !run.ended
        {
            // The frontend is gone: keep what was said, and tell any display
            // listening beside it.
            let (message, kept) = run.keep(&format!("{error:#}"), false);
            let _ = run.emit(Event::Error { message, kept });
        }
        result
    }
}

struct Run<'a> {
    segments: Segments,
    recipient: &'a mut dyn Recipient,
    output: &'a mut dyn FnMut(Output) -> Result<()>,
    inputs: &'a Receiver<Message>,
    status: &'a Mutex<Status>,
    /// The recording kept until its text is delivered.
    item: Option<Item>,
    /// Why the recording cannot be kept.
    unkept: Option<String>,
    /// Segments with speech, kept or not.
    recorded: usize,
    /// The frontend was shown how the session ended.
    ended: bool,
    /// A kept recording is replayed.
    replaying: bool,
}

impl Run<'_> {
    fn record(&mut self, recording: &Recording, recorder: &mut dyn Recorder) -> Result<Ended> {
        if let Err(error) = recorder.start() {
            return self.fail(format!("{error:#}"), false);
        }
        let started = Instant::now();
        let limit = Duration::from_secs(recording.max_seconds);
        let mut segment_started = started;
        // A failed transcription while recording goes on: the recording is
        // kept whole to replay.
        let mut failed: Option<String> = None;
        loop {
            let elapsed = started.elapsed();
            let status = Status {
                phase: Phase::Listening,
                recording_ms: millis(elapsed),
                input_level: recorder.level(),
            };
            let message = match &failed {
                Some(_) => Some(
                    "Transcription failed; the recording will be kept to send again".to_owned(),
                ),
                None => self.recipient.picked().map(|picked| match picked {
                    Ok(agent) => format!("Press the shortcut again to send to {agent}"),
                    Err(error) => format!("{error}; the transcript will stay on the clipboard"),
                }),
            };
            self.emit(Event::Listening {
                recording_ms: status.recording_ms,
                input_level: status.input_level,
                message,
            })?;
            *self.status.lock().unwrap() = status;
            if let Some(item) = &mut self.item {
                item.set_recording_ms(millis(elapsed));
            }
            if elapsed >= limit {
                break;
            }
            // Each transcription stays within the services' limits: past three
            // quarters of a segment it ends at a pause, else at its limit.
            let held = segment_started.elapsed();
            let most = recorder.segment_limit();
            if held >= most || held >= most * 3 / 4 && recorder.level() < QUIET {
                match recorder.segment() {
                    Ok(Some(wav)) => self.add(wav),
                    Ok(None) => {}
                    Err(error) => return self.fail(format!("{error:#}"), false),
                }
                segment_started = Instant::now();
            }
            if failed.is_none()
                && let Err(error) = self.segments.collect()
            {
                let error = format!("Transcription failed: {error:#}");
                if self.item.is_none() {
                    return self.fail(error, false);
                }
                failed = Some(error);
            }
            match self.inputs.recv_timeout(TICK.min(limit - elapsed)) {
                Ok(Message::Control(Control::Stop | Control::Toggle)) => break,
                Ok(Message::Control(Control::Cancel)) => return self.canceled(),
                Ok(Message::Focus(pid)) => self.recipient.focused(pid),
                Ok(Message::Keep(reason)) => {
                    // What the microphone holds is kept too.
                    if let Ok(Some(wav)) = recorder.stop() {
                        self.add(wav);
                    }
                    return self.fail(reason, false);
                }
                Ok(Message::Control(Control::Start) | Message::Response { .. })
                | Err(RecvTimeoutError::Timeout) => {}
                Ok(Message::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    bail!("The dictation frontend closed while listening")
                }
            }
        }
        if let Some(item) = &mut self.item {
            item.set_recording_ms(millis(started.elapsed()));
        }
        match recorder.stop() {
            Ok(Some(wav)) => self.add(wav),
            Ok(None) => {}
            Err(error) => return self.fail(format!("{error:#}"), false),
        }
        if self.recorded == 0 {
            return self.fail("No microphone signal was detected".into(), false);
        }
        if let Some(failed) = failed {
            return self.fail(failed, false);
        }
        *self.status.lock().unwrap() = Status {
            phase: Phase::Transcribing,
            ..Status::default()
        };
        self.emit(Event::Transcribing)?;
        self.recipient.transcribing();
        // Transcription goes on; the keyboard decides only where the text goes.
        let intent = match self.request(Request::ReleaseKeyboard, RELEASE, true)? {
            Reply::Answer { ok: true, .. } => Intent::CapturedTarget,
            Reply::Answer { .. } | Reply::TimedOut => Intent::ClipboardOnly,
            Reply::Canceled => return self.canceled(),
        };
        let text = match self.transcribed()? {
            Ok(text) => text,
            Err(ended) => return Ok(ended),
        };
        self.deliver(text, intent)
    }

    /// Transcribe what a kept recording still needs, and deliver its text
    /// where it was meant to go.
    fn replay(&mut self, item: Item) -> Result<Ended> {
        let texts = item.texts();
        self.item = Some(item);
        self.replaying = true;
        *self.status.lock().unwrap() = Status {
            phase: Phase::Transcribing,
            ..Status::default()
        };
        self.emit(Event::Transcribing)?;
        self.recipient.transcribing();
        let texts = match texts {
            Ok(texts) => texts,
            Err(error) => {
                return self.fail(
                    format!("The kept recording could not be read: {error:#}"),
                    false,
                );
            }
        };
        self.segments.texts = texts;
        let segments = self.item.as_ref().map_or(0, Item::segments);
        for index in self.segments.texts.len()..segments {
            match self.item.as_ref().map(|item| item.audio(index)) {
                Some(Ok(wav)) => self.segments.push(wav),
                Some(Err(error)) => {
                    return self.fail(
                        format!("The kept recording could not be read: {error:#}"),
                        false,
                    );
                }
                None => {}
            }
        }
        let text = match self.transcribed()? {
            Ok(text) => text,
            Err(ended) => return Ok(ended),
        };
        self.deliver(text, Intent::ClipboardOnly)
    }

    /// Keep a segment's audio and transcribe it.
    fn add(&mut self, wav: Vec<u8>) {
        self.recorded += 1;
        if let Some(item) = &mut self.item
            && let Err(error) = item.add(&wav)
        {
            // A recording missing a part is not kept at all.
            self.unkept = Some(format!("{error:#}"));
            if let Some(item) = self.item.take() {
                item.discard();
            }
        }
        self.segments.push(wav);
    }

    /// The whole text once every segment is transcribed, or how the session
    /// ended instead.
    fn transcribed(&mut self) -> Result<Result<String, Ended>> {
        let text = loop {
            match self.segments.wait(TICK) {
                Ok(Some(text)) => break Ok(text),
                Ok(None) => match self.inputs.try_recv() {
                    Ok(Message::Control(Control::Cancel)) => return self.canceled().map(Err),
                    Ok(Message::Closed) => {
                        bail!("The dictation frontend closed while transcribing");
                    }
                    Ok(Message::Keep(reason)) => return self.fail(reason, false).map(Err),
                    Ok(Message::Focus(pid)) => self.recipient.focused(pid),
                    _ => {}
                },
                Err(error) => break Err(error),
            }
        };
        match text {
            // Too quiet to make out: nothing to send, paste, or copy.
            Ok(text) if text.trim().is_empty() => self
                .fail(
                    "Nothing was heard; speak closer to the microphone".into(),
                    false,
                )
                .map(Err),
            Ok(text) => Ok(Ok(text)),
            Err(error) => self
                .fail(format!("Transcription failed: {error:#}"), false)
                .map(Err),
        }
    }

    /// Hand the text to the picked agent, or have the frontend paste or copy it.
    fn deliver(&mut self, text: String, intent: Intent) -> Result<Ended> {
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
        // A paste that did not answer in time may have happened.
        let pasting = intent == Intent::CapturedTarget;
        match self.request(request, DELIVER, false)? {
            Reply::Answer {
                ok: true,
                outcome: Some(outcome),
                ..
            } => {
                let (title, message) = match self.replaying {
                    true => ("Copied", "Transcript copied to the clipboard"),
                    false => completed(outcome, intent),
                };
                self.delivered();
                self.emit(Event::Completed {
                    title: title.into(),
                    message: message.into(),
                })?;
                self.finish(true)?;
                Ok(Ended::Delivered(outcome))
            }
            Reply::Answer { error, .. } => self.fail(
                error.unwrap_or_else(|| "The transcript could not be delivered".into()),
                false,
            ),
            Reply::TimedOut | Reply::Canceled => {
                self.fail("The transcript was not delivered in time".into(), pasting)
            }
        }
    }

    /// Submit the transcript to `agent` while the frontend copies it,
    /// showing where it goes until the agent has it.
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
        // The copy runs beside the submission, so the agent never waits for it.
        let copy = self.send(Request::Deliver {
            transcript: text.clone(),
            intent: Intent::ClipboardOnly,
        })?;
        let sent = match agent {
            Ok(agent) => match self.recipient.submit(&text) {
                Ok(taken) => Ok((agent, taken)),
                Err(error) if muxscope_protocol::uncertain(&error) => Err((
                    format!(
                        "The worker did not confirm that {agent} got the transcript, \
                         so it may have arrived"
                    ),
                    true,
                )),
                Err(error) => Err((
                    format!("{agent} did not get the transcript: {error:#}"),
                    false,
                )),
            },
            Err(error) => Err((error, false)),
        };
        // Whatever became of the copy, the agent's answer stands.
        let copied = matches!(
            self.answer(copy, DELIVER, false),
            Ok(Reply::Answer { ok: true, .. })
        );
        match sent {
            Ok((agent, taken)) => {
                let copied = if copied { " and copied it" } else { "" };
                let (title, message) = match taken {
                    Taken::Now => ("Sent", format!("Sent the transcript to {agent}{copied}")),
                    Taken::Queued => (
                        "Sent",
                        format!(
                            "Sent the transcript to {agent}{copied}; \
                             it is working and reads it after its current step"
                        ),
                    ),
                };
                self.delivered();
                self.emit(Event::Completed {
                    title: title.into(),
                    message,
                })?;
                self.finish(true)?;
                Ok(Ended::Submitted)
            }
            Err((error, uncertain)) if copied => {
                self.fail(format!("{error}; it is on the clipboard"), uncertain)
            }
            Err((error, uncertain)) => self.fail(error, uncertain),
        }
    }

    /// Send `request` and wait for its answer, a cancel when `cancellable`,
    /// or the deadline.
    fn request(&mut self, request: Request, timeout: Duration, cancellable: bool) -> Result<Reply> {
        let id = self.send(request)?;
        self.answer(id, timeout, cancellable)
    }

    fn send(&mut self, request: Request) -> Result<u64> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        (self.output)(Output::Request { id, request })?;
        Ok(id)
    }

    fn answer(&mut self, id: u64, timeout: Duration, cancellable: bool) -> Result<Reply> {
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
                Ok(Message::Keep(reason)) => return Err(anyhow!(reason)),
                Ok(Message::Control(_) | Message::Response { .. }) => {}
                Err(RecvTimeoutError::Timeout) => return Ok(Reply::TimedOut),
                Ok(Message::Closed) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!("The dictation frontend closed during a request"));
                }
            }
        }
    }

    fn emit(&mut self, event: Event) -> Result<()> {
        self.ended |= event.ended();
        (self.output)(Output::Event { event })
    }

    fn finish(&mut self, ok: bool) -> Result<()> {
        (self.output)(Output::Finished { ok })
    }

    fn delivered(&mut self) {
        if let Some(item) = self.item.take() {
            item.delivered();
        }
    }

    fn canceled(&mut self) -> Result<Ended> {
        // A replay canceled stays kept; a recording canceled is discarded.
        if self.replaying {
            return self.fail("Replay canceled".into(), false);
        }
        if let Some(item) = self.item.take() {
            item.discard();
        }
        self.emit(Event::Canceled)?;
        self.finish(true)?;
        Ok(Ended::Canceled)
    }

    /// Show why the session failed and end it, keeping the recording if
    /// anything was recorded.
    fn fail(&mut self, reason: String, uncertain: bool) -> Result<Ended> {
        let (message, kept) = self.keep(&reason, uncertain);
        self.emit(Event::Error {
            message: message.clone(),
            kept,
        })?;
        self.finish(false)?;
        Ok(Ended::Failed(message))
    }

    /// Keep the recording, if it holds anything, saying so after `reason`;
    /// the kept recording's ID.
    fn keep(&mut self, reason: &str, uncertain: bool) -> (String, Option<String>) {
        let Some(item) = self.item.take() else {
            return match (&self.unkept, self.recorded) {
                (Some(unkept), 1..) => (
                    format!("{reason}; the recording could not be kept: {unkept}"),
                    None,
                ),
                _ => (reason.into(), None),
            };
        };
        if item.segments() == 0 {
            item.discard();
            return (reason.into(), None);
        }
        let id = item.id().to_owned();
        let destination = self.recipient.destination();
        let texts = self.segments.texts.clone();
        match item.keep(&texts, destination, reason, uncertain) {
            Ok(()) => (
                format!("{reason}; kept the recording to send again"),
                Some(id),
            ),
            Err(error) => (
                format!("{reason}; the recording could not be kept: {error:#}"),
                None,
            ),
        }
    }
}

/// A recording's segments, transcribed one after another on a thread of
/// their own while the recording goes on. Dropping them stops the work.
struct Segments {
    queue: Option<mpsc::Sender<Vec<u8>>>,
    results: Receiver<Result<String>>,
    stop: Arc<AtomicBool>,
    /// The texts so far, in order: those a replay had, then each transcribed.
    texts: Vec<String>,
    /// Segments sent to transcribe and not yet back.
    pending: usize,
    /// The first failure, after which nothing more is transcribed.
    failed: Option<String>,
}

impl Segments {
    fn start(transcriber: Arc<dyn Transcriber>, texts: Vec<String>) -> Result<Self> {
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
            texts,
            pending: 0,
            failed: None,
        })
    }

    fn push(&mut self, wav: Vec<u8>) {
        if self.failed.is_none()
            && let Some(queue) = &self.queue
            && queue.send(wav).is_ok()
        {
            self.pending += 1;
        }
    }

    /// Keep the texts done so far; the first failure ends the transcription.
    fn collect(&mut self) -> Result<()> {
        if let Some(failed) = &self.failed {
            bail!("{failed}");
        }
        while let Ok(text) = self.results.try_recv() {
            self.received(text)?;
        }
        Ok(())
    }

    fn received(&mut self, text: Result<String>) -> Result<()> {
        self.pending -= 1;
        match text {
            Ok(text) => {
                self.texts.push(text);
                Ok(())
            }
            Err(error) => {
                let error = format!("{error:#}");
                self.failed = Some(error.clone());
                self.queue = None;
                bail!("{error}")
            }
        }
    }

    /// No more segments come: the whole text once every segment is done,
    /// `None` while some still are.
    fn wait(&mut self, timeout: Duration) -> Result<Option<String>> {
        self.queue = None;
        self.collect()?;
        if self.pending > 0 {
            match self.results.recv_timeout(timeout) {
                Ok(text) => self.received(text)?,
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("The transcription stopped unexpectedly")
                }
            }
        }
        if self.pending > 0 {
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
    use crate::{frontend::Input, kept::Kept};
    use std::sync::{atomic::AtomicUsize, mpsc::Sender};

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
    ) -> (Result<Ended>, Vec<serde_json::Value>) {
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
                thread::spawn(move || {
                    thread::sleep(after);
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
        let recording = Recording::default();
        let mut recorder = FakeRecorder {
            started: false,
            fail_stop,
            segment_limit,
            segments: 0,
        };
        let source = Source::Microphone {
            recording: &recording,
            recorder: &mut recorder,
            store,
        };
        let (ended, lines) = session(source, recipient, respond, transcriber, controls, toggle_on);
        assert!(!recorder.started);
        (ended, lines, recorder.segments)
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
        let (ended, lines, segments) = run_with(
            &mut Paste,
            answer,
            Numbered::new("part", usize::MAX),
            Duration::from_millis(120),
            None,
            vec![(Duration::from_millis(600), Control::Toggle)],
            Some(&store),
            None,
        );
        assert_eq!(ended.unwrap(), Ended::Delivered(Outcome::Pasted));
        assert!(segments >= 2, "{segments} segments");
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
            Ended::Failed(
                "Transcription failed: HTTP 500; kept the recording to send again".into()
            )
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
        let (ended, lines, kept) =
            run(answer, failing, None, vec![(Duration::ZERO, Control::Stop)]);
        assert_eq!(
            ended.unwrap(),
            Ended::Failed(
                "Transcription failed: HTTP 401; kept the recording to send again".into()
            )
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
                return Err(muxscope_protocol::Uncertain("timed out".into()).into());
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
            lines.iter().any(
                |line| line["event"]["message"] == "Press the shortcut again to send to Master"
            )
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
        let (ended, _, segments) = run_with(
            &mut recipient,
            answer,
            Numbered::new("part", 1),
            Duration::from_millis(80),
            None,
            vec![(Duration::from_millis(500), Control::Toggle)],
            Some(&store),
            None,
        );
        assert!(matches!(ended.unwrap(), Ended::Failed(_)));
        assert!(recipient.submitted.is_empty());
        let recorded = segments + 1;

        // A replay that fails again keeps what it transcribed.
        let again = Numbered::new("again", 1);
        let (ended, lines) = replay(&store, &mut recipient, answer, again.clone(), vec![]);
        assert_eq!(
            ended.unwrap(),
            Ended::Failed(
                "Transcription failed: HTTP 500; kept the recording to send again".into()
            )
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
}
