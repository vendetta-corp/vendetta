//! The chat view's link to the app plugin (docs/app-protocol.md), as the web
//! and iOS apps keep theirs: a paired device's WebSocket on a thread of its
//! own, `hello` with the last epoch, sequence, and known keys (or `pair` the
//! first time), deflated frames inflated, pings, reconnects with the kit's
//! backoff, and the coordinator's workers through the kit's `Endpoints`. The
//! chat state is the model's, on the UI thread; this only carries frames.
use super::hosts::{self, Host};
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
    vendetta_protocol_rt::state_directory().join(DEVICE_FILE)
}

pub(crate) fn load_device() -> Option<Device> {
    let path = device_path();
    let raw = vendetta_safe_fs::read_regular_text(&path, 64 * 1024).ok()?;
    serde_json::from_str::<Device>(&raw)
        .ok()
        .filter(|device| !device.token.is_empty())
}

pub(crate) fn save_device(device: &Device) -> Result<()> {
    let directory = vendetta_protocol_rt::state_directory();
    vendetta_protocol_rt::private_state_directory(&directory)?;
    vendetta_protocol_rt::write_private(&device_path(), &serde_json::to_vec(device)?)
}

/// How the first frame introduces this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Credentials {
    Token(String),
    Pair { code: String, device_name: String },
}

/// Where and as whom the link connects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// The endpoint it paired with, this worker's app; it never leaves a
    /// worker's, and falls back from a coordinator's only while it is down.
    pub url: String,
    /// This worker's own app endpoint, a fallback beside the fleet's workers.
    pub local: Option<String>,
    /// This worker's id in the fleet, whose entry falls back to `local`.
    pub own_worker: Option<String>,
    pub credentials: Credentials,
    /// The device those credentials are, as the server knows it; none until it is paired.
    pub device: String,
    /// The device file to keep the pairing in; tests keep none.
    pub keep: bool,
    /// When a coordinator pairing falls back to a worker and tries again.
    pub timers: Timers,
    /// Whether this connection asks the server for live diffs (`hello` `live_diffs`).
    pub live_diffs: bool,
    /// The coordinator or other computer it connects to; none on this one.
    pub host: Option<Host>,
}

/// What the chat view starts from, as the worker's control socket says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    Ready(Box<Settings>),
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
/// `wanted` names the computer the owner chose. Blocking: run it off the UI thread.
pub(crate) fn plan(chosen: Option<&hosts::Chosen>) -> Plan {
    if let Ok(url) = std::env::var(URL_ENV) {
        let token = std::env::var(TOKEN_ENV).unwrap_or_default();
        return Plan::Ready(Box::new(Settings {
            url: url.clone(),
            local: Some(url),
            own_worker: None,
            credentials: Credentials::Token(token),
            device: String::new(),
            keep: false,
            timers: Timers::default(),
            live_diffs: true,
            host: None,
        }));
    }
    let saved = load_device();
    match plan_to(control(), saved, chosen) {
        Ok(plan) => plan,
        Err(error) => Plan::Failed(format!("{error:#}")),
    }
}

fn control() -> Result<vendetta_protocol_rt::Client> {
    vendetta_protocol_rt::Client::connect(&vendetta_protocol_rt::socket_path()?, "chooser")
}

/// How often, and for how long, a computer is asked whether it knows a
/// device paired just now: the coordinator hands it on within seconds, and
/// ten refusals in a minute would make every device wait.
const SPREADS_EVERY: Duration = Duration::from_secs(3);
const SPREADS_WITHIN: Duration = Duration::from_secs(12);

/// The plan for the one the owner chose, or the default; the link never
/// leaves it.
fn plan_to(
    control: Result<vendetta_protocol_rt::Client>,
    saved: Option<Device>,
    chosen: Option<&hosts::Chosen>,
) -> Result<Plan> {
    // This computer's app may answer while its worker doesn't.
    if chosen.is_some_and(hosts::Chosen::here) {
        return plan_with(control, saved);
    }
    let control = control.context(hosts::NO_WORKER)?;
    let known = hosts::known(&control)?;
    let host = match chosen {
        Some(chosen) => hosts::find(&known, chosen)?,
        None => (hosts::default_of(&known).cloned()).context(hosts::NO_WORKER)?,
    };
    if host.here {
        return plan_with(Ok(control), saved);
    }
    if let Some(why) = host.no_app() {
        bail!(why);
    }
    let url = host.url.clone().expect("it has an app");
    let device = match saved {
        Some(saved) => saved,
        // This computer's app pairs the terminal, for every computer of the owner's.
        None => match plan_with(Ok(control), None)? {
            Plan::Ready(here) => {
                let device = pair_here(&here)?;
                let paired = Instant::now();
                loop {
                    std::thread::sleep(SPREADS_EVERY);
                    if answers(&url, &device.token) || paired.elapsed() >= SPREADS_WITHIN {
                        break;
                    }
                }
                device
            }
            other => return Ok(other),
        },
    };
    let own = known.into_iter().find(|host| host.here);
    Ok(Plan::Ready(Box::new(Settings {
        url,
        local: None,
        own_worker: own.map(|host| host.id).filter(|id| !id.is_empty()),
        credentials: Credentials::Token(device.token),
        device: device.device,
        keep: true,
        // The owner chose it: no fallback, however long it is down.
        timers: Timers {
            fallback_ms: i64::MAX,
            ..Timers::default()
        },
        live_diffs: true,
        host: Some(host),
    })))
}

/// Pairs with this computer's app and keeps the device.
fn pair_here(here: &Settings) -> Result<Device> {
    let first = first_frame(&here.credentials, &Resume::default(), true, true);
    let paired = first_answer(&here.url, &first, &["paired"])
        .context("Could not pair with the app plugin")?;
    let token = paired["token"]
        .as_str()
        .context("The app plugin gave no token")?;
    let device = Device {
        token: token.to_owned(),
        device: paired["device"].as_str().unwrap_or_default().to_owned(),
        url: here.url.clone(),
    };
    if here.keep {
        save_device(&device)?;
    }
    Ok(device)
}

fn plan_with(control: Result<vendetta_protocol_rt::Client>, saved: Option<Device>) -> Result<Plan> {
    let control = match control {
        Ok(control) => control,
        // Paired already: the app answers without the worker's word.
        Err(_) if saved.is_some() => {
            let saved = saved.expect("checked");
            return Ok(Plan::Ready(Box::new(Settings {
                url: saved.url.clone(),
                local: Some(saved.url),
                own_worker: None,
                credentials: Credentials::Token(saved.token),
                device: saved.device,
                keep: true,
                timers: Timers::default(),
                live_diffs: true,
                host: None,
            })));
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
        return Ok(Plan::Ready(Box::new(Settings {
            url: local.clone(),
            local: Some(local),
            own_worker,
            credentials: Credentials::Token(saved.token),
            device: saved.device,
            keep: true,
            timers: Timers::default(),
            live_diffs: true,
            host: None,
        })));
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
    // The pairing is this worker's, and so is every link after it.
    Ok(Plan::Ready(Box::new(Settings {
        url: url.to_owned(),
        local: Some(url.to_owned()),
        own_worker,
        credentials: Credentials::Pair {
            code: code.to_owned(),
            device_name: device_name(),
        },
        device: String::new(),
        keep: true,
        timers: Timers::default(),
        live_diffs: true,
        host: None,
    })))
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
    /// The kit's endpoints as they stand: which serves now, the paired
    /// worker, and the fleet's workers, for what is out of reach.
    Endpoint(Box<Reach>),
    /// This is `device` now, paired: its token is kept, or `error` says why not.
    Paired {
        device: String,
        error: Option<String>,
    },
}

/// The link's [`Endpoints`], as the view asks them what is out of reach.
#[derive(Clone, Debug)]
pub(crate) struct Reach(pub Endpoints);

impl PartialEq for Reach {
    fn eq(&self, other: &Self) -> bool {
        self.0.save() == other.0.save() && self.0.direct() == other.0.direct()
    }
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
    /// A frame, and its hold on `Session::unwritten` until it is written or let go.
    Send(String, Arc<()>),
    Stop,
}

/// How long closing waits for the frames sent just before to be written.
const LAST_FRAMES: Duration = Duration::from_millis(500);

/// The UI thread's handle on the link.
pub(crate) struct Session {
    commands: mpsc::Sender<Command>,
    /// Shared by every frame not written yet.
    unwritten: Arc<()>,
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
            unwritten: Arc::new(()),
            incoming,
            resume,
            url,
        }
    }

    /// Writes a frame on the live connection; one written while there is
    /// none is dropped, as the model's unanswered sends expect.
    pub(crate) fn send(&self, frame: &Value) {
        let _ = self
            .commands
            .send(Command::Send(frame.to_string(), self.unwritten.clone()));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        // The chooser may exit now, and the link's thread with it: what the
        // last key sent, a chat read, goes first.
        let until = Instant::now() + LAST_FRAMES;
        while Arc::strong_count(&self.unwritten) > 1 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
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
pub(crate) fn first_frame(
    credentials: &Credentials,
    resume: &Resume,
    fresh: bool,
    live_diffs: bool,
) -> Value {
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
            if !live_diffs {
                hello["live_diffs"] = json!(false);
            }
            hello
        }
    }
}

/// The newest `workers` event in `frame`, alone or in an `events` batch.
fn workers_event(frame: &Value) -> Option<&Value> {
    let named = |event: &&Value| event["type"] == "workers";
    match frame["events"].as_array() {
        Some(events) if frame["type"] == "events" => events.iter().rev().find(named),
        _ => Some(frame).filter(named),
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
    endpoints: Endpoints,
    commands: mpsc::Receiver<Command>,
    reporter: Reporter,
    resume: Arc<Mutex<Resume>>,
    /// Where it connects now, for the view's media URLs.
    url: Arc<Mutex<String>>,
    backoff: Backoff,
    fresh: bool,
    /// A connection trying the coordinator while a worker serves: its outcome.
    trial: Option<mpsc::Receiver<bool>>,
}

impl Connection {
    fn new(
        settings: Settings,
        commands: mpsc::Receiver<Command>,
        reporter: Reporter,
        resume: Arc<Mutex<Resume>>,
    ) -> Self {
        let endpoints = Endpoints::new(&settings.url, settings.timers);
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
            trial: None,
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
                Ended::Dropped => self.endpoints.failed(now_ms()),
            }
            let mut delay = self.backoff.next(jitter());
            // A coordinator pairing tries again soon enough to move to a worker on time.
            if self.endpoints.has_workers() {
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
                Ok(Command::Send(..)) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => return true,
            }
        }
    }

    fn target(&mut self) -> String {
        let target = self.endpoints.target(now_ms());
        // Another endpoint holds other state: it is read whole.
        if target.fresh {
            self.fresh = true;
        }
        let _ = self
            .reporter
            .report(Incoming::Endpoint(Box::new(Reach(self.endpoints.clone()))));
        target.url
    }

    fn serve(&mut self, mut socket: Socket) -> Ended {
        let resume = self.resume.lock().map(|r| r.clone()).unwrap_or_default();
        let paired_first = matches!(self.credentials, Credentials::Pair { .. });
        let first = first_frame(
            &self.credentials,
            &resume,
            self.fresh,
            self.settings.live_diffs,
        );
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
                    Ok(Command::Send(text, _unwritten)) if authenticated => {
                        if socket.send(Message::text(text)).is_err() {
                            return Ended::Dropped;
                        }
                    }
                    Ok(Command::Send(..)) => {}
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
            if kind == "error" {
                // One of a request's own settles that request, in the model.
                let refusal = vendetta_kit::link::refused(&vendetta_kit::link::heard_frame(&frame));
                if refusal.busy {
                    return Ended::Dropped;
                }
                if let Some(code) = refusal.refused {
                    let message = refusal.message;
                    let _ = self
                        .reporter
                        .report(Incoming::Link(Link::Refused { code, message }));
                    return self.wait_for_stop();
                }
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
                let _ = self.reporter.report(Incoming::Paired {
                    device: device.device,
                    error,
                });
            }
            if matches!(kind.as_str(), "snapshot" | "welcome") {
                self.endpoints.serving(frame["self_worker"].as_str());
                self.workers_named(&frame, !authenticated);
            } else if let Some(event) = workers_event(&frame) {
                self.workers_named(event, false);
            }
            if !authenticated && matches!(kind.as_str(), "snapshot" | "welcome") {
                authenticated = true;
                self.backoff.reset();
                // A `pair` frame carries no `live_diffs` field; turn them off once welcomed.
                if paired_first
                    && !self.settings.live_diffs
                    && socket
                        .send(Message::text(
                            json!({"type": "live_diffs", "on": false}).to_string(),
                        ))
                        .is_err()
                {
                    return Ended::Dropped;
                }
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
                Ok(Command::Send(..)) => {}
            }
        }
    }

    /// The workers a `snapshot`, `welcome`, or `workers` event names;
    /// `answered` by the endpoint's first frame.
    fn workers_named(&mut self, frame: &Value, answered: bool) {
        let workers = workers_of(
            frame,
            self.settings.own_worker.as_deref(),
            self.settings.local.as_deref(),
        );
        let endpoints = &mut self.endpoints;
        endpoints.workers(workers);
        if answered {
            endpoints.answered(now_ms());
        }
        let _ = self
            .reporter
            .report(Incoming::Endpoint(Box::new(Reach(endpoints.clone()))));
    }

    /// While a worker serves: once due, a trial connection to the
    /// coordinator; true once it answered, to move back to it.
    fn coordinator_back(&mut self) -> bool {
        if let Some(trial) = &self.trial {
            match trial.try_recv() {
                Ok(true) => {
                    self.trial = None;
                    self.endpoints.coordinator_answered();
                    return true;
                }
                Ok(false) | Err(mpsc::TryRecvError::Disconnected) => self.trial = None,
                Err(mpsc::TryRecvError::Empty) => return false,
            }
        }
        let Credentials::Token(token) = &self.credentials else {
            return false;
        };
        let Some(url) = self.endpoints.retry_due(now_ms()) else {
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
    let hello = json!({"type": "hello", "token": token, "epoch": "", "cursor": "0"});
    first_answer(url, &hello, &["welcome", "snapshot"]).is_some()
}

/// The first frame of one of `kinds` that `url` answers `first` with.
fn first_answer(url: &str, first: &Value, kinds: &[&str]) -> Option<Value> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    let mut socket = connect(url, deadline).ok()?;
    socket.send(Message::text(first.to_string())).ok()?;
    while Instant::now() < deadline {
        match socket.read() {
            Ok(message) => {
                let Ok(Some(text)) = frame_text(message) else {
                    continue;
                };
                let frame: Value = serde_json::from_str(&text).unwrap_or_default();
                let kind = frame["type"].as_str().unwrap_or_default();
                if kinds.contains(&kind) {
                    let _ = socket.close(None);
                    return Some(frame);
                }
            }
            Err(error) if would_block(&error) => {}
            Err(_) => return None,
        }
    }
    None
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
        let control = vendetta_protocol_rt::Client::over(worker.connect(), "chooser");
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
    fn a_linked_worker_pairs_here_and_stays_here() {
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
        assert_eq!(settings.own_worker.as_deref(), Some("w1"));
        // Paired already, it still connects here, never to the coordinator's app.
        let saved = Device {
            token: "kept".into(),
            device: "d".into(),
            url: "ws://127.0.0.1:9/v1".into(),
        };
        let (plan, _) = plan_through(
            |worker| {
                worker
                    .reply(
                        "coordinator_status",
                        json!({"state": "linked", "app_url": "wss://hub/v1", "worker_id": "w1"}),
                    )
                    .reply("service_call", json!({"listen": "127.0.0.1:2"}));
            },
            Some(saved),
        );
        let Plan::Ready(settings) = plan else {
            panic!("{plan:?}")
        };
        assert_eq!(settings.url, "ws://127.0.0.1:2/v1");
    }

    fn plan_named(wanted: &str) -> Result<Plan> {
        plan_on(
            hosts::tests::fleet,
            Some(hosts::Chosen::named(wanted.into())),
        )
    }

    fn plan_on(
        script: impl FnOnce(&crate::server::fake::Worker),
        chosen: Option<hosts::Chosen>,
    ) -> Result<Plan> {
        let folder = crate::test_support::tempdir().unwrap();
        let worker = crate::server::fake::Worker::serve(&folder.path().join("tmux"));
        script(&worker);
        worker.reply("service_call", json!({"listen": "127.0.0.1:2"}));
        let control = vendetta_protocol_rt::Client::over(worker.connect(), "chooser");
        let saved = Device {
            token: "kept".into(),
            device: "d".into(),
            url: "ws://127.0.0.1:1/v1".into(),
        };
        plan_to(control, Some(saved), chosen.as_ref())
    }

    #[test]
    fn with_nothing_chosen_it_is_the_coordinator_or_this_computer_without_one() {
        let at = |status: serde_json::Value| {
            let script = |worker: &crate::server::fake::Worker| {
                worker
                    .reply("coordinator_status", status)
                    .reply("list_workers", json!({"workers": []}));
            };
            match plan_on(script, None).unwrap() {
                Plan::Ready(settings) => (settings.url, settings.host.map(|host| host.id)),
                other => panic!("{other:?}"),
            }
        };
        let hub = ("wss://hub.example/v1".into(), Some("coordinator".into()));
        let here = ("ws://127.0.0.1:2/v1".into(), None);
        for state in ["linked", "unreachable", "off"] {
            // Known before the worker's link has tried, and while it is down.
            let status = json!({"state": state, "app_url": "wss://hub.example/v1"});
            assert_eq!(at(status), hub, "{state}");
        }
        assert_eq!(at(json!({"state": "linked"})), here, "it runs no app");
        assert_eq!(at(json!({"state": "off"})), here);
        // Nobody knows which it is: said, and this computer not taken instead.
        let saved = Device {
            token: "kept".into(),
            device: "d".into(),
            url: "ws://127.0.0.1:1/v1".into(),
        };
        let down = plan_to(Err(anyhow!("down")), Some(saved), None).unwrap_err();
        assert!(down.to_string().contains("is not running"), "{down}");
    }

    #[test]
    fn a_remembered_computer_is_found_by_its_id_and_missed_by_its_name() {
        let remembered = |id: &str, name: &str| {
            let (id, name) = (id.into(), name.into());
            plan_on(hosts::tests::fleet, Some(hosts::Chosen { id, name }))
        };
        let url = |plan: Result<Plan>| match plan.unwrap() {
            Plan::Ready(settings) => settings.url,
            other => panic!("{other:?}"),
        };
        assert_eq!(url(remembered("w3", "old name")), "wss://pi.example/v1");
        let here = remembered(hosts::HERE, hosts::HERE);
        assert_eq!(url(here), "ws://127.0.0.1:2/v1");
        let gone = remembered("w9", "shed").unwrap_err().to_string();
        assert_eq!(gone, "shed is no longer one of your computers.");
    }

    #[test]
    fn a_named_computer_is_connected_to_and_never_left() {
        for (wanted, url, host) in [
            ("coordinator", "wss://hub.example/v1", Some("coordinator")),
            ("pi", "wss://pi.example/v1", Some("w3")),
            // This computer's own name is its own app.
            ("box", "ws://127.0.0.1:2/v1", None),
        ] {
            let Plan::Ready(settings) = plan_named(wanted).unwrap() else {
                panic!("{wanted} was not planned");
            };
            assert_eq!(settings.url, url);
            assert_eq!(settings.credentials, Credentials::Token("kept".into()));
            assert_eq!(settings.own_worker.as_deref(), Some("w1"));
            assert_eq!(settings.host.as_ref().map(|h| h.id.as_str()), host);
            if host.is_none() {
                continue;
            }
            // Down for a year, with other computers to fall back to.
            let mut endpoints = Endpoints::new(&settings.url, settings.timers);
            endpoints.target(0);
            endpoints.workers(vec![
                serde_json::from_value(json!(
                    {"id": "w2", "name": "attic", "url": "wss://attic.example/v1", "state": "linked"}
                ))
                .unwrap(),
            ]);
            endpoints.answered(0);
            endpoints.failed(1);
            assert_eq!(endpoints.target(31_536_000_000).url, url);
        }
    }

    #[test]
    fn a_named_computer_that_cant_be_found_is_said_and_not_replaced() {
        let why = |wanted| plan_named(wanted).unwrap_err().to_string();
        assert_eq!(why("shed"), "No computer is named shed.");
        assert_eq!(why("attic"), "There is no app to connect to on attic.");
        let down = plan_to(
            Err(anyhow!("down")),
            None,
            Some(&hosts::Chosen::named("pi".into())),
        )
        .unwrap_err();
        assert!(down.to_string().contains("is not running"), "{down}");
    }

    #[test]
    fn a_new_terminal_pairs_with_this_computers_app_for_the_others() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let here = Settings {
            url: format!("ws://{}/v1", listener.local_addr().unwrap()),
            local: None,
            own_worker: None,
            credentials: Credentials::Pair {
                code: "123456".into(),
                device_name: "Terminal on box".into(),
            },
            device: String::new(),
            keep: false,
            timers: Timers::default(),
            live_diffs: true,
            host: None,
        };
        let app = std::thread::spawn(move || {
            let mut served = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            let first = served.read().unwrap().into_text().unwrap();
            say(
                &mut served,
                &json!({"type": "paired", "token": "new", "device": "d"}),
            );
            first
        });
        assert_eq!(pair_here(&here).unwrap().token, "new");
        assert!(app.join().unwrap().contains("123456"));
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
            first_frame(&token, &resume, false, true),
            json!({"type": "hello", "token": "t", "epoch": "e1", "cursor": "42", "known": ["k2", "k1"]})
        );
        // Off asks the server for no live edits.
        assert_eq!(
            first_frame(&token, &resume, false, false),
            json!({"type": "hello", "token": "t", "epoch": "e1", "cursor": "42", "known": ["k2", "k1"], "live_diffs": false})
        );
        // A fresh start asks for the whole state.
        assert_eq!(
            first_frame(&token, &resume, true, true)["cursor"],
            json!("0")
        );
        let pair = Credentials::Pair {
            code: "123456".into(),
            device_name: "Terminal on box".into(),
        };
        assert_eq!(
            first_frame(&pair, &resume, false, false),
            json!({"type": "pair", "code": "123456", "device_name": "Terminal on box"})
        );
        assert!(
            first_frame(&token, &Resume::default(), false, true)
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

    /// A server's next connection, whose client said hello, and the session
    /// linked to it.
    fn linked() -> (std::net::TcpListener, WebSocket<TcpStream>, Session) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let session = Session::start(
            Settings {
                url: format!("ws://{}/v1", listener.local_addr().unwrap()),
                local: None,
                own_worker: None,
                credentials: Credentials::Token("t".into()),
                device: String::new(),
                keep: false,
                timers: Timers::default(),
                live_diffs: true,
                host: None,
            },
            None,
        );
        let served = welcomed(&listener);
        (listener, served, session)
    }

    fn welcomed(listener: &std::net::TcpListener) -> WebSocket<TcpStream> {
        let mut served = tungstenite::accept(listener.accept().unwrap().0).unwrap();
        served
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let hello = served.read().unwrap().into_text().unwrap();
        assert!(hello.contains("\"hello\""), "{hello}");
        say(
            &mut served,
            &json!({"type": "welcome", "epoch": "e", "seq": 0}),
        );
        served
    }

    fn say(served: &mut WebSocket<TcpStream>, frame: &Value) {
        served.send(Message::text(frame.to_string())).unwrap();
    }

    /// The next report `wanted` takes.
    fn reported(session: &Session, wanted: impl Fn(&Incoming) -> bool) -> Incoming {
        loop {
            let incoming = session
                .incoming
                .recv_timeout(Duration::from_secs(30))
                .expect("a report");
            if wanted(&incoming) {
                return incoming;
            }
        }
    }

    #[test]
    fn a_frame_sent_as_the_chooser_closes_is_written_first() {
        let (_listener, mut served, session) = linked();
        reported(&session, |incoming| {
            matches!(incoming, Incoming::Link(Link::Online))
        });
        session.send(&json!({"type": "read", "topic": "t"}));
        let unwritten = session.unwritten.clone();
        drop(session);
        assert_eq!(Arc::strong_count(&unwritten), 1, "written before it closed");
        assert!(served.read().unwrap().into_text().unwrap().contains("read"));
    }

    #[test]
    fn a_request_refused_as_busy_keeps_the_link_and_a_busy_server_ends_it() {
        let (listener, mut served, session) = linked();
        reported(&session, |incoming| {
            matches!(incoming, Incoming::Link(Link::Online))
        });
        say(
            &mut served,
            &json!({"type": "error", "code": "busy", "request": "agents", "id": "r1",
                    "message": "Too many requests at once; try again shortly"}),
        );
        let next = reported(&session, |incoming| {
            matches!(incoming, Incoming::Link(_))
                || matches!(incoming, Incoming::Frame(frame) if frame["type"] == "error")
        });
        assert!(
            matches!(&next, Incoming::Frame(frame) if frame["id"] == "r1"),
            "the request's refusal reaches the model"
        );
        // The same connection still carries frames both ways.
        session.send(&json!({"type": "read", "topic": "t"}));
        assert!(served.read().unwrap().into_text().unwrap().contains("read"));
        // Refused as a connection, it links again.
        say(
            &mut served,
            &json!({"type": "error", "code": "busy", "message": "Too many failed attempts"}),
        );
        reported(&session, |incoming| {
            matches!(incoming, Incoming::Link(Link::Waiting(_)))
        });
        welcomed(&listener);
        reported(&session, |incoming| {
            matches!(incoming, Incoming::Link(Link::Online))
        });
    }

    /// The server sends events made close together in one frame.
    #[test]
    fn workers_named_in_a_batch_of_events_are_heard_as_alone() {
        let (_listener, mut served, session) = linked();
        let workers = |state: &str| {
            json!({"type": "workers", "workers": [
                {"id": "w1", "name": "box", "state": "linked"},
                {"id": "w2", "name": "pi", "state": state}
            ]})
        };
        let batch = |state: &str| {
            json!({"type": "events", "seq": 9, "events": [
                {"type": "typing", "topic": "t"}, workers(state), {"type": "typing", "topic": "t"}
            ]})
        };
        for (frame, away) in [
            (workers("linked"), false),
            (batch("unreachable"), true),
            (batch("linked"), false),
        ] {
            say(&mut served, &frame);
            reported(&session, |incoming| {
                matches!(incoming, Incoming::Endpoint(reach)
                    if reach.0.has_workers() && reach.0.worker_unreachable(Some("w2")) == away)
            });
        }
    }
}
