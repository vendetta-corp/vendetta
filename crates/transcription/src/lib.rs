//! Speech to text behind one interface. Each provider is an adapter behind
//! [`Transcriber`]: callers hand over validated [`Audio`] and get plain text.
//! Credentials come from their source on every upload and are never stored.
mod audio;
mod chatgpt;
mod codex_lb;
mod command;
mod elevenlabs;
mod http;
mod worker;

use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub use audio::{Audio, MAX_AUDIO_BYTES, MAX_AUDIO_SECONDS};
pub use worker::Worker;

/// The longest transcript any backend may return, in UTF-8 bytes.
pub const MAX_TEXT_BYTES: usize = 65_536;
const DEFAULT_TIMEOUT: u64 = 60;
const MAX_TIMEOUT: u64 = 300;

/// A `[transcription]` table: `provider` picks the adapter, the other keys
/// belong to it.
// No Debug: credential commands may name sensitive references.
#[derive(Clone, Deserialize)]
#[serde(tag = "provider")]
pub enum Settings {
    /// The ChatGPT subscription's dictation endpoint, as Codex uses it.
    #[serde(rename = "chatgpt")]
    ChatGpt(chatgpt::Settings),
    /// A codex-lb proxy's native transcription route.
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

pub trait Transcriber: Send + Sync {
    /// Transcribe one recording. Nothing is retried: a failure after the
    /// upload began leaves it to the caller whether to send it again.
    fn transcribe(&self, audio: Audio, stop: &AtomicBool) -> Result<String>;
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

fn deadline(timeout_seconds: u64) -> Instant {
    Instant::now() + Duration::from_secs(timeout_seconds)
}

pub(crate) fn check_running(stop: &AtomicBool, deadline: Instant) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "Transcription cancelled");
    ensure!(Instant::now() < deadline, "Transcription deadline exceeded");
    Ok(())
}

/// Trim a transcript and bound it; the text itself never enters an error.
fn clean_text(mut text: String) -> Result<String> {
    ensure!(
        text.len() <= MAX_TEXT_BYTES && !text.trim().is_empty(),
        "Transcription service returned empty or oversized text"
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
