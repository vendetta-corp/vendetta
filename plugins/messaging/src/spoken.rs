//! A marked send's recordings, transcribed off the router thread: at most two
//! of a send at a time, each within the transcriber's own deadline and
//! all of a send's within one, so other chats are served meanwhile.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use muxscope_transcription::{Audio, Transcriber};

/// The declared length of a marked send's recordings together.
pub(crate) const SPOKEN_TOTAL_SECONDS: u32 = 15 * 60;
/// Their bytes together, beside the 16 MiB of marked pictures.
pub(crate) const SPOKEN_TOTAL_BYTES: usize = 16 * 1024 * 1024;
/// Recordings of a send transcribed at once.
pub(crate) const AT_ONCE: usize = 2;
/// From the first recording's start to the last transcript.
pub(crate) const DEADLINE: Duration = Duration::from_secs(600);
/// Later input to the same chat waits behind a send being transcribed.
pub(crate) const MAX_HELD: usize = 16;

/// What became of a send's recordings.
pub(crate) enum Outcome {
    /// Every transcript, in the order the clips were sent.
    Heard(Vec<String>),
    /// Why the send fails; nothing reaches the agent.
    Failed(String),
}

/// One marked send's recordings being transcribed.
pub(crate) struct Job {
    labels: Vec<String>,
    transcripts: Vec<Option<String>>,
    receiver: Receiver<(usize, Result<String>)>,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
}

impl Job {
    /// Starts transcribing `clips` (each with what the owner calls it, such
    /// as "the spoken note of mark 2"). On an error nothing keeps running.
    pub(crate) fn start(
        transcriber: Arc<dyn Transcriber>,
        clips: Vec<(String, Audio)>,
        deadline: Duration,
    ) -> Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let count = clips.len();
        let (labels, audio): (Vec<_>, Vec<_>) = clips.into_iter().unzip();
        let queue = Arc::new(Mutex::new(
            audio.into_iter().enumerate().collect::<VecDeque<_>>(),
        ));
        // Dropped on any error below, which cancels the threads already started.
        let job = Self {
            labels,
            transcripts: vec![None; count],
            receiver,
            cancel: cancel.clone(),
            deadline: Instant::now() + deadline,
        };
        for _thread in 0..count.min(AT_ONCE) {
            let (transcriber, queue, sender, cancel) = (
                transcriber.clone(),
                queue.clone(),
                sender.clone(),
                cancel.clone(),
            );
            // Each call opens its own connection to the worker; a cancelled
            // send ends its calls at their next check.
            thread::Builder::new()
                .name("spoken-transcription".into())
                .spawn(move || {
                    loop {
                        let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                        let Some((index, audio)) = next else { break };
                        let result = transcriber.transcribe(audio, &cancel);
                        if sender.send((index, result)).is_err() {
                            break;
                        }
                    }
                })?;
        }
        Ok(job)
    }

    /// The outcome once settled; `None` while clips are still being heard.
    pub(crate) fn poll(&mut self, now: Instant) -> Option<Outcome> {
        loop {
            match self.receiver.try_recv() {
                Ok((index, Ok(text))) if acceptable(&text) => {
                    self.transcripts[index] = Some(text);
                }
                Ok((index, Ok(_))) => {
                    return Some(self.fail(format!(
                        "Transcribing {} returned empty, oversized, or invalid text. The marked message was not sent; send it again.",
                        self.labels[index]
                    )));
                }
                Ok((index, Err(_))) => {
                    return Some(self.fail(format!(
                        "Transcribing {} failed. Check the configured transcription service, then send the marked message again. Nothing was sent.",
                        self.labels[index]
                    )));
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.transcripts.iter().all(Option::is_some) {
                        break;
                    }
                    return Some(self.fail(
                        "Transcription ended without every transcript. The marked message was not sent; send it again.".into(),
                    ));
                }
            }
        }
        if self.transcripts.iter().all(Option::is_some) {
            return Some(Outcome::Heard(
                self.transcripts
                    .iter_mut()
                    .filter_map(Option::take)
                    .collect(),
            ));
        }
        (now >= self.deadline).then(|| {
            self.fail(format!(
                "Transcribing the marked message's voice took longer than {} seconds. Nothing was sent; send it again.",
                DEADLINE.as_secs()
            ))
        })
    }

    fn fail(&mut self, why: String) -> Outcome {
        self.cancel.store(true, Ordering::Relaxed);
        Outcome::Failed(why)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The check a voice note's transcript passes, for a spoken note.
// Copied from the router's voice loop to stay out of it; sharing one helper is
// a follow-up for whichever voice change merges second.
pub(crate) fn acceptable(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 65536
        && !text
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
}
