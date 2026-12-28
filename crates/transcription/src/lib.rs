//! Speech to text behind one interface. Each provider is an adapter behind
//! [`Transcriber`]: callers hand over validated [`Audio`] and get plain text.
//! Credentials come from their source on every upload and are never stored.
mod audio;
mod chatgpt;
mod codex_lb;
mod command;
mod elevenlabs;
mod http;
mod long;
mod worker;

use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

pub use audio::{Audio, FfmpegUnusable, MAX_AUDIO_BYTES, MAX_AUDIO_SECONDS, wav_file};
pub use long::TOTAL_TIME;
pub use worker::{Offer, Worker, availability, provider as offered_provider};

/// The longest transcript any backend may return, in UTF-8 bytes.
pub const MAX_TEXT_BYTES: usize = 65_536;
const DEFAULT_TIMEOUT: u64 = 60;
const MAX_TIMEOUT: u64 = 300;

/// Speech to text: `provider` picks the service, the other keys are its own.
// No Debug: credential commands may name sensitive references.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(tag = "provider")]
pub enum Settings {
    /// The ChatGPT subscription's dictation endpoint, as Codex uses it.
    #[serde(rename = "chatgpt")]
    ChatGpt(chatgpt::Settings),
    /// A codex-lb proxy's transcription route.
    #[serde(rename = "codex-lb")]
    CodexLb(codex_lb::Settings),
    /// ElevenLabs speech to text.
    #[serde(rename = "elevenlabs")]
    ElevenLabs(elevenlabs::Settings),
    /// Any program that reads WAV on stdin and prints the transcript.
    #[serde(rename = "command")]
    Command(command::Settings),
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::ChatGpt(settings) => settings.validate(),
            Self::CodexLb(settings) => settings.validate(),
            Self::ElevenLabs(settings) => settings.validate(),
            Self::Command(settings) => settings.validate(),
        }
    }

    pub fn provider(&self) -> &'static str {
        match self {
            Self::ChatGpt(_) => "chatgpt",
            Self::CodexLb(_) => "codex-lb",
            Self::ElevenLabs(_) => "elevenlabs",
            Self::Command(_) => "command",
        }
    }
}

/// Why a recording has no transcript, nor ever will: nothing can be made out in it, or the service
/// won't take it. Any other error may pass, and another try do better.
#[derive(Debug)]
pub struct NotHeard(String);

impl NotHeard {
    /// What the speech service puts before one, for its callers.
    pub const CODE: &str = "speech_not_heard: ";

    pub(crate) fn new(why: impl Into<String>) -> Self {
        Self(why.into())
    }

    /// The one `error` says, if it does.
    pub fn of(error: &anyhow::Error) -> Option<&Self> {
        error.downcast_ref()
    }
}

impl std::fmt::Display for NotHeard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotHeard {}

/// What a recording said, and how much of it was heard.
pub struct Transcript {
    pub text: String,
    /// Seconds of audio transcribed, to the nearest second.
    pub seconds: u32,
    /// The recording was longer: only its first `seconds` were transcribed.
    pub cut: bool,
}

pub trait Transcriber: Send + Sync {
    /// Transcribe one recording, up to [`MAX_AUDIO_SECONDS`] of it. A transient
    /// failure (the connection, HTTP 408, 429, or 5xx) is tried again up to three
    /// times within the deadline; anything else fails at once.
    fn transcribe(&self, audio: Audio, stop: &AtomicBool) -> Result<String>;

    /// Transcribe the first `max_seconds` of a recording, in segments, within
    /// [`TOTAL_TIME`]. Longer audio is cut, never refused; any segment failing
    /// fails it whole. Stand-ins that do not measure report 0 seconds.
    fn transcribe_up_to(
        &self,
        audio: Audio,
        max_seconds: u32,
        stop: &AtomicBool,
    ) -> Result<Transcript> {
        let _ = max_seconds;
        Ok(Transcript {
            text: self.transcribe(audio, stop)?,
            seconds: 0,
            cut: false,
        })
    }
}

impl<T: long::Segmented> Transcriber for T {
    fn transcribe(&self, audio: Audio, stop: &AtomicBool) -> Result<String> {
        Ok(long::transcribe(self, audio, MAX_AUDIO_SECONDS, stop)?.text)
    }

    fn transcribe_up_to(
        &self,
        audio: Audio,
        max_seconds: u32,
        stop: &AtomicBool,
    ) -> Result<Transcript> {
        long::transcribe(self, audio, max_seconds, stop)
    }
}

pub fn create(settings: &Settings) -> Result<Box<dyn Transcriber>> {
    settings.validate()?;
    Ok(match settings {
        Settings::ChatGpt(settings) => Box::new(chatgpt::ChatGpt::new(settings)),
        Settings::CodexLb(settings) => Box::new(codex_lb::CodexLb::new(settings)?),
        Settings::ElevenLabs(settings) => Box::new(elevenlabs::ElevenLabs::new(settings)),
        Settings::Command(settings) => Box::new(command::Command::new(settings)),
    })
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT
}

fn validate_timeout(seconds: u64) -> Result<()> {
    ensure!(
        (1..=MAX_TIMEOUT).contains(&seconds),
        "transcription.timeout_seconds must be between 1 and {MAX_TIMEOUT}"
    );
    Ok(())
}

fn validate_language(language: Option<&str>) -> Result<()> {
    if let Some(language) = language {
        ensure!(
            (2..=35).contains(&language.len())
                && language
                    .split('-')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric())),
            "transcription.language must be a language code"
        );
    }
    Ok(())
}

pub(crate) fn check_running(stop: &AtomicBool, deadline: Instant) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "Transcription cancelled");
    ensure!(Instant::now() < deadline, "Transcription deadline exceeded");
    Ok(())
}

/// One service answer, bounded; it may be empty, as for a silent segment.
fn bounded_text(text: String) -> Result<String> {
    ensure!(
        text.len() <= MAX_TEXT_BYTES,
        NotHeard::new("Transcription service returned oversized text")
    );
    Ok(text)
}

/// Trim a transcript and bound it; the text itself never enters an error.
fn clean_text(mut text: String) -> Result<String> {
    ensure!(
        !text.trim().is_empty(),
        NotHeard::new("nothing could be made out in it")
    );
    ensure!(
        text.len() <= MAX_TEXT_BYTES,
        NotHeard::new("Transcription service returned oversized text")
    );
    let trimmed_end = text.trim_end().len();
    text.truncate(trimmed_end);
    let leading = text.len() - text.trim_start().len();
    text.drain(..leading);
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_tables_reject_foreign_keys() {
        let chatgpt = "provider = 'chatgpt'\ntoken = { env = 'TOKEN' }\nlanguage = 'en'";
        assert_eq!(
            toml::from_str::<Settings>(chatgpt).unwrap().provider(),
            "chatgpt"
        );
        for table in [
            "provider = 'openai'\ntoken = { env = 'TOKEN' }",
            "provider = 'chatgpt'\ntoken = { env = 'TOKEN' }\nendpoint = 'http://127.0.0.1'",
            "provider = 'chatgpt'\ntoken = { env = 'TOKEN' }\nmodel = 'x'",
            "provider = 'elevenlabs'\ntoken = { env = 'KEY' }\nprompt = 'x'",
            "provider = 'command'\ncommand = ['x']\ntoken = { env = 'KEY' }",
            "token = { env = 'TOKEN' }",
        ] {
            assert!(toml::from_str::<Settings>(table).is_err(), "{table}");
        }
    }

    #[test]
    fn transcripts_are_trimmed_and_bounded() {
        assert_eq!(clean_text("  hello \n".into()).unwrap(), "hello");
        assert!(clean_text(" \n ".into()).is_err());
        assert!(clean_text("é".repeat(MAX_TEXT_BYTES / 2 + 1)).is_err());
        assert!(validate_language(Some("en\r\n--boundary")).is_err());
        assert!(validate_language(Some("pt-BR")).is_ok());
        assert!(validate_timeout(0).is_err() && validate_timeout(MAX_TIMEOUT + 1).is_err());
    }
}
