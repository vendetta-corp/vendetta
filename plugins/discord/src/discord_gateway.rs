//! Discord WebSocket gateway connection, heartbeats, and resume loop.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use tungstenite::handshake::HandshakeError;
use tungstenite::http::Uri;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};
use ureq::unversioned::resolver::{DefaultResolver, Resolver};
use ureq::unversioned::transport::NextTimeout;

const IO_SLICE: Duration = Duration::from_millis(100);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const ACK_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a drop waits for the listener to end: a few [`IO_SLICE`]s.
const CLOSE_WAIT: Duration = Duration::from_millis(300);
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_MESSAGE: usize = 2 * 1024 * 1024;
const MAX_QUEUE_BYTES: usize = 8 * 1024 * 1024;
const MAX_QUEUE_EVENTS: usize = 256;
const INTENTS: u64 = 1 | (1 << 9) | (1 << 15);

/// Owns only this listener's lifetime. Dropping it must not stop another transport.
pub(super) struct Gateway {
    queue: Arc<Mutex<Queue>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    /// Closed as the thread ends.
    ended: mpsc::Receiver<()>,
}

impl Gateway {
    pub(super) fn start(
        url: String,
        token: String,
        stop: Arc<AtomicBool>,
        owner: String,
        guild: String,
    ) -> Result<Self> {
        Self::start_with(url, token, stop, owner, guild, Options::default())
    }

    #[cfg(test)]
    pub(super) fn start_for_test(
        url: String,
        token: String,
        stop: Arc<AtomicBool>,
        owner: String,
        guild: String,
        callback_base: String,
    ) -> Result<Self> {
        Self::start_with(
            url,
            token,
            stop,
            owner,
            guild,
            Options {
                allow_loopback: true,
                callback_base,
                identify_spacing: Duration::from_millis(10),
                retry_base: Duration::from_millis(5),
                invalid_session_delay: Duration::from_millis(5),
                ..Options::default()
            },
        )
    }

    fn start_with(
        url: String,
        token: String,
        external: Arc<AtomicBool>,
        owner: String,
        guild: String,
        options: Options,
    ) -> Result<Self> {
        let url = gateway_url(&url, options.allow_loopback)?;
        ensure!(
            !token.is_empty() && token.len() <= 512 && !token.chars().any(char::is_whitespace),
            "Discord Gateway credential is invalid"
        );
        ensure!(
            [&owner, &guild].into_iter().all(|id| {
                !id.is_empty()
                    && id.len() <= 20
                    && id.bytes().all(|byte| byte.is_ascii_digit())
                    && id.parse::<u64>().is_ok_and(|id| id > 0)
            }),
            "Discord Gateway owner or guild scope is invalid"
        );
        let identity = Identity {
            token,
            owner,
            guild,
        };
        let queue = Arc::new(Mutex::new(Queue::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Stop {
            own: stop.clone(),
            external,
        };
        let worker_queue = queue.clone();
        let (running, ended) = mpsc::channel::<()>();
        let thread = thread::Builder::new()
            .name("vendetta-discord-gateway".into())
            .spawn(move || {
                let _running = running;
                if let Err(error) = run(&url, &identity, &worker_stop, &worker_queue, &options) {
                    // All errors in this module are local fixed descriptions. Never
                    // attach socket/HTTP errors, payloads, session IDs, or URLs.
                    if let Ok(mut queue) = worker_queue.lock() {
                        queue.fail(error.to_string());
                    }
                }
            })
            .map_err(|_| anyhow!("Discord Gateway listener could not start"))?;
        Ok(Self {
            queue,
            stop,
            thread: Some(thread),
            ended,
        })
    }

    pub(super) fn drain(&mut self, limit: usize) -> Result<Vec<Value>> {
        let mut queue = self
            .queue
            .lock()
            .map_err(|_| anyhow!("Discord Gateway queue failed"))?;
        if let Some(error) = &queue.failure {
            bail!("{error}");
        }
        if self.thread.as_ref().is_some_and(JoinHandle::is_finished) {
            queue.fail("Discord Gateway listener stopped".into());
            bail!("Discord Gateway listener stopped");
        }
        ensure!(
            queue.connected,
            "Discord Gateway is connecting or reconnecting"
        );
        let count = limit.min(queue.events.len());
        let mut result = Vec::with_capacity(count);
        for _ in 0..count {
            if let Some((value, bytes)) = queue.events.pop_front() {
                queue.bytes -= bytes;
                result.push(value);
            }
        }
        Ok(result)
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            // An open connection is closed cleanly. One being made is left, as is the
            // acknowledgement of a press nobody takes any more.
            if self.ended.recv_timeout(CLOSE_WAIT) != Err(RecvTimeoutError::Timeout) {
                let _ = thread.join();
            }
        }
    }
}

#[derive(Default)]
struct Queue {
    events: VecDeque<(Value, usize)>,
    bytes: usize,
    connected: bool,
    failure: Option<String>,
}

impl Queue {
    fn push(&mut self, event: Value, bytes: usize, capacity: usize) -> Result<()> {
        if self.failure.is_some() {
            bail!("Discord Gateway queue failed");
        }
        if self.events.len() >= capacity || bytes > MAX_QUEUE_BYTES.saturating_sub(self.bytes) {
            // A missing event must never turn later callbacks into a partial stream.
            self.fail("Discord Gateway queue overflow; reconnect explicitly to continue".into());
            bail!("Discord Gateway queue overflow; reconnect explicitly to continue");
        }
        self.bytes += bytes;
        self.events.push_back((event, bytes));
        Ok(())
    }

    fn fail(&mut self, error: String) {
        self.events.clear();
        self.bytes = 0;
        self.connected = false;
        self.failure = Some(error);
    }
}

#[derive(Clone)]
struct Stop {
    own: Arc<AtomicBool>,
    external: Arc<AtomicBool>,
}

impl Stop {
    fn stopped(&self) -> bool {
        self.own.load(Ordering::Acquire) || self.external.load(Ordering::Acquire)
    }

    fn wait(&self, duration: Duration) -> bool {
        let deadline = Instant::now() + duration;
        while !self.stopped() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            thread::park_timeout(left.min(IO_SLICE));
        }
        false
    }
}

struct Identity {
    token: String,
    owner: String,
    guild: String,
}

impl Identity {
    fn admits(&self, event: &Value, session: &Session) -> bool {
        let data = &event["d"];
        let user = match event["t"].as_str() {
            Some("MESSAGE_CREATE") => &data["author"],
            Some("INTERACTION_CREATE")
                if data["type"].as_u64() == Some(3)
                    && session.application.is_some()
                    && data["application_id"].as_str() == session.application.as_deref() =>
            {
                &data["member"]["user"]
            }
            _ => return false,
        };
        data["guild_id"].as_str() == Some(self.guild.as_str())
            && user["id"].as_str() == Some(self.owner.as_str())
            && matches!(user.get("bot"), None | Some(Value::Bool(false)))
            && data.get("webhook_id").is_none_or(Value::is_null)
    }
}

struct Options {
    allow_loopback: bool,
    callback_base: String,
    capacity: usize,
    identify_spacing: Duration,
    retry_base: Duration,
    invalid_session_delay: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            allow_loopback: false,
            callback_base: "https://discord.com/api/v10".into(),
            capacity: MAX_QUEUE_EVENTS,
            identify_spacing: Duration::from_secs(5),
            retry_base: Duration::from_millis(500),
            invalid_session_delay: Duration::from_secs(1),
        }
    }
}

fn gateway_url(url: &str, allow_loopback: bool) -> Result<String> {
    let uri: Uri = url
        .parse()
        .map_err(|_| anyhow!("Discord Gateway URL is invalid"))?;
    let host = uri
        .host()
        .ok_or_else(|| anyhow!("Discord Gateway URL is invalid"))?;
    let secure = uri.scheme_str() == Some("wss")
        && (host == "gateway.discord.gg" || host.ends_with(".discord.gg"))
        && uri.port_u16().is_none_or(|port| port == 443);
    let loopback =
        cfg!(test) && allow_loopback && uri.scheme_str() == Some("ws") && host == "127.0.0.1";
    ensure!(
        (secure || loopback)
            && uri
                .authority()
                .is_some_and(|authority| !authority.as_str().contains('@'))
            && matches!(uri.path(), "" | "/"),
        "Discord Gateway URL is not an approved secure endpoint"
    );
    // Do not accept compression or an unexpected API version from a resume URL.
    Ok(format!(
        "{}://{}/?v=10&encoding=json",
        uri.scheme_str().unwrap_or("wss"),
        uri.authority().unwrap()
    ))
}

/// Converts OS socket timeouts to resumable WouldBlock and checks the total
/// operation deadline even when a peer trickles bytes continuously.
struct BoundedStream {
    socket: TcpStream,
    stop: Stop,
    deadline: Instant,
}

impl BoundedStream {
    fn check(&self) -> io::Result<()> {
        if self.stop.stopped() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "Gateway stopped",
            ));
        }
        if Instant::now() >= self.deadline {
            return Err(io::Error::from(io::ErrorKind::WouldBlock));
        }
        Ok(())
    }
}

fn resumable_io<T>(result: io::Result<T>) -> io::Result<T> {
    result.map_err(|error| {
        if error.kind() == io::ErrorKind::TimedOut {
            io::Error::from(io::ErrorKind::WouldBlock)
        } else {
            error
        }
    })
}

impl Read for BoundedStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        resumable_io(self.socket.read(buffer))
    }
}

impl Write for BoundedStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.check()?;
        resumable_io(self.socket.write(buffer))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.check()?;
        resumable_io(self.socket.flush())
    }
}

type Socket = WebSocket<MaybeTlsStream<BoundedStream>>;

fn io_deadline(socket: &mut Socket, deadline: Instant) {
    match socket.get_mut() {
        MaybeTlsStream::Plain(stream) => stream.deadline = deadline,
        MaybeTlsStream::Rustls(stream) => stream.sock.deadline = deadline,
        _ => {}
    }
}

fn connect(url: &str, stop: &Stop) -> Result<Socket> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let uri: Uri = url
        .parse()
        .map_err(|_| anyhow!("Discord Gateway URL is invalid"))?;
    let authority = uri
        .authority()
        .ok_or_else(|| anyhow!("Discord Gateway URL is invalid"))?;
    let dns_uri: Uri = format!("https://{authority}")
        .parse()
        .map_err(|_| anyhow!("Discord Gateway URL is invalid"))?;
    // The existing HTTP resolver bounds DNS waiting too; its helper receives only
    // the hostname, never the bot credential, session, or message contents.
    let addresses = DefaultResolver::default()
        .resolve(
            &dns_uri,
            &ureq::Agent::config_builder().build(),
            NextTimeout {
                after: ACK_TIMEOUT.into(),
                reason: ureq::Timeout::Resolve,
            },
        )
        .map_err(|_| anyhow!("Discord Gateway name resolution failed"))?;
    let mut connected = None;
    for address in addresses.iter() {
        if stop.stopped() || Instant::now() >= deadline {
            bail!("Discord Gateway connection stopped or timed out");
        }
        let timeout = deadline.saturating_duration_since(Instant::now());
        if let Ok(socket) = TcpStream::connect_timeout(address, timeout) {
            connected = Some(socket);
            break;
        }
    }
    let socket = connected.ok_or_else(|| anyhow!("Discord Gateway connection failed"))?;
    socket
        .set_read_timeout(Some(IO_SLICE))
        .map_err(|_| anyhow!("Discord Gateway socket setup failed"))?;
    socket
        .set_write_timeout(Some(IO_SLICE))
        .map_err(|_| anyhow!("Discord Gateway socket setup failed"))?;
    let stream = BoundedStream {
        socket,
        stop: stop.clone(),
        deadline,
    };
    let config = WebSocketConfig::default()
        .read_buffer_size(16 * 1024)
        .write_buffer_size(0)
        .max_write_buffer_size(16 * 1024)
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let mut handshake = tungstenite::client_tls_with_config(url, stream, Some(config), None);
    loop {
        match handshake {
            Ok((socket, _)) => return Ok(socket),
            Err(HandshakeError::Interrupted(mid))
                if !stop.stopped() && Instant::now() < deadline =>
            {
                handshake = mid.handshake();
            }
            Err(_) => bail!("Discord Gateway secure handshake failed"),
        }
    }
}

#[derive(Default)]
struct Session {
    id: Option<String>,
    url: Option<String>,
    application: Option<String>,
    sequence: Option<u64>,
}

impl Session {
    fn resumable(&self) -> bool {
        self.id.is_some()
            && self.url.is_some()
            && self.application.is_some()
            && self.sequence.is_some()
    }
}

struct Heartbeat {
    interval: Duration,
    next: Instant,
    outstanding: Option<Instant>,
}

impl Heartbeat {
    fn new(interval: Duration, now: Instant, jitter: Duration) -> Self {
        Self {
            interval,
            next: now + jitter,
            outstanding: None,
        }
    }

    fn expired(&self, now: Instant) -> bool {
        self.outstanding
            .is_some_and(|sent| now.saturating_duration_since(sent) >= self.interval)
    }

    fn sent(&mut self, now: Instant, scheduled: bool) {
        // An unsolicited heartbeat must not postpone the existing ACK deadline.
        self.outstanding.get_or_insert(now);
        if scheduled {
            self.next = now + self.interval;
        }
    }
}

fn jitter(maximum: Duration) -> Duration {
    // Timing jitter is not cryptographic; no credential-derived entropy is used.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mixed = nanos.wrapping_mul(0x9e3779b97f4a7c15).rotate_left(37);
    Duration::from_nanos((mixed % maximum.as_nanos().max(1)) as u64)
}

fn send(socket: &mut Socket, payload: Value) -> Result<()> {
    let text = payload.to_string();
    ensure!(
        text.len() <= 4096,
        "Discord Gateway outgoing payload exceeds limit"
    );
    io_deadline(socket, Instant::now() + IO_SLICE);
    socket
        .send(Message::text(text))
        .map_err(|_| anyhow!("Discord Gateway write failed"))
}

enum Disconnect {
    Resume(Duration),
    Identify(Duration),
    Stop,
}

fn close_action(code: u16) -> Result<Disconnect> {
    match code {
        4004 => bail!("Discord Gateway authentication rejected"),
        4010..=4014 => bail!("Discord Gateway configuration or privileged intents rejected"),
        1000 | 1001 | 4003 | 4007 | 4009 => Ok(Disconnect::Identify(Duration::ZERO)),
        4008 => Ok(Disconnect::Resume(Duration::from_secs(30))),
        _ => Ok(Disconnect::Resume(Duration::ZERO)),
    }
}

fn acknowledge(agent: &ureq::Agent, event: &Value, session: &Session, options: &Options) -> bool {
    let data = &event["d"];
    if data["type"].as_u64() != Some(3)
        || data["application_id"].as_str() != session.application.as_deref()
        || session.application.is_none()
    {
        return false;
    }
    let Some(id) = data["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()))
    else {
        return false;
    };
    let Some(token) = data["token"].as_str().filter(|token| {
        !token.is_empty()
            && token.len() <= 512
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    }) else {
        return false;
    };
    let url = format!(
        "{}/interactions/{id}/{token}/callback",
        options.callback_base
    );
    // Admission already bound the owner, guild, and application. Type 6 only
    // defers the response; authoritative channel and callback checks stay upstream.
    // No retry, redirect, pooled-connection replay, response body, or diagnostics.
    agent
        .post(&url)
        .header("User-Agent", "Vendetta (Discord messaging, 0.1)")
        .send_json(json!({"type": 6}))
        .is_ok_and(|response| response.status().is_success())
}

fn connection(
    socket: &mut Socket,
    identity: &Identity,
    stop: &Stop,
    queue: &Mutex<Queue>,
    session: &mut Session,
    options: &Options,
    identifies: &mut VecDeque<Instant>,
) -> Result<Disconnect> {
    let agent = vendetta_http::agent(
        vendetta_http::strict_direct(ACK_TIMEOUT).https_only(!options.allow_loopback),
    );
    let started = Instant::now();
    let mut heartbeat: Option<Heartbeat> = None;
    let mut authenticated = false;
    loop {
        if stop.stopped() {
            // Closing normally is appropriate only for an intentional shutdown.
            io_deadline(socket, Instant::now() + IO_SLICE);
            let _ = socket.close(None);
            return Ok(Disconnect::Stop);
        }
        let now = Instant::now();
        if heartbeat.is_none() && now.duration_since(started) >= HELLO_TIMEOUT {
            return Ok(Disconnect::Resume(Duration::ZERO));
        }
        if !authenticated && now.duration_since(started) >= AUTH_TIMEOUT {
            return Ok(Disconnect::Resume(Duration::ZERO));
        }
        if let Some(heartbeat) = heartbeat.as_mut() {
            if heartbeat.expired(now) {
                return Ok(Disconnect::Resume(Duration::ZERO));
            }
            if now >= heartbeat.next {
                if send(socket, json!({"op": 1, "d": session.sequence})).is_err() {
                    return Ok(Disconnect::Resume(Duration::ZERO));
                }
                heartbeat.sent(now, true);
            }
        }
        io_deadline(socket, Instant::now() + IO_SLICE);
        let message = match socket.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                continue;
            }
            Err(tungstenite::Error::Capacity(_)) => bail!("Discord Gateway payload exceeds limit"),
            Err(_) => return Ok(Disconnect::Resume(Duration::ZERO)),
        };
        let text = match message {
            Message::Text(text) => text,
            Message::Close(frame) => {
                return close_action(frame.map_or(1006, |frame| u16::from(frame.code)));
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => bail!("Discord Gateway returned unsupported encoding"),
        };
        let bytes = text.len();
        let mut event: Value = serde_json::from_str(&text)
            .map_err(|_| anyhow!("Discord Gateway payload is invalid"))?;
        match event["op"].as_u64() {
            Some(10) => {
                ensure!(
                    heartbeat.is_none(),
                    "Discord Gateway repeated its handshake"
                );
                let millis = event["d"]["heartbeat_interval"]
                    .as_u64()
                    .filter(|millis| (100..=300_000).contains(millis))
                    .ok_or_else(|| anyhow!("Discord Gateway heartbeat interval is invalid"))?;
                let interval = Duration::from_millis(millis);
                heartbeat = Some(Heartbeat::new(interval, Instant::now(), jitter(interval)));
                let authentication = if session.resumable() {
                    json!({"op": 6, "d": {"token": identity.token, "session_id": session.id, "seq": session.sequence}})
                } else {
                    let now = Instant::now();
                    identifies
                        .retain(|at| now.duration_since(*at) < Duration::from_secs(24 * 60 * 60));
                    ensure!(
                        identifies.len() < 100,
                        "Discord Gateway daily identify safety limit reached"
                    );
                    // Count the attempt before writing: an uncertain IDENTIFY counts.
                    identifies.push_back(now);
                    *session = Session::default();
                    json!({"op": 2, "d": {"token": identity.token, "intents": INTENTS,
                        "properties": {"os": std::env::consts::OS, "browser": "vendetta", "device": "vendetta"}}})
                };
                if send(socket, authentication).is_err() {
                    return Ok(Disconnect::Resume(Duration::ZERO));
                }
            }
            Some(11) => {
                if let Some(heartbeat) = heartbeat.as_mut() {
                    heartbeat.outstanding = None;
                }
            }
            Some(1) => {
                let Some(heartbeat) = heartbeat.as_mut() else {
                    bail!("Discord Gateway requested a heartbeat before Hello");
                };
                if send(socket, json!({"op": 1, "d": session.sequence})).is_err() {
                    return Ok(Disconnect::Resume(Duration::ZERO));
                }
                heartbeat.sent(Instant::now(), false);
            }
            Some(7) => return Ok(Disconnect::Resume(Duration::ZERO)),
            Some(9) => {
                let delay =
                    options.invalid_session_delay + jitter(options.invalid_session_delay * 4);
                return if event["d"].as_bool() == Some(true) && session.resumable() {
                    Ok(Disconnect::Resume(delay))
                } else {
                    Ok(Disconnect::Identify(delay))
                };
            }
            Some(0) => {
                ensure!(
                    heartbeat.is_some(),
                    "Discord Gateway dispatched before Hello"
                );
                let sequence = event["s"]
                    .as_u64()
                    .ok_or_else(|| anyhow!("Discord Gateway dispatch sequence is invalid"))?;
                if session.sequence.is_some_and(|last| sequence <= last) {
                    continue;
                }
                let kind = event["t"]
                    .as_str()
                    .ok_or_else(|| anyhow!("Discord Gateway dispatch type is invalid"))?;
                let resumed = kind == "RESUMED";
                let interaction = kind == "INTERACTION_CREATE";
                let routed = identity.admits(&event, session);
                let ready = if kind == "READY" {
                    ensure!(
                        !authenticated && !session.resumable(),
                        "Discord Gateway session changed unexpectedly"
                    );
                    let id = event["d"]["session_id"]
                        .as_str()
                        .filter(|id| !id.is_empty() && id.len() <= 256)
                        .ok_or_else(|| anyhow!("Discord Gateway session metadata is invalid"))?
                        .to_owned();
                    let application = event["d"]["application"]["id"]
                        .as_str()
                        .filter(|id| {
                            !id.is_empty()
                                && id.len() <= 20
                                && id.bytes().all(|b| b.is_ascii_digit())
                        })
                        .ok_or_else(|| anyhow!("Discord Gateway application metadata is invalid"))?
                        .to_owned();
                    let url = gateway_url(
                        event["d"]["resume_gateway_url"].as_str().unwrap_or(""),
                        options.allow_loopback,
                    )?;
                    Some((id, application, url))
                } else {
                    // Resume replay precedes RESUMED, but belongs to the already
                    // authenticated, retained session; new sessions require READY.
                    ensure!(
                        session.resumable(),
                        "Discord Gateway dispatched before authentication"
                    );
                    None
                };
                if routed && interaction {
                    event["_vendetta_ack"] =
                        Value::Bool(acknowledge(&agent, &event, session, options));
                }
                if routed {
                    queue
                        .lock()
                        .map_err(|_| anyhow!("Discord Gateway queue failed"))?
                        .push(event, bytes + 32, options.capacity)?;
                }
                // Metadata and out-of-scope events are consumed without retention.
                // Admitted events must enter the queue before the cursor advances.
                session.sequence = Some(sequence);
                if let Some((id, application, url)) = ready {
                    session.id = Some(id);
                    session.application = Some(application);
                    session.url = Some(url);
                    authenticated = true;
                } else if resumed {
                    authenticated = true;
                }
                if authenticated {
                    queue
                        .lock()
                        .map_err(|_| anyhow!("Discord Gateway queue failed"))?
                        .connected = true;
                }
            }
            _ => bail!("Discord Gateway opcode is unsupported"),
        }
    }
}

fn run(
    url: &str,
    identity: &Identity,
    stop: &Stop,
    queue: &Mutex<Queue>,
    options: &Options,
) -> Result<()> {
    let mut session = Session::default();
    let mut identifies = VecDeque::new();
    let mut failures = 0u32;
    let mut delay = Duration::ZERO;
    loop {
        if !session.resumable()
            && let Some(last) = identifies.back()
        {
            delay = delay.max(
                options
                    .identify_spacing
                    .saturating_sub(Instant::now().duration_since(*last)),
            );
        }
        if !stop.wait(delay) {
            return Ok(());
        }
        let started = Instant::now();
        let destination = session.url.as_deref().unwrap_or(url);
        let action = match connect(destination, stop) {
            Ok(mut socket) => connection(
                &mut socket,
                identity,
                stop,
                queue,
                &mut session,
                options,
                &mut identifies,
            )?,
            Err(_) => Disconnect::Resume(Duration::ZERO),
        };
        queue
            .lock()
            .map_err(|_| anyhow!("Discord Gateway queue failed"))?
            .connected = false;
        if stop.stopped() || matches!(action, Disconnect::Stop) {
            return Ok(());
        }
        if started.elapsed() >= Duration::from_secs(60) {
            failures = 0;
        }
        failures = failures.saturating_add(1);
        let minimum = match action {
            Disconnect::Identify(delay) => {
                // Sequence numbers are scoped to a session, not globally ordered.
                session = Session::default();
                delay
            }
            Disconnect::Resume(delay) => delay,
            Disconnect::Stop => return Ok(()),
        };
        let backoff = (options.retry_base * (1u32 << failures.min(6))).min(Duration::from_secs(30));
        delay = minimum.max(backoff + jitter(options.retry_base));
    }
}

#[cfg(test)]
#[path = "discord_gateway/tests.rs"]
mod tests;
