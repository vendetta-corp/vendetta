//! The chat view's link to the app plugin (docs/app-protocol.md), as the web
//! and iOS apps keep theirs: a paired device's WebSocket on a thread of its
//! own, `hello` with the last epoch, sequence, and known keys (or `pair` the
//! first time), deflated frames inflated, pings, reconnects with the kit's
//! backoff, and the coordinator's workers through the kit's `Endpoints`. The
//! chat state is the model's, on the UI thread; this only carries frames.
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};
use tungstenite::handshake::HandshakeError;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};
use vendetta_kit::connect::{Backoff, Endpoints, Timers, Worker};

/// The paired device's file in the state folder.
pub(crate) const DEVICE_FILE: &str = "tui-app.json";
/// Points the chat view at an app endpoint, with `VENDETTA_TUI_APP_TOKEN`, for tests.
pub(crate) const URL_ENV: &str = "VENDETTA_TUI_APP_URL";
pub(crate) const TOKEN_ENV: &str = "VENDETTA_TUI_APP_TOKEN";

/// How long a connection may take from opening to being welcomed.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// How often the client pings; silence for 2.5 times as long closes the link.
const PING_EVERY: Duration = Duration::from_secs(25);
/// How long one read waits before the thread looks at what to send.
const SLICE: Duration = Duration::from_millis(50);
/// The largest frame taken, inflated or not.
const MAX_FRAME: usize = 64 * 1024 * 1024;

/// What the TUI keeps of its pairing: 0600 in the state folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Device {
    pub token: String,
    #[serde(default)]
    pub device: String,
    /// The local app endpoint it paired with, `ws://HOST:PORT/v1`.
    #[serde(default)]
    pub url: String,
}

fn device_path() -> PathBuf {
    vendetta_protocol::state_directory().join(DEVICE_FILE)
}

pub(crate) fn load_device() -> Option<Device> {
    let path = device_path();
    let raw = vendetta_ui_common::safe_file::read_regular_text(&path, 64 * 1024).ok()?;
    serde_json::from_str::<Device>(&raw)
        .ok()
        .filter(|device| !device.token.is_empty())
}

pub(crate) fn save_device(device: &Device) -> Result<()> {
    let directory = vendetta_protocol::state_directory();
    vendetta_protocol::private_state_directory(&directory)?;
    vendetta_protocol::write_private(&device_path(), &serde_json::to_vec(device)?)
}

/// How the first frame introduces this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Credentials {
    Token(String),
    Pair { code: String, device_name: String },
}

/// How long a coordinator may refuse a device just paired with this worker,
/// before it has adopted it.
const ADOPTING: Duration = Duration::from_secs(60);

/// Where and as whom the link connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// The endpoint it connects to first: the coordinator's app when this
    /// worker is linked to one, else this worker's.
    pub url: String,
    /// This worker's own app endpoint, a fallback beside the fleet's workers.
    pub local: Option<String>,
    /// This worker's id in the fleet, whose entry falls back to `local`.
    pub own_worker: Option<String>,
    pub credentials: Credentials,
    /// The device file to keep the pairing in; tests keep none.
    pub keep: bool,
    /// The coordinator's app, where a pairing made here moves once paired.
    pub fleet: Option<String>,
}

/// What the chat view starts from, as the worker's control socket says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    Ready(Settings),
    /// The app plugin is off: the words to show.
    Off(String),
    Failed(String),
}

pub(crate) const APP_OFF: &str = "The app plugin is off, and the chat view is its client. Enable it with `[plugins.app]` in ~/.config/vendetta/config.toml (`vendetta config edit`), then reopen Chats.";

/// The device's name: "Terminal on HOST".
fn device_name() -> String {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        })
        .map(|host| host.trim().to_owned())
        .filter(|host| !host.is_empty())
        .unwrap_or_else(|| "this computer".to_owned());
    format!("Terminal on {host}")
}

/// The loopback address of the app's `endpoint` answer, as `ws://HOST:PORT/v1`.
fn local_url(endpoint: &Value) -> Option<String> {
    endpoint["listen"]
        .as_str()
        .filter(|listen| !listen.is_empty())
        .map(|listen| format!("ws://{listen}/v1"))
}

/// Reads where to connect, pairing first when this device has no token.
/// Blocking: run it off the UI thread.
pub(crate) fn plan() -> Plan {
    if let Ok(url) = std::env::var(URL_ENV) {
        let token = std::env::var(TOKEN_ENV).unwrap_or_default();
        return Plan::Ready(Settings {
            url: url.clone(),
            local: Some(url),
            own_worker: None,
            credentials: Credentials::Token(token),
            keep: false,
            fleet: None,
        });
    }
    match plan_with_worker(load_device()) {
        Ok(plan) => plan,
        Err(error) => Plan::Failed(format!("{error:#}")),
    }
}

fn plan_with_worker(saved: Option<Device>) -> Result<Plan> {
    let socket = vendetta_protocol::socket_path()?;
    plan_with(
        vendetta_protocol::Client::connect(&socket, "chooser"),
        saved,
    )
}

fn plan_with(control: Result<vendetta_protocol::Client>, saved: Option<Device>) -> Result<Plan> {
    let control = match control {
        Ok(control) => control,
        // Paired already: the app answers without the worker's word.
        Err(_) if saved.is_some() => {
            let saved = saved.expect("checked");
            return Ok(Plan::Ready(Settings {
                url: saved.url.clone(),
                local: Some(saved.url),
                own_worker: None,
                credentials: Credentials::Token(saved.token),
                keep: true,
                fleet: None,
            }));
        }
        Err(error) => {
            return Err(error.context(
                "The Vendetta worker is not running; start it with `vendetta notify start`",
            ));
        }
    };
    let status = control
        .call("coordinator_status", json!({}))
        .unwrap_or(Value::Null);
    let linked = status["state"] == "linked";
    let fleet = linked
        .then(|| status["app_url"].as_str().map(str::to_owned))
        .flatten()
        .filter(|url| !url.is_empty());
    let own_worker = status["worker_id"].as_str().map(str::to_owned);
    if let Some(saved) = saved {
        // The app's address now, should its listen address have moved since pairing.
        let local = control
            .call(
                "service_call",
                json!({"service": "app", "method": "endpoint", "args": {}}),
            )
            .ok()
            .and_then(|endpoint| local_url(&endpoint))
            .unwrap_or(saved.url);
        return Ok(Plan::Ready(Settings {
            url: fleet.unwrap_or_else(|| local.clone()),
            local: Some(local),
            own_worker,
            credentials: Credentials::Token(saved.token),
            keep: true,
            fleet: None,
        }));
    }
    let paired = control.call(
        "service_call",
        json!({"service": "app", "method": "pair", "args": {}}),
    );
    let paired = match paired {
        Ok(paired) => paired,
        Err(error) => {
            let words = format!("{error:#}");
            if words.contains("service_unknown") || words.contains("service_starting") {
                return Ok(Plan::Off(APP_OFF.to_owned()));
            }
            return Err(error.context("Could not pair with the app plugin"));
        }
    };
    let code = paired["code"]
        .as_str()
        .context("The app plugin gave no pairing code")?;
    let url = paired["url"]
        .as_str()
        .filter(|url| !url.is_empty())
        .context("The app plugin gave no endpoint")?;
    // The pairing is this worker's: the first link goes there, and later ones
    // to the coordinator, which knows the device by then.
    Ok(Plan::Ready(Settings {
        url: url.to_owned(),
        local: Some(url.to_owned()),
        own_worker,
        credentials: Credentials::Pair {
            code: code.to_owned(),
            device_name: device_name(),
        },
        keep: true,
        fleet,
    }))
}

/// The link's state, as the view shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Link {
    Connecting,
    Online,
    /// Waiting this many seconds before it tries again.
    Waiting(f64),
    /// The server refused this device; trying again will not help.
    Refused {
        code: String,
        message: String,
    },
}

/// What the thread tells the UI.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Incoming {
    Link(Link),
    /// A frame the server sent, parsed.
    Frame(Value),
    /// The endpoint serving now: a worker directly, or none for the paired
    /// server; with the fleet's workers as the last frame named them.
    Endpoint {
        direct: Option<Worker>,
        workers: Vec<Worker>,
    },
    /// The device was paired: its token is kept, or `error` says why not.
    Paired {
        error: Option<String>,
    },
}

/// Where a `hello` resumes, kept by the model as it applies frames.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Resume {
    pub epoch: String,
    pub seq: u64,
    /// Content keys of the messages held, newest first.
    pub known: Vec<String>,
}

enum Command {
    Send(String),
    Stop,
}

/// The UI thread's handle on the link.
pub(crate) struct Session {
    commands: mpsc::Sender<Command>,
    pub incoming: mpsc::Receiver<Incoming>,
    pub resume: Arc<Mutex<Resume>>,
    /// The endpoint connected to last, `ws://` or `wss://`: its `/media/` URLs.
    pub url: Arc<Mutex<String>>,
}

impl Session {
    /// Starts the link's thread; `wake` nudges the UI loop for each report.
    pub(crate) fn start(settings: Settings, wake: Option<mpsc::SyncSender<()>>) -> Self {
        let (commands, receiver) = mpsc::channel();
        let (sender, incoming) = mpsc::channel();
        let resume = Arc::new(Mutex::new(Resume::default()));
        let shared = resume.clone();
        let url = Arc::new(Mutex::new(settings.url.clone()));
        let current = url.clone();
        std::thread::Builder::new()
            .name("chat-link".into())
            .spawn(move || {
                let mut connection =
                    Connection::new(settings, receiver, Reporter { sender, wake }, shared);
                connection.url = current;
                connection.run();
            })
            .expect("spawn the chat link");
        Self {
            commands,
            incoming,
            resume,
            url,
        }
    }

    /// Writes a frame on the live connection; one written while there is
    /// none is dropped, as the model's unanswered sends expect.
    pub(crate) fn send(&self, frame: &Value) {
        let _ = self.commands.send(Command::Send(frame.to_string()));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
    }
}

struct Reporter {
    sender: mpsc::Sender<Incoming>,
    wake: Option<mpsc::SyncSender<()>>,
}

impl Reporter {
    fn report(&self, incoming: Incoming) -> bool {
        let sent = self.sender.send(incoming).is_ok();
        if let Some(wake) = &self.wake {
            let _ = wake.try_send(());
        }
        sent
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// A frame's JSON: text as it came, binary inflated (RFC 1951, no header).
pub(crate) fn frame_text(message: Message) -> Result<Option<String>> {
    match message {
        Message::Text(text) => Ok(Some(text.as_str().to_owned())),
        Message::Binary(data) => {
            let mut text = String::new();
            flate2::read::DeflateDecoder::new(&data[..])
                .take(MAX_FRAME as u64)
                .read_to_string(&mut text)
                .context("Inflate a frame")?;
            Ok(Some(text))
        }
        _ => Ok(None),
    }
}

/// The first frame: `pair`, or `hello` resuming where the model is.
pub(crate) fn first_frame(credentials: &Credentials, resume: &Resume, fresh: bool) -> Value {
    match credentials {
        Credentials::Pair { code, device_name } => {
            json!({"type": "pair", "code": code, "device_name": device_name})
        }
        Credentials::Token(token) => {
            let (epoch, seq) = if fresh {
                ("", 0)
            } else {
                (resume.epoch.as_str(), resume.seq)
            };
            let mut hello =
                json!({"type": "hello", "token": token, "epoch": epoch, "cursor": seq.to_string()});
            if !resume.known.is_empty() {
                hello["known"] = json!(resume.known);
            }
            hello
        }
    }
}

/// The workers a frame names, with this worker's entry reached at its own
/// local endpoint: loopback is closer than its public name.
pub(crate) fn workers_of(frame: &Value, own: Option<&str>, local: Option<&str>) -> Vec<Worker> {
    let mut workers: Vec<Worker> = frame
        .get("workers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|worker| serde_json::from_value(worker.clone()).ok())
        .collect();
    if let (Some(own), Some(local)) = (own, local)
        && let Some(worker) = workers.iter_mut().find(|worker| worker.id == own)
    {
        worker.url = Some(local.to_owned());
    }
    workers
}

fn connect(url: &str, deadline: Instant) -> Result<Socket> {
    let uri: tungstenite::http::Uri = url.parse().map_err(|_| anyhow!("Bad app URL {url}"))?;
    let host = uri.host().context("The app URL names no host")?;
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("wss") {
            443
        } else {
            80
        });
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let mut stream = None;
    for address in (host, port).to_socket_addrs()? {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        if let Ok(found) = TcpStream::connect_timeout(&address, left) {
            stream = Some(found);
            break;
        }
    }
    let stream = stream.with_context(|| format!("Could not reach {url}"))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(SLICE))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    let mut handshake = tungstenite::client_tls_with_config(url, stream, Some(config), None);
    loop {
        match handshake {
            Ok((socket, _)) => return Ok(socket),
            Err(HandshakeError::Interrupted(mid)) if Instant::now() < deadline => {
                handshake = mid.handshake();
            }
            Err(HandshakeError::Interrupted(_)) => bail!("The app endpoint did not answer"),
            Err(HandshakeError::Failure(error)) => return Err(error.into()),
        }
    }
}

fn would_block(error: &tungstenite::Error) -> bool {
    matches!(error, tungstenite::Error::Io(error)
        if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

fn jitter() -> f64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    0.8 + f64::from(nanos % 1000) / 1000.0 * 0.4
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// How one connection ended.
enum Ended {
    /// It dropped or failed: its endpoint may be down.
    Dropped,
    /// This side replaced it, as for a reconnect or a move back to the coordinator.
    Replaced,
    Stopped,
}

/// The link's thread.
struct Connection {
    settings: Settings,
    credentials: Credentials,
    endpoints: Option<Endpoints>,
    commands: mpsc::Receiver<Command>,
    reporter: Reporter,
    resume: Arc<Mutex<Resume>>,
    /// Where it connects now, for the view's media URLs.
    url: Arc<Mutex<String>>,
    backoff: Backoff,
    fresh: bool,
    workers: Vec<Worker>,
    /// A connection trying the coordinator while a worker serves: its outcome.
    trial: Option<mpsc::Receiver<bool>>,
    /// Until when a refusal is the coordinator not knowing a device just
    /// paired with this worker yet, and is tried again.
    adopting: Option<Instant>,
}

impl Connection {
    fn new(
        settings: Settings,
        commands: mpsc::Receiver<Command>,
        reporter: Reporter,
        resume: Arc<Mutex<Resume>>,
    ) -> Self {
        // A pairing connects where it paired; the fleet's endpoints wait for a token.
        let endpoints = matches!(settings.credentials, Credentials::Token(_))
            .then(|| Endpoints::new(&settings.url, Timers::default()));
        Self {
            credentials: settings.credentials.clone(),
            settings,
            endpoints,
            commands,
            reporter,
            resume,
            url: Arc::default(),
            backoff: Backoff::default(),
            fresh: false,
            workers: Vec::new(),
            trial: None,
            adopting: None,
        }
    }

    fn run(mut self) {
        loop {
            let url = self.target();
            if let Ok(mut current) = self.url.lock() {
                current.clone_from(&url);
            }
            if !self.reporter.report(Incoming::Link(Link::Connecting)) {
                return;
            }
            let ended = match connect(&url, Instant::now() + CONNECT_TIMEOUT) {
                Ok(socket) => self.serve(socket),
                Err(_) => Ended::Dropped,
            };
            match ended {
                Ended::Stopped => return,
                Ended::Replaced => continue,
                Ended::Dropped => {
                    if let Some(endpoints) = &mut self.endpoints {
                        endpoints.failed(now_ms());
                    }
                }
            }
            let mut delay = self.backoff.next(jitter());
            // A coordinator pairing tries again soon enough to move to a worker on time.
            if self.endpoints.as_ref().is_some_and(Endpoints::has_workers) {
                delay = delay.min(2.0);
            }
            if !self.reporter.report(Incoming::Link(Link::Waiting(delay))) {
                return;
            }
            if !self.wait(Duration::from_secs_f64(delay)) {
                return;
            }
        }
    }

    /// Waits out a backoff; false once stopped.
    fn wait(&mut self, delay: Duration) -> bool {
        let until = Instant::now() + delay;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            match self.commands.recv_timeout(left) {
                Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return false,
                // Nothing goes while offline: the model sends again once online.
                Ok(Command::Send(_)) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => return true,
            }
        }
    }

    fn target(&mut self) -> String {
        let Some(endpoints) = &mut self.endpoints else {
            return self.settings.url.clone();
        };
        let target = endpoints.target(now_ms());
        // Another endpoint holds other state: it is read whole.
        if target.fresh {
            self.fresh = true;
        }
        let _ = self.reporter.report(Incoming::Endpoint {
            direct: target.worker,
            workers: self.workers.clone(),
        });
        target.url
    }

    fn serve(&mut self, mut socket: Socket) -> Ended {
        let resume = self.resume.lock().map(|r| r.clone()).unwrap_or_default();
        let first = first_frame(&self.credentials, &resume, self.fresh);
        self.fresh = false;
        if socket.send(Message::text(first.to_string())).is_err() {
            return Ended::Dropped;
        }
        let opened = Instant::now();
        let mut authenticated = false;
        let mut heard = Instant::now();
        let mut pinged = Instant::now();
        loop {
            if !authenticated && opened.elapsed() > CONNECT_TIMEOUT {
                return Ended::Dropped;
            }
            if heard.elapsed() > PING_EVERY.mul_f64(2.5) {
                return Ended::Dropped;
            }
            if pinged.elapsed() >= PING_EVERY {
                pinged = Instant::now();
                if socket
                    .send(Message::text(json!({"type": "ping"}).to_string()))
                    .is_err()
                {
                    return Ended::Dropped;
                }
            }
            loop {
                match self.commands.try_recv() {
                    Ok(Command::Send(text)) if authenticated => {
                        if socket.send(Message::text(text)).is_err() {
                            return Ended::Dropped;
                        }
                    }
                    Ok(Command::Send(_)) => {}
                    Ok(Command::Stop) | Err(mpsc::TryRecvError::Disconnected) => {
                        let _ = socket.close(None);
                        return Ended::Stopped;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            if self.coordinator_back() {
                let _ = socket.close(None);
                return Ended::Replaced;
            }
            let message = match socket.read() {
                Ok(message) => message,
                Err(error) if would_block(&error) => {
                    let _ = socket.flush();
                    continue;
                }
                Err(_) => return Ended::Dropped,
            };
            heard = Instant::now();
            let Ok(Some(text)) = frame_text(message) else {
                continue;
            };
            let Ok(frame) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let kind = frame["type"].as_str().unwrap_or_default().to_owned();
            if kind == "error"
                && let Some(code) = frame["code"].as_str()
                && ["unauthorized", "pairing", "busy"].contains(&code)
            {
                // A busy server is temporary; a refused device is not, but for
                // one the coordinator has yet to hear of from this worker.
                if code == "busy" || self.adopting.is_some_and(|until| Instant::now() < until) {
                    return Ended::Dropped;
                }
                let message = frame["message"].as_str().unwrap_or("Refused").to_owned();
                let _ = self.reporter.report(Incoming::Link(Link::Refused {
                    code: code.to_owned(),
                    message,
                }));
                return self.wait_for_stop();
            }
            if kind == "paired"
                && let Some(token) = frame["token"].as_str()
            {
                self.credentials = Credentials::Token(token.to_owned());
                let device = Device {
                    token: token.to_owned(),
                    device: frame["device"].as_str().unwrap_or_default().to_owned(),
                    url: self.settings.local.clone().unwrap_or_default(),
                };
                let error = self
                    .settings
                    .keep
                    .then(|| save_device(&device).err().map(|e| format!("{e:#}")))
                    .flatten();
                let _ = self.reporter.report(Incoming::Paired { error });
                // Paired with this worker: its chats alone take input here, so
                // the link moves to the coordinator's app, which adopts the device.
                if let Some(fleet) = self.settings.fleet.take() {
                    self.settings.url = fleet;
                    self.endpoints = Some(Endpoints::new(&self.settings.url, Timers::default()));
                    self.adopting = Some(Instant::now() + ADOPTING);
                    self.fresh = true;
                    return Ended::Replaced;
                }
            }
            if matches!(kind.as_str(), "snapshot" | "welcome" | "workers") {
                self.workers_named(&frame, !authenticated && kind != "workers");
            }
            if !authenticated && matches!(kind.as_str(), "snapshot" | "welcome") {
                authenticated = true;
                self.backoff.reset();
                if !self.reporter.report(Incoming::Link(Link::Online)) {
                    return Ended::Stopped;
                }
            }
            if !self.reporter.report(Incoming::Frame(frame)) {
                return Ended::Stopped;
            }
        }
    }

    /// A refused device waits to be dropped: trying again will not help.
    fn wait_for_stop(&mut self) -> Ended {
        loop {
            match self.commands.recv() {
                Ok(Command::Stop) | Err(_) => return Ended::Stopped,
                Ok(Command::Send(_)) => {}
            }
        }
    }

    fn workers_named(&mut self, frame: &Value, answered: bool) {
        let Some(endpoints) = &mut self.endpoints else {
            return;
        };
        let workers = workers_of(
            frame,
            self.settings.own_worker.as_deref(),
            self.settings.local.as_deref(),
        );
        if !workers.is_empty() {
            self.workers = workers.clone();
        }
        endpoints.workers(workers);
        if answered {
            endpoints.answered(now_ms());
        }
        let _ = self.reporter.report(Incoming::Endpoint {
            direct: endpoints.direct(),
            workers: self.workers.clone(),
        });
    }

    /// While a worker serves: once due, a trial connection to the
    /// coordinator; true once it answered, to move back to it.
    fn coordinator_back(&mut self) -> bool {
        if let Some(trial) = &self.trial {
            match trial.try_recv() {
                Ok(true) => {
                    self.trial = None;
                    if let Some(endpoints) = &mut self.endpoints {
                        endpoints.coordinator_answered();
                    }
                    return true;
                }
                Ok(false) | Err(mpsc::TryRecvError::Disconnected) => self.trial = None,
                Err(mpsc::TryRecvError::Empty) => return false,
            }
        }
        let Credentials::Token(token) = &self.credentials else {
            return false;
        };
        let Some(url) = self
            .endpoints
            .as_mut()
            .and_then(|endpoints| endpoints.retry_due(now_ms()))
        else {
            return false;
        };
        let (sender, receiver) = mpsc::channel();
        let token = token.clone();
        self.trial = Some(receiver);
        std::thread::spawn(move || {
            let _ = sender.send(answers(&url, &token));
        });
        false
    }
}

/// Whether `url` welcomes this device now.
fn answers(url: &str, token: &str) -> bool {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let Ok(mut socket) = connect(url, deadline) else {
        return false;
    };
    let hello = json!({"type": "hello", "token": token, "epoch": "", "cursor": "0"});
    if socket.send(Message::text(hello.to_string())).is_err() {
        return false;
    }
    while Instant::now() < deadline {
        match socket.read() {
            Ok(message) => {
                let Ok(Some(text)) = frame_text(message) else {
                    continue;
                };
                let kind = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|frame| frame["type"].as_str().map(str::to_owned));
                if matches!(kind.as_deref(), Some("welcome" | "snapshot")) {
                    let _ = socket.close(None);
                    return true;
                }
            }
            Err(error) if would_block(&error) => {}
            Err(_) => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// `plan_with` over the test's scripted worker.
    fn plan_through(
        script: impl FnOnce(&crate::server::fake::Worker),
        saved: Option<Device>,
    ) -> (Plan, Vec<(String, Value)>) {
        let folder = crate::test_support::tempdir().unwrap();
        let worker = crate::server::fake::Worker::serve(&folder.path().join("tmux"));
        script(&worker);
        let control = vendetta_protocol::Client::over(worker.connect(), "chooser");
        let plan = plan_with(control, saved).unwrap_or_else(|e| Plan::Failed(format!("{e:#}")));
        (plan, worker.calls())
    }

    #[test]
    fn with_no_device_it_pairs_through_the_worker_as_terminal_on_this_host() {
        let (plan, calls) = plan_through(
            |worker| {
                worker.answer("service_call", |params| match params["method"].as_str() {
                    Some("pair") => Ok(json!({"code": "123456", "url": "ws://127.0.0.1:9/v1"})),
                    other => Err(format!("unexpected {other:?}")),
                });
            },
            None,
        );
        let Plan::Ready(settings) = plan else {
            panic!("{plan:?}")
        };
        assert_eq!(settings.url, "ws://127.0.0.1:9/v1");
        assert!(settings.keep, "the pairing is kept");
        let Credentials::Pair { code, device_name } = settings.credentials else {
            panic!("no pairing")
        };
        assert_eq!(code, "123456");
        assert!(device_name.starts_with("Terminal on "), "{device_name}");
        assert_eq!(
            calls
                .iter()
                .filter(|(method, _)| method == "service_call")
                .count(),
            1
        );
    }

    #[test]
    fn a_linked_worker_pairs_here_first_and_moves_to_the_coordinators_app() {
        let (plan, _) = plan_through(
            |worker| {
                worker
                    .reply(
                        "coordinator_status",
                        json!({"state": "linked", "app_url": "wss://hub/v1", "worker_id": "w1"}),
                    )
                    .reply(
                        "service_call",
                        json!({"code": "1", "url": "ws://127.0.0.1:9/v1"}),
                    );
            },
            None,
        );
        let Plan::Ready(settings) = plan else {
            panic!("{plan:?}")
        };
        assert_eq!(settings.url, "ws://127.0.0.1:9/v1");
        assert_eq!(settings.fleet.as_deref(), Some("wss://hub/v1"));
        assert_eq!(settings.own_worker.as_deref(), Some("w1"));
    }

    #[test]
    fn a_saved_device_uses_its_token_at_the_apps_address_now() {
        let saved = Device {
            token: "kept".into(),
            device: "d".into(),
            url: "ws://127.0.0.1:1/v1".into(),
        };
        let (plan, calls) = plan_through(
            |worker| {
                worker.reply("service_call", json!({"listen": "127.0.0.1:2"}));
            },
            Some(saved.clone()),
        );
        let Plan::Ready(settings) = plan else {
            panic!("{plan:?}")
        };
        assert_eq!(settings.url, "ws://127.0.0.1:2/v1");
        assert_eq!(settings.credentials, Credentials::Token("kept".into()));
        assert!(
            calls.iter().all(|(_, params)| params["method"] != "pair"),
            "a paired device paired again"
        );
        // With the worker down, the saved pairing still connects.
        let plan = plan_with(Err(anyhow!("down")), Some(saved)).unwrap();
        let Plan::Ready(settings) = plan else {
            panic!("{plan:?}")
        };
        assert_eq!(settings.url, "ws://127.0.0.1:1/v1");
    }

    #[test]
    fn with_the_app_plugin_off_chats_says_how_to_enable_it() {
        let (plan, _) = plan_through(
            |worker| {
                worker.answer("service_call", |_| Err("service_unknown: app".into()));
            },
            None,
        );
        assert_eq!(plan, Plan::Off(APP_OFF.to_owned()));
        let plan = plan_with(Err(anyhow!("down")), None);
        assert!(
            format!("{:#}", plan.unwrap_err()).contains("vendetta notify start"),
            "no way to start the worker said"
        );
    }

    #[test]
    fn the_local_url_is_the_endpoints_listen_address() {
        assert_eq!(
            local_url(&json!({"listen": "127.0.0.1:8743", "public_url": "wss://x/v1"})).as_deref(),
            Some("ws://127.0.0.1:8743/v1")
        );
        assert_eq!(local_url(&json!(null)), None);
    }

    #[test]
    fn a_hello_resumes_where_the_model_is_and_lists_what_it_knows() {
        let resume = Resume {
            epoch: "e1".into(),
            seq: 42,
            known: vec!["k2".into(), "k1".into()],
        };
        let token = Credentials::Token("t".into());
        assert_eq!(
            first_frame(&token, &resume, false),
            json!({"type": "hello", "token": "t", "epoch": "e1", "cursor": "42", "known": ["k2", "k1"]})
        );
        // A fresh start asks for the whole state.
        assert_eq!(first_frame(&token, &resume, true)["cursor"], json!("0"));
        let pair = Credentials::Pair {
            code: "123456".into(),
            device_name: "Terminal on box".into(),
        };
        assert_eq!(
            first_frame(&pair, &resume, false),
            json!({"type": "pair", "code": "123456", "device_name": "Terminal on box"})
        );
        assert!(
            first_frame(&token, &Resume::default(), false)
                .get("known")
                .is_none()
        );
    }

    #[test]
    fn a_deflated_frame_reads_as_its_json() {
        let json = r#"{"type":"snapshot","seq":3}"#;
        let mut deflated = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
        deflated.write_all(json.as_bytes()).unwrap();
        let data = deflated.finish().unwrap();
        assert_eq!(
            frame_text(Message::binary(data)).unwrap().as_deref(),
            Some(json)
        );
        assert_eq!(
            frame_text(Message::text("{}")).unwrap().as_deref(),
            Some("{}")
        );
        assert!(
            frame_text(Message::Ping(Vec::new().into()))
                .unwrap()
                .is_none()
        );
        assert!(frame_text(Message::binary(vec![0xff, 0x00, 0x13])).is_err());
    }

    #[test]
    fn this_workers_entry_falls_back_to_its_local_endpoint() {
        let frame = json!({"workers": [
            {"id": "w1", "name": "box", "url": "wss://box.example/v1", "state": "linked"},
            {"id": "w2", "name": "pi", "url": "wss://pi.example/v1", "state": "unreachable"},
            {"bad": true}
        ]});
        let workers = workers_of(&frame, Some("w1"), Some("ws://127.0.0.1:8743/v1"));
        assert_eq!(workers.len(), 2);
        assert_eq!(workers[0].url.as_deref(), Some("ws://127.0.0.1:8743/v1"));
        assert_eq!(workers[1].url.as_deref(), Some("wss://pi.example/v1"));
        assert!(workers_of(&json!({}), None, None).is_empty());
    }

    #[test]
    fn the_device_file_keeps_the_token_and_where_it_paired() {
        let saved: Device =
            serde_json::from_str(r#"{"token":"t","device":"d","url":"ws://127.0.0.1:1/v1"}"#)
                .unwrap();
        assert_eq!(saved.url, "ws://127.0.0.1:1/v1");
        let old: Device = serde_json::from_str(r#"{"token":"t"}"#).unwrap();
        assert!(old.url.is_empty());
    }
}
