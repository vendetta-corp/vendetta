//! Reading text aloud through a voice service, one piece at a time, each piece
//! carrying on from those before it. Each provider is an adapter behind
//! [`Voice`]; ElevenLabs is the first. Credentials come from their source at
//! the start of each reading, are held only while it lasts, and never stored.
use anyhow::{Result, anyhow, ensure};
use muxscope_credentials::TokenSource;
use std::{
    collections::VecDeque,
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// ElevenLabs accepts up to 5,000 characters per request with its multilingual model.
pub const CHUNK_CHARS: usize = 4_500;
/// The most audio one piece may return.
pub const MAX_AUDIO_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOKEN_BYTES: usize = 4 * 1024;
/// ElevenLabs carries a piece's intonation on from at most three before it.
const STITCHED: usize = 3;
pub const ENDPOINT: &str = "https://api.elevenlabs.io/v1/text-to-speech";

/// The text-to-speech endpoint: ElevenLabs', or, for tests only, a stand-in
/// at an `http://` loopback address.
pub fn endpoint(custom: Option<&str>) -> Result<String> {
    let Some(custom) = custom else {
        return Ok(ENDPOINT.into());
    };
    let loopback = custom
        .strip_prefix("http://")
        .and_then(|rest| rest.split('/').next())
        .and_then(|authority| authority.rsplit_once(':').map(|(host, _)| host))
        .is_some_and(|host| host == "127.0.0.1" || host == "localhost" || host == "[::1]");
    ensure!(
        custom == ENDPOINT || loopback,
        "narration.endpoint is only for tests: an http:// loopback address and port"
    );
    Ok(custom.trim_end_matches('/').to_owned())
}
/// `mp3_44100_128` is 128 kbit/s.
const MP3_BYTES_PER_SECOND: f64 = 16_000.0;

#[derive(Debug)]
pub struct Audio {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    pub seconds: f64,
}

/// A voice service adapter.
pub trait Voice: Send + Sync {
    /// Gets ready to read one reply, such as by loading the service's key.
    fn start(&self, stop: &AtomicBool) -> Result<Box<dyn Reading + '_>>;
}

/// One reply read aloud piece by piece, each continuing from those before it.
pub trait Reading {
    fn read(&mut self, piece: &str, stop: &AtomicBool) -> Result<Audio>;
}

/// What ElevenLabs needs: the key's source, the voice, the model, and how
/// long a request may take.
// No Debug: the credential command may name sensitive references.
#[derive(Clone)]
pub struct ElevenLabsSettings {
    pub token: TokenSource,
    pub voice: String,
    pub model: String,
    pub timeout_seconds: u64,
}

pub fn default_model() -> String {
    "eleven_multilingual_v2".into()
}

pub fn default_timeout() -> u64 {
    60
}

impl ElevenLabsSettings {
    pub fn validate(&self) -> Result<()> {
        self.token.validate()?;
        ensure!(
            !self.voice.is_empty()
                && self.voice.len() <= 64
                && self.voice.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "Narration voice must be the provider's voice ID"
        );
        ensure!(
            !self.model.is_empty()
                && self.model.len() <= 64
                && self
                    .model
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
            "Invalid narration model"
        );
        ensure!(
            (5..=300).contains(&self.timeout_seconds),
            "Narration timeout must be 5 to 300 seconds"
        );
        Ok(())
    }
}

struct Inner {
    settings: ElevenLabsSettings,
    endpoint: String,
    agent: ureq::Agent,
}

/// ElevenLabs text to speech. Cheap to clone: readings hold one.
#[derive(Clone)]
pub struct ElevenLabs(Arc<Inner>);

impl ElevenLabs {
    pub fn new(settings: &ElevenLabsSettings, endpoint: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(endpoint.starts_with("https://"))
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(16 * 1024)
            .timeout_global(Some(Duration::from_secs(settings.timeout_seconds)))
            .build();
        Self(Arc::new(Inner {
            settings: settings.clone(),
            endpoint: endpoint.to_owned(),
            agent: ureq::Agent::new_with_config(config),
        }))
    }

    /// A reading of its own, which outlives this borrow: the key is loaded
    /// now and dropped with the reading.
    pub fn begin(&self, stop: &AtomicBool) -> Result<ElevenLabsReading> {
        let settings = &self.0.settings;
        let deadline = Instant::now() + Duration::from_secs(settings.timeout_seconds);
        let key = settings
            .token
            .load_with_limits(stop, deadline, MAX_TOKEN_BYTES)?;
        let mut key = ureq::http::HeaderValue::from_str(key.trim())
            .map_err(|_| anyhow!("The narration key is invalid"))?;
        key.set_sensitive(true);
        Ok(ElevenLabsReading {
            voice: self.clone(),
            key,
            previous: VecDeque::new(),
        })
    }
}

impl Voice for ElevenLabs {
    fn start(&self, stop: &AtomicBool) -> Result<Box<dyn Reading + '_>> {
        Ok(Box::new(self.begin(stop)?))
    }
}

pub struct ElevenLabsReading {
    voice: ElevenLabs,
    key: ureq::http::HeaderValue,
    /// The latest pieces' request IDs, which carry their intonation on.
    previous: VecDeque<String>,
}

impl Reading for ElevenLabsReading {
    fn read(&mut self, piece: &str, stop: &AtomicBool) -> Result<Audio> {
        ensure!(!stop.load(Ordering::Acquire), "Reading aloud was cancelled");
        let inner = &self.voice.0;
        let url = format!(
            "{}/{}?output_format=mp3_44100_128",
            inner.endpoint, inner.settings.voice
        );
        let mut body = serde_json::json!({"text": piece, "model_id": inner.settings.model});
        if !self.previous.is_empty() {
            body["previous_request_ids"] = serde_json::json!(self.previous);
        }
        let mut response = inner
            .agent
            .post(&url)
            .header("xi-api-key", self.key.clone())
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
        if let Some(id) = response
            .headers()
            .get("request-id")
            .and_then(|id| id.to_str().ok())
            .filter(|id| !id.is_empty() && id.len() <= 128)
        {
            self.previous.push_back(id.to_owned());
            if self.previous.len() > STITCHED {
                self.previous.pop_front();
            }
        }
        let mut audio = Vec::new();
        response
            .body_mut()
            .with_config()
            .limit(MAX_AUDIO_BYTES)
            .reader()
            .read_to_end(&mut audio)
            .map_err(|_| anyhow!("The voice service's audio could not be read within limits"))?;
        ensure!(!audio.is_empty(), "The voice service returned no audio");
        Ok(Audio {
            mime: "audio/mpeg",
            seconds: audio.len() as f64 / MP3_BYTES_PER_SECOND,
            bytes: audio,
        })
    }
}
