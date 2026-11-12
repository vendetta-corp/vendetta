//! The worker's control socket: every `Control` tool for local plugins, plus
//! change events. Each connection owns a `Control`, so handles and guards
//! behave exactly as they do for an in-process caller.

use crate::{
    host::{Host, Hosts},
    mcp_control::Control,
    media::Image,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use muxscope_protocol::{
    Caller, CallerKind, Dictation, Event, Frame, Hello, PROTOCOL, Subscribe, Topic, Welcome,
};
use muxscope_transcription::{Audio, Transcriber};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufReader, ErrorKind},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const QUEUE: usize = 256;
/// How many notifications the HUD can show.
const NOTIFICATIONS: usize = 100;
/// Numbers each connection, so the one that reported a dictation owns it.
static CONNECTIONS: AtomicU64 = AtomicU64::new(0);
const HEALTH_STATES: [&str; 3] = ["starting", "running", "unavailable"];
/// Files are stat'ed every tick, and as soon as a live agent's transcript is
/// written (see [`crate::file_wake`]), at most once per [`WAKE_GAP`]. Status
/// records wait for the tick: Claude's helpers rewrite theirs many times a
/// second as heartbeats, which would keep the loop awake for nothing. Agent discovery queries tmux and walks /proc, so it runs on
/// a slower cadence, or at once when a status record changes.
const FILE_TICK: Duration = Duration::from_millis(250);
/// The shortest pass a write wakes: writes within it are seen together.
const WAKE_GAP: Duration = Duration::from_millis(50);
/// How long a changed status record waits for others written with it, so
/// agents changing together are one scan, not one per pass they straddle.
const STATUS_SETTLE: Duration = Duration::from_millis(20);
const AGENT_SCAN: Duration = Duration::from_secs(1);
/// Transcript lookups walk provider directories; retry misses slowly.
const RESOLVE_RETRY: Duration = Duration::from_secs(10);

/// Plugin processes the worker spawned, by pid and Linux process start time,
/// and the health each reported. A pid alone is never trusted.
#[derive(Clone, Default)]
pub(crate) struct Supervision {
    trusted: Arc<Mutex<HashMap<(u32, String), String>>>,
    health: Arc<Mutex<HashMap<String, String>>>,
}

impl Supervision {
    pub(crate) fn trust(&self, plugin: &str, pid: u32, start: String) {
        self.trusted
            .lock()
            .unwrap()
            .insert((pid, start), plugin.to_owned());
    }

    pub(crate) fn revoke(&self, pid: u32, start: &str) {
        self.trusted
            .lock()
            .unwrap()
            .remove(&(pid, start.to_owned()));
    }

    /// The plugin name for a live peer, or none for any other process. The
    /// start time is read now, so a recycled pid is never trusted.
    pub(crate) fn plugin(&self, pid: u32) -> Option<String> {
        let start = crate::codex::process_start(pid);
        if start.is_empty() {
            return None;
        }
        self.trusted.lock().unwrap().get(&(pid, start)).cloned()
    }

    pub(crate) fn report(&self, plugin: &str, state: &str) -> Result<()> {
        ensure!(
            HEALTH_STATES.contains(&state),
            "Health must be starting, running, or unavailable"
        );
        self.health
            .lock()
            .unwrap()
            .insert(plugin.to_owned(), state.to_owned());
        Ok(())
    }

    pub(crate) fn health(&self, plugin: &str) -> Option<String> {
        self.health.lock().unwrap().get(plugin).cloned()
    }

    pub(crate) fn forget_health(&self, plugin: &str) {
        self.health.lock().unwrap().remove(plugin);
    }
}

struct Subscriber {
    topics: HashSet<Topic>,
    queue: SyncSender<Event>,
    overflowed: Arc<AtomicBool>,
}

/// Every changed agent listing, for in-process observers such as alerts.
pub(crate) type Listing = Arc<Vec<Value>>;

#[derive(Default)]
struct Hub {
    next: u64,
    subscribers: HashMap<u64, Subscriber>,
    watchers: Vec<SyncSender<Listing>>,
    /// The personal hub vault whose task changes are published, when enabled.
    vault: Option<PathBuf>,
    /// The configured speech-to-text service and its provider name.
    transcription: Option<(Arc<dyn Transcriber>, &'static str)>,
    /// The latest dictation, the connection that reported it, and when.
    dictation: Option<(u64, Dictation, Instant)>,
    /// The newest notifications, newest first, kept in memory only while a
    /// connection subscribes to them.
    notifications: std::collections::VecDeque<Value>,
    notified: u64,
    /// The connections of plugins that deliver alerts, such as ntfy, by plugin name.
    deliverers: HashMap<u64, String>,
    /// Each test notification's deliveries: by plugin, whether it reported delivery.
    tests: HashMap<u64, std::collections::BTreeMap<String, Option<bool>>>,
    /// Agents' alerts, pending and recently fired, kept in memory only.
    alerts: crate::alerts::Alerts,
    /// The actions for desktop-wide keys each plugin's connection offers, with
    /// its name; the worker's own under [`OWN_ACTIONS`].
    actions: std::collections::BTreeMap<u64, (String, Vec<muxscope_protocol::Action>)>,
    /// What plugins that show agents' replies have shown, so alerts follow it.
    shown: Shown,
    /// What became of the prompts each connection's `send_message` accepted.
    prompts: Arc<Mutex<crate::prompts::Prompts>>,
    /// The newest scan of any connection, which other connections' reads reuse.
    scans: crate::mcp_control::SharedScan,
}

/// The connections of plugins that show agents' replies, holding alerts until
/// they report each chat shown, and the newest listing they showed by
/// conversation key.
#[derive(Default)]
struct Shown {
    holders: HashSet<u64>,
    listings: HashMap<String, i64>,
}

/// How many conversations' shown listings are remembered.
const MAX_SHOWN: usize = 1024;

impl Hub {
    fn publish(&mut self, event: &Event) {
        let topic = event.topic();
        self.subscribers.retain(|_, subscriber| {
            if !subscriber.topics.contains(&topic) {
                return true;
            }
            match subscriber.queue.try_send(event.clone()) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) => {
                    subscriber.overflowed.store(true, Ordering::Release);
                    true
                }
                Err(TrySendError::Disconnected(_)) => false,
            }
        });
    }

    /// Whether any connection subscribes to `notifications`.
    fn notifications_wanted(&self) -> bool {
        self.subscribers
            .values()
            .any(|subscriber| subscriber.topics.contains(&Topic::Notifications))
    }

    /// Keep `notice`, numbered and timed: the newest of the last
    /// [`NOTIFICATIONS`]. Kept only while a connection subscribes to them.
    fn notify(&mut self, mut notice: Value) -> Option<u64> {
        if !self.notifications_wanted() {
            return None;
        }
        self.notified += 1;
        notice["id"] = json!(self.notified);
        notice["at_ms"] = json!(chrono::Utc::now().timestamp_millis());
        self.notifications.push_front(notice);
        self.notifications.truncate(NOTIFICATIONS);
        self.publish(&Event::Notifications);
        Some(self.notified)
    }

    fn active(&self) -> bool {
        !self.subscribers.is_empty() || !self.watchers.is_empty()
    }

    /// A full watcher misses that listing; the next change carries current state.
    fn deliver(&mut self, listing: &Listing) {
        self.watchers.retain(|watcher| {
            !matches!(
                watcher.try_send(listing.clone()),
                Err(TrySendError::Disconnected(_))
            )
        });
    }
}

pub(crate) struct Server {
    path: PathBuf,
    hub: Arc<Mutex<Hub>>,
    stop: Arc<AtomicBool>,
    connections: Connections,
    threads: Vec<JoinHandle<()>>,
    _lock: File,
}

impl Server {
    pub(crate) fn start(tmux_socket: PathBuf, supervision: Supervision) -> Result<Self> {
        let server = Self::bind(muxscope_protocol::socket_path()?, tmux_socket, supervision)?;
        // The relay and schedules run here record their prompts with the rest.
        crate::prompts::install(server.hub.lock().unwrap().prompts.clone());
        // The worker's own service calls announce themselves here.
        crate::services::install(server.publisher());
        Ok(server)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Publishes events from elsewhere in the worker, such as its machines'.
    pub(crate) fn publisher(&self) -> Box<dyn Fn(&Event) + Send + Sync> {
        let hub = self.hub.clone();
        Box::new(move |event| hub.lock().unwrap().publish(event))
    }

    /// What another person's link needs of this worker: its events, its
    /// prompts and scans, and its tmux server.
    pub(crate) fn peer_context(&self, tmux_socket: PathBuf) -> crate::peers::Context {
        let (prompts, scans) = {
            let hub = self.hub.lock().unwrap();
            (hub.prompts.clone(), hub.scans.clone())
        };
        let hub = self.hub.clone();
        let subscribe: crate::peers::Subscribe = Arc::new(move |topics: Vec<Topic>| {
            let (queue, events) = mpsc::sync_channel(QUEUE);
            let overflowed = Arc::new(AtomicBool::new(false));
            let mut hub = hub.lock().unwrap();
            hub.next += 1;
            let key = hub.next;
            hub.subscribers.insert(
                key,
                Subscriber {
                    topics: topics.into_iter().chain([Topic::Resync]).collect(),
                    queue,
                    overflowed: overflowed.clone(),
                },
            );
            (events, overflowed)
        });
        crate::peers::Context {
            tmux_socket,
            subscribe,
            publish: Arc::from(self.publisher()),
            prompts,
            scans,
        }
    }

    /// Publish `tasks` events when this personal hub vault's tasks or inbox change.
    pub(crate) fn watch_tasks(&self, vault: PathBuf) {
        self.hub.lock().unwrap().vault = Some(vault);
    }

    /// The worker's own actions for desktop-wide keys, listed before any plugin's.
    pub(crate) fn offer_actions(&self, actions: Vec<muxscope_protocol::Action>) {
        let mut hub = self.hub.lock().unwrap();
        hub.actions
            .insert(OWN_ACTIONS, ("muxscope".into(), actions));
        hub.publish(&Event::Actions);
    }

    /// Offer speech to text to supervised plugins through `transcribe`.
    pub(crate) fn serve_transcription(
        &self,
        transcriber: Box<dyn Transcriber>,
        provider: &'static str,
    ) {
        self.hub.lock().unwrap().transcription = Some((transcriber.into(), provider));
    }

    /// Offer a notification to the HUD and the plugins that read them,
    /// through `notifications`; its id, while any connection subscribes.
    pub(crate) fn notify(&self, notice: Value) -> Option<u64> {
        self.hub.lock().unwrap().notify(notice)
    }

    /// Whether any connection reads notifications, such as the HUD or ntfy.
    pub(crate) fn notifications_wanted(&self) -> bool {
        self.hub.lock().unwrap().notifications_wanted()
    }

    /// The alert of notification `id` is due: plugins that deliver alerts
    /// push it now. Gone from the newest [`NOTIFICATIONS`], it is not sent.
    pub(crate) fn push(&self, id: u64, push: Value) {
        let mut hub = self.hub.lock().unwrap();
        if let Some(notice) = hub
            .notifications
            .iter_mut()
            .find(|notice| notice["id"] == json!(id))
        {
            notice["push"] = push;
            hub.publish(&Event::Notifications);
        }
    }

    /// Whether a plugin that shows agents' replies has shown this
    /// conversation's listing of `updated_ms` or a newer one; none while no
    /// such plugin is connected, so nothing waits for it.
    pub(crate) fn shown(&self, conversation: &str, updated_ms: i64) -> Option<bool> {
        let hub = self.hub.lock().unwrap();
        (!hub.shown.holders.is_empty()).then(|| {
            hub.shown
                .listings
                .get(conversation)
                .is_some_and(|shown| *shown >= updated_ms)
        })
    }

    /// Tells the owner something from the worker itself: an alert, as
    /// `muxscope alert` sounds, and a HUD notification.
    pub(crate) fn owner_alert(&self) -> crate::project_reconcile::Alerter {
        let hub = self.hub.clone();
        Arc::new(move |title: &str, text: &str| {
            let now = chrono::Utc::now().timestamp_millis();
            if let Ok(text) = crate::alerts::text(text) {
                let mut locked = hub.lock().unwrap();
                if locked
                    .alerts
                    .add(
                        text.clone(),
                        crate::alerts::Sound::default(),
                        now,
                        None,
                        now,
                    )
                    .is_ok()
                {
                    locked.alerts.fire(now);
                    locked.publish(&Event::Alerts);
                }
                locked.notify(
                    json!({"agent": title, "project": "", "pane": "", "provider": "",
                        "event": "error", "text": text}),
                );
            }
        })
    }

    /// Starts `watch_agents` on demand: the reconciler watches only while
    /// a trusted project file declares an agent, and drops it otherwise.
    pub(crate) fn agent_watcher(&self) -> crate::project_reconcile::Watcher {
        let hub = self.hub.clone();
        Arc::new(move || {
            let (sender, receiver) = mpsc::sync_channel(8);
            hub.lock().unwrap().watchers.push(sender);
            receiver
        })
    }

    /// Agent listings as they change, keeping the scan running without plugins.
    pub(crate) fn watch_agents(&self) -> Receiver<Listing> {
        let (sender, receiver) = mpsc::sync_channel(8);
        self.hub.lock().unwrap().watchers.push(sender);
        receiver
    }

    fn bind(path: PathBuf, tmux_socket: PathBuf, supervision: Supervision) -> Result<Self> {
        let directory = path.parent().context("Control socket has no directory")?;
        private_directory(directory)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock()
            .map_err(|_| anyhow::anyhow!("Another worker already serves this control socket"))?;
        // The lock proves any existing socket file is stale.
        match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let stop = Arc::new(AtomicBool::new(false));
        let hub = Arc::new(Mutex::new(Hub::default()));
        let connections = Connections::default();
        let publisher = {
            let (stop, hub, tmux_socket) = (stop.clone(), hub.clone(), tmux_socket.clone());
            thread::Builder::new()
                .name("control-events".into())
                .spawn(move || publish_loop(&tmux_socket, &hub, &stop))?
        };
        let acceptor = {
            let (stop, connections, hub) = (stop.clone(), connections.clone(), hub.clone());
            thread::Builder::new()
                .name("control-accept".into())
                .spawn(move || {
                    accept_loop(
                        &listener,
                        &tmux_socket,
                        &hub,
                        &connections,
                        &stop,
                        &supervision,
                    );
                })?
        };
        Ok(Self {
            path,
            hub,
            stop,
            connections,
            threads: vec![publisher, acceptor],
            _lock: lock,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Wake the blocking accept, then every connection's reader.
        let _ = UnixStream::connect(&self.path);
        for (_, stream) in self.connections.lock().unwrap().drain() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

fn private_directory(path: &Path) -> Result<()> {
    match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
    {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && metadata.uid() == current_uid() && metadata.mode() & 0o077 == 0,
        "Control socket directory must be a private directory owned by you"
    );
    Ok(())
}

fn current_uid() -> u32 {
    muxscope_protocol::process::uid()
}

/// The connected peer's pid and uid, as recorded by the kernel.
fn peer(stream: &UnixStream) -> Result<(u32, u32)> {
    muxscope_protocol::process::peer(stream)
        .context("Control socket peer credentials are unavailable")
}

type Connections = Arc<Mutex<HashMap<u64, UnixStream>>>;

fn accept_loop(
    listener: &UnixListener,
    tmux_socket: &Path,
    hub: &Arc<Mutex<Hub>>,
    connections: &Connections,
    stop: &Arc<AtomicBool>,
    supervision: &Supervision,
) {
    let mut threads: Vec<JoinHandle<()>> = Vec::new();
    for (key, stream) in (0u64..).zip(listener.incoming()) {
        if stop.load(Ordering::Acquire) {
            break;
        }
        threads.retain(|thread| !thread.is_finished());
        let Ok(stream) = stream else { continue };
        let Some((pid, _)) = peer(&stream).ok().filter(|(_, uid)| *uid == current_uid()) else {
            continue;
        };
        let Ok(handle) = stream.try_clone() else {
            continue;
        };
        connections.lock().unwrap().insert(key, handle);
        let (tmux_socket, hub, connections, supervision, stop) = (
            tmux_socket.to_path_buf(),
            hub.clone(),
            connections.clone(),
            supervision.clone(),
            stop.clone(),
        );
        if let Ok(thread) = thread::Builder::new()
            .name("control-connection".into())
            .spawn(move || {
                let _ = serve(stream, &tmux_socket, &hub, pid, &supervision, &stop);
                // Close every clone so the peer sees the end of the stream.
                if let Some(stream) = connections.lock().unwrap().remove(&key) {
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            })
        {
            threads.push(thread);
        }
    }
    for (_, stream) in connections.lock().unwrap().drain() {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    for thread in threads {
        let _ = thread.join();
    }
}

type Writer = Arc<Mutex<UnixStream>>;

fn respond(writer: &Writer, id: u64, result: Result<Value>) -> Result<()> {
    let mut frame = match result {
        Ok(result) => Frame::Response {
            id,
            result: Some(result),
            error: None,
        },
        Err(error) => Frame::Response {
            id,
            result: None,
            error: Some(format!("{error:#}")),
        },
    };
    // An oversized reply is an ordinary error; dropping the connection would
    // make a read the caller can never complete look like a lost mutation.
    if serde_json::to_vec(&frame).map_or(true, |line| line.len() >= muxscope_protocol::MAX_FRAME) {
        frame = Frame::Response {
            id,
            result: None,
            error: Some("Control response exceeds the frame limit".into()),
        };
    }
    muxscope_protocol::write_frame(&mut *writer.lock().unwrap(), &frame)
}

fn serve(
    stream: UnixStream,
    tmux_socket: &Path,
    hub: &Arc<Mutex<Hub>>,
    peer_pid: u32,
    supervision: &Supervision,
    stop: &AtomicBool,
) -> Result<()> {
    let writer: Writer = Arc::new(Mutex::new(stream.try_clone()?));
    let mut reader = BufReader::new(stream);
    let Some(Frame::Request { id, method, params }) = muxscope_protocol::read_frame(&mut reader)?
    else {
        bail!("Control connection must start with a request");
    };
    if method != "hello" {
        return respond(&writer, id, Err(anyhow::anyhow!("hello must come first")));
    }
    let hello: Hello = serde_json::from_value(params)?;
    if hello.protocol != PROTOCOL {
        return respond(
            &writer,
            id,
            Err(anyhow::anyhow!(
                "Unsupported control protocol {}; this core speaks {PROTOCOL}",
                hello.protocol
            )),
        );
    }
    respond(
        &writer,
        id,
        Ok(serde_json::to_value(Welcome {
            protocol: PROTOCOL,
            tmux_socket: tmux_socket.to_path_buf(),
        })?),
    )?;
    // The kernel-recorded peer is checked on every privileged call, against the
    // worker's own registrations.
    // Inside a machine, the host's link acts for the owner, whose own rights
    // the host checked before forwarding.
    let reporter = crate::machines::report::is_reporter(peer_pid);
    let (prompts, scans) = {
        let hub = hub.lock().unwrap();
        (hub.prompts.clone(), hub.scans.clone())
    };
    let mut control = Control::new(crate::host::open(Some(tmux_socket.to_path_buf()))?)
        .supervised({
            let supervision = supervision.clone();
            move || reporter || supervision.plugin(peer_pid).is_some()
        })
        .owner({
            let tmux_socket = tmux_socket.to_path_buf();
            move || reporter || chooser_peer(peer_pid, &tmux_socket)
        })
        .peer(peer_pid)
        .machine_link(reporter)
        .prompts(prompts)
        .sharing_scans(scans);
    let mut subscription: Option<(u64, JoinHandle<()>)> = None;
    let connection = CONNECTIONS.fetch_add(1, Ordering::Relaxed);
    let mut proxy_reported = false;
    let mut shares_reported = false;
    let mut declared_providers = false;
    let mut declared_services = false;
    let mut tailnet_reported = false;
    let result = (|| -> Result<()> {
        while let Some(frame) = muxscope_protocol::read_frame(&mut reader)? {
            let Frame::Request { id, method, params } = frame else {
                bail!("Control clients may only send requests");
            };
            let result = match method.as_str() {
                "hello" => Err(anyhow::anyhow!("hello was already sent")),
                "subscribe" if subscription.is_none() => {
                    let subscribe: Subscribe = serde_json::from_value(params)?;
                    subscription = Some(subscribe_events(hub, &writer, subscribe)?);
                    Ok(json!({}))
                }
                "subscribe" => Err(anyhow::anyhow!("Already subscribed")),
                // A subscriber's listing right after an `agents` event is of the
                // watcher's scan that published it; whatever changed since, the
                // next event tells. A connection that hears no events, such as a
                // command run right after starting an agent, lists afresh.
                "list_agents" | "list_history" if subscription.is_some() => {
                    control.read(|control| control.call(&method, params))
                }
                "send_image" => send_image(&mut control, params),
                "report_health" => report_health(supervision.plugin(peer_pid), supervision, params),
                "transcription" => transcription(hub, supervision.plugin(peer_pid)),
                // Narration through the admin, for a person who takes voice from it.
                "narration" => {
                    supervision
                        .plugin(peer_pid)
                        .context("narration is only available to supervised plugins")?;
                    Ok(match crate::voice_share::admin_offer() {
                        Some(offer) if offer["narration"] == true => {
                            json!({"available": true, "provider": "admin", "rewrite": offer["rewrite"]})
                        }
                        _ => json!({"available": false}),
                    })
                }
                "narrate_start" | "narrate_piece" | "narrate_end" => {
                    supervision
                        .plugin(peer_pid)
                        .context("narration is only available to supervised plugins")?;
                    crate::voice_share::narrate_via_admin(method.as_str(), params)
                }
                "transcribe" => {
                    let peer = writer.lock().unwrap().try_clone()?;
                    while_connected(&peer, stop, |stop| {
                        transcribe(hub, supervision.plugin(peer_pid), params, stop)
                    })
                }
                "report_dictation" => {
                    report_dictation(hub, supervision.plugin(peer_pid), connection, params)
                }
                "dictation_state" => Ok(dictation_state(hub)),
                "set_actions" => set_actions(hub, supervision.plugin(peer_pid), connection, params),
                "hold_alerts" => hold_alerts(hub, supervision.plugin(peer_pid), connection),
                "report_shown" => report_shown(hub, supervision.plugin(peer_pid), params),
                "actions" => Ok(actions(hub)),
                "set_providers" => (|| -> Result<Value> {
                    let plugin = supervision
                        .plugin(peer_pid)
                        .context("set_providers is only available to supervised plugins")?;
                    crate::connections::set(connection, &plugin, &params["providers"])?;
                    declared_providers = true;
                    crate::connections::plumb(
                        &muxscope_protocol::state_directory(),
                        &crate::connections::machines(),
                    );
                    hub.lock().unwrap().publish(&Event::Providers);
                    Ok(json!({}))
                })(),
                "providers" => Ok(crate::connections::list()),
                "set_services" => (|| -> Result<Value> {
                    let plugin = supervision
                        .plugin(peer_pid)
                        .context("set_services is only available to supervised plugins")?;
                    crate::services::set(connection, &plugin, &params["services"])?;
                    declared_services = true;
                    hub.lock().unwrap().publish(&Event::Services);
                    Ok(json!({}))
                })(),
                "services" => Ok(crate::services::list()),
                // Whoever the method names: checked here, from the kernel's peer.
                "service_call" => (|| -> Result<Value> {
                    let service = params["service"].as_str().unwrap_or_default();
                    let method = params["method"].as_str().unwrap_or_default();
                    let allowed = crate::services::callers(service, method)?;
                    let caller = service_caller(
                        &mut control,
                        supervision.plugin(peer_pid),
                        chooser_peer(peer_pid, tmux_socket),
                        &allowed,
                    )
                    .with_context(|| {
                        format!("service_refused: {service} {method} is not for this caller")
                    })?;
                    let deadline = params["deadline_ms"].as_u64().map(Duration::from_millis);
                    let publish = |event: &Event| hub.lock().unwrap().publish(event);
                    let peer = writer.lock().unwrap().try_clone()?;
                    while_connected(&peer, stop, |stop| {
                        crate::services::call(
                            &publish,
                            service,
                            method,
                            params["args"].clone(),
                            caller,
                            deadline,
                            stop,
                        )
                    })
                })(),
                "service_take" => (|| -> Result<Value> {
                    supervision
                        .plugin(peer_pid)
                        .context("service_take is only available to supervised plugins")?;
                    crate::services::take(connection, params["call"].as_u64().unwrap_or(0))
                })(),
                "service_reply" => (|| -> Result<Value> {
                    supervision
                        .plugin(peer_pid)
                        .context("service_reply is only available to supervised plugins")?;
                    let result = match params["error"].as_str() {
                        Some(error) => Err(error.chars().take(400).collect()),
                        None => Ok(params["result"].clone()),
                    };
                    crate::services::reply(
                        connection,
                        params["call"].as_u64().unwrap_or(0),
                        result,
                    )?;
                    Ok(json!({}))
                })(),
                // A change in what a plugin's service serves, for the events
                // its declaration names.
                "raise_event" => (|| -> Result<Value> {
                    supervision
                        .plugin(peer_pid)
                        .context("raise_event is only available to supervised plugins")?;
                    let kind = params["kind"].as_str().unwrap_or_default();
                    ensure!(
                        crate::services::raises(connection, kind),
                        "raise_event: no service of this plugin's raises {kind:?}"
                    );
                    let event = match kind {
                        "tasks" => Event::Tasks,
                        _ => bail!("raise_event: {kind:?} is not a plugin's to raise"),
                    };
                    hub.lock().unwrap().publish(&event);
                    Ok(json!({}))
                })(),
                // A plugin's own schedules, by its name as the id's prefix.
                "schedule_upsert" | "schedule_remove" => (|| -> Result<Value> {
                    let plugin = supervision.plugin(peer_pid).with_context(|| {
                        format!("{method} is only available to supervised plugins")
                    })?;
                    if method == "schedule_upsert" {
                        crate::scheduling::plugin_upsert(&plugin, params["schedule"].clone())
                    } else {
                        let id = params["id"]
                            .as_str()
                            .context("schedule_remove names an id")?;
                        Ok(json!({"removed": crate::scheduling::plugin_remove(&plugin, id)?}))
                    }
                })(),
                // Any caller of this user's, agents included: the CLI and apps connect
                // and disconnect through it.
                "provider_call" => (|| -> Result<Value> {
                    let provider = params["provider"].as_str().unwrap_or_default().to_owned();
                    let action = params["action"].as_str().unwrap_or_default().to_owned();
                    let (call, answer) =
                        crate::connections::begin(&provider, &action, params["args"].clone())?;
                    hub.lock().unwrap().publish(&Event::ProviderCall {
                        call,
                        provider: provider.clone(),
                    });
                    let time = if action == "list" {
                        crate::connections::LIST_TIME
                    } else {
                        crate::connections::CALL_TIME
                    };
                    crate::connections::wait(call, &answer, time)
                })(),
                "provider_take" => (|| -> Result<Value> {
                    supervision
                        .plugin(peer_pid)
                        .context("provider_take is only available to supervised plugins")?;
                    crate::connections::take(connection, params["call"].as_u64().unwrap_or(0))
                })(),
                "provider_reply" => (|| -> Result<Value> {
                    supervision
                        .plugin(peer_pid)
                        .context("provider_reply is only available to supervised plugins")?;
                    let result = match params["error"].as_str() {
                        Some(error) => Err(error.chars().take(400).collect()),
                        None => Ok(params["result"].clone()),
                    };
                    crate::connections::reply(
                        connection,
                        params["call"].as_u64().unwrap_or(0),
                        result,
                    )?;
                    Ok(json!({}))
                })(),
                "provider_targets" => (|| -> Result<Value> {
                    supervision
                        .plugin(peer_pid)
                        .context("provider_targets is only available to supervised plugins")?;
                    let provider = params["provider"].as_str().unwrap_or_default();
                    ensure!(
                        crate::connections::git_hosts()
                            .iter()
                            .any(|(id, _)| id == provider),
                        "provider_targets: {provider} serves no git host"
                    );
                    Ok(crate::connections::targets(
                        provider,
                        &muxscope_protocol::state_directory(),
                        &crate::connections::machines(),
                    ))
                })(),
                "claude_proxy_targets" => {
                    proxy_plugin(supervision.plugin(peer_pid), "claude_proxy_targets")?;
                    crate::claude_proxy::targets_value()
                }
                "claude_proxy_report" => {
                    proxy_plugin(supervision.plugin(peer_pid), "claude_proxy_report")?;
                    let in_use = crate::claude_proxy::mcp_in_use_all();
                    let changed = crate::claude_proxy::report(params)?;
                    proxy_reported = true;
                    if changed {
                        let mut hub = hub.lock().unwrap();
                        hub.publish(&Event::ClaudeLogin);
                        // People show how many sessions use each shared server.
                        if crate::claude_proxy::mcp_in_use_all() != in_use {
                            hub.publish(&Event::People);
                        }
                    }
                    Ok(json!({}))
                }
                // Names, descriptions, and states of the admin's skills and
                // MCP servers; never a definition.
                "share_items_report" => {
                    proxy_plugin(supervision.plugin(peer_pid), "share_items_report")?;
                    let changed = crate::shared_tools::report(params)?;
                    shares_reported = true;
                    if changed {
                        let mut hub = hub.lock().unwrap();
                        hub.publish(&Event::People);
                        hub.publish(&Event::ClaudeProxyTargets);
                    }
                    Ok(json!({}))
                }
                // Names, states, and counts only; never a token.
                "claude_login" => Ok(crate::claude_proxy::status()),
                // One-line notes for agents' chats, such as a reload for new tools.
                "agent_notes" => Ok(crate::shared_reload::notes()),
                // In a machine, from its host: its sessions reload for new tools.
                "shared_reload" => {
                    ensure!(
                        std::env::var_os(crate::machines::INSIDE_ENV).is_some(),
                        "shared_reload is a machine's, asked by its host"
                    );
                    crate::shared_reload::request(params["from"].as_str())
                }
                "shared_reload_status" => {
                    ensure!(
                        std::env::var_os(crate::machines::INSIDE_ENV).is_some(),
                        "shared_reload_status is a machine's, asked by its host"
                    );
                    let mut status =
                        crate::shared_reload::notes_after(params["after"].as_u64().unwrap_or(0));
                    // The machine's own skills and servers win over the admin's.
                    if !params["names"].is_null() {
                        status["clashes"] = crate::shared_reload::clashes(&params["names"]);
                    }
                    Ok(status)
                }
                // A machine about to start: the proxy reads its targets now,
                // not at its next pass, so the socket and gitconfig are there.
                "claude_proxy_sync" => {
                    crate::connections::plumb(
                        &muxscope_protocol::state_directory(),
                        &crate::connections::machines(),
                    );
                    hub.lock().unwrap().publish(&Event::ClaudeProxyTargets);
                    hub.lock().unwrap().publish(&Event::Machines);
                    Ok(json!({}))
                }
                "tailscale_targets" => {
                    tailscale_plugin(supervision.plugin(peer_pid), "tailscale_targets")?;
                    crate::tailnet::targets_value()
                }
                "tailscale_report" => {
                    tailscale_plugin(supervision.plugin(peer_pid), "tailscale_report")?;
                    let changed = crate::tailnet::report(params)?;
                    tailnet_reported = true;
                    if changed {
                        hub.lock().unwrap().publish(&Event::Tailnet);
                    }
                    Ok(json!({}))
                }
                // Addresses and states only.
                "tailnet" => Ok(crate::tailnet::status()),
                // An instance added or removed: the plugin reads its targets now.
                "tailscale_sync" => {
                    hub.lock().unwrap().publish(&Event::TailscaleTargets);
                    Ok(json!({}))
                }
                "test_notification" => Ok(test_notification(hub, stop)),
                "deliver_notifications" => {
                    deliver_notifications(hub, supervision.plugin(peer_pid), connection)
                }
                "notification_delivered" => {
                    notification_delivered(hub, supervision.plugin(peer_pid), params)
                }
                "notifications" => Ok(
                    json!({"notifications": hub.lock().unwrap().notifications.iter().collect::<Vec<_>>()}),
                ),
                "alert" => alert(hub, &mut control, peer_pid, params),
                "cancel_alert" => cancel_alert(hub, params),
                "alerts" => Ok(json!({"alerts": hub.lock().unwrap().alerts.list()})),
                "prompts" => {
                    let prompts = hub.lock().unwrap().prompts.clone();
                    let list = prompts.lock().unwrap().list();
                    let mut listed = serde_json::to_value(list)?;
                    if let Some(listed) = listed.as_array_mut() {
                        listed.extend(crate::machines::route::machine_prompts());
                    }
                    Ok(json!({ "prompts": listed }))
                }
                "canvas_move" | "canvas_tidy" | "canvas_color" => {
                    let result = control.call(&method, params);
                    if result.is_ok() {
                        hub.lock().unwrap().publish(&Event::Canvas);
                    }
                    result
                }
                _ => control.call(&method, params),
            };
            // An outcome the worker cannot know, such as a machine's link
            // ending after the call was written, is not answered: the client
            // sees the connection end, which it treats as uncertain.
            if let Err(error) = &result
                && muxscope_protocol::uncertain(error)
            {
                bail!("{method} is uncertain: {error:#}");
            }
            respond(&writer, id, result)?;
        }
        Ok(())
    })();
    if let Some((key, thread)) = subscription {
        // Dropping the queue sender ends the event writer.
        hub.lock().unwrap().subscribers.remove(&key);
        let _ = thread.join();
    }
    // A dictation outlives no plugin that reported it, nor do its keys, nor
    // does its hold on alerts, nor the proxy's status.
    let mut hub = hub.lock().unwrap();
    if proxy_reported && crate::claude_proxy::forget() {
        hub.publish(&Event::ClaudeLogin);
    }
    if shares_reported && crate::shared_tools::forget() {
        hub.publish(&Event::People);
    }
    if tailnet_reported && crate::tailnet::forget() {
        hub.publish(&Event::Tailnet);
    }
    hub.shown.holders.remove(&connection);
    if declared_services && crate::services::forget(connection) {
        hub.publish(&Event::Services);
    }
    hub.deliverers.remove(&connection);
    if declared_providers && crate::connections::forget(connection) {
        crate::connections::plumb(
            &muxscope_protocol::state_directory(),
            &crate::connections::machines(),
        );
        hub.publish(&Event::Providers);
    }
    if hub.actions.remove(&connection).is_some() {
        hub.publish(&Event::Actions);
    }
    if hub
        .dictation
        .as_ref()
        .is_some_and(|(owner, _, _)| *owner == connection)
    {
        hub.dictation = None;
        hub.publish(&Event::Dictation);
    }
    result
}

/// Only the supervised Tailscale plugin reads its targets and reports.
fn tailscale_plugin(plugin: Option<String>, method: &str) -> Result<()> {
    ensure!(
        plugin.as_deref() == Some(crate::tailnet::PLUGIN),
        "{method} is only available to the supervised tailscale plugin"
    );
    Ok(())
}

/// Only the supervised Claude proxy reads its targets and reports.
fn proxy_plugin(plugin: Option<String>, method: &str) -> Result<()> {
    ensure!(
        plugin.as_deref() == Some(crate::claude_proxy::PLUGIN),
        "{method} is only available to the supervised claude-proxy plugin"
    );
    Ok(())
}

/// A chooser the owner runs: registered for this worker's tmux server by pid
/// and start time, with no agent among its ancestors. Agents share the user,
/// so this keeps them from owner methods by accident; it is not a security
/// boundary, as same-user processes never are.
/// The first kind of caller a method allows that this peer is: a supervised
/// plugin, the owner's chooser, the configured Master or one under it, then
/// anyone. The Master is looked up only when nothing before it matched.
fn service_caller(
    control: &mut Control,
    plugin: Option<String>,
    chooser: bool,
    allowed: &[CallerKind],
) -> Option<Caller> {
    let caller = |kind, plugin| Caller {
        kind,
        plugin,
        on_behalf: None,
    };
    if allowed.contains(&CallerKind::Plugin) && plugin.is_some() {
        return Some(caller(CallerKind::Plugin, plugin));
    }
    if allowed.contains(&CallerKind::Owner) && chooser {
        return Some(caller(CallerKind::Owner, None));
    }
    if allowed.contains(&CallerKind::Master)
        && crate::personal_hub::load_config()
            .ok()
            .map(|config| config.master.project)
            .filter(|project| !project.is_empty())
            .is_some_and(|project| control.caller_is_master(&project).unwrap_or(false))
    {
        return Some(caller(CallerKind::Master, None));
    }
    allowed
        .contains(&CallerKind::Any)
        .then(|| caller(CallerKind::Any, None))
}

fn chooser_peer(pid: u32, tmux_socket: &Path) -> bool {
    let start = crate::codex::process_start(pid);
    if start.is_empty() {
        return false;
    }
    let Ok(directory) = crate::visibility::runtime_file(tmux_socket, "display.choosers") else {
        return false;
    };
    if !muxscope_ui_common::visibility::live_records(&directory)
        .iter()
        .any(|record| record.pid == pid && record.start == start)
    {
        return false;
    }
    let processes = crate::codex::processes();
    let mut current = pid;
    for _ in 0..128 {
        let Some((parent, name)) = processes.get(&current) else {
            break;
        };
        let command_line = muxscope_protocol::process::command_line(current).unwrap_or_default();
        if crate::providers::detect::process_provider(name, &command_line).is_some() {
            return false;
        }
        if *parent <= 1 || *parent == current {
            break;
        }
        current = *parent;
    }
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Health {
    state: String,
}

/// Only the supervised process itself can describe its health; the name comes
/// from the worker's own registration, never from the request.
fn report_health(
    plugin: Option<String>,
    supervision: &Supervision,
    params: Value,
) -> Result<Value> {
    let plugin = plugin.context("report_health is only available to supervised plugins")?;
    let health: Health = serde_json::from_value(params)?;
    supervision.report(&plugin, &health.state)?;
    Ok(json!({}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendImage {
    id: String,
    #[serde(default)]
    text: String,
    images: Vec<EncodedImage>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct EncodedImage {
    mime_type: String,
    data: String,
}

/// Validate the whole batch before anything reaches the agent.
/// Whether speech to text is configured, and with which provider.
fn transcription(hub: &Mutex<Hub>, plugin: Option<String>) -> Result<Value> {
    plugin.context("transcription is only available to supervised plugins")?;
    let provider = hub
        .lock()
        .unwrap()
        .transcription
        .as_ref()
        .map(|(_, provider)| *provider);
    if provider.is_none()
        && crate::voice_share::admin_offer().is_some_and(|offer| offer["transcription"] == true)
    {
        return Ok(json!({"available": true, "provider": "admin"}));
    }
    Ok(json!({"available": provider.is_some(), "provider": provider}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DictationReport {
    state: Option<Dictation>,
}

/// Only a supervised plugin reports a dictation, which its connection owns
/// until it reports another or ends. An ending stays until then, so a display
/// that reads late still sees it; `null` says there is none.
fn report_dictation(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    connection: u64,
    params: Value,
) -> Result<Value> {
    plugin.context("report_dictation is only available to supervised plugins")?;
    let report: DictationReport = serde_json::from_value(params)?;
    ensure!(
        report.state.as_ref().is_none_or(Dictation::valid),
        "The dictation report is out of bounds"
    );
    let mut hub = hub.lock().unwrap();
    hub.dictation = report
        .state
        .map(|state| (connection, state, Instant::now()));
    hub.publish(&Event::Dictation);
    Ok(json!({}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionsRequest {
    actions: Vec<muxscope_protocol::Action>,
}

/// Where the worker's own actions live among the connections'.
const OWN_ACTIONS: u64 = u64::MAX;

/// A supervised plugin's actions for desktop-wide keys, replacing those it
/// offered before; its connection owns them until it ends.
fn set_actions(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    connection: u64,
    params: Value,
) -> Result<Value> {
    let plugin = plugin.context("set_actions is only available to supervised plugins")?;
    let request: ActionsRequest = serde_json::from_value(params)?;
    ensure!(
        request.actions.len() <= muxscope_protocol::MAX_ACTIONS
            && request.actions.iter().all(muxscope_protocol::Action::valid),
        "Name each action as namespace:action, with a command to run"
    );
    let mut hub = hub.lock().unwrap();
    if request.actions.is_empty() {
        hub.actions.remove(&connection);
    } else {
        hub.actions.insert(connection, (plugin, request.actions));
    }
    hub.publish(&Event::Actions);
    Ok(json!({}))
}

/// A supervised plugin that shows agents' replies, such as the app, holds
/// their alerts while its connection lasts, so a push never arrives before
/// what it announces.
fn hold_alerts(hub: &Mutex<Hub>, plugin: Option<String>, connection: u64) -> Result<Value> {
    plugin.context("hold_alerts is only available to supervised plugins")?;
    hub.lock().unwrap().shown.holders.insert(connection);
    Ok(json!({}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShownReport {
    conversation_key: String,
    updated_ms: i64,
}

/// A supervised plugin showed this conversation as listed at `updated_ms`:
/// its replies, question, or approval as of that listing.
fn report_shown(hub: &Mutex<Hub>, plugin: Option<String>, params: Value) -> Result<Value> {
    plugin.context("report_shown is only available to supervised plugins")?;
    let report: ShownReport = serde_json::from_value(params)?;
    ensure!(
        !report.conversation_key.is_empty() && report.conversation_key.len() <= 1024,
        "Name the conversation by its key"
    );
    let mut hub = hub.lock().unwrap();
    let listings = &mut hub.shown.listings;
    if listings.len() >= MAX_SHOWN && !listings.contains_key(&report.conversation_key) {
        // The oldest listings belong to turns whose alerts have long gone out.
        let mut ages: Vec<i64> = listings.values().copied().collect();
        ages.sort_unstable();
        let cutoff = ages[ages.len() / 2];
        listings.retain(|_, shown| *shown > cutoff);
    }
    let shown = listings.entry(report.conversation_key).or_insert(i64::MIN);
    *shown = (*shown).max(report.updated_ms);
    Ok(json!({}))
}

/// Every action offered, the worker's first, for the plugin that binds keys
/// to them.
fn actions(hub: &Mutex<Hub>) -> Value {
    let hub = hub.lock().unwrap();
    let own = hub.actions.get(&OWN_ACTIONS).into_iter();
    let listed: Vec<Value> = own
        .chain(hub.actions.range(..OWN_ACTIONS).map(|(_, offered)| offered))
        .flat_map(|(plugin, actions)| {
            actions.iter().map(move |action| {
                json!({"plugin": plugin, "name": action.name, "run": action.run,
                    "description": action.description})
            })
        })
        .collect();
    json!({"actions": listed})
}

/// A test alert, `muxscope notify test`'s: shown in the HUD, pushed by every
/// plugin that delivers alerts, waiting up to [`crate::notifications::TEST_WAIT`]
/// for each to say whether it delivered it. One that never says failed.
fn test_notification(hub: &Mutex<Hub>, stop: &AtomicBool) -> Value {
    let wait = crate::notifications::TEST_WAIT;
    let deadline = Instant::now() + wait;
    // Plugins give up first, so their answer arrives within the wait.
    let expires_ms = chrono::Utc::now().timestamp_millis()
        + i64::try_from(wait.saturating_sub(Duration::from_secs(5)).as_millis()).unwrap_or(0);
    let id = {
        let mut hub = hub.lock().unwrap();
        let deliverers: std::collections::BTreeMap<String, Option<bool>> = hub
            .deliverers
            .values()
            .map(|plugin| (plugin.clone(), None))
            .collect();
        let id = hub.notify(json!({"agent": "Muxscope", "project": "", "pane": "",
            "provider": "", "event": "test", "text": "Notification delivery is working.",
            "push": {"title": "Muxscope · Test notification",
                "body": "Notification delivery is working.", "chat": null,
                "expires_ms": expires_ms, "test": true}}));
        if let Some(id) = id {
            hub.tests.insert(id, deliverers);
        }
        id
    };
    let Some(id) = id else {
        return json!({"deliveries": []});
    };
    loop {
        let mut locked = hub.lock().unwrap();
        let answered = locked
            .tests
            .get(&id)
            .is_none_or(|deliveries| deliveries.values().all(Option::is_some));
        if answered || Instant::now() >= deadline || stop.load(Ordering::Acquire) {
            let deliveries = locked.tests.remove(&id).unwrap_or_default();
            return json!({"deliveries": deliveries
                .into_iter()
                .map(|(plugin, delivered)| json!({"plugin": plugin,
                    "delivered": delivered == Some(true)}))
                .collect::<Vec<_>>()});
        }
        drop(locked);
        thread::sleep(Duration::from_millis(50));
    }
}

/// A supervised plugin delivers alerts, such as ntfy: each test waits for
/// its answer while its connection lasts.
fn deliver_notifications(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    connection: u64,
) -> Result<Value> {
    let plugin = plugin.context("deliver_notifications is only available to supervised plugins")?;
    hub.lock().unwrap().deliverers.insert(connection, plugin);
    Ok(json!({}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delivered {
    id: u64,
    delivered: bool,
}

/// A plugin that delivers alerts says whether notification `id` reached its
/// service; a waiting test reads it, and any other is only acknowledged.
fn notification_delivered(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    params: Value,
) -> Result<Value> {
    let plugin =
        plugin.context("notification_delivered is only available to supervised plugins")?;
    let report: Delivered = serde_json::from_value(params)?;
    if let Some(delivered) = hub
        .lock()
        .unwrap()
        .tests
        .get_mut(&report.id)
        .and_then(|deliveries| deliveries.get_mut(&plugin))
    {
        *delivered = Some(report.delivered);
    }
    Ok(json!({}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AlertRequest {
    text: String,
    #[serde(default)]
    sound: crate::alerts::Sound,
    at_ms: Option<i64>,
}

/// Sets an alert for the agent among the peer and its ancestors, matched to
/// a listed agent by pid and start time; without one, for the root chat.
/// One due now fires at once. Subscribers hear of it either way.
fn alert(hub: &Mutex<Hub>, control: &mut Control, peer: u32, params: Value) -> Result<Value> {
    let request: AlertRequest = serde_json::from_value(params)?;
    let text = crate::alerts::text(&request.text)?;
    let now = chrono::Utc::now().timestamp_millis();
    let at_ms = crate::alerts::time(request.at_ms, now)?;
    let listing = control.call("list_agents", json!({}))?;
    let agents = listing["agents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let conversation = crate::alerts::caller(
        peer,
        &crate::codex::processes(),
        agents,
        crate::codex::process_start,
    );
    let mut hub = hub.lock().unwrap();
    let alert = hub
        .alerts
        .add(text, request.sound, at_ms, conversation, now)?;
    hub.alerts.fire(now);
    hub.publish(&Event::Alerts);
    Ok(json!({"id": alert.id, "at_ms": alert.at_ms, "conversation_key": alert.conversation_key}))
}

/// Cancels a pending alert by its ID, so it never sounds.
fn cancel_alert(hub: &Mutex<Hub>, params: Value) -> Result<Value> {
    let request: crate::alerts::Cancel = serde_json::from_value(params)?;
    let mut hub = hub.lock().unwrap();
    let alert = hub
        .alerts
        .cancel(request.id, chrono::Utc::now().timestamp_millis())?;
    hub.publish(&Event::Alerts);
    Ok(json!({"id": alert.id}))
}

fn dictation_state(hub: &Mutex<Hub>) -> Value {
    match &hub.lock().unwrap().dictation {
        Some((_, state, at)) => json!({
            "state": state,
            "age_ms": u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX),
        }),
        None => json!({"state": null, "age_ms": 0}),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transcribe {
    /// Base64 Ogg/Opus, WebM/Opus, WAV, MP3, or M4A, up to 32 MiB.
    audio: String,
    /// How much of it to transcribe; longer audio is cut there.
    #[serde(default = "most_seconds")]
    max_seconds: u32,
}

fn most_seconds() -> u32 {
    muxscope_transcription::MAX_AUDIO_SECONDS
}

/// Run `work` with a stop that also fires once the peer hangs up, so a long
/// call ends with its caller instead of running on for no one.
pub(crate) fn while_connected<T>(
    peer: &UnixStream,
    stop: &AtomicBool,
    work: impl FnOnce(&AtomicBool) -> T,
) -> T {
    use std::os::fd::AsRawFd;
    let ended = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let watcher = scope.spawn(|| {
            let mut byte = 0u8;
            while !done.load(Ordering::Acquire) {
                // Peeking leaves any next request unread; zero is the peer's end.
                let read = unsafe {
                    libc::recv(
                        peer.as_raw_fd(),
                        (&raw mut byte).cast(),
                        1,
                        libc::MSG_PEEK | libc::MSG_DONTWAIT,
                    )
                };
                if read == 0 || stop.load(Ordering::Acquire) {
                    ended.store(true, Ordering::Release);
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let result = work(&ended);
        done.store(true, Ordering::Release);
        let _ = watcher.join();
        result
    })
}

/// Transcribe the first `max_seconds` of one recording with the configured
/// service, in segments. Nothing is retried, and neither the audio nor the
/// text is kept.
fn transcribe(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    params: Value,
    stop: &AtomicBool,
) -> Result<Value> {
    plugin.context("transcribe is only available to supervised plugins")?;
    let own = hub.lock().unwrap().transcription.clone();
    let Some((transcriber, _)) = own else {
        // A person without their own: the admin's, when they take it.
        if crate::voice_share::takes_voice(&muxscope_protocol::state_directory()) {
            return crate::voice_share::transcribe_via_admin(params, stop);
        }
        anyhow::bail!("No transcription service is configured; set [transcription]");
    };
    let request: Transcribe = serde_json::from_value(params)?;
    let bytes = STANDARD
        .decode(request.audio)
        .map_err(|_| anyhow!("audio must be base64"))?;
    let transcript =
        transcriber.transcribe_up_to(Audio::from_bytes(bytes)?, request.max_seconds, stop)?;
    Ok(json!({
        "text": transcript.text,
        "seconds": transcript.seconds,
        "cut": transcript.cut,
    }))
}

fn send_image(control: &mut Control, params: Value) -> Result<Value> {
    let request: SendImage = serde_json::from_value(params)?;
    ensure!(
        (1..=10).contains(&request.images.len()),
        "Image batches hold one to ten images"
    );
    let images = request
        .images
        .iter()
        .map(|image| {
            let image = Image::from_bytes(STANDARD.decode(&image.data)?).and_then(|decoded| {
                ensure!(
                    decoded.mime() == image.mime_type,
                    "Image type does not match its bytes"
                );
                Ok(decoded)
            })?;
            Ok(image)
        })
        .collect::<Result<Vec<_>>>()?;
    // A machine's agent takes the same validated batch through its machine.
    if control.machine_handles().get(&request.id).is_some()
        || control.peer_handles().get(&request.id).is_some()
    {
        return control.call(
            "send_image",
            json!({"id": request.id, "text": request.text, "images": request.images}),
        );
    }
    control.send_image(&request.id, &images, &request.text)
}

fn subscribe_events(
    hub: &Arc<Mutex<Hub>>,
    writer: &Writer,
    subscribe: Subscribe,
) -> Result<(u64, JoinHandle<()>)> {
    let (queue, events) = mpsc::sync_channel(QUEUE);
    let overflowed = Arc::new(AtomicBool::new(false));
    let key = {
        let mut hub = hub.lock().unwrap();
        hub.next += 1;
        let key = hub.next;
        hub.subscribers.insert(
            key,
            Subscriber {
                topics: subscribe
                    .topics
                    .into_iter()
                    .chain([Topic::Resync])
                    .collect(),
                queue,
                overflowed: overflowed.clone(),
            },
        );
        key
    };
    let writer = writer.clone();
    let thread = thread::Builder::new()
        .name("control-subscriber".into())
        .spawn(move || write_events(&events, &writer, &overflowed))?;
    Ok((key, thread))
}

fn write_events(events: &Receiver<Event>, writer: &Writer, overflowed: &AtomicBool) {
    let mut seq = 0;
    while let Ok(mut event) = events.recv() {
        if overflowed.swap(false, Ordering::AcqRel) {
            while events.try_recv().is_ok() {}
            event = Event::Resync;
        }
        seq += 1;
        let frame = Frame::Event { seq, event };
        if muxscope_protocol::write_frame(&mut *writer.lock().unwrap(), &frame).is_err() {
            break;
        }
    }
}

/// What the publisher last observed for one agent's transcript.
struct Transcript {
    session_id: String,
    path: Option<PathBuf>,
    resolved: Instant,
    stamp: Option<(u64, u64, i64, i64)>,
}

#[derive(Default)]
struct Observed {
    agents: Option<u64>,
    listing: Option<Listing>,
    transcripts: HashMap<String, Transcript>,
    history: Option<u64>,
    deletions: Option<u64>,
    tasks: Option<u64>,
    statuses: Option<u64>,
    names: Option<u64>,
    teams: Option<u64>,
    mutes: Option<u64>,
    kept: Option<u64>,
    projects: Option<u64>,
    config: Option<u64>,
    scanned: Option<Instant>,
}

impl Observed {
    /// What wakes the loop when written: the folders of the live agents'
    /// transcripts. Nothing while nobody listens.
    fn watched(&self) -> HashSet<PathBuf> {
        self.transcripts
            .values()
            .filter_map(|transcript| transcript.path.as_deref()?.parent())
            .map(Path::to_path_buf)
            .collect()
    }
}

fn publish_loop(tmux_socket: &Path, hub: &Mutex<Hub>, stop: &AtomicBool) {
    let mut control = None;
    let mut observed = Observed::default();
    let mut wake = crate::file_wake::Wake::new();
    // The last pass that looked at everything; one a transcript write wakes
    // between ticks looks at transcripts alone.
    let mut swept: Option<Instant> = None;
    let heartbeat =
        muxscope_protocol::Heartbeat::new("Control socket scan", Duration::from_secs(120));
    while !stop.load(Ordering::Acquire) {
        heartbeat.beat();
        let started = Instant::now();
        let full = swept
            .is_none_or(|at| started.duration_since(at) + Duration::from_millis(5) >= FILE_TICK);
        if full {
            swept = Some(started);
            fire_alerts(hub);
            let prompts = hub.lock().unwrap().prompts.clone();
            if crate::prompts::refresh(&prompts) {
                hub.lock().unwrap().publish(&Event::Prompts);
            }
        }
        if hub.lock().unwrap().active() {
            if control.is_none() {
                let scans = hub.lock().unwrap().scans.clone();
                control = crate::host::open(Some(tmux_socket.to_path_buf()))
                    .ok()
                    .map(|host| (Control::new(host.clone()).publishing_scans(scans), host));
            }
            if let Some((control, host)) = control.as_mut() {
                let vault = hub.lock().unwrap().vault.clone();
                let events = if full {
                    scan(control, host.as_ref(), vault.as_deref(), &mut observed)
                } else {
                    transcript_events(&mut observed)
                };
                for event in events {
                    hub.lock().unwrap().publish(&event);
                }
                if let Some(listing) = observed.listing.take() {
                    hub.lock().unwrap().deliver(&listing);
                }
            }
        } else {
            // Nobody listens: a later subscriber starts from a full read.
            observed = Observed::default();
        }
        wake.watch(&observed.watched());
        let tick = swept.unwrap_or(started) + FILE_TICK;
        wake.sleep(started + WAKE_GAP, tick);
    }
}

/// Fires the alerts that came due and tells subscribers.
fn fire_alerts(hub: &Mutex<Hub>) {
    let mut hub = hub.lock().unwrap();
    if hub.alerts.fire(chrono::Utc::now().timestamp_millis()) {
        hub.publish(&Event::Alerts);
    }
}

fn fingerprint(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Hash names, sizes, and modification times of a directory's entries.
fn directory_stamp(path: &Path) -> u64 {
    let mut entries: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            Some((
                entry.file_name(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ))
        })
        .collect();
    entries.sort();
    fingerprint(&entries)
}

fn changed(previous: &mut Option<u64>, current: u64) -> bool {
    previous.replace(current) != Some(current)
}

/// Status records without their liveness heartbeats: a change here is an
/// observed agent transition and warrants discovery before the next cadence.
fn status_stamp(path: &Path) -> u64 {
    let mut entries: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|s| s == "json"))
        .filter_map(|entry| {
            let record: crate::hooks::HookState =
                serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
            Some((
                entry.file_name(),
                record.state,
                record.question_pending,
                record.session_id,
                record.detail,
                record.updated_ms,
            ))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    fingerprint(&entries)
}

/// A `transcript` event for each live agent whose transcript changed.
fn transcript_events(observed: &mut Observed) -> Vec<Event> {
    let mut events = Vec::new();
    for (key, transcript) in &mut observed.transcripts {
        let Some(stamp) = transcript.path.as_ref().and_then(|path| {
            let metadata = fs::metadata(path).ok()?;
            Some((
                metadata.ino(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ))
        }) else {
            continue;
        };
        if transcript.stamp.replace(stamp) != Some(stamp) {
            events.push(Event::Transcript {
                process_key: key.clone(),
            });
        }
    }
    events
}

fn scan(
    control: &mut Control,
    host: &Hosts,
    vault: Option<&Path>,
    observed: &mut Observed,
) -> Vec<Event> {
    let mut events = Vec::new();
    let statuses = changed(
        &mut observed.statuses,
        status_stamp(&crate::hooks::directory()),
    );
    // A new name retitles live agents and recorded conversations at once.
    let names = changed(&mut observed.names, fingerprint(&crate::names::stamp()));
    // A team change places live agents and recorded conversations at once.
    let teams = changed(&mut observed.teams, fingerprint(&crate::teams::stamp()));
    if teams {
        events.push(Event::Teams);
    }
    // So does muting.
    let mutes = changed(&mut observed.mutes, fingerprint(&crate::mutes::stamp()));
    // And keeping.
    let kept = changed(&mut observed.kept, fingerprint(&crate::kept::stamp()));
    // And a project file's agents.
    let projects = changed(&mut observed.projects, crate::project_file::generation());
    if projects {
        events.push(Event::ProjectFiles);
    }
    // A changed `[auto_delete]` dates exited conversations anew.
    let config = changed(
        &mut observed.config,
        fingerprint(&crate::auto_delete::stamp().ok()),
    );
    if statuses {
        thread::sleep(STATUS_SETTLE);
        observed.statuses = Some(status_stamp(&crate::hooks::directory()));
    }
    if statuses
        || names
        || teams
        || mutes
        || kept
        || projects
        || observed.scanned.is_none_or(|at| at.elapsed() >= AGENT_SCAN)
    {
        observed.scanned = Some(Instant::now());
        scan_agents(control, host, observed, &mut events);
    }
    events.extend(transcript_events(observed));
    if changed(
        &mut observed.history,
        directory_stamp(&crate::history::directory()),
    ) || names
        || teams
        || mutes
        || kept
        || projects
        || config
    {
        events.push(Event::History);
    }
    if changed(
        &mut observed.deletions,
        directory_stamp(&crate::lifecycle::directory().join("lifecycle")),
    ) {
        events.push(Event::Deletions);
    }
    // Tasks are files in the vault; the inbox holds captures awaiting Master.
    if let Some(vault) = vault {
        let inbox = fs::metadata(vault.join("Inbox.md"))
            .ok()
            .map(|meta| (meta.len(), meta.mtime(), meta.mtime_nsec()));
        if changed(
            &mut observed.tasks,
            fingerprint(&(directory_stamp(&vault.join("Tasks")), inbox)),
        ) {
            events.push(Event::Tasks);
        }
    }
    events
}

fn scan_agents(
    control: &mut Control,
    host: &Hosts,
    observed: &mut Observed,
    events: &mut Vec<Event>,
) {
    let Ok(listing) = control.call("list_agents", json!({})) else {
        return;
    };
    let mut agents: Vec<Value> = listing["agents"].as_array().cloned().unwrap_or_default();
    // Handles are per connection; everything else is observable state.
    for agent in &mut agents {
        if let Some(agent) = agent.as_object_mut() {
            agent.remove("id");
        }
    }
    agents.sort_by_key(|agent| agent["process_key"].as_str().unwrap_or("").to_owned());
    // Typed terminal input resets inactivity without touching a transcript.
    let revisions = host.input_revisions();
    if changed(
        &mut observed.agents,
        fingerprint(&(
            serde_json::to_string(&agents).unwrap_or_default(),
            revisions,
        )),
    ) {
        events.push(Event::Agents);
        observed.listing = Some(Arc::new(agents.clone()));
    }
    let live: HashSet<_> = agents
        .iter()
        .filter_map(|agent| agent["process_key"].as_str())
        .collect();
    observed
        .transcripts
        .retain(|key, _| live.contains(key.as_str()));
    for agent in &agents {
        let (Some(key), Some(provider), Some(session_id)) = (
            agent["process_key"].as_str(),
            agent["provider"].as_str(),
            agent["session_id"].as_str(),
        ) else {
            continue;
        };
        let Some(provider) = muxscope_protocol::Provider::parse(provider)
            .filter(|provider| crate::providers::supports_transcripts(*provider))
        else {
            continue;
        };
        if session_id.is_empty() {
            continue;
        }
        let transcript = observed
            .transcripts
            .entry(key.to_owned())
            .or_insert_with(|| Transcript {
                session_id: String::new(),
                path: None,
                resolved: Instant::now(),
                stamp: None,
            });
        if transcript.session_id != session_id
            || transcript.path.is_none() && transcript.resolved.elapsed() >= RESOLVE_RETRY
        {
            transcript.session_id = session_id.to_owned();
            transcript.resolved = Instant::now();
            transcript.path = transcript_path(key, provider, session_id);
        }
    }
}

fn transcript_path(
    process_key: &str,
    provider: muxscope_protocol::Provider,
    session_id: &str,
) -> Option<PathBuf> {
    let (server, _, pid, start) = crate::mcp_control::process_identity(process_key)?;
    crate::history::session_file(server, provider.as_str(), pid, start, session_id).or_else(|| {
        crate::providers::resolve_session_file(provider, session_id, None)
            .ok()
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxscope_protocol::Client;

    fn server() -> (tempfile::TempDir, Server) {
        let directory = crate::test_support::tempdir().unwrap();
        let control = directory.path().join("control");
        let server = Server::bind(
            control.join("test.sock"),
            directory.path().join("no-tmux"),
            Supervision::default(),
        )
        .unwrap();
        (directory, server)
    }

    #[test]
    fn heartbeats_do_not_count_as_status_changes() {
        let directory = crate::test_support::tempdir().unwrap();
        let path = directory.path().join("claude-native-1-1-2-2.json");
        let write = |state: &str, heartbeat: i64| {
            fs::write(
                &path,
                json!({"provider":"claude","pid":1,"process_start":"1","session_id":"s",
                       "state":state,"detail":"d","updated_ms":5,"heartbeat_ms":heartbeat})
                .to_string(),
            )
            .unwrap();
        };
        write("idle", 10);
        let idle = status_stamp(directory.path());
        write("idle", 20);
        assert_eq!(status_stamp(directory.path()), idle);
        write("running", 30);
        assert_ne!(status_stamp(directory.path()), idle);
    }

    #[test]
    fn socket_is_private_singleton_and_removed_on_drop() {
        let (directory, server) = server();
        let path = server.path().to_path_buf();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
            0o700
        );
        assert!(
            Server::bind(
                path.clone(),
                directory.path().join("no-tmux"),
                Supervision::default()
            )
            .is_err()
        );
        drop(server);
        assert!(!path.exists());
        // A stale socket file from a crashed worker is replaced. A fork
        // elsewhere in the test binary can hold the listener until it execs.
        UnixListener::bind(&path).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let server = loop {
            match Server::bind(
                path.clone(),
                directory.path().join("no-tmux"),
                Supervision::default(),
            ) {
                Ok(server) => break server,
                Err(error) => {
                    assert!(std::time::Instant::now() < deadline, "{error:#}");
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        };
        Client::connect(server.path(), "test").unwrap();
    }

    #[test]
    fn calls_reach_a_per_connection_control_and_errors_stay_certain() {
        let (directory, server) = server();
        let client = Client::connect(server.path(), "test").unwrap();
        assert_eq!(
            client.welcome().tmux_socket,
            directory.path().join("no-tmux")
        );
        let error = client
            .call("read_agent", json!({"id":"missing"}))
            .unwrap_err();
        assert!(!muxscope_protocol::uncertain(&error));
        assert!(client.call("hello", json!({})).is_err());
        assert!(client.call("no_such_tool", json!({})).is_err());
        client.subscribe(&[Topic::Agents]).unwrap();
        assert!(client.subscribe(&[Topic::Agents]).is_err());
        // The connection keeps serving after errors.
        assert!(client.call("read_agent", json!({"id":"missing"})).is_err());
    }

    #[test]
    fn protocol_mismatch_and_missing_hello_are_rejected() {
        let (_directory, server) = server();
        for first in [
            Frame::Request {
                id: 1,
                method: "hello".into(),
                params: json!({"plugin":"x","protocol":PROTOCOL + 1}),
            },
            Frame::Request {
                id: 1,
                method: "list_agents".into(),
                params: json!({}),
            },
        ] {
            let stream = UnixStream::connect(server.path()).unwrap();
            let mut writer = stream.try_clone().unwrap();
            muxscope_protocol::write_frame(&mut writer, &first).unwrap();
            let mut reader = BufReader::new(stream);
            let Some(Frame::Response {
                error: Some(_),
                result: None,
                ..
            }) = muxscope_protocol::read_frame(&mut reader).unwrap()
            else {
                panic!("expected an error response");
            };
            assert_eq!(muxscope_protocol::read_frame(&mut reader).unwrap(), None);
        }
    }

    #[test]
    fn subscribers_get_their_topics_in_order_and_resync_after_overflow() {
        let mut hub = Hub::default();
        let (queue, events) = mpsc::sync_channel(2);
        let overflowed = Arc::new(AtomicBool::new(false));
        hub.subscribers.insert(
            1,
            Subscriber {
                topics: [Topic::History, Topic::Resync].into(),
                queue,
                overflowed: overflowed.clone(),
            },
        );
        hub.publish(&Event::Agents);
        hub.publish(&Event::History);
        hub.publish(&Event::History);
        assert!(!overflowed.load(Ordering::Acquire));
        hub.publish(&Event::History);
        assert!(overflowed.load(Ordering::Acquire));
        let (left, right) = UnixStream::pair().unwrap();
        let writer = Arc::new(Mutex::new(left));
        drop(hub);
        write_events(&events, &writer, &overflowed);
        drop(writer);
        let mut reader = BufReader::new(right);
        let mut frames = Vec::new();
        while let Some(frame) = muxscope_protocol::read_frame(&mut reader).unwrap() {
            frames.push(frame);
        }
        assert_eq!(
            frames,
            [Frame::Event {
                seq: 1,
                event: Event::Resync
            }]
        );
    }

    #[test]
    fn only_registered_live_processes_are_supervised_and_report_health() {
        let directory = crate::test_support::tempdir().unwrap();
        let supervision = Supervision::default();
        let server = Server::bind(
            directory.path().join("control/test.sock"),
            directory.path().join("no-tmux"),
            supervision.clone(),
        )
        .unwrap();
        let pid = std::process::id();
        let start = crate::codex::process_start(pid);
        let connect = || Client::connect(server.path(), "messaging").unwrap();
        let denied = connect()
            .call("report_health", json!({"state":"running"}))
            .unwrap_err();
        assert!(denied.to_string().contains("supervised"), "{denied}");
        assert!(connect().call("deletions_list", json!({})).is_err());
        // A pid with the wrong start time is a different process.
        supervision.trust("messaging", pid, format!("{start}0"));
        assert!(
            connect()
                .call("report_health", json!({"state":"running"}))
                .is_err()
        );
        supervision.trust("messaging", pid, start.clone());
        let client = connect();
        client
            .call("report_health", json!({"state":"running"}))
            .unwrap();
        assert_eq!(supervision.health("messaging").as_deref(), Some("running"));
        for bad in [
            json!({"state":"healthy"}),
            json!({"state":"running","plugin":"x"}),
        ] {
            assert!(client.call("report_health", bad).is_err());
        }
        assert_eq!(supervision.health("messaging").as_deref(), Some("running"));
        supervision.revoke(pid, &start);
        assert!(
            connect()
                .call("report_health", json!({"state":"unavailable"}))
                .is_err()
        );
        supervision.forget_health("messaging");
        assert_eq!(supervision.health("messaging"), None);
    }

    /// A canonical WAV of `seconds` of a quiet tone at `rate`.
    fn muxscope_wav(rate: u32, seconds: u32) -> Vec<u8> {
        let samples = rate * seconds;
        let mut wav = Vec::with_capacity(44 + samples as usize * 2);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 2).to_le_bytes());
        wav.extend_from_slice(b"\x02\0\x10\0data");
        wav.extend_from_slice(&(samples * 2).to_le_bytes());
        for index in 0..samples {
            let value: i16 = if index % 2 == 0 { 100 } else { -100 };
            wav.extend_from_slice(&value.to_le_bytes());
        }
        wav
    }

    #[test]
    fn supervised_plugins_transcribe_with_the_configured_service() {
        let directory = crate::test_support::tempdir().unwrap();
        let supervision = Supervision::default();
        let server = Server::bind(
            directory.path().join("control/test.sock"),
            directory.path().join("no-tmux"),
            supervision.clone(),
        )
        .unwrap();
        let connect = || Client::connect(server.path(), "messaging").unwrap();
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data\x02\0\0\0\0\0".to_vec();
        let size = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&size.to_le_bytes());
        let audio = json!({"audio": STANDARD.encode(&wav)});
        assert!(connect().call("transcription", json!({})).is_err());
        assert!(connect().call("transcribe", audio.clone()).is_err());
        let pid = std::process::id();
        supervision.trust("messaging", pid, crate::codex::process_start(pid));
        assert_eq!(
            connect().call("transcription", json!({})).unwrap(),
            json!({"available": false, "provider": null})
        );
        let missing = connect().call("transcribe", audio.clone()).unwrap_err();
        assert!(missing.to_string().contains("[transcription]"), "{missing}");
        let settings: muxscope_transcription::Settings =
            toml::from_str("provider = 'command'\ncommand = ['sh', '-c', 'wc -c | tr -d \" \"']")
                .unwrap();
        server.serve_transcription(
            muxscope_transcription::create(&settings).unwrap(),
            settings.provider(),
        );
        let client = connect();
        assert_eq!(
            client.call("transcription", json!({})).unwrap(),
            json!({"available": true, "provider": "command"})
        );
        assert_eq!(
            client.call("transcribe", audio.clone()).unwrap(),
            json!({"text": wav.len().to_string(), "seconds": 0, "cut": false})
        );
        // Sixteen minutes at 8 kHz, asked for fifteen: cut, and heard in segments.
        let long = muxscope_wav(8_000, 960);
        let reply = client
            .call(
                "transcribe",
                json!({"audio": STANDARD.encode(&long), "max_seconds": 900}),
            )
            .unwrap();
        assert_eq!(
            (reply["seconds"].clone(), reply["cut"].clone()),
            (json!(900), json!(true))
        );
        let parts: Vec<usize> = reply["text"]
            .as_str()
            .unwrap()
            .split(' ')
            .map(|part| part.parse().unwrap())
            .collect();
        assert!(parts.len() >= 7, "{parts:?}");
        assert_eq!(
            parts.iter().map(|wav| wav - 44).sum::<usize>(),
            8_000 * 2 * 900
        );
        for bad in [
            json!({"audio": "not base64!"}),
            json!({"audio": STANDARD.encode(b"private")}),
            json!({}),
            json!({"audio": STANDARD.encode(&wav), "max_seconds": 0}),
            json!({"audio": STANDARD.encode(&wav), "max_seconds": 1801}),
            json!({"audio": STANDARD.encode(&wav), "other": 1}),
        ] {
            assert!(client.call("transcribe", bad).is_err());
        }
    }

    #[test]
    fn a_cancelled_transcription_ends_its_call_and_the_service_promptly() {
        use std::sync::atomic::AtomicBool;
        let directory = crate::test_support::tempdir().unwrap();
        let supervision = Supervision::default();
        let server = Server::bind(
            directory.path().join("control/test.sock"),
            directory.path().join("no-tmux"),
            supervision.clone(),
        )
        .unwrap();
        let pid = std::process::id();
        supervision.trust("messaging", pid, crate::codex::process_start(pid));
        let started = directory.path().join("service.pid");
        let settings: muxscope_transcription::Settings = toml::from_str(&format!(
            "provider = 'command'\ncommand = ['sh', '-c', 'echo $$ > {}; exec sleep 600']",
            started.display()
        ))
        .unwrap();
        server.serve_transcription(
            muxscope_transcription::create(&settings).unwrap(),
            settings.provider(),
        );
        let client = Client::connect(server.path(), "messaging").unwrap();
        let worker = muxscope_transcription::Worker::offered(
            &client,
            server.path().to_path_buf(),
            "messaging",
        )
        .unwrap()
        .unwrap();
        // The call's own threads, where the system lists them by name.
        #[cfg(target_os = "linux")]
        let calls = || {
            std::fs::read_dir("/proc/self/task")
                .unwrap()
                .filter(|task| {
                    std::fs::read_to_string(task.as_ref().unwrap().path().join("comm"))
                        .is_ok_and(|name| name.trim() == "transcription")
                })
                .count()
        };
        let stop = AtomicBool::new(false);
        let wav = muxscope_wav(8_000, 2);
        let begun = Instant::now();
        thread::scope(|scope| {
            let call = scope.spawn(|| {
                worker.transcribe(
                    muxscope_transcription::Audio::from_bytes(wav).unwrap(),
                    &stop,
                )
            });
            while !started.exists() {
                assert!(
                    begun.elapsed() < Duration::from_secs(10),
                    "The service never started"
                );
                thread::sleep(Duration::from_millis(20));
            }
            let service: u32 = std::fs::read_to_string(&started)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert!(muxscope_protocol::process::alive(service));
            #[cfg(target_os = "linux")]
            assert_eq!(calls(), 1);
            stop.store(true, Ordering::Release);
            let cancelled = Instant::now();
            assert!(call.join().unwrap().is_err());
            // Without the fix the call waits its reply time (630 s) and the
            // service runs its 600 s: 10 s tells them apart on any machine.
            assert!(cancelled.elapsed() < Duration::from_secs(10));
            // The waiting thread, and the worker's service, end as well.
            let gone = |check: &dyn Fn() -> bool| {
                while !check() {
                    assert!(cancelled.elapsed() < Duration::from_secs(10));
                    thread::sleep(Duration::from_millis(20));
                }
            };
            #[cfg(target_os = "linux")]
            gone(&|| calls() == 0);
            // The worker saw its caller leave: the service is gone on every
            // system, which the call returning alone would not show.
            gone(&|| !muxscope_protocol::process::alive(service));
        });
    }

    #[test]
    fn plugins_offer_actions_that_end_with_them() {
        let directory = crate::test_support::tempdir().unwrap();
        let supervision = Supervision::default();
        let server = Server::bind(
            directory.path().join("control/test.sock"),
            directory.path().join("no-tmux"),
            supervision.clone(),
        )
        .unwrap();
        let connect = |name| Client::connect(server.path(), name).unwrap();
        let offered = json!({"actions": [{"name": "dictation:toggle",
            "run": ["/bin/muxscope-dictation", "toggle"], "description": "Toggle dictation"}]});
        // Only a plugin the worker started offers actions; anyone may read them.
        assert!(
            connect("dictation")
                .call("set_actions", offered.clone())
                .is_err()
        );
        server.offer_actions(vec![muxscope_protocol::Action {
            name: "muxscope:chooser".into(),
            run: vec!["/bin/muxscope".into(), "shortcut".into(), "chooser".into()],
            description: "Muxscope: chooser".into(),
        }]);
        let binder = connect("shortcuts");
        binder.subscribe(&[Topic::Actions]).unwrap();
        let pid = std::process::id();
        supervision.trust("dictation", pid, crate::codex::process_start(pid));
        let plugin = connect("dictation");
        plugin.call("set_actions", offered.clone()).unwrap();
        assert_eq!(
            binder.next_event(Duration::from_secs(5)).unwrap(),
            Some(Event::Actions)
        );
        let listed = binder.call("actions", json!({})).unwrap();
        // The worker's own come first.
        assert_eq!(listed["actions"][0]["name"], "muxscope:chooser");
        assert_eq!(listed["actions"][0]["plugin"], "muxscope");
        assert_eq!(listed["actions"][1]["plugin"], "dictation");
        assert_eq!(listed["actions"][1]["run"][1], "toggle");
        for bad in [
            json!({"actions": [{"name": "toggle", "run": ["x"], "description": ""}]}),
            json!({"actions": [{"name": "dictation:toggle", "run": [], "description": ""}]}),
            json!({"actions": [{"name": "dictation:toggle", "run": ["x"], "description": "a\nb"}]}),
            json!({"actions": [{"name": "dictation:toggle", "key": "alt+s", "run": ["x"], "description": ""}]}),
        ] {
            assert!(plugin.call("set_actions", bad).is_err());
        }
        // A plugin's actions end with it; the worker's stay.
        drop(plugin);
        assert_eq!(
            binder.next_event(Duration::from_secs(5)).unwrap(),
            Some(Event::Actions)
        );
        let listed = binder.call("actions", json!({})).unwrap();
        assert_eq!(listed["actions"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn alerts_wait_for_a_plugin_that_shows_replies_until_it_reports_the_chat() {
        let directory = crate::test_support::tempdir().unwrap();
        let supervision = Supervision::default();
        let server = Server::bind(
            directory.path().join("control/test.sock"),
            directory.path().join("no-tmux"),
            supervision.clone(),
        )
        .unwrap();
        let connect = |name| Client::connect(server.path(), name).unwrap();
        let report = |updated_ms: i64| json!({"conversation_key": "conversation-a", "updated_ms": updated_ms});
        let stranger = connect("stranger");
        assert!(stranger.call("hold_alerts", json!({})).is_err());
        assert!(stranger.call("report_shown", report(2000)).is_err());
        assert_eq!(server.shown("conversation-a", 2000), None);
        let pid = std::process::id();
        supervision.trust("messaging", pid, crate::codex::process_start(pid));
        let app = connect("messaging");
        app.call("hold_alerts", json!({})).unwrap();
        assert_eq!(server.shown("conversation-a", 2000), Some(false));
        app.call("report_shown", report(1000)).unwrap();
        assert_eq!(server.shown("conversation-a", 2000), Some(false));
        app.call("report_shown", report(2000)).unwrap();
        assert_eq!(server.shown("conversation-a", 2000), Some(true));
        assert_eq!(server.shown("conversation-a", 3000), Some(false));
        assert_eq!(server.shown("conversation-b", 0), Some(false));
        // An older listing never takes back a newer one.
        app.call("report_shown", report(1000)).unwrap();
        assert_eq!(server.shown("conversation-a", 2000), Some(true));
        for bad in [
            json!({"conversation_key": "", "updated_ms": 1}),
            json!({"conversation_key": "conversation-a"}),
            json!({"conversation_key": "conversation-a", "updated_ms": 1, "other": 1}),
        ] {
            assert!(app.call("report_shown", bad).is_err());
        }
        // The hold ends with the plugin's connection.
        drop(app);
        let deadline = Instant::now() + Duration::from_secs(5);
        while server.shown("conversation-a", 3000).is_some() {
            assert!(
                Instant::now() < deadline,
                "the hold outlived its connection"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_supervised_plugin_reports_the_dictation_any_display_reads() {
        let directory = crate::test_support::tempdir().unwrap();
        let supervision = Supervision::default();
        let server = Server::bind(
            directory.path().join("control/test.sock"),
            directory.path().join("no-tmux"),
            supervision.clone(),
        )
        .unwrap();
        let connect = |name| Client::connect(server.path(), name).unwrap();
        let listening = json!({"state": {"phase": "listening", "recording_ms": 900, "input_level": 400, "message": null}});
        assert!(
            connect("dictation")
                .call("report_dictation", listening.clone())
                .is_err()
        );
        let display = connect("hud");
        display.subscribe(&[Topic::Dictation]).unwrap();
        assert_eq!(
            display.call("dictation_state", json!({})).unwrap(),
            json!({"state": null, "age_ms": 0})
        );
        let pid = std::process::id();
        supervision.trust("dictation", pid, crate::codex::process_start(pid));
        let plugin = connect("dictation");
        plugin.call("report_dictation", listening.clone()).unwrap();
        assert_eq!(
            display.next_event(Duration::from_secs(5)).unwrap(),
            Some(Event::Dictation)
        );
        let read = display.call("dictation_state", json!({})).unwrap();
        assert_eq!(read["state"], listening["state"]);
        assert!(read["age_ms"].as_u64().unwrap() < 5_000);
        for bad in [
            json!({"state": {"phase": "listening", "recording_ms": 1, "input_level": 1001, "message": null}}),
            json!({"state": {"phase": "error", "message": "x".repeat(2000)}}),
            json!({"state": {"phase": "unknown"}}),
            json!({"state": null, "other": 1}),
        ] {
            assert!(plugin.call("report_dictation", bad).is_err());
        }
        // The dictation ends with the plugin that reported it.
        drop(plugin);
        assert_eq!(
            display.next_event(Duration::from_secs(5)).unwrap(),
            Some(Event::Dictation)
        );
        assert_eq!(
            display.call("dictation_state", json!({})).unwrap(),
            json!({"state": null, "age_ms": 0})
        );
    }

    #[test]
    fn alerts_are_listed_as_they_are_set_fire_and_are_cancelled() {
        let (_directory, server) = server();
        let display = Client::connect(server.path(), "messaging").unwrap();
        display.subscribe(&[Topic::Alerts]).unwrap();
        assert_eq!(
            display.call("alerts", json!({})).unwrap(),
            json!({"alerts": []})
        );
        let agent = Client::connect(server.path(), "alert").unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        for bad in [
            json!({"text": ""}),
            json!({"text": "two\nlines"}),
            json!({"text": "x".repeat(301)}),
            json!({"text": "x", "sound": "siren"}),
            json!({"text": "x", "at_ms": now + 2 * 24 * 3600 * 1000}),
            json!({"text": "x", "at_ms": now - 3600 * 1000}),
            json!({"text": "x", "in": "5m"}),
        ] {
            let error = agent.call("alert", bad.clone()).unwrap_err();
            assert!(!muxscope_protocol::uncertain(&error), "{bad}");
        }
        let event = || display.next_event(Duration::from_secs(5)).unwrap();
        let listed = || -> Vec<(String, String)> {
            display.call("alerts", json!({})).unwrap()["alerts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|alert| {
                    (
                        alert["text"].as_str().unwrap().to_owned(),
                        alert["state"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        };
        let later = agent
            .call(
                "alert",
                json!({"text": "Back to work", "sound": "bell", "at_ms": now + 600}),
            )
            .unwrap();
        assert_eq!(later["at_ms"], now + 600);
        assert_eq!(event(), Some(Event::Alerts));
        assert_eq!(listed(), [("Back to work".into(), "pending".into())]);
        let timer = agent
            .call("alert", json!({"text": "Rest over", "at_ms": now + 60_000}))
            .unwrap();
        assert_eq!(event(), Some(Event::Alerts));
        // One due now fires at once.
        let set = agent.call("alert", json!({"text": "Next set"})).unwrap();
        assert!(set["id"].as_u64() > timer["id"].as_u64());
        assert_eq!(event(), Some(Event::Alerts));
        let read = display.call("alerts", json!({})).unwrap();
        let first = &read["alerts"][0];
        assert_eq!(
            (
                &first["id"],
                &first["text"],
                &first["sound"],
                &first["state"]
            ),
            (
                &set["id"],
                &json!("Next set"),
                &json!("ping"),
                &json!("fired")
            )
        );
        assert!(first["set_ms"].as_i64() <= first["ended_ms"].as_i64());
        // The later one fires when its time comes; a cancelled one never does.
        assert_eq!(event(), Some(Event::Alerts));
        assert_eq!(
            agent
                .call("cancel_alert", json!({"id": timer["id"]}))
                .unwrap(),
            json!({"id": timer["id"]})
        );
        assert_eq!(event(), Some(Event::Alerts));
        assert_eq!(
            listed(),
            [
                ("Rest over".into(), "cancelled".into()),
                ("Back to work".into(), "fired".into()),
                ("Next set".into(), "fired".into()),
            ]
        );
        for (id, refusal) in [
            (&timer["id"], "already cancelled"),
            (&set["id"], "already sounded"),
            (&json!(7), "No alert 7"),
        ] {
            let error = agent.call("cancel_alert", json!({"id": id})).unwrap_err();
            assert!(error.to_string().contains(refusal), "{error}");
        }
    }

    #[test]
    fn notifications_reach_the_hud_newest_first_and_bounded() {
        let directory = crate::test_support::tempdir().unwrap();
        let supervision = Supervision::default();
        let server = Server::bind(
            directory.path().join("control/test.sock"),
            directory.path().join("no-tmux"),
            supervision.clone(),
        )
        .unwrap();
        // Nothing is kept while nobody reads them.
        assert_eq!(server.notify(json!({"agent": "Unread", "text": "x"})), None);
        assert!(!server.notifications_wanted());
        let display = Client::connect(server.path(), "hud").unwrap();
        display.subscribe(&[Topic::Notifications]).unwrap();
        assert_eq!(
            display.call("notifications", json!({})).unwrap(),
            json!({"notifications": []})
        );
        server.notify(json!({"agent": "Fix the build", "text": "Done."}));
        assert_eq!(
            display.next_event(Duration::from_secs(5)).unwrap(),
            Some(Event::Notifications)
        );
        for index in 0..NOTIFICATIONS {
            server.notify(json!({"agent": format!("Agent {index}"), "text": "needs input"}));
        }
        let read = display.call("notifications", json!({})).unwrap();
        let list = read["notifications"].as_array().unwrap();
        assert_eq!(list.len(), NOTIFICATIONS);
        assert_eq!(list[0]["agent"], format!("Agent {}", NOTIFICATIONS - 1));
        assert!(list[0]["id"].as_u64() > list[1]["id"].as_u64());
        assert!(list[0]["at_ms"].as_i64().unwrap() > 0);
        assert!(list.iter().all(|notice| notice["agent"] != "Fix the build"));
        // A due alert gains what plugins push.
        let id = list[0]["id"].as_u64().unwrap();
        display.drain_events().unwrap();
        server.push(
            id,
            json!({"title": "t", "body": "b", "chat": null, "expires_ms": 1}),
        );
        assert_eq!(
            display.next_event(Duration::from_secs(5)).unwrap(),
            Some(Event::Notifications)
        );
        let read = display.call("notifications", json!({})).unwrap();
        assert_eq!(read["notifications"][0]["push"]["title"], "t");
        // Only supervised plugins deliver alerts and report them.
        assert!(display.call("deliver_notifications", json!({})).is_err());
        assert!(
            display
                .call(
                    "notification_delivered",
                    json!({"id": id, "delivered": true})
                )
                .is_err()
        );
        // `muxscope notify test` shows one in the HUD, with nobody to push it.
        let tester = Client::connect(server.path(), "notify-test").unwrap();
        assert_eq!(
            tester.call("test_notification", json!({})).unwrap(),
            json!({"deliveries": []})
        );
        let read = display.call("notifications", json!({})).unwrap();
        let test = &read["notifications"][0];
        assert_eq!(
            (test["agent"].as_str(), test["event"].as_str()),
            (Some("Muxscope"), Some("test"))
        );
        assert_eq!(test["push"]["test"], true);
        let first_test = test["id"].as_u64().unwrap();
        // A plugin that delivers alerts answers each test; its failure is the test's.
        let pid = std::process::id();
        supervision.trust("ntfy", pid, crate::codex::process_start(pid));
        let ntfy = Client::connect(server.path(), "ntfy").unwrap();
        ntfy.subscribe(&[Topic::Notifications]).unwrap();
        ntfy.call("deliver_notifications", json!({})).unwrap();
        let answering = std::thread::spawn(move || {
            loop {
                let read = ntfy.call("notifications", json!({})).unwrap();
                let newest = &read["notifications"][0];
                if newest["event"] == "test" && newest["id"].as_u64() != Some(first_test) {
                    ntfy.call(
                        "notification_delivered",
                        json!({"id": newest["id"], "delivered": false}),
                    )
                    .unwrap();
                    return;
                }
                ntfy.next_event(Duration::from_secs(5)).unwrap();
            }
        });
        assert_eq!(
            tester.call("test_notification", json!({})).unwrap(),
            json!({"deliveries": [{"plugin": "ntfy", "delivered": false}]})
        );
        answering.join().unwrap();
    }

    #[test]
    fn an_oversized_reply_becomes_an_error_instead_of_closing_the_connection() {
        let (left, right) = UnixStream::pair().unwrap();
        let writer: Writer = Arc::new(Mutex::new(left));
        let huge = json!({"data": "a".repeat(muxscope_protocol::MAX_FRAME)});
        respond(&writer, 7, Ok(huge)).unwrap();
        respond(&writer, 8, Ok(json!({"small": true}))).unwrap();
        drop(writer);
        let mut reader = BufReader::new(right);
        assert_eq!(
            muxscope_protocol::read_frame(&mut reader).unwrap(),
            Some(Frame::Response {
                id: 7,
                result: None,
                error: Some("Control response exceeds the frame limit".into()),
            })
        );
        assert_eq!(
            muxscope_protocol::read_frame(&mut reader).unwrap(),
            Some(Frame::Response {
                id: 8,
                result: Some(json!({"small": true})),
                error: None,
            })
        );
    }

    #[test]
    fn image_batches_are_validated_before_dispatch() {
        let (_directory, server) = server();
        let client = Client::connect(server.path(), "test").unwrap();
        for images in [
            json!([]),
            json!([{"mime_type":"image/png","data":"not base64!"}]),
            json!([{"mime_type":"image/png","data":STANDARD.encode(b"not an image")}]),
        ] {
            let error = client
                .call(
                    "send_image",
                    json!({"id":"missing","text":"","images":images}),
                )
                .unwrap_err();
            assert!(!muxscope_protocol::uncertain(&error));
        }
    }
}
