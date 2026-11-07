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

/// `[plugins.messaging.app.web_push]`: on unless turned off. Nothing is sent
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
            "plugins.messaging.app.web_push.subject must be a mailto: or https:// URL"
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
}

impl Subscription {
    /// Reads `{endpoint, keys: {p256dh, auth}}`, checking each part.
    pub(crate) fn parse(value: &serde_json::Value) -> Result<Self> {
        let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_owned();
        let subscription = Self {
            endpoint: text(&value["endpoint"]),
            p256dh: text(&value["keys"]["p256dh"]),
            auth: text(&value["keys"]["auth"]),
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
        "body": body,
        "topic": notice.topic,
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
        let Ok(devices) = store.read() else {
            continue;
        };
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
mod tests {
    use super::*;
    use crate::apns::Notice;
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpListener;

    /// A browser's side: its key pair and secret, and decryption by the RFC.
    struct Browser {
        private: agreement::EphemeralPrivateKey,
        subscription: Subscription,
    }

    fn browser(endpoint: &str) -> Browser {
        let rng = SystemRandom::new();
        let private =
            agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let public = private.compute_public_key().unwrap();
        let mut auth = [0u8; 16];
        rng.fill(&mut auth).unwrap();
        Browser {
            subscription: Subscription {
                endpoint: endpoint.into(),
                p256dh: URL_SAFE_NO_PAD.encode(public.as_ref()),
                auth: URL_SAFE_NO_PAD.encode(auth),
            },
            private,
        }
    }

    fn decrypt(browser: Browser, body: &[u8]) -> Vec<u8> {
        let (salt, rest) = body.split_at(16);
        assert_eq!(&rest[..4], &RECORD_SIZE.to_be_bytes());
        let id_len = rest[4] as usize;
        let (sender, record) = rest[5..].split_at(id_len);
        let ua = decode(&browser.subscription.p256dh).unwrap();
        let auth = decode(&browser.subscription.auth).unwrap();
        let shared = agreement::agree_ephemeral(
            browser.private,
            &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, sender),
            |secret| secret.to_vec(),
        )
        .unwrap();
        let ikm = hkdf(&auth, &shared, &[b"WebPush: info\0", &ua, sender], 32).unwrap();
        let cek = hkdf(salt, &ikm, &[b"Content-Encoding: aes128gcm\0"], 16).unwrap();
        let nonce = hkdf(salt, &ikm, &[b"Content-Encoding: nonce\0"], 12).unwrap();
        let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek).unwrap());
        let mut record = record.to_vec();
        let plain = key
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(&nonce).unwrap(),
                aead::Aad::empty(),
                &mut record,
            )
            .unwrap();
        assert_eq!(plain.last(), Some(&2), "the last record's delimiter");
        plain[..plain.len() - 1].to_vec()
    }

    fn notice(body: &str) -> Notice {
        Notice {
            title: "Build".into(),
            body: body.into(),
            topic: Some("42".into()),
            question: false,
            badge: 3,
            sound: None,
            except: Vec::new(),
        }
    }

    #[test]
    fn encrypts_for_the_browser_alone() {
        let browser = browser("https://push.example/send/abc");
        let subscription = browser.subscription.clone();
        let sealed = encrypt(&subscription, b"{\"hello\":1}").unwrap();
        assert_eq!(sealed.len(), 16 + 4 + 1 + 65 + 11 + 1 + 16);
        assert_eq!(decrypt(browser, &sealed), b"{\"hello\":1}");
        // Each notice has its own salt and key.
        assert_ne!(
            encrypt(&subscription, b"x").unwrap()[..86],
            encrypt(&subscription, b"x").unwrap()[..86]
        );
        assert!(encrypt(&subscription, &[b'x'; MAX_PLAINTEXT + 1]).is_err());
    }

    #[test]
    fn payload_words_notices_as_apns_does() {
        let shown: serde_json::Value =
            serde_json::from_str(&payload(true, &notice("Done."))).unwrap();
        assert_eq!(
            shown,
            json!({"title":"Build","body":"Done.","topic":"42","question":false,"alert":null,"badge":3})
        );
        let hidden: serde_json::Value =
            serde_json::from_str(&payload(false, &notice("Done."))).unwrap();
        assert_eq!(hidden["body"], "New message");
        let mut question = notice("Which one?");
        question.question = true;
        let hidden: serde_json::Value = serde_json::from_str(&payload(false, &question)).unwrap();
        assert_eq!(hidden["body"], "Question waiting");
        let mut alert = notice("Start set 3");
        alert.sound = Some(crate::app_wire::AlertSound::Bell);
        let shown: serde_json::Value = serde_json::from_str(&payload(true, &alert)).unwrap();
        assert_eq!(shown["alert"], "bell");
        let long: serde_json::Value =
            serde_json::from_str(&payload(true, &notice(&"a".repeat(400)))).unwrap();
        assert_eq!(long["body"].as_str().unwrap().chars().count(), 151);
    }

    #[test]
    fn subscriptions_and_settings_are_checked() {
        let good = browser("https://fcm.googleapis.com/fcm/send/x").subscription;
        let value = json!({"endpoint": good.endpoint, "expirationTime": null,
                           "keys": {"p256dh": good.p256dh, "auth": good.auth}});
        assert_eq!(Subscription::parse(&value).unwrap(), good);
        for endpoint in [
            "http://push.example/x",
            "https://",
            "ftp://push.example/x",
            "https://push.example/a b",
            "http://127.0.0.2:80/x",
        ] {
            let mut bad = value.clone();
            bad["endpoint"] = json!(endpoint);
            assert!(Subscription::parse(&bad).is_err(), "{endpoint}");
        }
        assert!(Subscription::parse(&json!({"endpoint":"http://127.0.0.1:9/x","keys":{"p256dh":good.p256dh,"auth":good.auth}})).is_ok());
        let mut bad = value.clone();
        bad["keys"]["auth"] = json!("AAAA");
        assert!(Subscription::parse(&bad).is_err());
        let mut bad = value;
        bad["keys"]["p256dh"] = json!(good.auth);
        assert!(Subscription::parse(&bad).is_err());

        assert_eq!(
            audience("https://push.example:8443/send/x?y"),
            "https://push.example:8443"
        );
        let defaults = WebPushSettings::default();
        assert_eq!(
            subject(&defaults, "wss://box.tail.ts.net/v1"),
            "https://box.tail.ts.net"
        );
        assert!(validate(&defaults).is_ok());
        for (value, ok) in [
            ("mailto:me@x.dev", true),
            ("https://x.dev", true),
            ("me@x.dev", false),
        ] {
            let settings = WebPushSettings {
                subject: Some(value.into()),
                ..WebPushSettings::default()
            };
            assert_eq!(validate(&settings).is_ok(), ok, "{value}");
        }
    }

    #[test]
    fn keeps_one_private_key() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let first = Vapid::load_or_create(dir.path()).unwrap();
        let again = Vapid::load_or_create(dir.path()).unwrap();
        assert_eq!(first.public_key(), again.public_key());
        assert_eq!(decode(&first.public_key()).unwrap().len(), 65);
        let mode = fs::metadata(dir.path().join(KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::write(dir.path().join(KEY_FILE), b"{}").unwrap();
        assert!(Vapid::load_or_create(dir.path()).is_err());
    }

    /// A push service on loopback: answers each request with the next status
    /// and keeps what it got.
    type Request = (Vec<(String, String)>, Vec<u8>);

    fn stand_in(statuses: Vec<u16>) -> (String, Receiver<Request>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/push/abc", listener.local_addr().unwrap());
        let (sender, receiver) = sync_channel(16);
        thread::spawn(move || {
            for (stream, status) in listener.incoming().zip(statuses) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut headers = Vec::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(": ") {
                        headers.push((name.to_ascii_lowercase(), value.to_owned()));
                    } else {
                        headers.push((":request".into(), line.to_owned()));
                    }
                }
                let length: usize = headers
                    .iter()
                    .find(|(name, _)| name == "content-length")
                    .map_or(0, |(_, value)| value.parse().unwrap());
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                sender.send((headers, body)).unwrap();
            }
        });
        (endpoint, receiver)
    }

    fn device(id: &str, subscription: Subscription) -> crate::app_devices::Device {
        crate::app_devices::Device {
            id: id.into(),
            name: id.into(),
            token_sha256: "0".repeat(64),
            created_ms: 0,
            last_seen_ms: 0,
            push: None,
            web_push: Some(subscription),
        }
    }

    #[test]
    fn delivers_signed_encrypted_notices_and_forgets_gone_browsers() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        fs::create_dir(&state).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let vapid = Arc::new(Vapid::load_or_create(&state).unwrap());
        let store = crate::app_devices::Store::new(state.clone());
        let (endpoint, received) = stand_in(vec![201, 410, 201]);
        let reading = browser(&endpoint);
        let watching = browser(&endpoint.replace("abc", "watching"));
        store
            .update(|devices| {
                devices
                    .devices
                    .push(device("phone", reading.subscription.clone()));
                devices
                    .devices
                    .push(device("desk", watching.subscription.clone()));
                Ok(())
            })
            .unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let sender = start(
            WebPushSettings::default(),
            "mailto:owner@x.dev".into(),
            vapid.clone(),
            store.clone(),
            stop.clone(),
        )
        .unwrap();
        let mut question = notice("Which one?");
        question.question = true;
        question.except = vec!["desk".into()];
        sender.send(question.clone()).unwrap();
        let (headers, body) = received.recv_timeout(Duration::from_secs(10)).unwrap();
        let header = |name: &str| {
            headers
                .iter()
                .find(|(found, _)| found == name)
                .map(|(_, value)| value.clone())
                .unwrap_or_default()
        };
        assert_eq!(header(":request"), "POST /push/abc HTTP/1.1");
        assert_eq!(header("content-encoding"), "aes128gcm");
        assert_eq!(header("ttl"), TTL_SECONDS.to_string());
        assert_eq!(header("urgency"), "high");
        // The token is ours, for this service, and the key is the one browsers subscribed with.
        let authorization = header("authorization");
        let (token, key) = authorization
            .strip_prefix("vapid t=")
            .unwrap()
            .split_once(", k=")
            .unwrap();
        assert_eq!(key, vapid.public_key());
        let (message, signature) = token.rsplit_once('.').unwrap();
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, decode(key).unwrap())
            .verify(message.as_bytes(), &decode(signature).unwrap())
            .unwrap();
        let claims: serde_json::Value =
            serde_json::from_slice(&decode(message.split('.').nth(1).unwrap()).unwrap()).unwrap();
        assert_eq!(claims["aud"], audience(&endpoint));
        assert_eq!(claims["sub"], "mailto:owner@x.dev");
        assert!(claims["exp"].as_i64().unwrap() > crate::app_devices::now_ms() / 1000);
        let shown: serde_json::Value = serde_json::from_slice(&decrypt(reading, &body)).unwrap();
        assert_eq!(
            shown,
            serde_json::from_str::<serde_json::Value>(&payload(true, &question)).unwrap()
        );

        // The service says the browser is gone: its subscription goes, the device stays.
        sender.send(notice("Done.")).unwrap();
        received.recv_timeout(Duration::from_secs(10)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let devices = store.read().unwrap();
            let phone = devices.devices.iter().find(|d| d.id == "phone").unwrap();
            if phone.web_push.is_none() {
                assert!(
                    devices
                        .devices
                        .iter()
                        .any(|d| d.id == "desk" && d.web_push.is_some())
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the gone subscription stayed"
            );
            thread::sleep(Duration::from_millis(20));
        }
        stop.store(true, Ordering::Release);
    }
}
