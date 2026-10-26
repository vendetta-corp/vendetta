//! The Muxscope worker's configured service, for its supervised plugins. Each
//! recording gets a connection of its own, so a long upload never holds up the
//! caller's other calls.
use crate::{Audio, Transcriber};
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use muxscope_protocol::Client;
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

/// Longer than any service's own deadline, so the worker's answer arrives.
const REPLY_TIME: Duration = Duration::from_secs(330);
const STOP_INTERVAL: Duration = Duration::from_millis(50);

pub struct Worker {
    /// The plugin name the connection introduces itself with.
    plugin: String,
    control: PathBuf,
}

impl Worker {
    /// The worker's service, when `[transcription]` configures one. `client`
    /// is the plugin's existing connection to `control`.
    pub fn offered(client: &Client, control: PathBuf, plugin: &str) -> Result<Option<Self>> {
        let reply = client.call("transcription", json!({}))?;
        Ok((reply["available"] == true).then(|| Self {
            plugin: plugin.into(),
            control,
        }))
    }
}

impl Transcriber for Worker {
    fn transcribe(&self, audio: Audio, stop: &AtomicBool) -> Result<String> {
        ensure!(!stop.load(Ordering::Relaxed), "Transcription cancelled");
        let client = Client::connect(&self.control, &self.plugin)?;
        let audio = STANDARD.encode(audio.into_bytes());
        let (sender, reply) = mpsc::channel();
        // Shutdown never waits for the service; the call ends with its connection.
        thread::Builder::new()
            .name("transcription".into())
            .spawn(move || {
                let result = client.call_timeout("transcribe", json!({"audio": audio}), REPLY_TIME);
                let _ = sender.send(result);
            })?;
        loop {
            match reply.recv_timeout(STOP_INTERVAL) {
                Ok(result) => {
                    return result?["text"]
                        .as_str()
                        .map(str::to_owned)
                        .context("The worker returned no transcript");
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
