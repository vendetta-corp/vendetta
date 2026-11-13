//! The speech service (`muxscope-speech`), through the Muxscope worker, for its
//! supervised plugins; for a person, the admin's where theirs has none. Each
//! recording gets a connection of its own, so a long upload never holds up the
//! caller's other calls, and a stop closes it, which cancels the call.
use crate::{Audio, Transcriber, Transcript};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use muxscope_protocol::{
    Client,
    services::{MAX_DEADLINE, SPEECH},
};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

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

/// What the speech service offers for speech to text: its provider and the
/// longest recording it transcribes, from `transcribe`'s declared
/// `max_seconds`; none while no speech plugin serves it. `client` is a
/// plugin's connection to the worker.
pub fn offer(client: &Client) -> Result<Option<(String, u32)>> {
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
            .filter(|(_, seconds)| *seconds > 0)),
        Err(error) if error.to_string().starts_with("service_unknown") => Ok(None),
        Err(error) => Err(error),
    }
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

    /// The speech service, when it offers speech to text now.
    pub fn offered(client: &Client, control: PathBuf, plugin: &str) -> Result<Option<Self>> {
        Ok(offer(client)?.map(|(_, seconds)| {
            let worker = Self::new(control, plugin);
            let _ = worker.max_seconds.set(seconds);
            worker
        }))
    }

    /// The longest recording the service transcribes, as it offers it.
    fn max_seconds(&self) -> Result<u32> {
        if let Some(seconds) = self.max_seconds.get() {
            return Ok(*seconds);
        }
        let client = Client::connect(&self.control, &self.plugin)?;
        let offered = offer(&client);
        client.close();
        let (_, seconds) = offered?.context(
            "Speech to text is not configured; set [plugins.speech.transcription] in the Muxscope config",
        )?;
        Ok(*self.max_seconds.get_or_init(|| seconds))
    }
}

impl Transcriber for Worker {
    fn transcribe(&self, audio: Audio, stop: &AtomicBool) -> Result<String> {
        let most = self.max_seconds()?;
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
        let max_seconds = max_seconds.min(self.max_seconds()?);
        let client = Arc::new(Client::connect(&self.control, &self.plugin)?);
        let audio = STANDARD.encode(audio.into_bytes());
        let (sender, reply) = mpsc::channel();
        // A stop closes the connection: the waiting thread wakes at once, and
        // the worker sees its caller leave and stops the service.
        let _closing = Closing(client.clone());
        thread::Builder::new()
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
                        match error.to_string().starts_with("service_unknown") {
                            true => anyhow!("Speech to text is not configured; set [plugins.speech.transcription] in the Muxscope config"),
                            false => error,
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
