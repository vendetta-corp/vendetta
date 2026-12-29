//! The speech service (`vendetta-speech`), through the Vendetta worker, for its
//! supervised plugins; for a person, the admin's where theirs has none. Each
//! recording gets a connection of its own, so a long upload never holds up the
//! caller's other calls, and a stop closes it, which cancels the call.
use crate::{Audio, Transcriber, Transcript};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::services::{MAX_DEADLINE, SPEECH};
use vendetta_protocol_rt::Client;

/// Longer than any method's deadline, so the worker's answer arrives.
const REPLY_TIME: Duration = MAX_DEADLINE.saturating_add(Duration::from_secs(30));
const STOP_INTERVAL: Duration = Duration::from_millis(50);

/// Closes a call's connection when the caller stops waiting for it.
struct Closing(Arc<Client>);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.close();
    }
}

pub struct Worker {
    /// The plugin name the connection introduces itself with.
    plugin: String,
    control: PathBuf,
    /// The most of a recording the service transcribes, as it offered; asked
    /// with the first recording when unknown.
    max_seconds: OnceLock<u32>,
}

/// What the speech service says of speech to text now.
pub enum Offer {
    /// Its provider and the longest recording it transcribes, from
    /// `transcribe`'s declared `max_seconds`.
    Ready(String, u32),
    /// Its plugin is enabled and has not served it yet, as after the worker
    /// starts: it will answer.
    Starting,
    /// None: no speech plugin serves it, or the one that does has no
    /// transcription.
    Missing,
}

/// What the speech service offers for speech to text. `client` is a
/// plugin's connection to the worker.
pub fn availability(client: &Client) -> Result<Offer> {
    match client.call(
        "service_call",
        json!({"service": SPEECH, "method": "offer", "args": {}}),
    ) {
        Ok(offer) => Ok(offer["transcription"]
            .as_str()
            .zip(offer["max_seconds"].as_u64())
            .and_then(|(provider, seconds)| {
                Some((provider.to_owned(), u32::try_from(seconds).ok()?))
            })
            .filter(|(_, seconds)| *seconds > 0)
            .map_or(Offer::Missing, |(provider, seconds)| {
                Offer::Ready(provider, seconds)
            })),
        Err(error) if error.to_string().starts_with("service_starting") => Ok(Offer::Starting),
        Err(error)
            if error.to_string().starts_with("service_unknown")
                || error.to_string().starts_with("worker_unreachable") =>
        {
            Ok(Offer::Missing)
        }
        Err(error) => Err(error),
    }
}

/// [`availability`]'s provider and longest recording, or none while it is
/// not ready.
pub fn offer(client: &Client) -> Result<Option<(String, u32)>> {
    Ok(match availability(client)? {
        Offer::Ready(provider, seconds) => Some((provider, seconds)),
        Offer::Starting | Offer::Missing => None,
    })
}

/// The speech service's provider for speech to text, or none while no
/// speech plugin serves it.
pub fn provider(client: &Client) -> Result<Option<String>> {
    Ok(offer(client)?.map(|(provider, _)| provider))
}

impl Worker {
    /// The speech service as a [`Transcriber`], whether or not it is up yet.
    pub fn new(control: PathBuf, plugin: &str) -> Self {
        Self {
            plugin: plugin.into(),
            control,
            max_seconds: OnceLock::new(),
        }
    }

    /// The speech service, when it offers speech to text now, or will once
    /// its plugin, starting, answers: a recording waits for that answer.
    pub fn offered(client: &Client, control: PathBuf, plugin: &str) -> Result<Option<Self>> {
        Ok(match availability(client)? {
            Offer::Ready(_, seconds) => {
                let worker = Self::new(control, plugin);
                let _ = worker.max_seconds.set(seconds);
                Some(worker)
            }
            Offer::Starting => Some(Self::new(control, plugin)),
            Offer::Missing => None,
        })
    }

    /// The longest recording the service transcribes, as it offers it; while
    /// its plugin is starting, waited for, up to [`starting_wait`].
    fn max_seconds(&self, stop: &AtomicBool) -> Result<u32> {
        if let Some(seconds) = self.max_seconds.get() {
            return Ok(*seconds);
        }
        let until = Instant::now() + starting_wait();
        loop {
            let client = Client::connect(&self.control, &self.plugin)?;
            let offered = availability(&client);
            client.close();
            match offered? {
                Offer::Ready(_, seconds) => return Ok(*self.max_seconds.get_or_init(|| seconds)),
                Offer::Missing => bail!(NOT_CONFIGURED),
                Offer::Starting => {
                    ensure!(
                        Instant::now() < until,
                        "Speech to text is still starting; send the recording again in a moment"
                    );
                    ensure!(!stop.load(Ordering::Relaxed), "Transcription cancelled");
                    thread::sleep(STARTING_POLL);
                }
            }
        }
    }
}

const NOT_CONFIGURED: &str =
    "Speech to text is not configured; set [plugins.speech.transcription] in the Vendetta config";
/// How often a recording asks again whether a starting speech plugin serves it.
const STARTING_POLL: Duration = Duration::from_millis(250);

/// How long a recording waits for a starting speech plugin to answer.
fn starting_wait() -> Duration {
    vendetta_instance::var("VENDETTA_TEST_SPEECH_STARTING_MS")
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(Duration::from_secs(30), Duration::from_millis)
}

impl Transcriber for Worker {
    fn transcribe(&self, audio: Audio, stop: &AtomicBool) -> Result<String> {
        let most = self.max_seconds(stop)?;
        Ok(self.transcribe_up_to(audio, most, stop)?.text)
    }

    fn transcribe_up_to(
        &self,
        audio: Audio,
        max_seconds: u32,
        stop: &AtomicBool,
    ) -> Result<Transcript> {
        ensure!(!stop.load(Ordering::Relaxed), "Transcription cancelled");
        // Never more than the service takes: a longer recording is cut there.
        let max_seconds = max_seconds.min(self.max_seconds(stop)?);
        let client = Arc::new(Client::connect(&self.control, &self.plugin)?);
        let audio = STANDARD.encode(audio.into_bytes());
        let (sender, reply) = mpsc::channel();
        // A stop closes the connection: the waiting thread wakes at once, and
        // the worker sees its caller leave and stops the service.
        let _closing = Closing(client.clone());
        vendetta_instance::Builder::new()
            .name("transcription".into())
            .spawn(move || {
                let result = client.call_timeout(
                    "service_call",
                    json!({"service": SPEECH, "method": "transcribe",
                        "args": {"audio": audio, "max_seconds": max_seconds}}),
                    REPLY_TIME,
                );
                let _ = sender.send(result);
            })?;
        loop {
            match reply.recv_timeout(STOP_INTERVAL) {
                Ok(result) => {
                    let reply = result.map_err(|error| {
                        let said = error.to_string();
                        match said.strip_prefix(crate::NotHeard::CODE) {
                            Some(why) => crate::NotHeard::new(why).into(),
                            None if said.starts_with("service_unknown") => anyhow!(NOT_CONFIGURED),
                            None => error,
                        }
                    })?;
                    return Ok(Transcript {
                        text: reply["text"]
                            .as_str()
                            .map(str::to_owned)
                            .context("The speech service returned no transcript")?,
                        seconds: reply["seconds"]
                            .as_u64()
                            .and_then(|seconds| u32::try_from(seconds).ok())
                            .context("The speech service returned no length")?,
                        cut: reply["cut"]
                            .as_bool()
                            .context("The speech service returned no cut")?,
                    });
                }
                Err(RecvTimeoutError::Timeout) => {
                    ensure!(!stop.load(Ordering::Relaxed), "Transcription cancelled");
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!("Transcription request ended without an answer"));
                }
            }
        }
    }
}
