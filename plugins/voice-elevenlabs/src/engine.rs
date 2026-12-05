//! ElevenLabs' Speech Engine over its REST API: one engine, named
//! "Vendetta", kept to the settings and the public URL it calls; a signed URL
//! minted for each call. The key is read from its source for each use and
//! never stored; nothing logs a URL.
use crate::settings::{Settings, identifier};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// ElevenLabs' API.
pub(crate) const API: &str = "https://api.elevenlabs.io";
/// The one engine kept in the account.
pub(crate) const ENGINE_NAME: &str = "Vendetta";
/// How long a minted URL is offered for; ElevenLabs' call for it is taken
/// within this long.
pub(crate) const MINTED_FOR: Duration = Duration::from_secs(120);
/// Each request to ElevenLabs.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE: u64 = 1024 * 1024;
const MAX_TOKEN_BYTES: usize = 4 * 1024;
/// Pages of engines looked through for "Vendetta", 100 each.
const MAX_PAGES: usize = 20;
/// The engine's `cascade_timeout_seconds`, its maximum (2–15).
pub(crate) const CASCADE_SECONDS: u64 = 15;
/// The engine's longest conversation; the hub ends each call at its own.
const MAX_SECONDS: u64 = 120 * 60;

/// What ElevenLabs sends the client: its audio and interruptions, both
/// sides' words and the voice's corrections of them, and voice activity.
const CLIENT_EVENTS: [&str; 6] = [
    "audio",
    "interruption",
    "user_transcript",
    "agent_response",
    "agent_response_correction",
    "vad_score",
];

/// The engine as ElevenLabs takes it, on create and on update alike.
pub(crate) fn engine(settings: &Settings, ws_url: &str) -> Value {
    json!({
        "name": ENGINE_NAME,
        // ElevenLabs takes a new URL only with its headers: none beyond its own.
        "speech_engine": {"ws_url": ws_url, "request_headers": {}},
        "asr": {"provider": settings.transcription, "user_input_audio_format": "pcm_16000"},
        "tts": {
            "model_id": settings.model,
            "voice_id": settings.voice,
            "agent_output_audio_format": "pcm_16000",
        },
        "turn": {"turn_eagerness": settings.eagerness},
        "conversation": {
            "max_duration_seconds": MAX_SECONDS,
            "client_events": CLIENT_EVENTS,
        },
        "privacy": {
            "record_voice": false,
            "retention_days": 0,
            "delete_transcript_and_pii": true,
            "delete_audio": true,
        },
        "auth": {"enable_auth": true},
        "language": settings.language,
        // How long ElevenLabs waits for a turn's final before asking again;
        // after about three asks it ends the conversation.
        "cascade_timeout_seconds": CASCADE_SECONDS,
    })
}

/// The API base: ElevenLabs', or, for tests only, a stand-in at an `http://`
/// loopback address.
pub(crate) fn api(custom: Option<&str>) -> Result<String> {
    let Some(custom) = custom else {
        return Ok(API.into());
    };
    let loopback = custom
        .strip_prefix("http://")
        .and_then(|rest| rest.split('/').next())
        .and_then(|authority| authority.rsplit_once(':').map(|(host, _)| host))
        .is_some_and(|host| host == "127.0.0.1" || host == "localhost" || host == "[::1]");
    ensure!(
        custom == API || loopback,
        "endpoint is only for tests: an http:// loopback address and port"
    );
    Ok(custom.trim_end_matches('/').to_owned())
}

/// The key ElevenLabs signs its upstream calls with: the SHA-256 of the
/// API key, trimmed and without a data residency suffix (`_residency_REGION`).
pub(crate) fn upstream_key(key: &str) -> [u8; 32] {
    let key = key.trim();
    let base = key
        .rsplit_once("_residency_")
        .filter(|(_, region)| {
            !region.is_empty()
                && region
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
        .map_or(key, |(base, _)| base);
    Sha256::digest(base.as_bytes()).into()
}

/// One call's signed URL.
// No Debug: the URL lets anyone start the conversation.
pub(crate) struct Minted {
    pub url: String,
    pub conversation: String,
    pub expires_ms: i64,
    pub upstream_key: [u8; 32],
}

/// Mints calls' URLs: ElevenLabs, or a stand-in in tests.
pub(crate) trait Engine: Send + Sync {
    /// Keeps the engine to the settings and `ws_url`.
    fn provision(&self, ws_url: &str, stop: &AtomicBool) -> Result<()>;
    /// Mints one conversation that calls `ws_url`.
    fn mint(&self, ws_url: &str, stop: &AtomicBool) -> Result<Minted>;
}

pub(crate) struct ElevenLabs {
    settings: Settings,
    base: String,
    agent: ureq::Agent,
    /// The engine's ID and the URL it was kept to; held while provisioning,
    /// so only one runs.
    engine: Mutex<Option<(String, String)>>,
}

/// A refusal or failure, with the status when ElevenLabs answered.
struct Failed {
    status: Option<u16>,
    error: anyhow::Error,
}

impl From<anyhow::Error> for Failed {
    fn from(error: anyhow::Error) -> Self {
        Self {
            status: None,
            error,
        }
    }
}

fn engine_id(value: &Value) -> Result<String> {
    let id = value["speech_engine_id"]
        .as_str()
        .filter(|id| id.starts_with("seng_") && identifier(id))
        .context("ElevenLabs answered without a Speech Engine ID")?;
    Ok(id.to_owned())
}

pub(crate) fn conversation_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// The `conversation_id` a signed URL's query carries.
fn conversation_in(url: &str) -> Option<&str> {
    url.split_once('?')?
        .1
        .split('&')
        .find_map(|pair| pair.strip_prefix("conversation_id="))
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

type Key = ureq::http::HeaderValue;

impl ElevenLabs {
    /// For settings already validated.
    pub(crate) fn new(settings: &Settings) -> Result<Self> {
        let base = api(settings.endpoint.as_deref())?;
        let config = ureq::Agent::config_builder()
            .https_only(base.starts_with("https://"))
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(16 * 1024)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build();
        Ok(Self {
            settings: settings.clone(),
            base,
            agent: ureq::Agent::new_with_config(config),
            engine: Mutex::new(None),
        })
    }

    /// The key, read now, as a header and as the upstream key.
    fn key(&self, stop: &AtomicBool) -> Result<(Key, [u8; 32])> {
        let raw = self.settings.token.load_with_limits(
            stop,
            Instant::now() + REQUEST_TIMEOUT,
            MAX_TOKEN_BYTES,
        )?;
        let mut key =
            Key::from_str(raw.trim()).map_err(|_| anyhow!("The ElevenLabs key is invalid"))?;
        key.set_sensitive(true);
        Ok((key, upstream_key(&raw)))
    }

    /// One request: its JSON answer, or why not. Error sources can echo
    /// headers, so a failure is reported without them.
    fn request(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
        key: &Key,
        stop: &AtomicBool,
    ) -> Result<Value, Failed> {
        if stop.load(Ordering::Acquire) {
            return Err(anyhow!("Cancelled").into());
        }
        let url = format!("{}{path}", self.base);
        let unreachable = |_| anyhow!("ElevenLabs could not be reached");
        let mut response = match (method, body) {
            ("GET", _) => {
                let mut request = self.agent.get(&url);
                for (name, value) in query {
                    request = request.query(*name, *value);
                }
                request.header("xi-api-key", key.clone()).call()
            }
            ("POST", Some(body)) => self
                .agent
                .post(&url)
                .header("xi-api-key", key.clone())
                .header("Content-Type", "application/json")
                .send(body.to_string()),
            ("PATCH", Some(body)) => self
                .agent
                .patch(&url)
                .header("xi-api-key", key.clone())
                .header("Content-Type", "application/json")
                .send(body.to_string()),
            _ => return Err(anyhow!("Unsupported request").into()),
        }
        .map_err(unreachable)?;
        let status = response.status().as_u16();
        if !response.status().is_success() {
            let answer: Value = response
                .body_mut()
                .with_config()
                .limit(MAX_RESPONSE)
                .read_json()
                .unwrap_or(Value::Null);
            let why = refusal(&answer, key.to_str().unwrap_or_default())
                .map(|why| format!(": {why}"))
                .unwrap_or_default();
            return Err(Failed {
                status: Some(status),
                error: anyhow!("ElevenLabs refused the request (HTTP {status}){why}"),
            });
        }
        if status == 204 {
            return Ok(Value::Null);
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE)
            .read_json()
            .map_err(|_| anyhow!("ElevenLabs' answer could not be read").into())
    }

    /// The oldest engine named "Vendetta", if any.
    fn find(&self, key: &Key, stop: &AtomicBool) -> Result<Option<String>> {
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut query = vec![
                ("page_size", "100"),
                ("search", ENGINE_NAME),
                ("sort_by", "created_at"),
                ("sort_direction", "asc"),
            ];
            if let Some(cursor) = &cursor {
                query.push(("cursor", cursor));
            }
            let page = self
                .request("GET", "/v1/speech-engine", &query, None, key, stop)
                .map_err(|failed| failed.error)
                .context("Listing Speech Engines")?;
            let engines = page["speech_engines"]
                .as_array()
                .context("ElevenLabs listed no Speech Engines")?;
            if let Some(found) = engines.iter().find(|engine| engine["name"] == ENGINE_NAME) {
                return engine_id(found).map(Some);
            }
            match page["next_cursor"].as_str() {
                Some(next) if page["has_more"] == true && !next.is_empty() => {
                    cursor = Some(next.to_owned());
                }
                _ => return Ok(None),
            }
        }
        bail!("ElevenLabs listed too many Speech Engines named {ENGINE_NAME}")
    }

    /// Finds the engine and updates it to the settings, or creates it.
    fn provision_with(&self, ws_url: &str, key: &Key, stop: &AtomicBool) -> Result<String> {
        let body = engine(&self.settings, ws_url);
        if let Some(id) = self.find(key, stop)? {
            match self.request(
                "PATCH",
                &format!("/v1/speech-engine/{id}"),
                &[],
                Some(&body),
                key,
                stop,
            ) {
                Ok(_) => return Ok(id),
                // Deleted since it was listed: create it.
                Err(Failed {
                    status: Some(404), ..
                }) => {}
                Err(failed) => return Err(failed.error.context("Updating the Speech Engine")),
            }
        }
        let created = self
            .request("POST", "/v1/speech-engine", &[], Some(&body), key, stop)
            .map_err(|failed| failed.error)
            .context("Creating the Speech Engine")?;
        engine_id(&created)
    }

    /// The engine's ID, provisioning it first when not yet kept to `ws_url`,
    /// or again when `stale` is the one ElevenLabs no longer has.
    fn engine(
        &self,
        ws_url: &str,
        key: &Key,
        stale: Option<&str>,
        stop: &AtomicBool,
    ) -> Result<String> {
        let mut engine = self
            .engine
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((id, url)) = engine.as_ref()
            && Some(id.as_str()) != stale
            && url == ws_url
        {
            return Ok(id.clone());
        }
        *engine = None;
        let id = self.provision_with(ws_url, key, stop)?;
        *engine = Some((id.clone(), ws_url.to_owned()));
        Ok(id)
    }

    fn signed(
        &self,
        engine: &str,
        key: &Key,
        stop: &AtomicBool,
    ) -> Result<(String, String), Failed> {
        let signed = self.request(
            "GET",
            "/v1/convai/conversation/get-signed-url",
            &[("agent_id", engine), ("include_conversation_id", "true")],
            None,
            key,
            stop,
        )?;
        let url = signed["signed_url"]
            .as_str()
            .filter(|url| url.starts_with("wss://") && url.len() <= 4096)
            .context("ElevenLabs answered without a signed wss:// URL")?
            .to_owned();
        let conversation = signed["conversation_id"]
            .as_str()
            .or_else(|| conversation_in(&url))
            .filter(|id| conversation_id(id))
            .context("ElevenLabs answered without a conversation ID")?
            .to_owned();
        Ok((url, conversation))
    }
}

impl Engine for ElevenLabs {
    fn provision(&self, ws_url: &str, stop: &AtomicBool) -> Result<()> {
        let (key, _) = self.key(stop)?;
        self.engine(ws_url, &key, None, stop).map(|_| ())
    }

    fn mint(&self, ws_url: &str, stop: &AtomicBool) -> Result<Minted> {
        let (key, upstream_key) = self.key(stop)?;
        let engine = self.engine(ws_url, &key, None, stop)?;
        let (url, conversation) = match self.signed(&engine, &key, stop) {
            // The engine was deleted: keep it again, once.
            Err(Failed {
                status: Some(404), ..
            }) => {
                let engine = self.engine(ws_url, &key, Some(&engine), stop)?;
                self.signed(&engine, &key, stop)
            }
            signed => signed,
        }
        .map_err(|failed| failed.error.context("Starting a conversation"))?;
        Ok(Minted {
            url,
            conversation,
            expires_ms: now_ms() + MINTED_FOR.as_millis() as i64,
            upstream_key,
        })
    }
}

#[cfg(test)]
mod tests;

/// Why ElevenLabs refused, from its answer's `detail` (a sentence, `{status,
/// message}`, or a list of `{loc, msg}`): printable, at most 300 characters,
/// and never when it holds `key`.
fn refusal(answer: &Value, key: &str) -> Option<String> {
    let detail = &answer["detail"];
    let text = match detail {
        Value::String(text) => text.clone(),
        Value::Object(fields) => [&fields.get("status"), &fields.get("message")]
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
            .collect::<Vec<_>>()
            .join(": "),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                let at = item["loc"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|part| match part {
                        Value::String(part) => part.clone(),
                        other => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(".");
                format!("{at} {}", item["msg"].as_str().unwrap_or_default())
            })
            .collect::<Vec<_>>()
            .join("; "),
        _ => return None,
    };
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect();
    let text = text.trim().to_owned();
    (!text.is_empty() && (key.is_empty() || !text.contains(key))).then_some(text)
}
