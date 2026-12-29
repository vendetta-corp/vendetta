//! ElevenLabs speech to text (Scribe). The API key comes from its source on
//! every upload.
use crate::{http, long::Segmented};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{sync::atomic::AtomicBool, time::Instant};
use vendetta_credentials::TokenSource;

const ENDPOINT: &str = "https://api.elevenlabs.io/v1/speech-to-text";
const MAX_KEY_BYTES: usize = 4 * 1024;

#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// An ElevenLabs API key.
    pub token: TokenSource,
    /// The ElevenLabs speech-to-text model.
    #[serde(default = "default_model")]
    #[schemars(extend("x-shared" = true))]
    pub model: String,
    /// The language spoken, as an ISO 639 code such as `en`; detected when unset.
    #[schemars(extend("x-shared" = true))]
    pub language: Option<String>,
    /// How long each part of a recording may take, in seconds, 1 to 300.
    #[serde(default = "crate::default_timeout")]
    #[schemars(extend("x-shared" = true))]
    pub timeout_seconds: u64,
}

fn default_model() -> String {
    "scribe_v2".into()
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        crate::validate_timeout(self.timeout_seconds)?;
        crate::validate_language(self.language.as_deref())?;
        ensure!(
            !self.model.is_empty()
                && self.model.len() <= 64
                && self
                    .model
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
            "transcription.model must be an ElevenLabs model ID"
        );
        self.token.validate()
    }
}

pub(crate) struct ElevenLabs {
    settings: Settings,
    agent: ureq::Agent,
    endpoint: String,
}

impl ElevenLabs {
    pub(crate) fn new(settings: &Settings) -> Self {
        Self {
            settings: settings.clone(),
            agent: http::agent(settings.timeout_seconds, true),
            endpoint: ENDPOINT.into(),
        }
    }
}

impl Segmented for ElevenLabs {
    fn timeout_seconds(&self) -> u64 {
        self.settings.timeout_seconds
    }

    fn segment(&self, wav: &[u8], stop: &AtomicBool, deadline: Instant) -> Result<String> {
        let key = self
            .settings
            .token
            .load_with_limits(stop, deadline, MAX_KEY_BYTES)?;
        // Dictation wants the words, not "(laughter)".
        let mut fields = vec![
            ("model_id", self.settings.model.as_str()),
            ("tag_audio_events", "false"),
        ];
        if let Some(language) = &self.settings.language {
            fields.push(("language_code", language.as_str()));
        }
        http::upload(
            &self.agent,
            http::Upload {
                endpoint: &self.endpoint,
                headers: vec![("xi-api-key", http::secret(&key, "ElevenLabs API key")?)],
                fields,
            },
            wav,
            stop,
            deadline,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tests::fixture_wav;
    use crate::http::tests::{fields, serve};
    use crate::{Audio, Transcriber};

    #[test]
    fn sends_the_model_language_and_key() {
        let (address, server) = serve(
            1,
            200,
            r#"{"language_code":"en","text":" Hello there. ","words":[]}"#.into(),
        );
        let settings: Settings =
            toml::from_str("token = { command = ['printf', 'xi-synthetic'] }\nlanguage = 'en'")
                .unwrap();
        settings.validate().unwrap();
        let mut backend = ElevenLabs::new(&settings);
        backend.agent = http::agent(settings.timeout_seconds, false);
        backend.endpoint = format!("http://{address}/v1/speech-to-text");
        let wav = fixture_wav();
        let text = backend
            .transcribe(
                Audio::from_bytes(wav.clone()).unwrap(),
                &AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!(text, "Hello there.");
        let (headers, body) = server.join().unwrap().remove(0);
        assert!(headers.starts_with("POST /v1/speech-to-text HTTP/1.1\r\n"));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("xi-api-key: xi-synthetic\r\n")
        );
        assert_eq!(
            fields(&headers, &body, &wav),
            [
                ("model_id".to_owned(), "scribe_v2".to_owned()),
                ("tag_audio_events".to_owned(), "false".to_owned()),
                ("language_code".to_owned(), "en".to_owned()),
            ]
        );
    }

    #[test]
    fn model_ids_cannot_inject_fields() {
        let settings: Settings =
            toml::from_str("token = { env = 'KEY' }\nmodel = \"x\\r\\n--b\"").unwrap();
        assert!(settings.validate().is_err());
    }
}
