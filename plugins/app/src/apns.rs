//! Apple Push Notification delivery for paired devices. The provider JWT is
//! signed in-process and handed to curl's HTTP/2 client through stdin, so
//! neither the key nor the token appears in process arguments.
use anyhow::{Context, Result, bail, ensure};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::{
        Arc, Condvar, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_credentials::TokenSource;
use vendetta_protocol_rt::QUIET;

const PREVIEW_CHARS: usize = 150;
const TOKEN_LIFETIME: Duration = Duration::from_secs(40 * 60);
const REQUEST_TIMEOUT: &str = "15";

/// `[plugins.app.apns]`: push notifications to the iPhone app through Apple.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApnsSettings {
    /// Your Apple Developer team ID, 10 characters.
    pub team_id: String,
    /// The APNs key's ID, 10 characters.
    pub key_id: String,
    /// The apps' bundle identifiers. A device pushes under the one it registered
    /// from; a device that did not say gets the first.
    pub topics: Vec<String>,
    /// The APNs `.p8` key, in PEM form: from the environment, a command, or the
    /// password manager.
    pub key: TokenSource,
    /// Include a short message preview; otherwise only the chat and what happened.
    #[serde(default = "preview_default")]
    pub preview: bool,
    /// A loopback `http://` stand-in pushes go to instead of Apple: a test's own.
    #[serde(skip)]
    pub(crate) stand_in: Option<String>,
}

fn preview_default() -> bool {
    true
}

pub(crate) fn validate(settings: &ApnsSettings) -> Result<()> {
    for (field, value, len) in [
        ("team_id", &settings.team_id, 10),
        ("key_id", &settings.key_id, 10),
    ] {
        ensure!(
            value.len() == len && value.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "plugins.app.apns.{field} must be a {len}-character Apple identifier"
        );
    }
    ensure!(
        !settings.topics.is_empty() && settings.topics.iter().all(|topic| valid_bundle(topic)),
        "plugins.app.apns.topics must list the apps' bundle identifiers"
    );
    settings.key.validate()
}

pub(crate) fn valid_bundle(bundle: &str) -> bool {
    !bundle.is_empty()
        && bundle.len() <= 155
        && bundle
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
}

/// The APNs topic for a device: its app's bundle identifier when configured.
pub(crate) fn topic_for<'a>(
    settings: &'a ApnsSettings,
    push: &crate::app_devices::PushToken,
) -> Option<&'a str> {
    match &push.bundle {
        Some(bundle) => settings
            .topics
            .iter()
            .find(|topic| *topic == bundle)
            .map(String::as_str),
        None => settings.topics.first().map(String::as_str),
    }
}

/// One agent message, approval, or question to announce.
#[derive(Clone, Debug)]
pub(crate) struct Notice {
    pub title: String,
    pub body: String,
    pub topic: Option<String>,
    /// The chat's conversation as every endpoint of the fleet names it: a device
    /// on another endpoint, whose `topic` ids differ, opens the chat by it.
    pub fleet_key: Option<String>,
    /// This worker's id, whose `topic` ids those are; none on a coordinator.
    pub worker: Option<String>,
    pub question: bool,
    /// A reply its agent flagged for the owner (`vendetta agent notify`).
    pub flagged: bool,
    pub badge: usize,
    /// An agent's alert plays its own sound, time-sensitive.
    pub sound: Option<crate::app_wire::AlertSound>,
    /// Devices that get it live instead.
    pub except: Vec<String>,
    /// A note that mentions this person: its author's display name.
    pub mention: Option<String>,
    /// The chat's project, shown under the title, as the apps show it.
    pub subtitle: Option<String>,
    /// The message it announces, so devices remove it once it is read or answered.
    pub message: Option<String>,
    /// Not an announcement but a clear: the delivered notices to remove, and
    /// `badge`, the unread count now. Nothing shows and nothing sounds.
    pub clear: Vec<Cleared>,
    /// Sent while this worker is linked to a coordinator, whose app pushes:
    /// only browser subscriptions the coordinator can't sign for get it.
    pub quiet: bool,
}

/// Delivered notices a clear removes: a chat's up to a message, as a read
/// marks it, or one message, as a question or approval is answered.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Cleared {
    pub topic: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upto: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl Notice {
    /// A clear for every device: those notices go, and the badge shows `badge`.
    pub(crate) fn clearing(clear: Vec<Cleared>, badge: usize, worker: Option<String>) -> Self {
        Self {
            title: String::new(),
            body: String::new(),
            topic: None,
            fleet_key: None,
            worker,
            question: false,
            flagged: false,
            badge,
            sound: None,
            except: Vec::new(),
            mention: None,
            subtitle: None,
            message: None,
            clear,
            quiet: false,
        }
    }

    /// Only what needs the owner rings: a question, an approval, a secret
    /// request (all `question`), a mention, a flagged reply, or an alert. Any
    /// other reply arrives silently.
    pub(crate) fn rings(&self) -> bool {
        self.question || self.flagged || self.mention.is_some() || self.sound.is_some()
    }

    pub(crate) fn is_clear(&self) -> bool {
        !self.clear.is_empty()
    }
}

/// The provider token both push threads share: Apple refuses one that
/// changes more often than every 20 minutes.
pub(crate) type SharedSigner = Arc<std::sync::Mutex<Signer>>;

/// How the provider key loads: each try's bound, and the waits after a
/// failure, doubling up to `max`. With no computer linked to read it through
/// the waits stay at `first`, and a push waits up to `push` for the key.
#[derive(Clone, Copy)]
pub(crate) struct KeyRetry {
    pub bound: Duration,
    pub first: Duration,
    pub max: Duration,
    pub push: Duration,
}

/// What the coordinator answers while no computer is linked to read a secret.
const UNREACHABLE: &str = "coordinator_unreachable";

/// The key, once loaded, and what its loader and a waiting push tell each other.
#[derive(Default)]
struct Keys {
    key: OnceLock<EcdsaKeyPair>,
    loading: std::sync::Mutex<Loading>,
    changed: Condvar,
}

#[derive(Default)]
struct Loading {
    /// The last try failed for want of a linked computer.
    unreachable: bool,
    /// A push asks for a try now.
    asked: bool,
}

impl Keys {
    /// Where the last try found no computer to read through: asks for one now,
    /// and waits up to `within` for the key. Any other failure waits for nothing.
    fn wanted(&self, within: Duration, stop: &AtomicBool) {
        let mut loading = self.loading.lock().unwrap();
        if self.key.get().is_some() || !loading.unreachable {
            return;
        }
        loading.asked = true;
        self.changed.notify_all();
        let until = Instant::now() + within;
        while self.key.get().is_none() && loading.unreachable && !stop.load(Ordering::Acquire) {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            loading = self
                .changed
                .wait_timeout(loading, left.min(QUIET))
                .unwrap()
                .0;
        }
    }
}

/// A password manager under load can take half a minute to answer.
const KEY_RETRY: KeyRetry = KeyRetry {
    bound: Duration::from_secs(60),
    first: Duration::from_secs(5),
    max: Duration::from_secs(5 * 60),
    push: Duration::from_secs(10),
};

/// The signer both push threads share, its key loading in the background
/// from now until it loads or `stop`.
pub(crate) fn signer(settings: &ApnsSettings, stop: Arc<AtomicBool>) -> Result<SharedSigner> {
    validate(settings)?;
    let source = settings.key.clone();
    let load = move |stop: &AtomicBool, until: Instant| source.load_with_limits(stop, until, 4096);
    signer_with(load, stop, KEY_RETRY)
}

fn signer_with(
    load: impl Fn(&AtomicBool, Instant) -> Result<String> + Send + 'static,
    stop: Arc<AtomicBool>,
    retry: KeyRetry,
) -> Result<SharedSigner> {
    let keys = Arc::new(Keys::default());
    let loading = keys.clone();
    thread::Builder::new()
        .name("apns-key".into())
        .spawn(move || load_key(&load, &stop, &retry, &loading))?;
    Ok(Arc::new(std::sync::Mutex::new(Signer {
        keys,
        wait: retry.push,
        cached: None,
    })))
}

/// Loads the key once, each try within `retry.bound`, waiting longer after
/// each failure; kept for the plugin's life once loaded. One for want of a
/// linked computer does not lengthen the wait.
fn load_key(
    load: &impl Fn(&AtomicBool, Instant) -> Result<String>,
    stop: &AtomicBool,
    retry: &KeyRetry,
    keys: &Keys,
) {
    let (mut said, mut failures) = (false, 0u32);
    while !stop.load(Ordering::Acquire) {
        let loaded = load(stop, Instant::now() + retry.bound).and_then(|pem| parse_key(&pem));
        let mut loading = keys.loading.lock().unwrap();
        let error = match loaded {
            Ok(pair) => {
                let _ = keys.key.set(pair);
                loading.unreachable = false;
                keys.changed.notify_all();
                if said {
                    eprintln!("App push: the APNs provider key loaded");
                }
                return;
            }
            Err(error) => format!("{error:#}"),
        };
        loading.unreachable = error.contains(UNREACHABLE);
        let wait = if loading.unreachable {
            retry.first
        } else {
            failures += 1;
            retry
                .first
                .saturating_mul(1 << (failures - 1).min(16))
                .min(retry.max)
        };
        keys.changed.notify_all();
        if !said {
            said = true;
            eprintln!(
                "App push unavailable: the APNs provider key could not be loaded \
                 ({error}); trying again in {} s",
                wait.as_secs()
            );
        }
        let until = Instant::now() + wait;
        while !stop.load(Ordering::Acquire) && !loading.asked {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            loading = keys
                .changed
                .wait_timeout(loading, left.min(QUIET))
                .unwrap()
                .0;
        }
        loading.asked = false;
    }
}

pub(crate) fn start(
    settings: ApnsSettings,
    store: crate::app_devices::Store,
    signer: SharedSigner,
    stop: Arc<AtomicBool>,
) -> Result<SyncSender<Notice>> {
    validate(&settings)?;
    let (sender, receiver) = sync_channel(64);
    thread::Builder::new()
        .name("app-push".into())
        .spawn(move || worker(settings, store, signer, stop, receiver))?;
    Ok(sender)
}

pub(crate) struct Signer {
    keys: Arc<Keys>,
    wait: Duration,
    cached: Option<(Instant, String)>,
}

fn worker(
    settings: ApnsSettings,
    store: crate::app_devices::Store,
    signer: SharedSigner,
    stop: Arc<AtomicBool>,
    receiver: Receiver<Notice>,
) {
    // Devices told of once: a stale pairing is skipped on every push.
    let mut skipped = std::collections::HashSet::new();
    while !stop.load(Ordering::Acquire) {
        let notice = match receiver.recv_timeout(QUIET) {
            Ok(notice) => notice,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let chat = notice.topic.as_deref().unwrap_or("root");
        // Linked: the coordinator's app pushes to every iPhone.
        if notice.quiet {
            if !notice.is_clear() {
                eprintln!("App push skipped for topic {chat}: linked to coordinator");
            }
            continue;
        }
        let Ok(devices) = store.read() else {
            continue;
        };
        let targets: Vec<_> = devices
            .devices
            .iter()
            .filter(|device| !notice.except.contains(&device.id))
            .filter_map(|device| device.push.clone().map(|push| (device.id.clone(), push)))
            .collect();
        if targets.is_empty() {
            if !notice.is_clear() {
                eprintln!("App push skipped for topic {chat}: no eligible push devices");
            }
            continue;
        }
        // Until the key loads (its loader says why not), notices are not sent.
        // One that waits for a computer to link is asked for now.
        let (keys, wait) = {
            let signer = signer.lock().unwrap();
            (signer.keys.clone(), signer.wait)
        };
        keys.wanted(wait, &stop);
        let Ok(jwt) = signer.lock().unwrap().token(&settings) else {
            if !notice.is_clear() {
                eprintln!("App push skipped for topic {chat}: APNs key not loaded");
            }
            continue;
        };
        let payload = payload(&settings, &notice);
        for (device, push) in targets {
            let Some(topic) = topic_for(&settings, &push) else {
                if let Some(line) = skipped_once(&mut skipped, &device) {
                    eprintln!("{line}");
                }
                continue;
            };
            match deliver(&Request {
                topic,
                jwt: &jwt,
                token: &push.token,
                sandbox: push.sandbox,
                push_type: "alert",
                stand_in: settings.stand_in.as_deref(),
                // A clear shows nothing, so it waits for the device's convenience.
                priority: if notice.is_clear() { 5 } else { 10 },
                payload: &payload,
            }) {
                Ok(Delivery::Sent) => {
                    let short: String = device.chars().take(8).collect();
                    let kind = if notice.is_clear() { "clear" } else { "alert" };
                    eprintln!("App push ({kind}) for topic {chat} sent to device {short}");
                }
                Ok(Delivery::Unregistered) => {
                    let _ = store.update(|devices| {
                        if let Some(record) = devices.devices.iter_mut().find(|d| d.id == device)
                            && record.push.as_ref() == Some(&push)
                        {
                            record.push = None;
                        }
                        Ok(())
                    });
                }
                Ok(Delivery::Rejected(status)) => {
                    if status == 403 {
                        signer.lock().unwrap().forget();
                    }
                    eprintln!("App push rejected by APNs (HTTP {status})");
                }
                Err(_) => eprintln!("App push delivery failed; it is not retried"),
            }
        }
    }
}

impl Signer {
    /// After APNs refuses the token: the next push signs a new one.
    pub(crate) fn forget(&mut self) {
        self.cached = None;
    }

    /// The provider token, at once: Err while the key is still loading.
    pub(crate) fn token(&mut self, settings: &ApnsSettings) -> Result<String> {
        if let Some((at, token)) = &self.cached
            && at.elapsed() < TOKEN_LIFETIME
        {
            return Ok(token.clone());
        }
        let Some(key) = self.keys.key.get() else {
            bail!("The APNs provider key is not loaded yet");
        };
        let token = jwt(key, &settings.team_id, &settings.key_id)?;
        self.cached = Some((Instant::now(), token.clone()));
        Ok(token)
    }
}

pub(crate) fn parse_key(pem: &str) -> Result<EcdsaKeyPair> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("-----") && !line.is_empty())
        .collect();
    let der = STANDARD.decode(body).context("Invalid APNs key encoding")?;
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &SystemRandom::new())
        .map_err(|_| anyhow::anyhow!("Invalid APNs provider key"))
}

pub(crate) fn jwt(key: &EcdsaKeyPair, team_id: &str, key_id: &str) -> Result<String> {
    let header = URL_SAFE_NO_PAD.encode(json!({"alg":"ES256","kid":key_id}).to_string());
    let claims = URL_SAFE_NO_PAD
        .encode(json!({"iss":team_id,"iat":crate::app_devices::now_ms() / 1000}).to_string());
    let message = format!("{header}.{claims}");
    let signature = key
        .sign(&SystemRandom::new(), message.as_bytes())
        .map_err(|_| anyhow::anyhow!("APNs token signing failed"))?;
    Ok(format!(
        "{message}.{}",
        URL_SAFE_NO_PAD.encode(signature.as_ref())
    ))
}

fn truncate(text: &str, limit: usize) -> String {
    let text = text.trim();
    let mut out: String = text.chars().take(limit).collect();
    if out.len() < text.len() {
        out.push('…');
    }
    out
}

/// A notice's title and body as every push channel words them: a short
/// preview when allowed, else what kind of message waits.
pub(crate) fn wording(preview: bool, notice: &Notice) -> (String, String) {
    let body = if preview && !notice.body.trim().is_empty() {
        truncate(&notice.body, PREVIEW_CHARS)
    } else if let Some(author) = &notice.mention {
        format!("{author} mentioned you")
    } else if notice.question {
        "Question waiting".into()
    } else if notice.sound.is_some() {
        "Alert".into()
    } else {
        "New message".into()
    };
    (truncate(&notice.title, 80), body)
}

pub(crate) fn payload(settings: &ApnsSettings, notice: &Notice) -> String {
    if notice.is_clear() {
        // Updates the badge as it lands; the app, woken, removes those notices.
        let mut payload = json!({
            "aps": {"badge": notice.badge, "content-available": 1},
            "clear": notice.clear,
        });
        if let Some(worker) = &notice.worker {
            payload["worker"] = json!(worker);
        }
        return payload.to_string();
    }
    let (title, body) = wording(settings.preview, notice);
    let mut alert = json!({"title": title, "body": body});
    if let Some(subtitle) = &notice.subtitle {
        alert["subtitle"] = json!(truncate(subtitle, 60));
    }
    let mut aps = json!({
        "alert": alert,
        "badge": notice.badge,
        "thread-id": notice.topic.clone().unwrap_or_else(|| "root".into()),
    });
    if notice.rings() {
        aps["sound"] = json!("default");
    }
    if notice.question {
        aps["category"] = json!("QUESTION");
        aps["interruption-level"] = json!("time-sensitive");
    }
    // The app bundles one sound file for each alert sound.
    if let Some(sound) = notice.sound {
        let name = serde_json::to_value(sound).unwrap_or_default();
        aps["sound"] = json!(format!("alert-{}.wav", name.as_str().unwrap_or("ping")));
        aps["interruption-level"] = json!("time-sensitive");
    }
    let mut payload = json!({"aps": aps, "topic": notice.topic, "message": notice.message});
    if let Some(key) = &notice.fleet_key {
        payload["fleet_key"] = json!(key);
    }
    if let Some(worker) = &notice.worker {
        payload["worker"] = json!(worker);
    }
    payload.to_string()
}

pub(crate) enum Delivery {
    Sent,
    Unregistered,
    Rejected(u16),
}

/// Quote a value for curl's `--config` syntax.
fn quoted(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// One push: the APNs topic, provider token, device or activity token, and
/// what to send.
pub(crate) struct Request<'a> {
    pub topic: &'a str,
    pub jwt: &'a str,
    pub token: &'a str,
    pub sandbox: bool,
    /// `alert` or `liveactivity`.
    pub push_type: &'a str,
    /// The settings' stand-in for Apple, a test's.
    pub stand_in: Option<&'a str>,
    /// 10 now, 5 when the device likes (a Live Activity's, not budgeted).
    pub priority: u8,
    pub payload: &'a str,
}

/// `VENDETTA_APNS_URL`, a loopback `http://` stand-in tests point pushes at
/// over plain HTTP; nothing else is honoured.
fn stand_in() -> Option<String> {
    std::env::var("VENDETTA_APNS_URL")
        .ok()
        .filter(|url| url.starts_with("http://127.0.0.1:") && !url.contains(char::is_whitespace))
}

pub(crate) fn deliver(request: &Request) -> Result<Delivery> {
    ensure!(
        crate::app_devices::valid_push_token(request.token),
        "Invalid push token"
    );
    let stand_in = request.stand_in.map(str::to_owned).or_else(stand_in);
    let base = stand_in.clone().unwrap_or_else(|| {
        if request.sandbox {
            "https://api.sandbox.push.apple.com".into()
        } else {
            "https://api.push.apple.com".into()
        }
    });
    let config = [
        format!(
            "url = {}",
            quoted(&format!("{base}/3/device/{}", request.token))
        ),
        format!(
            "header = {}",
            quoted(&format!("authorization: bearer {}", request.jwt))
        ),
        format!(
            "header = {}",
            quoted(&format!("apns-topic: {}", request.topic))
        ),
        format!(
            "header = {}",
            quoted(&format!("apns-push-type: {}", request.push_type))
        ),
        format!(
            "header = {}",
            quoted(&format!("apns-priority: {}", request.priority))
        ),
        format!("data-binary = {}", quoted(request.payload)),
    ]
    .join("\n");
    let mut child = Command::new("curl")
        .args([
            if stand_in.is_some() {
                "--http1.1"
            } else {
                "--http2"
            },
            "--silent",
            "--max-time",
            REQUEST_TIMEOUT,
            "--write-out",
            "\n%{http_code}",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("curl is required for app push notifications")?;
    child
        .stdin
        .take()
        .context("curl stdin")?
        .write_all(config.as_bytes())?;
    let output = child.wait_with_output()?;
    let output = String::from_utf8_lossy(&output.stdout);
    let (body, status) = output.rsplit_once('\n').unwrap_or(("", &output));
    classify(status.trim().parse().unwrap_or(0), body)
}

/// A token APNs says is gone, or belongs to another app or environment, is dropped.
fn classify(status: u16, body: &str) -> Result<Delivery> {
    let reason = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["reason"].as_str().map(str::to_owned));
    match (status, reason.as_deref()) {
        (200, _) => Ok(Delivery::Sent),
        (410, _) | (400, Some("BadDeviceToken" | "DeviceTokenNotForTopic")) => {
            Ok(Delivery::Unregistered)
        }
        (0, _) => bail!("APNs request failed"),
        (status, _) => Ok(Delivery::Rejected(status)),
    }
}

/// The line for a push skipped because the device's app is not in
/// `apns.topics`, said once per device for this process.
fn skipped_once(told: &mut std::collections::HashSet<String>, device: &str) -> Option<String> {
    told.insert(device.to_owned()).then(|| {
        let short: String = device.chars().take(8).collect();
        format!("App push skipped for device {short}: its app is not in apns.topics; later pushes to it are skipped silently")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_paired_twice_gets_one_push() {
        use std::io::{BufRead, BufReader, Read, Write};
        let (pem, _) = key();
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("notifications");
        std::fs::create_dir(&state).unwrap();
        std::fs::set_permissions(&state, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let shared = "ab".repeat(32);
        let other = "cd".repeat(32);
        let device = |id: &str, seen: i64, token: &str| crate::app_devices::Device {
            id: id.into(),
            name: id.into(),
            token_sha256: "0".repeat(64),
            created_ms: 1,
            last_seen_ms: seen,
            push: Some(crate::app_devices::PushToken {
                token: token.into(),
                sandbox: false,
                bundle: None,
            }),
            web_push: None,
            live: None,
        };
        // As the coordinator's registry held them: the phone's old pairing
        // still with the token its new one registered, then another phone.
        let devices = crate::app_devices::Devices {
            devices: vec![
                device("old", 5, &shared),
                device("new", 9, &shared),
                device("other", 1, &other),
            ],
            ..Default::default()
        };
        std::fs::write(
            state.join("app-devices.json"),
            serde_json::to_vec(&devices).unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(
            state.join("app-devices.json"),
            std::os::unix::fs::PermissionsExt::from_mode(0o600),
        )
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let settings = ApnsSettings {
            team_id: "TEAM123456".into(),
            key_id: "KEY1234567".into(),
            topics: vec!["dev.example.app".into()],
            key: TokenSource::Command {
                command: vec!["/bin/echo".into(), pem.trim().into()],
            },
            preview: true,
            stand_in: Some(format!("http://{}", listener.local_addr().unwrap())),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let source = settings.key.clone();
        let signer = signer_with(
            move |stop: &AtomicBool, until| source.load_with_limits(stop, until, 4096),
            stop.clone(),
            KeyRetry {
                bound: Duration::from_secs(10),
                first: Duration::from_millis(50),
                max: Duration::from_millis(200),
                push: Duration::from_secs(1),
            },
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while signer.lock().unwrap().token(&settings).is_err() {
            assert!(Instant::now() < deadline, "the key never loaded");
            thread::sleep(Duration::from_millis(20));
        }
        let sender = start(
            settings,
            crate::app_devices::Store::new(state),
            signer,
            stop.clone(),
        )
        .unwrap();
        sender
            .send(Notice {
                title: "Agent".into(),
                body: "Done".into(),
                topic: None,
                fleet_key: None,
                worker: None,
                question: false,
                flagged: false,
                badge: 1,
                sound: None,
                except: Vec::new(),
                mention: None,
                subtitle: None,
                message: None,
                clear: Vec::new(),
                quiet: false,
            })
            .unwrap();
        // Pushes go in the registry's order: the other phone's comes last.
        let (told, heard) = std::sync::mpsc::channel();
        let other_token = other.clone();
        thread::spawn(move || {
            let other = other_token;
            let mut tokens = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:")
                    {
                        length = value.trim().parse().unwrap();
                    }
                }
                reader.read_exact(&mut vec![0; length]).unwrap();
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                    .unwrap();
                let token = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .to_owned();
                let last = token == other;
                tokens.push(token);
                if last {
                    break;
                }
            }
            let _ = told.send(tokens);
        });
        let tokens = heard.recv_timeout(Duration::from_secs(10));
        stop.store(true, Ordering::Release);
        assert_eq!(tokens.expect("the pushes never came"), [shared, other]);
    }

    /// The app starts with no computer linked, so a key only a computer can
    /// read fails to load; the push right after one links goes out.
    #[test]
    fn a_push_after_a_computer_links_loads_the_key_and_goes_out() {
        use std::{
            io::{BufRead, BufReader, Write},
            sync::atomic::AtomicUsize,
        };
        let (pem, _) = key();
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("notifications");
        std::fs::create_dir(&state).unwrap();
        std::fs::set_permissions(&state, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let token = "ef".repeat(32);
        let devices = crate::app_devices::Devices {
            devices: vec![crate::app_devices::Device {
                id: "phone".into(),
                name: "phone".into(),
                token_sha256: "0".repeat(64),
                created_ms: 1,
                last_seen_ms: 1,
                push: Some(crate::app_devices::PushToken {
                    token: token.clone(),
                    sandbox: false,
                    bundle: None,
                }),
                web_push: None,
                live: None,
            }],
            ..Default::default()
        };
        let file = state.join("app-devices.json");
        std::fs::write(&file, serde_json::to_vec(&devices).unwrap()).unwrap();
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let settings = ApnsSettings {
            team_id: "TEAM123456".into(),
            key_id: "KEY1234567".into(),
            topics: vec!["dev.example.app".into()],
            key: TokenSource::Env {
                env: "UNUSED".into(),
            },
            preview: true,
            stand_in: Some(format!("http://{}", listener.local_addr().unwrap())),
        };
        let linked = Arc::new(AtomicBool::new(false));
        let tries = Arc::new(AtomicUsize::new(0));
        let (link, tried) = (linked.clone(), tries.clone());
        let load = move |_: &AtomicBool, _| {
            tried.fetch_add(1, Ordering::SeqCst);
            if link.load(Ordering::SeqCst) {
                Ok(pem.clone())
            } else {
                bail!("coordinator_unreachable: no worker is linked; try again")
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        // No try comes by itself within the test: only a push asks for one.
        let long = Duration::from_secs(3600);
        let retry = KeyRetry {
            bound: Duration::from_secs(10),
            first: long,
            max: long,
            push: Duration::from_millis(200),
        };
        let signer = signer_with(load, stop.clone(), retry).unwrap();
        let keys = signer.lock().unwrap().keys.clone();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !keys.loading.lock().unwrap().unreachable {
            assert!(Instant::now() < deadline, "the first try never failed");
            thread::sleep(Duration::from_millis(5));
        }
        for _ in 0..3 {
            keys.wanted(retry.push, &stop);
        }
        assert!(tries.load(Ordering::SeqCst) >= 3, "each push asks anew");
        linked.store(true, Ordering::SeqCst);
        let sender = start(
            settings,
            crate::app_devices::Store::new(state),
            signer,
            stop.clone(),
        )
        .unwrap();
        sender
            .send(Notice::clearing(
                vec![Cleared {
                    topic: None,
                    message: None,
                    upto: None,
                }],
                0,
                None,
            ))
            .unwrap();
        let (told, heard) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                .unwrap();
            let _ = told.send(line);
        });
        let line = heard.recv_timeout(Duration::from_secs(10));
        stop.store(true, Ordering::Release);
        assert!(line.expect("the push never went").contains(&token));
    }

    #[test]
    fn a_stale_pairing_is_named_once_per_device() {
        let mut told = std::collections::HashSet::new();
        let first = skipped_once(&mut told, "f8EC-Ce67D9xRest").unwrap();
        assert!(first.contains("device f8EC-Ce6"), "{first}");
        assert!(skipped_once(&mut told, "f8EC-Ce67D9xRest").is_none());
        assert!(skipped_once(&mut told, "c5fXhpKnfp3l").is_some());
        assert!(skipped_once(&mut told, "c5fXhpKnfp3l").is_none());
    }
    use ring::signature::{ECDSA_P256_SHA256_FIXED, KeyPair, UnparsedPublicKey};

    fn key() -> (String, Vec<u8>) {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            STANDARD.encode(pkcs8.as_ref())
        );
        let public = parse_key(&pem).unwrap().public_key().as_ref().to_vec();
        (pem, public)
    }

    #[test]
    fn the_key_loads_in_the_background_retries_and_is_kept() {
        let (pem, public) = key();
        let directory = tempfile::tempdir().unwrap();
        let key_file = directory.path().join("key.pem");
        let runs = directory.path().join("runs");
        std::fs::write(&key_file, &pem).unwrap();
        // Fails on its first run, then answers slowly, as a password manager
        // under load does.
        let script = format!(
            "echo run >> '{runs}'; [ \"$(wc -l < '{runs}')\" -gt 1 ] || exit 1; sleep 0.5; cat '{key}'",
            runs = runs.display(),
            key = key_file.display()
        );
        let source = TokenSource::Command {
            command: vec!["/bin/sh".into(), "-c".into(), script],
        };
        let settings = ApnsSettings {
            team_id: "TEAM123456".into(),
            key_id: "KEY1234567".into(),
            topics: vec!["dev.example.app".into()],
            key: source.clone(),
            preview: true,
            stand_in: None,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let retry = KeyRetry {
            bound: Duration::from_secs(10),
            first: Duration::from_millis(100),
            max: Duration::from_secs(1),
            push: Duration::from_secs(1),
        };
        let load = move |stop: &AtomicBool, until| source.load_with_limits(stop, until, 4096);
        let signer = signer_with(load, stop.clone(), retry).unwrap();
        // A push asking meanwhile is told at once, never held up.
        let asked = Instant::now();
        assert!(signer.lock().unwrap().token(&settings).is_err());
        assert!(asked.elapsed() < Duration::from_millis(100));
        let deadline = Instant::now() + Duration::from_secs(10);
        let token = loop {
            if let Ok(token) = signer.lock().unwrap().token(&settings) {
                break token;
            }
            assert!(Instant::now() < deadline, "the key never loaded");
            thread::sleep(Duration::from_millis(20));
        };
        let (signed, signature) = token.rsplit_once('.').unwrap();
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &public)
            .verify(
                signed.as_bytes(),
                &URL_SAFE_NO_PAD.decode(signature).unwrap(),
            )
            .unwrap();
        // Kept: a new token later signs without loading again.
        signer.lock().unwrap().forget();
        assert!(signer.lock().unwrap().token(&settings).is_ok());
        // sleep-ok: a window in which no further load may run (3x the first retry's wait)
        thread::sleep(Duration::from_millis(300));
        assert_eq!(std::fs::read_to_string(&runs).unwrap().lines().count(), 2);
        stop.store(true, Ordering::Release);
    }

    #[test]
    fn tokens_apns_disowns_are_dropped() {
        for body in [
            r#"{"reason":"BadDeviceToken"}"#,
            r#"{"reason":"DeviceTokenNotForTopic"}"#,
        ] {
            assert!(matches!(classify(400, body), Ok(Delivery::Unregistered)));
        }
        assert!(matches!(classify(410, ""), Ok(Delivery::Unregistered)));
        assert!(matches!(
            classify(400, r#"{"reason":"PayloadEmpty"}"#),
            Ok(Delivery::Rejected(400))
        ));
        assert!(matches!(classify(403, ""), Ok(Delivery::Rejected(403))));
        assert!(matches!(classify(200, ""), Ok(Delivery::Sent)));
        assert!(classify(0, "").is_err());
    }

    #[test]
    fn provider_tokens_are_valid_es256_jwts() {
        let (pem, public) = key();
        let token = jwt(&parse_key(&pem).unwrap(), "TEAM123456", "KEY1234567").unwrap();
        let parts: Vec<_> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header, json!({"alg":"ES256","kid":"KEY1234567"}));
        let claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["iss"], "TEAM123456");
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, public)
            .verify(
                format!("{}.{}", parts[0], parts[1]).as_bytes(),
                &URL_SAFE_NO_PAD.decode(parts[2]).unwrap(),
            )
            .unwrap();
    }

    #[test]
    fn payloads_respect_preview_settings_and_mark_questions() {
        let mut settings = ApnsSettings {
            team_id: "TEAM123456".into(),
            key_id: "KEY1234567".into(),
            topics: vec!["dev.example.vendetta".into()],
            key: TokenSource::Env {
                env: "UNUSED".into(),
            },
            preview: true,
            stand_in: None,
        };
        validate(&settings).unwrap();
        let notice = Notice {
            title: "vendetta / tests".into(),
            body: "x".repeat(400),
            topic: Some("t1".into()),
            fleet_key: None,
            worker: None,
            question: true,
            flagged: false,
            badge: 3,
            sound: None,
            except: Vec::new(),
            mention: None,
            subtitle: None,
            message: None,
            clear: Vec::new(),
            quiet: false,
        };
        let value: serde_json::Value = serde_json::from_str(&payload(&settings, &notice)).unwrap();
        assert_eq!(value["aps"]["category"], "QUESTION");
        assert_eq!(value["aps"]["badge"], 3);
        assert_eq!(value["aps"]["thread-id"], "t1");
        assert_eq!(value["topic"], "t1");
        assert!(
            value.get("fleet_key").is_none(),
            "a chat with no fleet key names none"
        );
        assert!(value.get("worker").is_none(), "a coordinator names none");
        // A device on another endpoint of the fleet, whose ids differ, opens the chat by its key.
        let keyed = Notice {
            fleet_key: Some("0123456789abcdef0123456789abcdef".into()),
            worker: Some("00112233aabbccdd".into()),
            ..notice.clone()
        };
        let value: serde_json::Value = serde_json::from_str(&payload(&settings, &keyed)).unwrap();
        assert_eq!(value["fleet_key"], "0123456789abcdef0123456789abcdef");
        assert_eq!(value["worker"], "00112233aabbccdd");
        assert_eq!(value["topic"], "t1");
        assert!(
            value["aps"]["alert"]["body"]
                .as_str()
                .unwrap()
                .chars()
                .count()
                <= PREVIEW_CHARS + 1
        );
        settings.preview = false;
        let value: serde_json::Value = serde_json::from_str(&payload(&settings, &notice)).unwrap();
        assert_eq!(value["aps"]["alert"]["body"], "Question waiting");
        assert_eq!(value["aps"]["sound"], "default");
    }

    #[test]
    fn only_what_needs_the_owner_rings() {
        let settings = ApnsSettings {
            team_id: "TEAM123456".into(),
            key_id: "KEY1234567".into(),
            topics: vec!["dev.example.vendetta".into()],
            key: TokenSource::Env {
                env: "UNUSED".into(),
            },
            preview: true,
            stand_in: None,
        };
        let notice = |question, mention: Option<&str>| Notice {
            title: "vendetta / tests".into(),
            body: "Done".into(),
            topic: Some("t1".into()),
            fleet_key: None,
            worker: None,
            question,
            flagged: false,
            badge: 1,
            sound: None,
            except: Vec::new(),
            mention: mention.map(str::to_owned),
            subtitle: None,
            message: None,
            clear: Vec::new(),
            quiet: false,
        };
        let sound = |notice: &Notice| {
            let value: serde_json::Value =
                serde_json::from_str(&payload(&settings, notice)).unwrap();
            value["aps"].get("sound").cloned()
        };
        assert_eq!(sound(&notice(true, None)), Some(json!("default")));
        assert_eq!(sound(&notice(false, Some("Ana"))), Some(json!("default")));
        assert_eq!(sound(&notice(false, None)), None, "a reply is silent");
        let flagged = Notice {
            flagged: true,
            ..notice(false, None)
        };
        assert_eq!(sound(&flagged), Some(json!("default")));
    }

    #[test]
    fn alerts_play_their_sound_time_sensitive() {
        let mut settings = ApnsSettings {
            team_id: "TEAM123456".into(),
            key_id: "KEY1234567".into(),
            topics: vec!["dev.example.vendetta".into()],
            key: TokenSource::Env {
                env: "UNUSED".into(),
            },
            preview: true,
            stand_in: None,
        };
        for (sound, file) in [
            (crate::app_wire::AlertSound::Ping, "alert-ping.wav"),
            (crate::app_wire::AlertSound::Chime, "alert-chime.wav"),
            (crate::app_wire::AlertSound::Bell, "alert-bell.wav"),
            (crate::app_wire::AlertSound::Alarm, "alert-alarm.wav"),
        ] {
            let notice = Notice {
                title: "Coach".into(),
                body: "Start set 3".into(),
                topic: Some("t1".into()),
                fleet_key: None,
                worker: None,
                question: false,
                flagged: false,
                badge: 1,
                sound: Some(sound),
                except: Vec::new(),
                mention: None,
                subtitle: None,
                message: None,
                clear: Vec::new(),
                quiet: false,
            };
            let value: serde_json::Value =
                serde_json::from_str(&payload(&settings, &notice)).unwrap();
            assert_eq!(value["aps"]["sound"], file);
            assert_eq!(value["aps"]["interruption-level"], "time-sensitive");
            assert_eq!(value["aps"]["alert"]["body"], "Start set 3");
            assert!(value["aps"].get("category").is_none());
        }
        settings.preview = false;
        let notice = Notice {
            title: "Coach".into(),
            body: "Start set 3".into(),
            topic: None,
            fleet_key: None,
            worker: None,
            question: false,
            flagged: false,
            badge: 1,
            sound: Some(crate::app_wire::AlertSound::Bell),
            except: Vec::new(),
            mention: None,
            subtitle: None,
            message: None,
            clear: Vec::new(),
            quiet: false,
        };
        let value: serde_json::Value = serde_json::from_str(&payload(&settings, &notice)).unwrap();
        assert_eq!(value["aps"]["alert"]["body"], "Alert");
    }

    #[test]
    fn clears_set_the_badge_and_name_the_notices_to_remove() {
        let settings = ApnsSettings {
            team_id: "TEAM123456".into(),
            key_id: "KEY1234567".into(),
            topics: vec!["dev.example.vendetta".into()],
            key: TokenSource::Env {
                env: "UNUSED".into(),
            },
            preview: true,
            stand_in: None,
        };
        let clear = Notice::clearing(
            vec![Cleared {
                topic: Some("t1".into()),
                upto: Some("42".into()),
                message: None,
            }],
            3,
            None,
        );
        let value: serde_json::Value = serde_json::from_str(&payload(&settings, &clear)).unwrap();
        assert_eq!(
            value,
            json!({"aps": {"badge": 3, "content-available": 1}, "clear": [{"topic": "t1", "upto": "42"}]})
        );
        let clear = Notice::clearing(clear.clear, 3, Some("00112233aabbccdd".into()));
        let value: serde_json::Value = serde_json::from_str(&payload(&settings, &clear)).unwrap();
        assert_eq!(value["worker"], "00112233aabbccdd");
    }

    #[test]
    fn curl_config_values_are_escaped() {
        assert_eq!(quoted("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
    }

    #[test]
    fn each_device_pushes_under_its_own_app() {
        let settings = ApnsSettings {
            team_id: "TEAM123456".into(),
            key_id: "KEY1234567".into(),
            topics: vec![
                "dev.example.vendetta".into(),
                "dev.example.vendetta.dev".into(),
            ],
            key: TokenSource::Env {
                env: "UNUSED".into(),
            },
            preview: true,
            stand_in: None,
        };
        validate(&settings).unwrap();
        let push = |bundle: Option<&str>| crate::app_devices::PushToken {
            token: "ab".repeat(32),
            sandbox: false,
            bundle: bundle.map(Into::into),
        };
        assert_eq!(
            topic_for(&settings, &push(None)),
            Some("dev.example.vendetta")
        );
        assert_eq!(
            topic_for(&settings, &push(Some("dev.example.vendetta.dev"))),
            Some("dev.example.vendetta.dev")
        );
        assert_eq!(topic_for(&settings, &push(Some("dev.other.app"))), None);
        assert!(
            validate(&ApnsSettings {
                topics: Vec::new(),
                ..settings.clone()
            })
            .is_err()
        );
        assert!(
            validate(&ApnsSettings {
                topics: vec!["bad topic".into()],
                ..settings
            })
            .is_err()
        );
    }
}
