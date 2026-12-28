//! An owner send's recordings, transcribed off the router thread: a voice
//! note and the voice notes it replies to, or a marked send's spoken notes. At
//! most two at a time across every send, each within the transcriber's own
//! deadline and all of a send's within one, so other chats are served meanwhile.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use vendetta_transcription::{Audio, Transcriber};

/// How far past the plugin's `voice.max_seconds` a marked send's
/// measured voice may run before it is refused: recorders stop a little late.
pub const GRACE_SECONDS: u32 = 5;
/// A marked send's recordings' bytes together, beside the 16 MiB of marked pictures.
pub const SPOKEN_TOTAL_BYTES: usize = 16 * 1024 * 1024;
/// Recordings transcribed at once, across every send of a router.
pub(crate) const AT_ONCE: usize = 2;
/// From the first recording's start to the last transcript.
pub(crate) const DEADLINE: Duration = Duration::from_secs(600);
/// Later input to the same chat waits behind a send being transcribed.
pub(crate) const MAX_HELD: usize = 16;

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// Fails starting a send's second thread, after its first started.
    pub(crate) static FAIL_SECOND_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The places for transcribing, shared by every send of a router.
#[derive(Clone, Default)]
pub struct Places(Arc<(Mutex<usize>, Condvar)>);

/// One of the [`AT_ONCE`] places, held while a recording is transcribed.
struct Place(Places);

impl Places {
    /// Waits for a place; `None` once the send is cancelled.
    fn take(&self, cancel: &AtomicBool) -> Option<Place> {
        let (running, freed) = &*self.0;
        let mut running = running.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            if *running < AT_ONCE {
                *running += 1;
                return Some(Place(self.clone()));
            }
            running = freed
                .wait_timeout(running, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let (running, freed) = &*self.0.0;
        *running.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        freed.notify_one();
    }
}

/// A length as the owner reads it: `4:05`, or `1:02:03` past an hour.
pub fn clock(seconds: u32) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// One recording to transcribe: what the owner calls it (such as "the spoken
/// note of mark 2"), its audio, and how much of it to hear.
pub struct Clip {
    pub(crate) label: String,
    pub(crate) audio: Audio,
    pub(crate) max_seconds: u32,
}

/// One recording's transcript, and how much of it was heard.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub(crate) text: String,
    pub(crate) seconds: u32,
    /// The recording ran past its limit; only the first `seconds` were heard.
    pub(crate) cut: bool,
}

/// What became of a send's recordings.
pub enum Outcome {
    /// Every transcript, in the order the clips were sent.
    Heard(Vec<Said>),
    /// Why the send fails; nothing reaches the agent.
    Failed(String),
    /// The same, where another try may do better: speech could not be reached. And the cause.
    Unreachable(String, String),
}

/// One send's recordings being transcribed.
pub struct Job {
    /// What was sent, for the owner: "marked message" or "voice note".
    subject: &'static str,
    labels: Vec<String>,
    transcripts: Vec<Option<Said>>,
    receiver: Receiver<(usize, Result<vendetta_transcription::Transcript>)>,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
}

impl Job {
    /// Starts transcribing `clips` of a `subject` ("marked message" or
    /// "voice note"). On an error nothing keeps running.
    pub(crate) fn start(
        transcriber: Arc<dyn Transcriber>,
        places: &Places,
        subject: &'static str,
        clips: Vec<Clip>,
        deadline: Duration,
    ) -> Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let count = clips.len();
        let mut labels = Vec::with_capacity(count);
        let mut queue = VecDeque::with_capacity(count);
        for (index, clip) in clips.into_iter().enumerate() {
            labels.push(clip.label);
            queue.push_back((index, clip.audio, clip.max_seconds));
        }
        let queue = Arc::new(Mutex::new(queue));
        // Dropped on any error below, which cancels the threads already started.
        let job = Self {
            subject,
            labels,
            transcripts: vec![None; count],
            receiver,
            cancel: cancel.clone(),
            deadline: Instant::now() + deadline,
        };
        for _thread in 0..count.min(AT_ONCE) {
            let (transcriber, queue, sender, cancel, places) = (
                transcriber.clone(),
                queue.clone(),
                sender.clone(),
                cancel.clone(),
                places.clone(),
            );
            #[cfg(any(test, feature = "testing"))]
            if _thread == 1 && FAIL_SECOND_THREAD.with(std::cell::Cell::get) {
                anyhow::bail!("Could not start a transcription thread");
            }
            // Each call opens its own connection to the worker; a cancelled
            // send ends its calls at their next check.
            vendetta_instance::Builder::new()
                .name("spoken-transcription".into())
                .spawn(move || {
                    loop {
                        let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                        let Some((index, audio, max_seconds)) = next else {
                            break;
                        };
                        let Some(_place) = places.take(&cancel) else {
                            break;
                        };
                        let result = transcriber.transcribe_up_to(audio, max_seconds, &cancel);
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
        let subject = self.subject;
        loop {
            match self.receiver.try_recv() {
                Ok((index, Ok(transcript))) if acceptable(&transcript.text) => {
                    self.transcripts[index] = Some(Said {
                        text: transcript.text,
                        seconds: transcript.seconds,
                        cut: transcript.cut,
                    });
                }
                Ok((index, Ok(_))) => {
                    return Some(self.fail(format!(
                        "Transcribing {} returned empty, oversized, or invalid text. The {subject} was not sent; send it again.",
                        self.labels[index]
                    )));
                }
                Ok((index, Err(error))) => {
                    // Transcription errors never carry headers or bodies (crates/transcription/src/http.rs).
                    eprintln!("Transcribing {} failed: {error:#}", self.labels[index]);
                    if let Some(why) = vendetta_transcription::NotHeard::of(&error) {
                        return Some(self.fail(format!(
                            "Transcribing {} failed: {why}. The {subject} was not sent; send it again.",
                            self.labels[index]
                        )));
                    }
                    return Some(self.unreachable(&format!("{error:#}"), format!(
                        "Transcribing {} failed: {error:#}. Check the configured transcription service, then send the {subject} again. Nothing was sent.",
                        self.labels[index]
                    )));
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.transcripts.iter().all(Option::is_some) {
                        break;
                    }
                    return Some(self.fail(format!(
                        "Transcription ended without every transcript. The {subject} was not sent; send it again."
                    )));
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
            self.unreachable("it took too long", format!(
                "Transcribing the {subject}'s voice took longer than {} seconds. Nothing was sent; send it again.",
                DEADLINE.as_secs()
            ))
        })
    }

    fn unreachable(&mut self, cause: &str, why: String) -> Outcome {
        self.cancel.store(true, Ordering::Relaxed);
        Outcome::Unreachable(why, cause.to_owned())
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

/// The check every transcript passes before it reaches an agent.
pub(crate) fn acceptable(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 65536
        && !text
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::sync::atomic::AtomicUsize;

    /// Counts how many recordings it hears at once, until the gate opens.
    struct Counting {
        running: AtomicUsize,
        most: AtomicUsize,
        gate: AtomicBool,
    }

    impl Transcriber for Counting {
        fn transcribe(&self, _audio: Audio, stop: &AtomicBool) -> Result<String> {
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            while !self.gate.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
            Ok("heard".into())
        }
    }

    fn clip() -> Clip {
        let wav = STANDARD
            .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
            .unwrap();
        Clip {
            label: "a clip".into(),
            audio: Audio::from_bytes(wav).unwrap(),
            max_seconds: 900,
        }
    }

    #[test]
    fn two_recordings_are_heard_at_once_across_every_send() {
        let counting = Arc::new(Counting {
            running: AtomicUsize::new(0),
            most: AtomicUsize::new(0),
            gate: AtomicBool::new(false),
        });
        let places = Places::default();
        let mut jobs: Vec<Job> = (0..2)
            .map(|_| {
                Job::start(
                    counting.clone(),
                    &places,
                    "marked message",
                    vec![clip(), clip()],
                    DEADLINE,
                )
                .unwrap()
            })
            .collect();
        let started = Instant::now();
        while counting.running.load(Ordering::SeqCst) < AT_ONCE {
            assert!(started.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(2));
        }
        // sleep-ok: a window in which a third job must not start; most stays at AT_ONCE.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(counting.most.load(Ordering::SeqCst), AT_ONCE);
        counting.gate.store(true, Ordering::SeqCst);
        for job in &mut jobs {
            let started = Instant::now();
            loop {
                match job.poll(Instant::now()) {
                    Some(Outcome::Heard(texts)) => {
                        break assert_eq!(
                            texts
                                .iter()
                                .map(|said| said.text.as_str())
                                .collect::<Vec<_>>(),
                            ["heard", "heard"]
                        );
                    }
                    Some(Outcome::Failed(why) | Outcome::Unreachable(why, _)) => panic!("{why}"),
                    None => {
                        assert!(started.elapsed() < Duration::from_secs(30));
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            }
        }
        assert_eq!(counting.most.load(Ordering::SeqCst), AT_ONCE);
    }
}
