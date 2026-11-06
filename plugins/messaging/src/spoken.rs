//! A marked send's recordings, transcribed off the router thread: at most two
//! at a time across every send, each within the transcriber's own deadline and
//! all of a send's within one, so other chats are served meanwhile.
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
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
/// Recordings transcribed at once, across every send of a router.
pub(crate) const AT_ONCE: usize = 2;
/// From the first recording's start to the last transcript.
pub(crate) const DEADLINE: Duration = Duration::from_secs(600);
/// Later input to the same chat waits behind a send being transcribed.
pub(crate) const MAX_HELD: usize = 16;

#[cfg(test)]
thread_local! {
    /// Fails starting a send's second thread, after its first started.
    pub(crate) static FAIL_SECOND_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The places for transcribing, shared by every send of a router.
#[derive(Clone, Default)]
pub(crate) struct Places(Arc<(Mutex<usize>, Condvar)>);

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
        places: &Places,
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
            let (transcriber, queue, sender, cancel, places) = (
                transcriber.clone(),
                queue.clone(),
                sender.clone(),
                cancel.clone(),
                places.clone(),
            );
            #[cfg(test)]
            if _thread == 1 && FAIL_SECOND_THREAD.with(std::cell::Cell::get) {
                anyhow::bail!("Could not start a transcription thread");
            }
            // Each call opens its own connection to the worker; a cancelled
            // send ends its calls at their next check.
            thread::Builder::new()
                .name("spoken-transcription".into())
                .spawn(move || {
                    loop {
                        let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                        let Some((index, audio)) = next else { break };
                        let Some(_place) = places.take(&cancel) else {
                            break;
                        };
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
                thread::sleep(Duration::from_millis(2));
            }
            self.running.fetch_sub(1, Ordering::SeqCst);
            Ok("heard".into())
        }
    }

    fn clip() -> (String, Audio) {
        let wav = STANDARD
            .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
            .unwrap();
        ("a clip".into(), Audio::from_bytes(wav).unwrap())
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
            .map(|_| Job::start(counting.clone(), &places, vec![clip(), clip()], DEADLINE).unwrap())
            .collect();
        let started = Instant::now();
        while counting.running.load(Ordering::SeqCst) < AT_ONCE {
            assert!(started.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(2));
        }
        thread::sleep(Duration::from_millis(100));
        assert_eq!(counting.most.load(Ordering::SeqCst), AT_ONCE);
        counting.gate.store(true, Ordering::SeqCst);
        for job in &mut jobs {
            let started = Instant::now();
            loop {
                match job.poll(Instant::now()) {
                    Some(Outcome::Heard(texts)) => break assert_eq!(texts, ["heard", "heard"]),
                    Some(Outcome::Failed(why)) => panic!("{why}"),
                    None => {
                        assert!(started.elapsed() < Duration::from_secs(30));
                        thread::sleep(Duration::from_millis(2));
                    }
                }
            }
        }
        assert_eq!(counting.most.load(Ordering::SeqCst), AT_ONCE);
    }
}
