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
mod tests;
