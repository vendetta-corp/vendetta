//! A codex-lb proxy's native transcription route. codex-lb picks one of its own
//! enrolled ChatGPT accounts; the local Codex credential is never read or sent.
use crate::{http, long::Segmented};
use anyhow::{Result, anyhow, ensure};
use serde::Deserialize;
use std::{net::IpAddr, sync::atomic::AtomicBool, time::Instant};
use vendetta_credentials::TokenSource;

const MAX_KEY_BYTES: usize = 4 * 1024;
const MAX_PROMPT_BYTES: usize = 4096;
/// codex-lb's own upload limit.
const MAX_WAV_BYTES: usize = 25_000_000;

#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The proxy's transcription address, such as
    /// `http://127.0.0.1:2455/backend-api/transcribe`; HTTPS unless on loopback.
    pub endpoint: String,
    /// The proxy API key, when its API-key policy is on.
    pub token: Option<TokenSource>,
    /// A hint for vocabulary and style, sent with each recording.
    #[schemars(extend("x-shared" = true))]
    pub prompt: Option<String>,
    /// Allow a proxy off this machine, which receives the recordings and the
    /// key; it must use HTTPS and needs a `token`.
    #[serde(default)]
    pub allow_remote: bool,
    /// How long each part of a recording may take, in seconds, 1 to 300.
    #[serde(default = "crate::default_timeout")]
    #[schemars(extend("x-shared" = true))]
    pub timeout_seconds: u64,
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        crate::validate_timeout(self.timeout_seconds)?;
        let (https, loopback) = endpoint(&self.endpoint)?;
        ensure!(
            https || loopback,
            "transcription.endpoint must use HTTPS unless it is loopback"
        );
        ensure!(
            loopback || (self.allow_remote && self.token.is_some()),
            "A remote codex-lb endpoint receives your recordings and its API key; set transcription.allow_remote = true and a token"
        );
        if let Some(token) = &self.token {
            token.validate()?;
        }
        if let Some(prompt) = &self.prompt {
            ensure!(
                !prompt.trim().is_empty()
                    && prompt.len() <= MAX_PROMPT_BYTES
                    && !prompt.contains('\0'),
                "transcription.prompt must contain between 1 and {MAX_PROMPT_BYTES} bytes"
            );
        }
        Ok(())
    }
}

/// Whether an `http(s)://host[:port]/path` endpoint is HTTPS and whether its
/// host is a loopback address. Names other than `localhost` are not loopback.
fn endpoint(endpoint: &str) -> Result<(bool, bool)> {
    let (https, rest) = if let Some(rest) = endpoint.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = endpoint.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(anyhow!("transcription.endpoint must be an http(s) URL"));
    };
    let authority = rest.split('/').next().unwrap_or_default();
    ensure!(
        !authority.is_empty()
            && !authority.contains('@')
            && endpoint
                .bytes()
                .all(|byte| byte.is_ascii_graphic() && !b"\"<>\\^`{|}#".contains(&byte)),
        "transcription.endpoint is not a valid URL"
    );
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or_default()
    } else {
        authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host)
    };
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    Ok((https, loopback))
}

pub(crate) struct CodexLb {
    settings: Settings,
    agent: ureq::Agent,
}

impl CodexLb {
    pub(crate) fn new(settings: &Settings) -> Result<Self> {
        let (https, _) = endpoint(&settings.endpoint)?;
        Ok(Self {
            settings: settings.clone(),
            agent: http::agent(settings.timeout_seconds, https),
        })
    }
}

impl Segmented for CodexLb {
    fn timeout_seconds(&self) -> u64 {
        self.settings.timeout_seconds
    }

    fn segment(&self, wav: &[u8], stop: &AtomicBool, deadline: Instant) -> Result<String> {
        ensure!(
            wav.len() <= MAX_WAV_BYTES,
            "The recording is too large for codex-lb"
        );
        let mut headers = Vec::new();
        if let Some(token) = &self.settings.token {
            let key = token.load_with_limits(stop, deadline, MAX_KEY_BYTES)?;
            headers.push((
                "Authorization",
                http::secret(&format!("Bearer {key}"), "codex-lb API key")?,
            ));
        }
        let mut fields = Vec::new();
        if let Some(prompt) = &self.settings.prompt {
            fields.push(("prompt", prompt.as_str()));
        }
        http::upload(
            &self.agent,
            http::Upload {
                endpoint: &self.settings.endpoint,
                headers,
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

    fn settings(endpoint: &str) -> Settings {
        Settings {
            endpoint: endpoint.into(),
            token: None,
            prompt: None,
            allow_remote: false,
            timeout_seconds: 60,
        }
    }

    #[test]
    fn remote_proxies_need_https_a_key_and_explicit_trust() {
        let key = Some(TokenSource::Env { env: "KEY".into() });
        for loopback in [
            "http://127.0.0.1:2455/backend-api/transcribe",
            "http://[::1]:2455/backend-api/transcribe",
            "http://localhost/backend-api/transcribe",
        ] {
            settings(loopback).validate().unwrap();
        }
        for refused in [
            "http://192.0.2.1/backend-api/transcribe",
            "https://proxy.example/backend-api/transcribe",
            "http://127.0.0.1.example/x",
            "http://user@127.0.0.1/x",
            "ftp://127.0.0.1/x",
            "http:///x",
        ] {
            assert!(settings(refused).validate().is_err(), "{refused}");
        }
        let remote = Settings {
            allow_remote: true,
            ..settings("https://proxy.example/backend-api/transcribe")
        };
        assert!(remote.validate().is_err());
        Settings {
            token: key.clone(),
            ..remote
        }
        .validate()
        .unwrap();
        assert!(
            Settings {
                token: key,
                allow_remote: true,
                ..settings("http://proxy.example/backend-api/transcribe")
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn sends_the_recording_prompt_and_key_but_no_codex_identity() {
        let directory = tempfile::tempdir().unwrap();
        let key = directory.path().join("key");
        std::fs::write(&key, "sk-clb-synthetic").unwrap();
        let (address, server) = serve(1, 200, r#"{"text":"hello"}"#.into());
        let backend = CodexLb::new(&Settings {
            token: Some(TokenSource::Command {
                command: vec!["cat".into(), key.to_str().unwrap().into()],
            }),
            prompt: Some("Vendetta, tmux".into()),
            ..settings(&format!("http://{address}/backend-api/transcribe"))
        })
        .unwrap();
        let wav = fixture_wav();
        let text = backend
            .transcribe(
                Audio::from_bytes(wav.clone()).unwrap(),
                &AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!(text, "hello");
        let (headers, body) = server.join().unwrap().remove(0);
        let lower = headers.to_ascii_lowercase();
        assert!(headers.contains("Bearer sk-clb-synthetic\r\n"));
        assert!(!lower.contains("chatgpt-account-id") && !lower.contains("originator"));
        assert_eq!(
            fields(&headers, &body, &wav),
            [("prompt".to_owned(), "Vendetta, tmux".to_owned())]
        );
    }

    #[test]
    fn sixteen_minutes_reach_the_loopback_service_as_segments_under_its_limit() {
        // 16 minutes at 16 kHz is 30.7 MB: over codex-lb's 25 MB as one upload.
        let mut samples = Vec::with_capacity(16_000 * 2 * 960);
        for index in 0..16_000 * 960 {
            let value: i16 = if index % 2 == 0 { 4000 } else { -4000 };
            samples.extend_from_slice(&value.to_le_bytes());
        }
        let segments = crate::long::split(&samples[..16_000 * 2 * 900], 16_000).len();
        // Sixteen minutes take a while to copy and split on a slow host.
        let (address, server) = crate::http::tests::serve_within(
            segments,
            200,
            r#"{"text":" part "}"#.into(),
            std::time::Duration::from_secs(60),
        );
        let backend = CodexLb::new(&settings(&format!(
            "http://{address}/backend-api/transcribe"
        )))
        .unwrap();
        let audio = Audio::from_bytes(crate::audio::wav_file(16_000, &samples)).unwrap();
        let transcript = backend
            .transcribe_up_to(audio, 900, &AtomicBool::new(false))
            .unwrap();
        assert_eq!((transcript.seconds, transcript.cut), (900, true));
        assert_eq!(transcript.text, vec!["part"; segments].join(" "));
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), segments);
        let mut heard = 0;
        for (_, body) in &requests {
            assert!(body.len() < MAX_WAV_BYTES / 4);
            let riff = body.windows(4).position(|w| w == b"RIFF").unwrap();
            assert_eq!(&body[riff + 36..riff + 40], b"data");
            heard += u32::from_le_bytes(body[riff + 40..riff + 44].try_into().unwrap()) as usize;
        }
        assert_eq!(heard, 16_000 * 2 * 900);
    }
}
