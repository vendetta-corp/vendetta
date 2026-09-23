use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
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
}

impl Gateway {
    pub(super) fn start(url: String, token: String, stop: Arc<AtomicBool>) -> Result<Self> {
        Self::start_with(url, token, stop, Options::default())
    }

    #[cfg(test)]
    pub(super) fn start_for_test(
        url: String,
        token: String,
        stop: Arc<AtomicBool>,
        callback_base: String,
    ) -> Result<Self> {
        Self::start_with(
            url,
            token,
            stop,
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
        options: Options,
    ) -> Result<Self> {
        let url = gateway_url(&url, options.allow_loopback)?;
        ensure!(
            !token.is_empty() && token.len() <= 512 && !token.chars().any(char::is_whitespace),
            "Discord Gateway credential is invalid"
        );
        let queue = Arc::new(Mutex::new(Queue::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Stop {
            own: stop.clone(),
            external,
        };
        let worker_queue = queue.clone();
        let thread = thread::Builder::new()
            .name("muxscope-discord-gateway".into())
            .spawn(move || {
                if let Err(error) = run(&url, &token, &worker_stop, &worker_queue, &options) {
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
            let _ = thread.join();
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
    // Type 6 only defers the component response. It neither authorizes a user nor
    // edits a menu. Owner, guild, channel, and callback validation remain upstream.
    // No retry, redirect, pooled-connection replay, response body, or diagnostics.
    agent
        .post(&url)
        .header(
            "User-Agent",
            "DiscordBot (https://git.example.com/gngeorgiev/muxscope, 0.1.0)",
        )
        .send_json(json!({"type": 6}))
        .is_ok_and(|response| response.status().is_success())
}

fn connection(
    socket: &mut Socket,
    token: &str,
    stop: &Stop,
    queue: &Mutex<Queue>,
    session: &mut Session,
    options: &Options,
    identifies: &mut VecDeque<Instant>,
) -> Result<Disconnect> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .https_only(!options.allow_loopback)
            .http_status_as_error(false)
            .max_redirects(0)
            .max_idle_connections(0)
            .max_response_header_size(16 * 1024)
            .timeout_global(Some(ACK_TIMEOUT))
            .proxy(None)
            .build(),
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
                    json!({"op": 6, "d": {"token": token, "session_id": session.id, "seq": session.sequence}})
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
                    json!({"op": 2, "d": {"token": token, "intents": INTENTS,
                        "properties": {"os": std::env::consts::OS, "browser": "muxscope", "device": "muxscope"}}})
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
                let routed = interaction || kind == "MESSAGE_CREATE";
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
                if interaction {
                    event["_muxscope_ack"] =
                        Value::Bool(acknowledge(&agent, &event, session, options));
                }
                if routed {
                    queue
                        .lock()
                        .map_err(|_| anyhow!("Discord Gateway queue failed"))?
                        .push(event, bytes + 32, options.capacity)?;
                }
                // Ignored metadata is consumed internally. Routed events must
                // enter the queue before the resume cursor can advance.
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

fn run(url: &str, token: &str, stop: &Stop, queue: &Mutex<Queue>, options: &Options) -> Result<()> {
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
                token,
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
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;
    use tungstenite::protocol::CloseFrame;
    use tungstenite::protocol::frame::coding::CloseCode;

    type ServerSocket = WebSocket<TcpStream>;

    fn listener() -> (TcpListener, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        (listener, url)
    }

    fn accept(listener: &TcpListener) -> ServerSocket {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    stream
                        .set_write_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    return tungstenite::accept(stream).unwrap();
                }
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("synthetic Gateway accept failed: {error}"),
            }
        }
    }

    fn server_send(socket: &mut ServerSocket, value: Value) {
        socket.send(Message::text(value.to_string())).unwrap();
    }

    fn receive_op(socket: &mut ServerSocket, opcode: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(
                Instant::now() < deadline,
                "expected Gateway opcode {opcode}"
            );
            match socket.read().unwrap() {
                Message::Text(text) => {
                    let event: Value = serde_json::from_str(&text).unwrap();
                    if event["op"] == opcode {
                        return event;
                    }
                    assert_eq!(event["op"], 1, "unexpected synthetic Gateway operation");
                    server_send(socket, json!({"op": 11}));
                }
                Message::Ping(_) | Message::Pong(_) => {}
                other => panic!("unexpected synthetic Gateway frame: {other:?}"),
            }
        }
    }

    fn hello(socket: &mut ServerSocket, interval: u64) {
        server_send(
            socket,
            json!({"op": 10, "d": {"heartbeat_interval": interval}}),
        );
    }

    fn ready(socket: &mut ServerSocket, url: &str, sequence: u64, session: &str) {
        server_send(
            socket,
            json!({"op": 0, "t": "READY", "s": sequence, "d": {
                "session_id": session, "resume_gateway_url": url, "application": {"id": "42"}
            }}),
        );
    }

    fn message(socket: &mut ServerSocket, sequence: u64, id: &str) {
        server_send(
            socket,
            json!({"op": 0, "t": "MESSAGE_CREATE", "s": sequence, "d": {"id": id, "content": "synthetic"}}),
        );
    }

    fn hold(mut socket: ServerSocket, done: mpsc::Receiver<()>) {
        socket
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(4);
        while done.try_recv().is_err() && Instant::now() < deadline {
            match socket.read() {
                Ok(Message::Text(text)) => {
                    let event: Value = serde_json::from_str(&text).unwrap();
                    if event["op"] == 1 {
                        server_send(&mut socket, json!({"op": 11}));
                    }
                }
                Ok(Message::Close(_)) | Err(tungstenite::Error::ConnectionClosed) => return,
                Err(tungstenite::Error::Io(error))
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => return,
                _ => {}
            }
        }
    }

    fn test_gateway(url: &str) -> Gateway {
        Gateway::start_for_test(
            url.into(),
            "synthetic-token".into(),
            Arc::new(AtomicBool::new(false)),
            "http://127.0.0.1:1/api/v10".into(),
        )
        .unwrap()
    }

    fn collect(gateway: &mut Gateway, count: usize) -> Vec<Value> {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut events = Vec::new();
        while events.len() < count {
            if let Ok(batch) = gateway.drain(16) {
                events.extend(batch);
            }
            assert!(
                Instant::now() < deadline,
                "synthetic Gateway events missing"
            );
            thread::sleep(Duration::from_millis(5));
        }
        events
    }

    #[test]
    fn synthetic_gateway_resumes_and_deduplicates_dispatch() {
        let (listener, url) = listener();
        let server_url = url.clone();
        let (done, finished) = mpsc::channel();
        let (start, started) = mpsc::channel();
        let (offline, disconnected) = mpsc::channel();
        let (resume, resume_allowed) = mpsc::channel();
        let server = thread::spawn(move || {
            started.recv_timeout(Duration::from_secs(3)).unwrap();
            let mut first = accept(&listener);
            hello(&mut first, 10_000);
            let identify = receive_op(&mut first, 2);
            assert_eq!(identify["d"]["intents"], INTENTS);
            ready(&mut first, &server_url, 1, "first-session");
            message(&mut first, 2, "first");
            server_send(&mut first, json!({"op": 7}));
            let mut resumed = accept(&listener);
            offline.send(()).unwrap();
            resume_allowed.recv_timeout(Duration::from_secs(3)).unwrap();
            hello(&mut resumed, 10_000);
            let resume = receive_op(&mut resumed, 6);
            assert_eq!(resume["d"]["seq"], 2);
            assert_eq!(resume["d"]["session_id"], "first-session");
            message(&mut resumed, 2, "duplicate-must-not-escape");
            message(&mut resumed, 3, "second");
            server_send(
                &mut resumed,
                json!({"op": 0, "s": 4, "t": "RESUMED", "d": {}}),
            );
            hold(resumed, finished);
        });
        let mut gateway = test_gateway(&url);
        assert!(
            gateway.drain(16).is_err(),
            "unauthenticated Gateway must be unavailable"
        );
        start.send(()).unwrap();
        disconnected.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(
            gateway.drain(16).is_err(),
            "disconnected Gateway must retain, not drain, queued input"
        );
        resume.send(()).unwrap();
        let events = collect(&mut gateway, 2);
        let ids: Vec<_> = events
            .iter()
            .filter_map(|event| event["d"]["id"].as_str())
            .collect();
        assert_eq!(ids, ["first", "second"]);
        drop(gateway);
        let _ = done.send(());
        server.join().unwrap();
    }

    #[test]
    fn synthetic_invalid_session_reidentifies_with_fresh_sequence() {
        let (listener, url) = listener();
        let server_url = url.clone();
        let (done, finished) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut first = accept(&listener);
            hello(&mut first, 10_000);
            receive_op(&mut first, 2);
            ready(&mut first, &server_url, 50, "old-session");
            message(&mut first, 51, "old");
            server_send(&mut first, json!({"op": 9, "d": false}));
            let mut new_session = accept(&listener);
            hello(&mut new_session, 10_000);
            receive_op(&mut new_session, 2);
            ready(&mut new_session, &server_url, 1, "new-session");
            message(&mut new_session, 2, "new");
            hold(new_session, finished);
        });
        let mut gateway = test_gateway(&url);
        let events = collect(&mut gateway, 2);
        let ids: Vec<_> = events
            .iter()
            .filter_map(|event| event["d"]["id"].as_str())
            .collect();
        assert_eq!(ids, ["old", "new"]);
        drop(gateway);
        let _ = done.send(());
        server.join().unwrap();
    }

    #[test]
    fn synthetic_requested_heartbeat_and_missing_ack_resume() {
        let (listener, url) = listener();
        let server_url = url.clone();
        let (done, finished) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut first = accept(&listener);
            hello(&mut first, 200);
            receive_op(&mut first, 2);
            ready(&mut first, &server_url, 1, "heartbeat-session");
            server_send(&mut first, json!({"op": 1, "d": null}));
            while receive_op(&mut first, 1)["d"] != 1 {
                server_send(&mut first, json!({"op": 11}));
            }
            // Deliberately omit ACK: the listener must abandon this socket.
            let mut resumed = accept(&listener);
            hello(&mut resumed, 10_000);
            assert_eq!(receive_op(&mut resumed, 6)["d"]["seq"], 1);
            server_send(
                &mut resumed,
                json!({"op": 0, "s": 2, "t": "RESUMED", "d": {}}),
            );
            message(&mut resumed, 3, "heartbeat-recovered");
            hold(resumed, finished);
        });
        let mut gateway = test_gateway(&url);
        let events = collect(&mut gateway, 1);
        assert_eq!(events[0]["d"]["id"], "heartbeat-recovered");
        drop(gateway);
        let _ = done.send(());
        server.join().unwrap();
    }

    #[test]
    fn heartbeat_ack_does_not_extend_an_unacknowledged_request() {
        let now = Instant::now();
        let interval = Duration::from_secs(10);
        let mut heartbeat = Heartbeat::new(interval, now, Duration::from_secs(3));
        assert_eq!(heartbeat.next, now + Duration::from_secs(3));
        heartbeat.sent(now, false);
        heartbeat.sent(now + Duration::from_secs(9), false);
        assert!(heartbeat.expired(now + interval));
        heartbeat.outstanding = None;
        assert!(!heartbeat.expired(now + interval));
    }

    #[test]
    fn synthetic_queue_overflow_fails_closed_without_partial_drain() {
        let (listener, url) = listener();
        let server_url = url.clone();
        let server = thread::spawn(move || {
            let mut socket = accept(&listener);
            hello(&mut socket, 10_000);
            receive_op(&mut socket, 2);
            ready(&mut socket, &server_url, 1, "overflow-session");
            message(&mut socket, 2, "would-be-partial");
            message(&mut socket, 3, "overflow");
            message(&mut socket, 4, "overflow-confirmed");
            let _ = socket.read();
        });
        let mut gateway = Gateway::start_with(
            url,
            "synthetic-token".into(),
            Arc::new(AtomicBool::new(false)),
            Options {
                allow_loopback: true,
                capacity: 2,
                ..Options::default()
            },
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !gateway.thread.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        for _ in 0..2 {
            let error = gateway.drain(16).unwrap_err().to_string();
            assert!(error.contains("overflow"));
            assert!(!error.contains("synthetic"));
        }
        drop(gateway);
        server.join().unwrap();
    }

    #[test]
    fn synthetic_fatal_authentication_stops_without_reconnect() {
        let (listener, url) = listener();
        let server = thread::spawn(move || {
            let mut socket = accept(&listener);
            hello(&mut socket, 10_000);
            receive_op(&mut socket, 2);
            socket
                .close(Some(CloseFrame {
                    code: CloseCode::Library(4004),
                    reason: "synthetic-token must never escape".into(),
                }))
                .unwrap();
        });
        let mut gateway = test_gateway(&url);
        let deadline = Instant::now() + Duration::from_secs(3);
        while !gateway.thread.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        let error = gateway.drain(16).unwrap_err().to_string();
        assert!(!error.contains("synthetic-token"));
        assert!(error.contains("authentication"));
        drop(gateway);
        server.join().unwrap();
        for code in 4010..=4014 {
            assert!(close_action(code).is_err());
        }
    }

    #[test]
    fn dropping_gateway_joins_idle_listener_without_stopping_other_transports() {
        let (listener, url) = listener();
        let server_url = url.clone();
        let (done, finished) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut socket = accept(&listener);
            hello(&mut socket, 10_000);
            receive_op(&mut socket, 2);
            ready(&mut socket, &server_url, 1, "idle-session");
            message(&mut socket, 2, "listener-ready");
            hold(socket, finished);
        });
        let external = Arc::new(AtomicBool::new(false));
        let mut gateway = Gateway::start_for_test(
            url,
            "synthetic-token".into(),
            external.clone(),
            "http://127.0.0.1:1".into(),
        )
        .unwrap();
        collect(&mut gateway, 1);
        let start = Instant::now();
        drop(gateway);
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(!external.load(Ordering::Acquire));
        let _ = done.send(());
        server.join().unwrap();
    }

    #[test]
    fn synthetic_component_ack_precedes_queue_and_checks_application() {
        let http = TcpListener::bind("127.0.0.1:0").unwrap();
        http.set_nonblocking(true).unwrap();
        let base = format!("http://{}/api/v10", http.local_addr().unwrap());
        let (acked, observed) = mpsc::channel();
        let callback = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                if let Ok((stream, _)) = http.accept() {
                    break stream;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            let header_end = loop {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0 && request.len() < 8192);
                request.extend_from_slice(&buffer[..count]);
                if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = std::str::from_utf8(&request[..header_end]).unwrap();
            let length: usize = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .unwrap()
                .1
                .trim()
                .parse()
                .unwrap();
            assert!(length <= 1024);
            while request.len() < header_end + length {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            assert_eq!(
                serde_json::from_slice::<Value>(&request[header_end..header_end + length]).unwrap(),
                json!({"type": 6})
            );
            assert!(request.starts_with(
                b"POST /api/v10/interactions/77/synthetic-interaction-token/callback "
            ));
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                .unwrap();
            acked.send(()).unwrap();
        });
        let (listener, url) = listener();
        let server_url = url.clone();
        let (done, finished) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut socket = accept(&listener);
            hello(&mut socket, 10_000);
            receive_op(&mut socket, 2);
            ready(&mut socket, &server_url, 1, "ack-session");
            for (sequence, application) in [(2, "42"), (3, "wrong-app")] {
                server_send(
                    &mut socket,
                    json!({"op": 0, "t": "INTERACTION_CREATE", "s": sequence, "d": {
                        "type": 3, "application_id": application, "id": "77", "token": "synthetic-interaction-token",
                        "data": {"custom_id": "synthetic"}
                    }}),
                );
            }
            hold(socket, finished);
        });
        let mut gateway = Gateway::start_for_test(
            url,
            "synthetic-token".into(),
            Arc::new(AtomicBool::new(false)),
            base,
        )
        .unwrap();
        let events = collect(&mut gateway, 2);
        observed.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(events[0]["_muxscope_ack"], true);
        assert_eq!(events[1]["_muxscope_ack"], false);
        drop(gateway);
        let _ = done.send(());
        server.join().unwrap();
        callback.join().unwrap();
    }

    #[test]
    fn synthetic_metadata_is_consumed_without_filling_queue() {
        let (listener, url) = listener();
        let server_url = url.clone();
        let (done, finished) = mpsc::channel();
        let server = thread::spawn(move || {
            let mut socket = accept(&listener);
            hello(&mut socket, 10_000);
            receive_op(&mut socket, 2);
            ready(&mut socket, &server_url, 1, "metadata-session");
            for sequence in 2..8 {
                server_send(
                    &mut socket,
                    json!({"op": 0, "s": sequence, "t": "GUILD_CREATE", "d": {"id": "123"}}),
                );
            }
            message(&mut socket, 8, "routed-after-metadata");
            hold(socket, finished);
        });
        let mut gateway = Gateway::start_with(
            url,
            "synthetic-token".into(),
            Arc::new(AtomicBool::new(false)),
            Options {
                allow_loopback: true,
                capacity: 1,
                ..Options::default()
            },
        )
        .unwrap();
        let events = collect(&mut gateway, 1);
        assert_eq!(events[0]["d"]["id"], "routed-after-metadata");
        drop(gateway);
        let _ = done.send(());
        server.join().unwrap();
    }

    #[test]
    fn gateway_urls_cannot_redirect_credentials() {
        for url in [
            "ws://gateway.discord.gg",
            "wss://evil.example",
            "wss://gateway.discord.gg.evil.example",
            "wss://secret@gateway.discord.gg",
            "wss://gateway.discord.gg:444",
            "wss://gateway.discord.gg/private",
        ] {
            assert!(gateway_url(url, false).is_err());
        }
        assert_eq!(
            gateway_url("wss://gateway-us-east1-b.discord.gg/?encoding=etf", false).unwrap(),
            "wss://gateway-us-east1-b.discord.gg/?v=10&encoding=json"
        );
    }
}
