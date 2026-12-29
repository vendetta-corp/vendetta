//! The ChatGPT subscription's dictation endpoint, as Codex Desktop calls it,
//! with an explicit subscription token source and never paid API credentials.
use crate::{http, long::Segmented};
use anyhow::{Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::{
    sync::atomic::AtomicBool,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use vendetta_credentials::TokenSource;

const ENDPOINT: &str = "https://chatgpt.com/backend-api/transcribe";
const MAX_TOKEN_BYTES: usize = 16 * 1024;

#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// A ChatGPT subscription access token, such as Codex's login, read for each
    /// recording.
    pub token: TokenSource,
    /// The language spoken, as a code such as `en`; detected when unset.
    #[schemars(extend("x-shared" = true))]
    pub language: Option<String>,
    /// How long each part of a recording may take, in seconds, 1 to 300.
    #[serde(default = "crate::default_timeout")]
    #[schemars(extend("x-shared" = true))]
    pub timeout_seconds: u64,
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        crate::validate_timeout(self.timeout_seconds)?;
        crate::validate_language(self.language.as_deref())?;
        self.token.validate()
    }
}

pub(crate) struct ChatGpt {
    settings: Settings,
    agent: ureq::Agent,
    endpoint: String,
}

impl ChatGpt {
    pub(crate) fn new(settings: &Settings) -> Self {
        Self {
            settings: settings.clone(),
            agent: http::agent(settings.timeout_seconds, true),
            endpoint: ENDPOINT.into(),
        }
    }

    fn upload(&self, wav: &[u8], stop: &AtomicBool, deadline: Instant) -> Result<String> {
        crate::check_running(stop, deadline)?;
        let token = self
            .settings
            .token
            .load_with_limits(stop, deadline, MAX_TOKEN_BYTES)?;
        let account = account_from_jwt(&token)?;
        let mut fields = Vec::new();
        if let Some(language) = &self.settings.language {
            fields.push(("language", language.as_str()));
        }
        http::upload(
            &self.agent,
            http::Upload {
                endpoint: &self.endpoint,
                headers: vec![
                    (
                        "Authorization",
                        http::secret(
                            &format!("Bearer {token}"),
                            "ChatGPT subscription access token",
                        )?,
                    ),
                    ("originator", "Codex Desktop".try_into()?),
                    (
                        "User-Agent",
                        "Codex Desktop/26.721 (Windows; x64)".try_into()?,
                    ),
                    (
                        "ChatGPT-Account-Id",
                        http::secret(&account, "ChatGPT account identity")?,
                    ),
                ],
                fields,
            },
            wav,
            stop,
            deadline,
        )
    }

    #[cfg(test)]
    fn for_test(settings: &Settings, address: std::net::SocketAddr) -> Result<Self> {
        ensure!(
            address.ip().is_loopback(),
            "Transcription test endpoint must be loopback"
        );
        settings.validate()?;
        Ok(Self {
            settings: settings.clone(),
            agent: http::agent(settings.timeout_seconds, false),
            endpoint: format!("http://{address}/backend-api/transcribe"),
        })
    }
}

impl Segmented for ChatGpt {
    fn timeout_seconds(&self) -> u64 {
        self.settings.timeout_seconds
    }

    fn segment(&self, wav: &[u8], stop: &AtomicBool, deadline: Instant) -> Result<String> {
        self.upload(wav, stop, deadline)
    }
}

#[derive(Deserialize)]
struct Claims {
    exp: u64,
    #[serde(rename = "https://api.openai.com/auth")]
    auth: Option<AccountClaim>,
}
#[derive(Deserialize)]
struct AccountClaim {
    chatgpt_account_id: Option<String>,
}

fn account_from_jwt(token: &str) -> Result<String> {
    ensure!(
        !token.is_empty()
            && token.len() <= MAX_TOKEN_BYTES
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
        "ChatGPT subscription access token is invalid"
    );
    let mut parts = token.split('.');
    let header = parts.next().unwrap_or_default();
    let payload = parts.next().unwrap_or_default();
    let signature = parts.next().unwrap_or_default();
    ensure!(
        !header.is_empty()
            && !payload.is_empty()
            && !signature.is_empty()
            && parts.next().is_none(),
        "ChatGPT subscription access token is invalid"
    );
    let header_bytes = URL_SAFE_NO_PAD
        .decode(header)
        .map_err(|_| anyhow!("ChatGPT subscription access token is invalid"))?;
    let header: serde_json::Value = serde_json::from_slice(&header_bytes)
        .map_err(|_| anyhow!("ChatGPT subscription access token is invalid"))?;
    ensure!(
        header.is_object(),
        "ChatGPT subscription access token is invalid"
    );
    URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| anyhow!("ChatGPT subscription access token is invalid"))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| anyhow!("ChatGPT subscription token claims are invalid"))?;
    let claims: Claims = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow!("ChatGPT subscription token claims are invalid"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| anyhow!("Could not check subscription token expiration"))?
        .as_secs();
    ensure!(
        claims.exp > now,
        "ChatGPT subscription access token has expired"
    );
    let account = claims
        .auth
        .and_then(|auth| auth.chatgpt_account_id)
        .ok_or_else(|| anyhow!("ChatGPT account identity is missing"))?;
    ensure!(
        !account.is_empty()
            && account.len() <= 256
            && account.bytes().all(|b| b.is_ascii_graphic()),
        "ChatGPT account identity is invalid"
    );
    Ok(account)
}

#[cfg(test)]
mod tests;
