//! The speech service (`muxscope-speech`), through the Muxscope worker, for its
//! supervised plugins; for a person, the admin's where theirs has none. Each
//! recording gets a connection of its own, so a long upload never holds up the
//! caller's other calls, and a stop closes it, which cancels the call.
use crate::{Audio, MAX_AUDIO_SECONDS, TOTAL_TIME, Transcriber, Transcript};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use muxscope_protocol::{Client, services::SPEECH};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

/// Longer than a whole recording's deadline, so the worker's answer arrives.
const REPLY_TIME: Duration = TOTAL_TIME.saturating_add(Duration::from_secs(30));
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
}

/// The speech service's provider for speech to text, or none while no
/// speech plugin serves it. `client` is a plugin's connection to the worker.
pub fn provider(client: &Client) -> Result<Option<String>> {
    match client.call(
        "service_call",
        json!({"service": SPEECH, "method": "offer", "args": {}}),
    ) {
        Ok(offer) => Ok(offer["transcription"].as_str().map(str::to_owned)),
        Err(error) if error.to_string().starts_with("service_unknown") => Ok(None),
        Err(error) => Err(error),
    }
}

impl Worker {
    /// The speech service as a [`Transcriber`], whether or not it is up yet.
    pub fn new(control: PathBuf, plugin: &str) -> Self {
        Self {
            plugin: plugin.into(),
            control,
        }
    }

    /// The speech service, when it offers speech to text now.
    pub fn offered(client: &Client, control: PathBuf, plugin: &str) -> Result<Option<Self>> {
        Ok(provider(client)?.map(|_| Self::new(control, plugin)))
    }
}

impl Transcriber for Worker {
    fn transcribe(&self, audio: Audio, stop: &AtomicBool) -> Result<String> {
        Ok(self.transcribe_up_to(audio, MAX_AUDIO_SECONDS, stop)?.text)
    }

    fn transcribe_up_to(
        &self,
        audio: Audio,
        max_seconds: u32,
        stop: &AtomicBool,
    ) -> Result<Transcript> {
        ensure!(!stop.load(Ordering::Relaxed), "Transcription cancelled");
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
