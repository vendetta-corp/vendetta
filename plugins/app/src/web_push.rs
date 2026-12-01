//! Web Push for paired browsers, beside APNs: the same notices and wording,
//! encrypted for each browser's subscription (RFC 8291, `aes128gcm`) and
//! signed with the plugin's own VAPID key (RFC 8292), kept in its state.
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    aead, agreement, hkdf,
    rand::{SecureRandom, SystemRandom},
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    thread,
    time::Duration,
};

const KEY_FILE: &str = "web-push.json";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a push service holds a notice for a browser that is offline.
const TTL_SECONDS: u32 = 24 * 60 * 60;
/// The one record's size; a notice is far smaller.
const RECORD_SIZE: u32 = 4096;
const MAX_PLAINTEXT: usize = 3 * 1024;
const MAX_ENDPOINT: usize = 2048;
/// How long a VAPID token is valid; push services take at most a day.
const TOKEN_SECONDS: i64 = 12 * 60 * 60;

/// `[plugins.app.web_push]`: on unless turned off. Nothing is sent
/// until a browser subscribes from its Settings.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPushSettings {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Include a short message preview; otherwise only the chat and kind.
    #[serde(default = "yes")]
    pub preview: bool,
    /// The VAPID contact push services may use: a `mailto:` or `https://`
    /// URL. Without it, the app's public origin.
    pub subject: Option<String>,
}

impl Default for WebPushSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            preview: true,
            subject: None,
        }
    }
}

fn yes() -> bool {
    true
}

pub(crate) fn validate(settings: &WebPushSettings) -> Result<()> {
    if let Some(subject) = &settings.subject {
        ensure!(
            (subject.starts_with("mailto:") || subject.starts_with("https://"))
                && subject.len() <= 256
                && !subject.contains(|c: char| c.is_whitespace() || c.is_control()),
            "plugins.app.web_push.subject must be a mailto: or https:// URL"
        );
    }
    Ok(())
}

/// The VAPID subject for an app whose devices use `public_url`.
pub(crate) fn subject(settings: &WebPushSettings, public_url: &str) -> String {
    if let Some(subject) = &settings.subject {
        return subject.clone();
    }
    let host = public_url
        .strip_prefix("wss://")
        .unwrap_or(public_url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    format!("https://{host}")
}

/// A browser's push subscription, as `PushSubscription.toJSON()` gives it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Subscription {
    pub endpoint: String,
    /// The browser's P-256 public key, uncompressed, base64url.
    pub p256dh: String,
    /// Its 16-byte authentication secret, base64url.
    pub auth: String,
    /// The server key it was made with (`applicationServerKey`): only that
    /// key's holder can push to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl Subscription {
    /// Reads `{endpoint, keys: {p256dh, auth}}`, checking each part.
    pub(crate) fn parse(value: &serde_json::Value) -> Result<Self> {
        let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_owned();
        let subscription = Self {
            endpoint: text(&value["endpoint"]),
            p256dh: text(&value["keys"]["p256dh"]),
            auth: text(&value["keys"]["auth"]),
            key: None,
        };
        ensure!(subscription.valid(), "Invalid push subscription");
        Ok(subscription)
    }

    pub(crate) fn valid(&self) -> bool {
        valid_endpoint(&self.endpoint)
            && decode(&self.p256dh).is_some_and(|key| key.len() == 65 && key[0] == 4)
            && decode(&self.auth).is_some_and(|auth| auth.len() == 16)
    }
}

fn decode(text: &str) -> Option<Vec<u8>> {
    // Browsers give base64url without padding; tolerate padding anyway.
    URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok()
}

/// An `https://` push service, or a loopback `http://` stand-in for tests.
fn valid_endpoint(endpoint: &str) -> bool {
    let loopback = ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
        .iter()
        .any(|prefix| endpoint.starts_with(prefix));
    (endpoint.starts_with("https://") || loopback)
        && endpoint.len() <= MAX_ENDPOINT
        && !audience(endpoint).ends_with("://")
        && endpoint.bytes().all(|byte| byte.is_ascii_graphic())
}

/// The endpoint's origin, which a VAPID token names as its audience.
fn audience(endpoint: &str) -> String {
    let (scheme, rest) = endpoint.split_once("://").unwrap_or(("https", endpoint));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    format!("{scheme}://{host}")
}

/// The plugin's VAPID key pair, made once and kept in its state (0600).
pub(crate) struct Vapid {
    key: EcdsaKeyPair,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    /// The P-256 private key, PKCS#8, base64url.
    vapid_pkcs8: String,
}

impl Vapid {
    pub(crate) fn load_or_create(directory: &Path) -> Result<Self> {
        let path = directory.join(KEY_FILE);
        let rng = SystemRandom::new();
        let pkcs8 = match fs::read(&path) {
            Ok(bytes) => {
                let file: KeyFile =
                    serde_json::from_slice(&bytes).context("Invalid web push key file")?;
                decode(&file.vapid_pkcs8).context("Invalid web push key file")?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
                    .map_err(|_| anyhow!("Cannot make a web push key"))?;
                let file = KeyFile {
                    vapid_pkcs8: URL_SAFE_NO_PAD.encode(pkcs8.as_ref()),
                };
                write_private(directory, &path, &serde_json::to_vec(&file)?)?;
                pkcs8.as_ref().to_vec()
            }
            Err(error) => return Err(error).context("Cannot read the web push key"),
        };
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8, &rng)
            .map_err(|_| anyhow!("Invalid web push key"))?;
        Ok(Self { key })
    }

    /// The public key browsers subscribe with (`applicationServerKey`),
    /// uncompressed and base64url.
    pub(crate) fn public_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.key.public_key().as_ref())
    }

    /// The `Authorization` header for a request to `endpoint`.
    fn authorization(&self, endpoint: &str, subject: &str) -> Result<String> {
        let header = URL_SAFE_NO_PAD.encode(json!({"typ":"JWT","alg":"ES256"}).to_string());
        let claims = URL_SAFE_NO_PAD.encode(
            json!({
                "aud": audience(endpoint),
                "exp": crate::app_devices::now_ms() / 1000 + TOKEN_SECONDS,
                "sub": subject,
            })
            .to_string(),
        );
        let message = format!("{header}.{claims}");
        let signature = self
            .key
            .sign(&SystemRandom::new(), message.as_bytes())
            .map_err(|_| anyhow!("Web push token signing failed"))?;
        Ok(format!(
            "vapid t={message}.{}, k={}",
            URL_SAFE_NO_PAD.encode(signature.as_ref()),
            self.public_key()
        ))
    }
}

fn write_private(directory: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = directory.join(format!(".{KEY_FILE}.tmp"));
    let _ = fs::remove_file(&temporary);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .context("Cannot keep the web push key")?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    File::open(directory)?.sync_all()?;
    Ok(())
}

/// What the service worker shows: the APNs notice's wording and chat.
pub(crate) fn payload(preview: bool, notice: &crate::apns::Notice) -> String {
    let (title, body) = crate::apns::wording(preview, notice);
    json!({
        "title": title,
        "subtitle": notice.subtitle,
        "body": body,
        "topic": notice.topic,
        "fleet_key": notice.fleet_key,
        "message": notice.message,
        "question": notice.question,
        "alert": notice.sound,
        "badge": notice.badge,
    })
    .to_string()
}

struct Len(usize);

impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn hkdf(salt: &[u8], secret: &[u8], info: &[&[u8]], len: usize) -> Result<Vec<u8>> {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(secret);
    let okm = prk
        .expand(info, Len(len))
        .map_err(|_| anyhow!("HKDF failed"))?;
    let mut out = vec![0; len];
    okm.fill(&mut out).map_err(|_| anyhow!("HKDF failed"))?;
    Ok(out)
}

/// One `aes128gcm` record for a browser (RFC 8291 and 8188): a fresh key
/// pair and salt each time, the header naming the sender's public key.
pub(crate) fn encrypt(subscription: &Subscription, plaintext: &[u8]) -> Result<Vec<u8>> {
    ensure!(plaintext.len() <= MAX_PLAINTEXT, "The notice is too large");
    let browser = decode(&subscription.p256dh).context("Invalid push subscription")?;
    let auth = decode(&subscription.auth).context("Invalid push subscription")?;
    let rng = SystemRandom::new();
    let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng)
        .map_err(|_| anyhow!("Cannot make a push key"))?;
    let public = private
        .compute_public_key()
        .map_err(|_| anyhow!("Cannot make a push key"))?;
    let public = public.as_ref().to_vec();
    let shared = agreement::agree_ephemeral(
        private,
        &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &browser),
        |secret| secret.to_vec(),
    )
    .map_err(|_| anyhow!("Invalid push subscription key"))?;
    let mut salt = [0u8; 16];
    rng.fill(&mut salt)
        .map_err(|_| anyhow!("Cannot make a push salt"))?;
    let ikm = hkdf(&auth, &shared, &[b"WebPush: info\0", &browser, &public], 32)?;
    let cek = hkdf(&salt, &ikm, &[b"Content-Encoding: aes128gcm\0"], 16)?;
    let nonce = hkdf(&salt, &ikm, &[b"Content-Encoding: nonce\0"], 12)?;
    let key = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_128_GCM, &cek).map_err(|_| anyhow!("AES key"))?,
    );
    let mut record = plaintext.to_vec();
    // The last (and only) record's delimiter.
    record.push(2);
    key.seal_in_place_append_tag(
        aead::Nonce::try_assume_unique_for_key(&nonce).map_err(|_| anyhow!("Nonce"))?,
        aead::Aad::empty(),
        &mut record,
    )
    .map_err(|_| anyhow!("Push encryption failed"))?;
    let mut body = salt.to_vec();
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(public.len() as u8);
    body.extend_from_slice(&public);
    body.extend_from_slice(&record);
    Ok(body)
}

pub(crate) fn start(
    settings: WebPushSettings,
    subject: String,
    vapid: Arc<Vapid>,
    store: crate::app_devices::Store,
    stop: Arc<AtomicBool>,
) -> Result<SyncSender<crate::apns::Notice>> {
    let (sender, receiver) = sync_channel(64);
    thread::Builder::new()
        .name("app-web-push".into())
        .spawn(move || worker(settings, subject, vapid, store, stop, receiver))?;
    Ok(sender)
}

enum Delivery {
    Sent,
    /// The browser unsubscribed, or the service forgot it.
    Gone,
    Rejected(u16),
}

fn worker(
    settings: WebPushSettings,
    subject: String,
    vapid: Arc<Vapid>,
    store: crate::app_devices::Store,
    stop: Arc<AtomicBool>,
    receiver: Receiver<crate::apns::Notice>,
) {
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .max_response_header_size(16 * 1024)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    while !stop.load(Ordering::Acquire) {
        let notice = match receiver.recv_timeout(Duration::from_millis(500)) {
            Ok(notice) => notice,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Browsers must show every push (Safari revokes a subscription that
        // shows none), so a clear never goes to one: an open page closes stale
        // notices itself as reads and answers reach it.
        if notice.is_clear() {
            continue;
        }
        let Ok(devices) = store.read() else {
            continue;
        };
        let own = vapid.public_key();
        let targets: Vec<_> = devices
            .devices
            .iter()
            .filter(|device| !notice.except.contains(&device.id))
            .filter_map(|device| {
                device
                    .web_push
                    .clone()
                    .map(|subscription| (device.id.clone(), subscription))
            })
            .filter(|(_, subscription)| {
                signs(
                    &own,
                    subscription,
                    notice.quiet,
                    devices.web_push_coordinator.as_deref(),
                )
            })
            .collect();
        if targets.is_empty() {
            continue;
        }
        let payload = payload(settings.preview, &notice);
        let urgent = notice.question || notice.sound.is_some();
        for (device, subscription) in targets {
            match deliver(&agent, &vapid, &subject, &subscription, &payload, urgent) {
                Ok(Delivery::Sent) => {}
                Ok(Delivery::Gone) => {
                    let _ = store.update(|devices| {
                        if let Some(record) = devices.devices.iter_mut().find(|d| d.id == device)
                            && record.web_push.as_ref() == Some(&subscription)
                        {
                            record.web_push = None;
                        }
                        Ok(())
                    });
                }
                Ok(Delivery::Rejected(status)) => {
                    eprintln!("Web push rejected by the push service (HTTP {status})")
                }
                Err(_) => eprintln!("Web push delivery failed; it is not retried"),
            }
        }
    }
}

/// Whether this app pushes to `subscription`: only to one made with its
/// own key, and while quiet (linked) only when the coordinator's app,
/// which pushes for the fleet, holds another key and so can't.
pub(crate) fn signs(
    own: &str,
    subscription: &Subscription,
    quiet: bool,
    coordinator: Option<&str>,
) -> bool {
    subscription.key.as_deref().unwrap_or(own) == own
        && (!quiet || coordinator.is_some_and(|coordinator| coordinator != own))
}

fn deliver(
    agent: &ureq::Agent,
    vapid: &Vapid,
    subject: &str,
    subscription: &Subscription,
    payload: &str,
    urgent: bool,
) -> Result<Delivery> {
    ensure!(subscription.valid(), "Invalid push subscription");
    let body = encrypt(subscription, payload.as_bytes())?;
    let mut authorization =
        ureq::http::HeaderValue::from_str(&vapid.authorization(&subscription.endpoint, subject)?)?;
    authorization.set_sensitive(true);
    let response = agent
        .post(&subscription.endpoint)
        .header("Authorization", authorization)
        .header("TTL", TTL_SECONDS.to_string())
        .header("Urgency", if urgent { "high" } else { "normal" })
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/octet-stream")
        .send(&body[..])
        // Error sources can echo the URL, which is the browser's secret.
        .map_err(|_| anyhow!("The push service could not be reached"))?;
    Ok(match response.status().as_u16() {
        200..=299 => Delivery::Sent,
        404 | 410 => Delivery::Gone,
        status => Delivery::Rejected(status),
    })
}

#[cfg(test)]
mod tests;
