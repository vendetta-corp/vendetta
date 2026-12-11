//! `[plugins.voice-elevenlabs]`: the key, the voice, where ElevenLabs calls,
//! and the engine's models.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use vendetta_credentials::TokenSource;

/// How soon a pause ends the owner's turn.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Eagerness {
    /// Waits longest.
    Patient,
    /// In between.
    #[default]
    Normal,
    /// Answers soonest.
    Eager,
}

/// A voice call's audio: it hears you and speaks through ElevenLabs.
// No Debug: the credential command may name sensitive references.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(default, rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    #[serde(default, rename = "command")]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
    /// An ElevenLabs API key.
    pub token: TokenSource,
    /// The ElevenLabs voice ID.
    #[schemars(extend("x-shared" = true))]
    pub voice: String,
    /// The loopback address ElevenLabs' calls arrive on, published with the
    /// Tailscale plugin or a proxy of your own.
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// The `wss://` URL ElevenLabs calls, for a proxy of your own; without
    /// it, the exposing plugin's public address.
    pub public_url: Option<String>,
    /// The ElevenLabs voice model.
    #[serde(default = "default_model")]
    #[schemars(extend("x-shared" = true))]
    pub model: String,
    /// The ElevenLabs model that hears you.
    #[serde(default = "default_transcription")]
    #[schemars(extend("x-shared" = true))]
    pub transcription: String,
    /// The language you speak, as a code such as `en`.
    #[serde(default = "default_language")]
    #[schemars(extend("x-shared" = true))]
    pub language: String,
    /// How soon a pause ends your turn.
    #[serde(default)]
    #[schemars(extend("x-shared" = true))]
    pub eagerness: Eagerness,
    /// For tests only: a stand-in API at an `http://` loopback address.
    pub endpoint: Option<String>,
}

fn default_listen() -> SocketAddr {
    ([127, 0, 0, 1], 8749).into()
}

fn default_model() -> String {
    "eleven_v4_turbo".into()
}

fn default_transcription() -> String {
    "scribe_v3_live".into()
}

fn default_language() -> String {
    "en".into()
}

pub(crate) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// A `wss://` URL with a host, printable and without credentials or fragment.
pub(crate) fn public_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("wss://") else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    url.len() <= 2048
        && url.bytes().all(|byte| byte.is_ascii_graphic())
        && !url.contains('#')
        && !authority.is_empty()
        && !authority.starts_with(':')
        && !authority.contains('@')
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        self.token.validate()?;
        ensure!(
            !self.voice.is_empty()
                && self.voice.len() <= 64
                && self.voice.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "voice must be ElevenLabs' voice ID"
        );
        ensure!(
            self.listen.ip().is_loopback(),
            "listen must be a loopback address; publish it with the exposing plugin"
        );
        if let Some(url) = &self.public_url {
            ensure!(
                public_url(url),
                "public_url must be a wss:// URL ElevenLabs can reach"
            );
        }
        ensure!(identifier(&self.model), "Invalid model");
        ensure!(
            identifier(&self.transcription),
            "Invalid transcription model"
        );
        ensure!(
            (2..=16).contains(&self.language.len())
                && self
                    .language
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
            "language must be a language code, such as en"
        );
        crate::engine::api(self.endpoint.as_deref())?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn parse(text: &str) -> Result<Settings> {
    let settings: Settings = toml::from_str(text)?;
    settings.validate()?;
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
            "voice-elevenlabs",
            env!("CARGO_MANIFEST_DIR"),
        );
    }

    const BASE: &str = "token = { env = 'KEY' }\nvoice = 'JBFqnCBsd6RMkjVDRZzb'\n";

    #[test]
    fn the_table_defaults_and_refuses_what_elevenlabs_would_not_take() {
        let settings = parse(BASE).unwrap();
        assert_eq!(settings.listen, default_listen());
        assert_eq!(settings.public_url, None);
        assert_eq!(settings.model, "eleven_v4_turbo");
        assert_eq!(settings.transcription, "scribe_v3_live");
        assert_eq!(
            (settings.language.as_str(), settings.eagerness),
            ("en", Eagerness::Normal)
        );
        let full = format!(
            "{BASE}listen = '127.0.0.1:9000'\npublic_url = 'wss://h.example:8443/voice'\n\
             eagerness = 'eager'\nlanguage = 'bg'\nenabled = true\n"
        );
        assert!(parse(&full).is_ok());
        for bad in [
            "voice = '../x'",
            "listen = '0.0.0.0:8749'",
            "public_url = 'https://h/voice'",
            "public_url = 'wss://u:p@h/voice'",
            "public_url = 'wss://h/voice#x'",
            "model = 'm odel'",
            "transcription = ''",
            "language = 'e'",
            "eagerness = 'hasty'",
            "endpoint = 'https://example.com'",
            "max_minutes = 5",
        ] {
            let text = if bad.starts_with("voice") {
                format!("token = {{ env = 'KEY' }}\n{bad}\n")
            } else {
                format!("{BASE}{bad}\n")
            };
            assert!(parse(&text).is_err(), "{bad}");
        }
        for url in ["wss:///voice", "wss://:8443/voice", "wss://host/a b"] {
            assert!(!public_url(url), "{url}");
        }
    }
}
