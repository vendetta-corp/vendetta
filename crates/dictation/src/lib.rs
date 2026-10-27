//! Dictation without a desktop: the microphone, one recording session, and
//! the line protocol a desktop frontend speaks to show it and deliver the
//! text. Hyprland, macOS, and any other desktop live in their frontends;
//! transcription is any [`muxscope_transcription::Transcriber`].
pub mod frontend;
pub mod recorder;
mod session;

use anyhow::{Result, ensure};
use serde::Deserialize;

pub use session::{Ended, Message, Paste, Phase, Recipient, Session, Status};

/// The longest recording the transcription services accept.
pub const MAX_SECONDS: u64 = muxscope_transcription::MAX_AUDIO_SECONDS as u64;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recording {
    /// A microphone ID or name from `muxscope-dictation devices`; the default
    /// input otherwise.
    pub device: Option<String>,
    /// At this length the recording stops and is transcribed.
    pub max_seconds: u64,
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            device: None,
            max_seconds: 120,
        }
    }
}

impl Recording {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=MAX_SECONDS).contains(&self.max_seconds),
            "max_seconds must be between 1 and {MAX_SECONDS}"
        );
        if let Some(device) = &self.device {
            ensure!(
                !device.is_empty() && device.len() <= 512 && !device.chars().any(char::is_control),
                "device must name a microphone"
            );
        }
        Ok(())
    }
}
