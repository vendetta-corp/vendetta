//! ntfy, supervised by the notification worker: each alert the worker says is
//! due is posted to one ntfy topic, as private as `[notifications]` makes it.
//! Each delivery is reported back to the worker, so `vendetta notify test`
//! fails when ntfy does. Alerts are never replayed: one that expires, or that
//! came while this plugin was down, is not sent. The coordinator's sends what
//! came meanwhile: the workers know what was sent, and list the rest as due.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    net::{Ipv4Addr, Ipv6Addr},
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{self, Receiver, RecvTimeoutError, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_credentials::TokenSource;
use vendetta_plugin_rt::{checked_table, terminating};
use vendetta_protocol::Topic;
use vendetta_protocol_rt::{Client, Heartbeat, Kept, control_socket};

/// Alerts waiting for delivery; more are dropped.
const QUEUE: usize = 32;
/// Attempts per alert, within its expiry.
const ATTEMPTS: u32 = 3;
const CONNECT_LIMIT: Duration = Duration::from_secs(3);
const ATTEMPT_LIMIT: Duration = Duration::from_secs(8);
/// The longest title and body sent, in bytes.
const MAX_TITLE: usize = 256;
const MAX_BODY: usize = 4096;
/// How long after a token that could not be read it is read again.
const TOKEN_RETRY: Duration = Duration::from_secs(60);
/// Plain HTTP to a loopback server, for isolated tests only.
const LOCAL_HTTP_ENV: &str = "VENDETTA_NTFY_ALLOW_LOCAL_HTTP";

/// Alerts pushed to an ntfy topic, so a phone without the Vendetta app still hears them.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled", default)]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// The topic's full HTTPS URL, as `https://HOST/TOPIC`.
    url: String,
    /// The bearer token for a protected topic: from the environment, a command, or
    /// the password manager.
    #[serde(default)]
    token: Option<TokenSource>,
    /// Tapping an alert opens its chat in the Vendetta app.
    #[serde(default)]
    #[schemars(extend("x-shared" = true))]
    app_links: bool,
}

/// One of the worker's notifications; only those with `push` are due.
#[derive(Deserialize)]
struct Notice {
    id: u64,
    #[serde(default)]
    push: Option<Push>,
}

/// What the worker says to push: private by default, as `[notifications]` says.
#[derive(Deserialize)]
struct Push {
    title: String,
    body: String,
    /// The conversation's hash, for an app link.
    #[serde(default)]
    chat: Option<String>,
    /// Until when it is worth sending, in Unix milliseconds.
    expires_ms: i64,
}

fn validate(settings: &Settings, local_http: bool) -> Result<()> {
    validate_url(&settings.url, local_http)?;
    if let Some(token) = &settings.token {
        token.validate().context("plugins.ntfy.token")?;
    }
    Ok(())
}

fn validate_url(url: &str, local_http: bool) -> Result<()> {
    let endpoint_error = "plugins.ntfy.url must be a full HTTPS topic URL (https://host/topic), without credentials, query, fragment, or encoded characters";
    ensure!(url.len() <= 1024 && url.is_ascii(), "{endpoint_error}");
    let (scheme, rest) = url.split_once("://").context(endpoint_error)?;
    let (authority, path) = rest.split_once('/').context(endpoint_error)?;
    ensure!(
        !path.is_empty()
            && path.split('/').all(|part| !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte))),
        "{endpoint_error}"
    );
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, suffix) = rest.split_once(']').context(endpoint_error)?;
        ensure!(host.parse::<Ipv6Addr>().is_ok(), "{endpoint_error}");
        let port = if suffix.is_empty() {
            None
        } else {
            Some(suffix.strip_prefix(':').context(endpoint_error)?)
        };
        (host, port)
    } else {
        let (host, port) = authority
            .split_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)));
        ensure!(
            !host.is_empty()
                && host.len() <= 253
                && host.split('.').all(|part| !part.is_empty()
                    && part.len() <= 63
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')),
            "{endpoint_error}"
        );
        if host
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            ensure!(host.parse::<Ipv4Addr>().is_ok(), "{endpoint_error}");
        }
        (host, port)
    };
    ensure!(
        port.is_none_or(|port| !port.is_empty()
            && port.bytes().all(|byte| byte.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|port| port > 0)),
        "{endpoint_error}"
    );
    ensure!(
        scheme == "https"
            || (scheme == "http"
                && local_http
                && matches!(host, "localhost" | "127.0.0.1" | "::1")),
        "plugins.ntfy.url requires HTTPS; isolated loopback HTTP tests require {LOCAL_HTTP_ENV}=1"
    );
    Ok(())
}

/// A bearer token: printable token characters only, so it cannot add a header.
fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 1024
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
}

/// A title as one header line: visible characters only, within its bound.
fn header_text(text: &str) -> String {
    let mut title = String::new();
    for character in text.chars().filter(|character| !character.is_control()) {
        if title.len() + character.len_utf8() > MAX_TITLE {
            break;
        }
        title.push(character);
    }
    title
}

/// A body within its bound, cut at a character.
fn bounded(text: &str) -> &str {
    let mut end = text.len().min(MAX_BODY);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A conversation hash as the app links it: 32 lowercase hex digits.
fn valid_chat(chat: &str) -> bool {
    chat.len() == 32
        && chat
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// Why one attempt failed, without the token, topic, or alert.
#[derive(Debug, PartialEq)]
enum Failure {
    Token,
    Unreachable,
    Status(u16),
    Expired,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Token => write!(formatter, "the token could not be read"),
            Self::Unreachable => write!(formatter, "the server could not be reached"),
            Self::Status(status) => write!(formatter, "the server answered HTTP {status}"),
            Self::Expired => write!(formatter, "the alert expired first"),
        }
    }
}

struct Ntfy {
    agent: ureq::Agent,
    url: String,
    app_links: bool,
    source: Option<TokenSource>,
    token: Option<String>,
    /// When the token was last read and failed.
    failed: Option<Instant>,
}

impl Ntfy {
    fn new(settings: Settings) -> Self {
        Self {
            agent: vendetta_http::agent(
                vendetta_http::strict(ATTEMPT_LIMIT).timeout_connect(Some(CONNECT_LIMIT)),
            ),
            url: settings.url,
            app_links: settings.app_links,
            source: settings.token,
            token: None,
            failed: None,
        }
    }

    /// The bearer token, read once and again a minute after a failed read.
    fn token(&mut self) -> Result<Option<String>, Failure> {
        let Some(source) = &self.source else {
            return Ok(None);
        };
        if self.token.is_none()
            && self
                .failed
                .is_none_or(|failed| failed.elapsed() >= TOKEN_RETRY)
        {
            static STOP: AtomicBool = AtomicBool::new(false);
            match source.load(&STOP) {
                Ok(token) if valid_token(&token) => self.token = Some(token),
                Ok(_) => {
                    eprintln!(
                        "vendetta-ntfy: plugins.ntfy.token must be a bearer token of at most 1024 token characters"
                    );
                    self.failed = Some(Instant::now());
                }
                Err(error) => {
                    eprintln!("vendetta-ntfy: plugins.ntfy.token: {error:#}");
                    self.failed = Some(Instant::now());
                }
            }
        }
        self.token.clone().map(Some).ok_or(Failure::Token)
    }

    /// One POST to the topic; only a 2xx answer delivered it, never a redirect.
    fn post(&self, push: &Push, token: Option<&str>, limit: Duration) -> Result<(), Failure> {
        use ureq::http::HeaderValue;
        let title = HeaderValue::from_bytes(header_text(&push.title).as_bytes())
            .map_err(|_| Failure::Unreachable)?;
        let mut request = self
            .agent
            .post(&self.url)
            .config()
            .timeout_global(Some(limit))
            .build()
            .header("Title", title)
            .header("Content-Type", "text/plain; charset=utf-8");
        if let Some(chat) = push
            .chat
            .as_deref()
            .filter(|chat| self.app_links && valid_chat(chat))
        {
            request = request.header("Click", format!("vendetta://conversation/{chat}"));
        }
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let response = request
            .send(bounded(&push.body).as_bytes())
            .map_err(|_| Failure::Unreachable)?;
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(Failure::Status(status))
        }
    }

    /// Up to [`ATTEMPTS`] posts while the alert is worth sending.
    fn deliver(&mut self, push: &Push) -> Result<(), Failure> {
        let mut failure = Failure::Expired;
        for attempt in 0..ATTEMPTS {
            let left = push.expires_ms.saturating_sub(now_ms());
            if left <= 0 || terminating() {
                return Err(Failure::Expired);
            }
            let limit = ATTEMPT_LIMIT.min(Duration::from_millis(left.unsigned_abs()));
            let token = self.token()?;
            failure = match self.post(push, token.as_deref(), limit) {
                Ok(()) => return Ok(()),
                Err(failure) => failure,
            };
            if attempt + 1 < ATTEMPTS {
                let left = push.expires_ms.saturating_sub(now_ms()).max(0);
                thread::sleep(
                    Duration::from_millis(250 << attempt)
                        .min(Duration::from_millis(left.unsigned_abs())),
                );
            }
        }
        Err(failure)
    }
}

/// An alert to post, and the connection that listed it, which is told of it.
struct Due {
    id: u64,
    push: Push,
    client: Arc<Client>,
}

/// Which alerts were sent or are not to be, by what each says: a worker that
/// starts anew gives its IDs to others.
#[derive(Default)]
struct Sent(HashMap<u64, i64>);

impl Sent {
    /// Whether `push` is due and was not sent yet; it is from now on.
    fn add(&mut self, push: &Push) -> bool {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        (&push.title, &push.body, &push.chat, push.expires_ms).hash(&mut hasher);
        push.expires_ms > now_ms() && self.0.insert(hasher.finish(), push.expires_ms).is_none()
    }

    fn keep(&mut self) {
        self.0.retain(|_, expires_ms| *expires_ms > now_ms());
    }
}

/// Posts each due alert in turn and tells the worker whether it arrived.
fn deliveries(mut ntfy: Ntfy, queue: Receiver<Due>) {
    let heartbeat = Heartbeat::new("ntfy deliveries", Duration::from_secs(120));
    let mut failing = false;
    while !terminating() {
        heartbeat.beat();
        let Due { id, push, client } = match queue.recv_timeout(Duration::from_secs(1)) {
            Ok(job) => job,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let result = ntfy.deliver(&push);
        // Given up because this one ends: the next sends it.
        if result.is_err() && terminating() {
            break;
        }
        match &result {
            Ok(()) => failing = false,
            Err(failure) if !failing => {
                eprintln!(
                    "vendetta-ntfy: delivery failed: {failure}; further failures are silent until one succeeds"
                );
                failing = true;
            }
            Err(_) => {}
        }
        // Reported once; an uncertain report is not repeated.
        let _ = client.call(
            "notification_delivered",
            json!({"id": id, "delivered": result.is_ok()}),
        );
    }
}

fn read(client: &Client) -> Result<Vec<Notice>> {
    let read = client.call("notifications", json!({}))?;
    Ok(read["notifications"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|notice| serde_json::from_value(notice.clone()).ok())
        .collect())
}

/// Waits a quarter second for events, short, so the worker's SIGTERM ends it soon: `dirty`
/// once its notifications changed.
fn turn(client: &Client, dirty: &mut bool) -> Result<()> {
    if client.next_event(Duration::from_millis(250))?.is_some() {
        client.drain_events()?;
        *dirty = true;
    }
    Ok(())
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-ntfy", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-ntfy",
        env!("CARGO_PKG_VERSION"),
        "Vendetta alerts pushed to an ntfy topic; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let local_http = std::env::var_os(LOCAL_HTTP_ENV).is_some_and(|value| value == "1");
    let config = checked_table(explicit.as_deref(), "ntfy", |settings| {
        validate(settings, local_http)
    })?;
    let settings = config.settings.context("Configure [plugins.ntfy] url")?;
    let mut control = Kept::start(control_socket()?, "ntfy", |client| {
        client.subscribe(&[Topic::Notifications, Topic::Resync])
    })?;
    let mut client = control.client().clone();
    let own = vendetta_protocol_rt::on_coordinator();
    // A new connection, and one before it; what was due before a worker's first is never sent.
    let (mut fresh, mut started) = (true, own);
    let mut sent = Sent::default();
    let (jobs, queue) = mpsc::sync_channel(QUEUE);
    let ntfy = Ntfy::new(settings);
    thread::Builder::new()
        .name("ntfy-deliveries".into())
        .spawn(move || deliveries(ntfy, queue))?;
    let heartbeat = Heartbeat::new("ntfy", Duration::from_secs(120));
    let mut warned = false;
    let mut dirty = true;
    // A worker linked to a coordinator sends nothing: the coordinator's ntfy
    // delivers for every worker. Unlinked, it delivers its own again.
    let poll = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    let (mut quiet, mut checked) = (false, None::<std::time::Instant>);
    while control.running(&heartbeat)? {
        if client.closed() {
            // Lost: the next one takes over, and what came due meanwhile is sent.
            if Arc::ptr_eq(&client, control.client()) {
                thread::sleep(Duration::from_millis(250));
                continue;
            }
            client = control.client().clone();
            (fresh, dirty) = (true, true);
        }
        match turn(&client, &mut dirty) {
            Err(_) if client.closed() => continue,
            turned => turned?,
        }
        if !own && checked.is_none_or(|at| at.elapsed() >= poll) {
            checked = Some(std::time::Instant::now());
            quiet = client
                .call("coordinator_status", json!({}))
                .is_ok_and(|status| status["state"] == "linked");
        }
        if !dirty {
            continue;
        }
        let notices = match read(&client) {
            Err(_) if client.closed() => continue,
            notices => notices?,
        };
        dirty = false;
        if fresh {
            let told = client
                .call("deliver_notifications", json!({}))
                .and_then(|_| client.call("report_health", json!({"state": "running"})));
            if told.is_err() && client.closed() {
                continue;
            }
            told?;
            fresh = false;
        }
        let first = !std::mem::replace(&mut started, true);
        // Oldest first, each once.
        for notice in notices.into_iter().rev() {
            let Some(push) = notice.push else { continue };
            if !sent.add(&push) || quiet || first {
                continue;
            }
            let due = Due {
                id: notice.id,
                push,
                client: client.clone(),
            };
            match jobs.try_send(due) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    if !warned {
                        eprintln!(
                            "vendetta-ntfy: too many alerts waiting; one was dropped (further drops are silent)"
                        );
                        warned = true;
                    }
                    let _ = client.call(
                        "notification_delivered",
                        json!({"id": notice.id, "delivered": false}),
                    );
                }
                Err(TrySendError::Disconnected(_)) => anyhow::bail!("Deliveries ended"),
            }
        }
        sent.keep();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("ntfy");
    }
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };

    #[test]
    fn endpoint_validation_rejects_injection_and_remote_plaintext() {
        for url in [
            "https://ntfy.sh/topic",
            "https://notify.example:8443/prefix/topic",
            "https://[::1]/topic",
        ] {
            assert!(validate_url(url, false).is_ok());
        }
        for url in [
            "http://example.com/topic",
            "https://user:pass@host/topic",
            "https://host/topic?actions=x",
            "https://host/topic#fragment",
            "https://host/topic\r\nheader=x",
            "https://host/../topic",
            "https://host/%0Atopic",
            "https://host",
            "https://host:99999/topic",
            "https://-host/topic",
            "http://localhost.example/topic",
        ] {
            assert!(validate_url(url, true).is_err(), "{url}");
        }
        assert!(validate_url("http://127.0.0.1:1234/topic", false).is_err());
        assert!(validate_url("http://127.0.0.1:1234/topic", true).is_ok());
        assert!(valid_token("token_value-123="));
        for token in ["", "x\nHeader: value", "x\"", "contains space"] {
            assert!(!valid_token(token));
        }
    }

    #[test]
    fn settings_take_a_token_source_and_refuse_unknown_keys() {
        let config = vendetta_plugin_rt::parse_plugin_table::<Settings>(
            "[plugins.ntfy]\nurl = \"https://ntfy.sh/t\"\ntoken = { env = \"NTFY_TOKEN\" }\napp_links = true\n[plugins.hud]\nx = 1\n", "ntfy")
        .unwrap();
        let settings = config.settings.unwrap();
        assert!(settings.app_links && settings.token.is_some());
        assert!(
            vendetta_plugin_rt::parse_plugin_table::<Settings>(
                "[plugins.ntfy]\nurl = \"https://ntfy.sh/t\"\ntoken_env = \"X\"\n",
                "ntfy"
            )
            .is_err()
        );
    }

    #[test]
    fn titles_stay_one_line_and_links_are_hashes_only() {
        assert_eq!(header_text("A\r\nTitle: x\u{7}"), "ATitle: x");
        assert!(header_text(&"·".repeat(300)).len() <= MAX_TITLE);
        assert_eq!(bounded(&"é".repeat(3000)).len(), MAX_BODY);
        assert!(valid_chat(&"0a".repeat(16)));
        assert!(!valid_chat(&"0A".repeat(16)));
        assert!(!valid_chat("../../x"));
    }

    /// A one-request server answering `status`, returning the request's head.
    fn server(status: u16) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/topic", listener.local_addr().unwrap());
        let thread = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut head = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let mut stream = reader.into_inner();
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            head + "\r\n" + &String::from_utf8(body).unwrap()
        });
        (url, thread)
    }

    fn ntfy(url: String, app_links: bool) -> Ntfy {
        Ntfy::new(Settings {
            _enabled: None,
            url,
            token: None,
            app_links,
        })
    }

    fn push() -> Push {
        Push {
            title: "Vendetta · Codex finished".into(),
            body: "Open Vendetta to view the session.".into(),
            chat: Some("0a".repeat(16)),
            expires_ms: now_ms() + 60_000,
        }
    }

    #[test]
    fn a_post_carries_the_title_token_and_link_and_only_2xx_delivers() {
        let (url, request) = server(200);
        let sent = ntfy(url, true).post(&push(), Some("tk_secret"), ATTEMPT_LIMIT);
        assert_eq!(sent, Ok(()));
        let request = request.join().unwrap();
        assert!(request.starts_with("POST /topic "), "{request}");
        assert!(request.contains("Vendetta · Codex finished"), "{request}");
        assert!(request.contains("Bearer tk_secret"), "{request}");
        assert!(request.contains(&format!("vendetta://conversation/{}", "0a".repeat(16))));
        assert!(request.ends_with("Open Vendetta to view the session."));
        let (url, request) = server(200);
        ntfy(url, false).post(&push(), None, ATTEMPT_LIMIT).unwrap();
        let request = request.join().unwrap().to_ascii_lowercase();
        assert!(!request.contains("click:") && !request.contains("authorization:"));
        for status in [302, 503] {
            let (url, request) = server(status);
            assert_eq!(
                ntfy(url, false).post(&push(), None, ATTEMPT_LIMIT),
                Err(Failure::Status(status))
            );
            request.join().unwrap();
        }
    }

    #[test]
    fn an_alert_is_sent_once_whatever_its_number_and_never_past_its_time() {
        let mut sent = Sent::default();
        let first = push();
        assert!(sent.add(&first) && !sent.add(&first));
        sent.keep();
        assert!(!sent.add(&first));
        let later = Push {
            expires_ms: first.expires_ms + 1,
            ..push()
        };
        assert!(sent.add(&later));
        let expired = Push {
            expires_ms: now_ms() - 1,
            ..push()
        };
        assert!(!sent.add(&expired));
    }

    #[test]
    fn an_expired_alert_is_never_sent() {
        let mut expired = push();
        expired.expires_ms = now_ms() - 1;
        assert_eq!(
            ntfy("http://127.0.0.1:1/topic".into(), false).deliver(&expired),
            Err(Failure::Expired)
        );
    }
}
