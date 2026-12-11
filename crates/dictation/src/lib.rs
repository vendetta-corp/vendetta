//! Dictation without a desktop: the microphone, one recording session, and
//! the line protocol a desktop frontend speaks to show it and deliver the
//! text. Hyprland, macOS, and any other desktop live in their frontends;
//! transcription is any [`vendetta_transcription::Transcriber`]. A recording
//! whose text was not delivered stays in the [`kept`] store to send again.
pub mod frontend;
pub mod kept;
pub mod recorder;
mod session;

use anyhow::{Result, ensure};
use serde::Deserialize;

pub use session::{Ended, Message, Paste, Phase, Recipient, Session, Source, Status, Taken};

/// The longest recording: past what one transcription takes, it goes in
/// segments, so this only stops one left running by mistake.
pub const MAX_SECONDS: u64 = 2 * 60 * 60;

/// The microphone, and how long one recording may run.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Recording {
    /// A microphone ID or name from `vendetta-dictation devices`; the default
    /// input otherwise.
    pub device: Option<String>,
    /// At this length the recording stops and is transcribed, up to 7200.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 1, max = 7200))]
    pub max_seconds: u64,
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            device: None,
            max_seconds: 30 * 60,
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
