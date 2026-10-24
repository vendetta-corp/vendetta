//! Reading agent replies aloud for the app through a configured voice service.
//! Each provider is an adapter behind [`Narrator`]; ElevenLabs is the first.
//! Credentials come from their source on every request and are never stored.
use anyhow::{Result, anyhow, ensure};
use muxscope_credentials::TokenSource;
use serde::Deserialize;
use std::{
    collections::VecDeque,
    io::Read,
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

/// The most text one request may narrate.
pub(crate) const MAX_TEXT_CHARS: usize = 20_000;
/// ElevenLabs accepts up to 5,000 characters per request with its multilingual model.
const CHUNK_CHARS: usize = 4_500;
const MAX_AUDIO_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOKEN_BYTES: usize = 4 * 1024;
const CACHE_ENTRIES: usize = 24;
const ENDPOINT: &str = "https://api.elevenlabs.io/v1/text-to-speech";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    ElevenLabs,
}

// No Debug: the credential command may name sensitive references.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub provider: Provider,
    pub token: TokenSource,
    /// The provider's voice ID.
    pub voice: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
}

fn default_model() -> String {
    "eleven_multilingual_v2".into()
}

fn default_timeout() -> u64 {
    60
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    settings.token.validate()?;
    ensure!(
        !settings.voice.is_empty()
            && settings.voice.len() <= 64
            && settings
                .voice
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric()),
        "Narration voice must be the provider's voice ID"
    );
    ensure!(
        !settings.model.is_empty()
            && settings.model.len() <= 64
            && settings
                .model
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
        "Invalid narration model"
    );
    ensure!(
        (5..=300).contains(&settings.timeout_seconds),
        "Narration timeout must be 5 to 300 seconds"
    );
    Ok(())
}

#[derive(Debug)]
pub(crate) struct Audio {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// A voice service adapter.
pub(crate) trait Narrator: Send + Sync {
    fn narrate(&self, text: &str, stop: &AtomicBool) -> Result<Audio>;
}

pub(crate) fn create(settings: &Settings) -> Result<Box<dyn Narrator>> {
    validate(settings)?;
    match settings.provider {
        Provider::ElevenLabs => Ok(Box::new(Cached::new(ElevenLabs::new(settings, ENDPOINT)))),
    }
}

/// A narrated text, its audio type, and the audio.
type Recent = (String, &'static str, std::sync::Arc<Vec<u8>>);

/// Recent narrations by text, so replaying a reply costs nothing.
struct Cached<N> {
    inner: N,
    recent: Mutex<VecDeque<Recent>>,
}

impl<N: Narrator> Cached<N> {
    fn new(inner: N) -> Self {
        Self {
            inner,
            recent: Mutex::new(VecDeque::new()),
        }
    }
}

impl<N: Narrator> Narrator for Cached<N> {
    fn narrate(&self, text: &str, stop: &AtomicBool) -> Result<Audio> {
        let hit = self
            .recent
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|(cached, _, _)| cached == text)
            .map(|(_, mime, bytes)| (*mime, bytes.clone()));
        if let Some((mime, bytes)) = hit {
            return Ok(Audio {
                mime,
                bytes: bytes.to_vec(),
            });
        }
        let audio = self.inner.narrate(text, stop)?;
        let mut recent = self.recent.lock().unwrap_or_else(|p| p.into_inner());
        recent.push_back((
            text.to_owned(),
            audio.mime,
            std::sync::Arc::new(audio.bytes.clone()),
        ));
        while recent.len() > CACHE_ENTRIES {
            recent.pop_front();
        }
        Ok(audio)
    }
}

/// Splits text into request-sized pieces at sentence or line ends.
pub(crate) fn chunks(text: &str, limit: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    for sentence in text.split_inclusive(['.', '!', '?', '\n']) {
        if current.chars().count() + sentence.chars().count() > limit && !current.trim().is_empty()
        {
            pieces.push(std::mem::take(&mut current).trim().to_owned());
        }
        if sentence.chars().count() > limit {
            // One overlong sentence splits at spaces.
            for word in sentence.split_inclusive(' ') {
                if current.chars().count() + word.chars().count() > limit && !current.is_empty() {
                    pieces.push(std::mem::take(&mut current).trim().to_owned());
                }
                current.push_str(word);
            }
        } else {
            current.push_str(sentence);
        }
    }
    if !current.trim().is_empty() {
        pieces.push(current.trim().to_owned());
    }
    pieces
}

struct ElevenLabs {
    settings: Settings,
    endpoint: String,
    agent: ureq::Agent,
}

impl ElevenLabs {
    fn new(settings: &Settings, endpoint: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(endpoint.starts_with("https://"))
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(16 * 1024)
            .timeout_global(Some(Duration::from_secs(settings.timeout_seconds)))
            .build();
        Self {
            settings: settings.clone(),
            endpoint: endpoint.to_owned(),
            agent: ureq::Agent::new_with_config(config),
        }
    }
}

impl Narrator for ElevenLabs {
    fn narrate(&self, text: &str, stop: &AtomicBool) -> Result<Audio> {
        let text = text.trim();
        ensure!(!text.is_empty(), "Nothing to read aloud");
        ensure!(
            text.chars().count() <= MAX_TEXT_CHARS,
            "This reply is too long to read aloud"
        );
        let deadline = Instant::now() + Duration::from_secs(self.settings.timeout_seconds);
        let key = self
            .settings
            .token
            .load_with_limits(stop, deadline, MAX_TOKEN_BYTES)?;
        let mut key = ureq::http::HeaderValue::from_str(key.trim())
            .map_err(|_| anyhow!("The narration key is invalid"))?;
        key.set_sensitive(true);
        let url = format!(
            "{}/{}?output_format=mp3_44100_128",
            self.endpoint, self.settings.voice
        );
        let mut audio = Vec::new();
        // MP3 frames concatenate, so pieces play back as one recording.
        for piece in chunks(text, CHUNK_CHARS) {
            ensure!(Instant::now() < deadline, "Reading aloud took too long");
            let body = serde_json::json!({"text": piece, "model_id": self.settings.model});
            let mut response = self
                .agent
                .post(&url)
                .header("xi-api-key", key.clone())
                .header("Accept", "audio/mpeg")
                .header("Content-Type", "application/json")
                .send(body.to_string())
                // Error sources can echo headers; report the failure only.
                .map_err(|_| anyhow!("The voice service could not be reached"))?;
            ensure!(
                response.status().is_success(),
                "The voice service refused the request (HTTP {})",
                response.status().as_u16()
            );
            response
                .body_mut()
                .with_config()
                .limit(MAX_AUDIO_BYTES)
                .reader()
                .read_to_end(&mut audio)
                .map_err(|_| {
                    anyhow!("The voice service's audio could not be read within limits")
                })?;
            ensure!(
                audio.len() as u64 <= MAX_AUDIO_BYTES,
                "The narration is too large"
            );
        }
        Ok(Audio {
            mime: "audio/mpeg",
            bytes: audio,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    fn settings(command: &str) -> Settings {
        Settings {
            provider: Provider::ElevenLabs,
            token: TokenSource::Command {
                command: vec!["/bin/sh".into(), "-c".into(), command.into()],
            },
            voice: "JBFqnCBsd6RMkjVDRZzb".into(),
            model: default_model(),
            timeout_seconds: 10,
        }
    }

    #[test]
    fn long_text_splits_at_sentences_and_overlong_ones_at_words() {
        let text = "One. Two is longer! Three?";
        assert_eq!(chunks(text, 15), ["One.", "Two is longer!", "Three?"]);
        assert_eq!(chunks("a b c d e f", 4), ["a b", "c d", "e f"]);
        assert_eq!(chunks("Short.", 100), ["Short."]);
        assert!(chunks("  ", 10).is_empty());
    }

    #[test]
    fn settings_reject_odd_voices_models_and_timeouts() {
        assert!(validate(&settings("echo k")).is_ok());
        let mut bad = settings("echo k");
        bad.voice = "../x".into();
        assert!(validate(&bad).is_err());
        let mut bad = settings("echo k");
        bad.model = "m odel".into();
        assert!(validate(&bad).is_err());
        let mut bad = settings("echo k");
        bad.timeout_seconds = 1;
        assert!(validate(&bad).is_err());
    }

    /// A loopback stand-in for the voice service: checks the key, voice, and
    /// body, counts requests, and answers with fake MP3 bytes.
    fn service(status: u16) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut length = 0;
                let mut key = String::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    if lower.starts_with("xi-api-key:") {
                        key = line[11..].trim().to_owned();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert!(
                    request.contains("/JBFqnCBsd6RMkjVDRZzb?output_format=mp3_44100_128"),
                    "{request}"
                );
                assert_eq!(key, "secret-key");
                assert_eq!(body["model_id"], "eleven_multilingual_v2");
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let audio = format!("MP3[{}]", body["text"].as_str().unwrap());
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{audio}",
                    audio.len()
                )
                .unwrap();
            }
        });
        (format!("http://{address}/v1/text-to-speech"), count)
    }

    #[test]
    fn elevenlabs_narrates_each_piece_and_replays_from_cache() {
        let (endpoint, count) = service(200);
        let narrator = Cached::new(ElevenLabs::new(&settings("printf secret-key"), &endpoint));
        let stop = AtomicBool::new(false);
        let audio = narrator.narrate("Hello there.", &stop).unwrap();
        assert_eq!(audio.mime, "audio/mpeg");
        assert_eq!(audio.bytes, b"MP3[Hello there.]");
        narrator.narrate("Hello there.", &stop).unwrap();
        assert_eq!(
            count.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a replay is cached"
        );
        let long = format!("{}. {}.", "a".repeat(4_000), "b".repeat(4_000));
        let audio = ElevenLabs::new(&settings("printf secret-key"), &endpoint)
            .narrate(&long, &stop)
            .unwrap();
        assert!(audio.bytes.starts_with(b"MP3[aaa") && audio.bytes.ends_with(b"bb.]"));
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    #[test]
    fn refusals_report_status_without_the_key() {
        let (endpoint, _) = service(401);
        let error = ElevenLabs::new(&settings("printf secret-key"), &endpoint)
            .narrate("Hi.", &AtomicBool::new(false))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("401") && !error.contains("secret-key"),
            "{error}"
        );
    }
}
