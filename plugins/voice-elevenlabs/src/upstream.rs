//! The loopback listener ElevenLabs' Speech Engine calls through the public
//! address: one WebSocket per call, signed with `sha256(api key)` and for a
//! conversation minted here. Anything else gets `403`, or a closed socket.
use crate::{
    call::{Call, Calls, Out},
    jwt,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::ErrorKind,
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket,
    handshake::server::{ErrorResponse, Request, Response},
    protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode},
};

/// The path the public address forwards.
pub(crate) const PATH: &str = "/voice";
/// Calls at once, signed or not.
const MAX_CONNECTIONS: usize = 4;
/// The most one frame from ElevenLabs holds: a whole conversation's history.
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(10);
/// How long a read waits before the connection writes what is queued.
const SLICE: Duration = Duration::from_millis(20);
/// How the server tells a live call from a gone one. ElevenLabs sends nothing
/// while the owner is quiet, pings included, so the server pings it every
/// `ping`; a call that answers nothing for `idle` is gone.
#[derive(Clone, Copy)]
pub(crate) struct Liveness {
    pub(crate) ping: Duration,
    pub(crate) idle: Duration,
}

const LIVENESS: Liveness = Liveness {
    ping: Duration::from_secs(20),
    idle: Duration::from_secs(90),
};
const WATCH: Duration = Duration::from_secs(60);
/// Failed calls tolerated per minute before every call waits a second.
const FAILURES: usize = 10;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

struct Listener {
    calls: Arc<Calls>,
    active: AtomicUsize,
    failures: Mutex<VecDeque<Instant>>,
    liveness: Liveness,
}

/// Binds `listen` and serves ElevenLabs' calls until `stop`.
pub(crate) fn start(
    listen: std::net::SocketAddr,
    calls: Arc<Calls>,
    stop: Arc<AtomicBool>,
) -> Result<std::net::SocketAddr> {
    start_with(listen, calls, stop, LIVENESS)
}

/// `start`, telling gone calls by `liveness`.
pub(crate) fn start_with(
    listen: std::net::SocketAddr,
    calls: Arc<Calls>,
    stop: Arc<AtomicBool>,
    liveness: Liveness,
) -> Result<std::net::SocketAddr> {
    let listener = TcpListener::bind(listen).context("Bind the voice upstream")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let shared = Arc::new(Listener {
        calls,
        active: AtomicUsize::new(0),
        failures: Mutex::new(VecDeque::new()),
        liveness,
    });
    thread::Builder::new()
        .name("voice-accept".into())
        .spawn(move || {
            let heartbeat = vendetta_protocol::Heartbeat::new("Voice accept", WATCH);
            while !stop.load(Ordering::Acquire) {
                heartbeat.beat();
                match listener.accept() {
                    Ok((stream, _)) => {
                        if shared.active.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                            shared.active.fetch_sub(1, Ordering::AcqRel);
                            continue;
                        }
                        let shared = shared.clone();
                        let spawned = thread::Builder::new().name("voice-upstream".into()).spawn({
                            let shared = shared.clone();
                            move || {
                                if let Err(error) = connection(stream, &shared) {
                                    eprintln!("Voice upstream refused: {error:#}");
                                    shared.fail();
                                }
                                shared.active.fetch_sub(1, Ordering::AcqRel);
                            }
                        });
                        if spawned.is_err() {
                            shared.active.fetch_sub(1, Ordering::AcqRel);
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(200)),
                }
            }
        })?;
    Ok(address)
}

impl Listener {
    fn throttled(&self) -> bool {
        let mut failures = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        while failures
            .front()
            .is_some_and(|at| at.elapsed() > FAILURE_WINDOW)
        {
            failures.pop_front();
        }
        failures.len() >= FAILURES
    }

    fn fail(&self) {
        let mut failures = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        failures.push_back(Instant::now());
    }
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or_default()
}

fn refuse(status: tungstenite::http::StatusCode, text: &str) -> ErrorResponse {
    let mut reject = ErrorResponse::new(Some(text.into()));
    *reject.status_mut() = status;
    // A whole response, so the proxy in front (Funnel) passes it on.
    let headers = reject.headers_mut();
    headers.insert(tungstenite::http::header::CONTENT_LENGTH, text.len().into());
    headers.insert(
        tungstenite::http::header::CONNECTION,
        tungstenite::http::HeaderValue::from_static("close"),
    );
    reject
}

/// Which key signed the call, and the conversation it names, if any.
type Signed = Option<([u8; 32], Option<String>)>;

fn connection(stream: TcpStream, shared: &Listener) -> Result<()> {
    if shared.throttled() {
        thread::sleep(Duration::from_secs(1));
    }
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(HANDSHAKE))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_MESSAGE_BYTES);
    config.max_frame_size = Some(MAX_MESSAGE_BYTES);
    let signed: Arc<Mutex<Signed>> = Arc::default();
    let keys = shared.calls.keys();
    // tungstenite's callback type fixes the error response.
    #[allow(clippy::result_large_err)]
    let check = {
        let signed = signed.clone();
        move |request: &Request, response: Response| {
            if request.uri().path() != PATH {
                return Err(refuse(
                    tungstenite::http::StatusCode::NOT_FOUND,
                    "Not found",
                ));
            }
            let token = request
                .headers()
                .get(jwt::HEADER)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default();
            let now = now_seconds();
            match keys
                .iter()
                .find_map(|key| Some((*key, jwt::verify(token, key, now).ok()?)))
            {
                Some((key, claims)) => {
                    *signed.lock().unwrap_or_else(|p| p.into_inner()) =
                        Some((key, claims.conversation));
                    Ok(response)
                }
                None => Err(refuse(
                    tungstenite::http::StatusCode::FORBIDDEN,
                    "Forbidden",
                )),
            }
        }
    };
    let mut socket =
        tungstenite::accept_hdr_with_config(stream, check, Some(config)).context("Handshake")?;
    let (key, named) = signed
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
        .context("Unsigned")?;
    let deadline = Instant::now() + HANDSHAKE;
    let init = loop {
        ensure!(Instant::now() < deadline, "No init");
        if let Some(value) = read(&mut socket)? {
            break value;
        }
    };
    let conversation = init["conversation_id"].as_str().unwrap_or_default();
    let (sender, outgoing) = mpsc::channel();
    let call = (init["type"] == "init"
        && named.as_deref().is_none_or(|named| named == conversation))
    .then(|| shared.calls.claim(conversation, &key, sender))
    .flatten();
    let Some(call) = call else {
        let _ = socket.close(Some(CloseFrame {
            code: CloseCode::Policy,
            reason: "Unknown conversation".into(),
        }));
        let _ = socket.flush();
        anyhow::bail!("Not a conversation started here");
    };
    socket.get_ref().set_read_timeout(Some(SLICE))?;
    let outcome = serve(&mut socket, &call, &outgoing, shared.liveness);
    if outcome.is_err() {
        call.closed_upstream();
    }
    let _ = socket.close(None);
    let _ = socket.flush();
    outcome
}

/// Reads ElevenLabs' messages and writes the call's until either ends.
fn serve(
    socket: &mut WebSocket<TcpStream>,
    call: &Arc<Call>,
    outgoing: &mpsc::Receiver<Out>,
    liveness: Liveness,
) -> Result<()> {
    let heartbeat = vendetta_protocol::Heartbeat::new("Voice upstream", WATCH);
    let mut heard = Instant::now();
    let mut pinged = Instant::now();
    loop {
        heartbeat.beat();
        if pinged.elapsed() >= liveness.ping {
            socket.send(Message::Ping(Vec::new().into()))?;
            pinged = Instant::now();
        }
        loop {
            match outgoing.try_recv() {
                Ok(Out::Frame(frame)) => socket.send(Message::text(frame.to_string()))?,
                Ok(Out::Close) | Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        if call.ended() {
            return Ok(());
        }
        ensure!(heard.elapsed() < liveness.idle, "ElevenLabs went quiet");
        let Some(message) = read(socket)? else {
            continue;
        };
        heard = Instant::now();
        match message["type"].as_str().unwrap_or_default() {
            "ping" => {
                let mut pong = json!({"type":"pong"});
                if let Some(id) = message.get("event_id") {
                    pong["event_id"] = id.clone();
                }
                socket.send(Message::text(pong.to_string()))?;
            }
            "user_transcript" => {
                let Some(event_id) = message["event_id"].as_u64() else {
                    continue;
                };
                // The whole history comes each time, oldest first.
                let users: Vec<&str> = message["user_transcript"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|turn| turn["role"] == "user")
                    .filter_map(|turn| turn["content"].as_str())
                    .collect();
                call.heard(event_id, &users);
            }
            // An error's message may quote what was said: never logged.
            "close" | "error" => {
                call.closed_upstream();
                return Ok(());
            }
            _ => {}
        }
    }
}

/// One JSON message, or none when nothing arrived within the read timeout.
fn read(socket: &mut WebSocket<TcpStream>) -> Result<Option<Value>> {
    match socket.read() {
        Ok(Message::Text(text)) => Ok(serde_json::from_str(text.as_str()).ok()),
        // A closed socket ends the conversation as its `close` does.
        Ok(Message::Close(_)) => Ok(Some(json!({"type":"close"}))),
        // An answer to the server's ping: the call is alive.
        Ok(Message::Pong(_)) => Ok(Some(json!({"type":"pong"}))),
        Ok(_) => Ok(None),
        Err(tungstenite::Error::Io(error))
            if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests;
