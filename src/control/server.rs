//! The worker's control socket: every `Control` tool for local plugins, plus
//! change events. Each connection owns a `Control`, so handles and guards
//! behave exactly as they do for an in-process caller.

use crate::control::methods::Control;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{BufReader, ErrorKind},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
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
use vendetta_agents::terminals::terminal::{Terminal, Terminals};
use vendetta_base::peer::while_connected;
use vendetta_plugins::Supervision;
use vendetta_protocol::{
    Caller, CallerKind, Dictation, Event, Frame, Hello, PROTOCOL, Subscribe, Topic, Welcome,
};

const QUEUE: usize = 256;
/// How many notifications the HUD can show.
const NOTIFICATIONS: usize = 100;
vendetta_instance::instance_local! {
    /// Numbers each connection, so the one that reported a dictation owns it.
    static CONNECTIONS: AtomicU64 = AtomicU64::new(0);
}
/// Files are stat'ed every tick, and as soon as a live agent's transcript or
/// a status record is written (see [`vendetta_base::file_wake`]), at most once
/// per [`WAKE_GAP`]. Native helpers rewrite their records several times a
/// second as heartbeats, so a record's wake reads only the records written,
/// and a heartbeat alone goes no further. Agent discovery queries tmux and
/// walks /proc, so it runs on a slower cadence, or at once when what a status
/// record says changes.
const FILE_TICK: Duration = Duration::from_millis(250);
/// The shortest pass a write wakes: writes within it are seen together.
const WAKE_GAP: Duration = Duration::from_millis(50);
/// How long a changed status record waits for others written with it, so
/// agents changing together are one scan, not one per pass they straddle.
const STATUS_SETTLE: Duration = Duration::from_millis(20);
/// How often agents are discovered when no changed status record, name,
/// team, or project file asks sooner. Each scan walks `/proc`: at 1 s that
/// was about 40% of the idle worker's CPU.
const AGENT_SCAN: Duration = Duration::from_secs(2);

/// How often agents are discovered: [`AGENT_SCAN`], shortened or lengthened
/// for an owned test worker by `VENDETTA_TEST_AGENT_SCAN_MS`.
pub(crate) fn agent_scan() -> Duration {
    vendetta_instance::instance_local! {
        static SCAN: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    }
    *SCAN.get_or_init(|| vendetta_protocol::timer("AGENT_SCAN", AGENT_SCAN))
}
/// Transcript lookups walk provider directories; retry misses slowly.
const RESOLVE_RETRY: Duration = Duration::from_secs(10);
/// A running agent's missing transcript is looked up sooner: its turn is
/// writing one, and each reply in it waits on the lookup.
const RESOLVE_RUNNING: Duration = Duration::from_secs(1);

struct Subscriber {
    topics: HashSet<Topic>,
    queue: SyncSender<Event>,
    overflowed: Arc<AtomicBool>,
}

use vendetta_agents::agents::handle::Listing;

#[derive(Default)]
struct Hub {
    next: u64,
    subscribers: HashMap<u64, Subscriber>,
    watchers: Vec<SyncSender<Listing>>,
    /// The latest dictation, the connection that reported it, and when.
    dictation: Option<(u64, Dictation, Instant)>,
    /// The newest notifications, newest first, kept in memory only while a
    /// connection subscribes to them.
    notifications: std::collections::VecDeque<rpc_plugins::Notification>,
    notified: u64,
    /// The connections of plugins that deliver alerts, such as ntfy, by plugin name.
    deliverers: HashMap<u64, String>,
    /// Each test notification's deliveries: by plugin, whether it reported delivery.
    tests: HashMap<u64, std::collections::BTreeMap<String, Option<bool>>>,
    /// Agents' alerts, pending and recently fired, kept in memory only.
    alerts: crate::worker::alerts::Alerts,
    /// Agents' and plugins' Live Activities, kept in memory only.
    live: crate::worker::live::Live,
    /// The actions for desktop-wide keys each plugin's connection offers, with
    /// its name; the worker's own under [`OWN_ACTIONS`].
    actions: std::collections::BTreeMap<u64, (String, Vec<vendetta_protocol::Action>)>,
    /// What plugins that show agents' replies have shown, so alerts follow it.
    shown: Shown,
    /// What became of the prompts each connection's `send_message` accepted.
    prompts: Arc<Mutex<vendetta_agents::agents::prompts::Prompts>>,
    /// The newest scan of any connection, which other connections' reads reuse.
    scans: vendetta_agents::agents::handle::SharedScan,
    /// What agents did, kept in memory only while a connection subscribes to it.
    activity: crate::worker::activity::Ring,
    /// This worker's own listing events, for its coordinator's link to pass on.
    fleet_tap: Option<SyncSender<Event>>,
    /// The agent processes running here as the last listing found them, by
    /// process key: what `agent_started` and `agent_exited` tell of.
    running: std::collections::BTreeMap<String, vendetta_protocol::AgentLifecycle>,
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

vendetta_instance::instance_local! {
    /// How many events the worker has published, of any topic: what a reader
    /// remembers a result by, to tell whether anything changed since.
    static PUBLISHED: AtomicU64 = AtomicU64::new(0);
}

/// The events published so far: unchanged, nothing the worker reports
/// changed.
pub(crate) fn published() -> u64 {
    PUBLISHED.load(Ordering::Acquire)
}

vendetta_instance::instance_local! {
    /// How many `tasks` events the worker has published.
    static TASKS_PUBLISHED: AtomicU64 = AtomicU64::new(0);
}

/// The `tasks` events published so far: unchanged, the tasks plugin has
/// announced no change.
pub(crate) fn tasks_published() -> u64 {
    TASKS_PUBLISHED.load(Ordering::Acquire)
}

impl Hub {
    /// An event of this worker's own: its subscribers hear it, and so does
    /// its coordinator's link.
    fn publish(&mut self, event: &Event) {
        if let Some(tap) = &self.fleet_tap
            && vendetta_base::link::wire::passed_on(event)
            && matches!(
                tap.try_send(event.clone()),
                Err(TrySendError::Disconnected(_))
            )
        {
            self.fleet_tap = None;
        }
        self.deliver_event(event);
    }

    /// Delivers an event to this worker's subscribers only: another
    /// worker's, from the coordinator, which never goes back up.
    fn deliver_event(&mut self, event: &Event) {
        PUBLISHED.fetch_add(1, Ordering::AcqRel);
        if matches!(event, Event::Tasks) {
            TASKS_PUBLISHED.fetch_add(1, Ordering::AcqRel);
        }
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
    fn notify(&mut self, mut notice: rpc_plugins::Notification) -> Option<u64> {
        if !self.notifications_wanted() {
            return None;
        }
        self.notified += 1;
        notice.id = self.notified;
        notice.at_ms = chrono::Utc::now().timestamp_millis();
        self.notifications.push_front(notice);
        self.notifications.truncate(NOTIFICATIONS);
        self.publish(&Event::Notifications);
        Some(self.notified)
    }

    /// Whether any connection subscribes to `activity`.
    fn activity_wanted(&self) -> bool {
        self.subscribers
            .values()
            .any(|subscriber| subscriber.topics.contains(&Topic::Activity))
    }

    /// Tells plugins of the agent processes that started and exited since
    /// the last listing. Only this host's processes, proven by pid and
    /// start time; one missing from a listing while it still runs stays.
    fn lifecycle(&mut self, listing: &Listing) {
        let listed: std::collections::BTreeMap<_, _> = listing
            .iter()
            .filter_map(agent_lifecycle)
            .map(|agent| (agent.process_key.clone(), agent))
            .collect();
        let exited: Vec<_> = self
            .running
            .iter()
            .filter(|(key, agent)| {
                !listed.contains_key(*key)
                    && vendetta_protocol::process::process_start(agent.pid) != agent.start_time
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in exited {
            if let Some(agent) = self.running.remove(&key) {
                self.publish(&Event::AgentExited(agent));
            }
        }
        for (key, agent) in listed {
            if let std::collections::btree_map::Entry::Vacant(slot) = self.running.entry(key) {
                slot.insert(agent.clone());
                self.publish(&Event::AgentStarted(agent));
            }
        }
    }

    fn active(&self) -> bool {
        !self.subscribers.is_empty() || !self.watchers.is_empty()
    }

    /// A full watcher misses that listing; the next change carries current state.
    fn deliver(&mut self, listing: &Listing) {
        self.lifecycle(listing);
        if self
            .live
            .sweep(chrono::Utc::now().timestamp_millis(), Some(listing))
        {
            self.publish(&Event::Live);
        }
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
    tmux_socket: PathBuf,
    supervision: Supervision,
    hub: Arc<Mutex<Hub>>,
    stop: Arc<AtomicBool>,
    connections: Connections,
    threads: Vec<JoinHandle<()>>,
    _lock: File,
}

impl Server {
    pub(crate) fn start(tmux_socket: PathBuf, supervision: Supervision) -> Result<Self> {
        let server = Self::bind(vendetta_protocol::socket_path()?, tmux_socket, supervision)?;
        // The relay and schedules run here record their prompts with the rest.
        let prompts = server.hub.lock().unwrap().prompts.clone();
        prompts
            .lock()
            .unwrap()
            .remember_in(vendetta_protocol::state_directory());
        vendetta_agents::agents::prompts::install(prompts);
        // Commands asked again under their request ID run once.
        crate::control::requests::install(crate::control::requests::open_worker());
        // The worker's own service calls announce themselves here.
        vendetta_plugins::services::install(server.publisher());
        vendetta_people::secrets::worker().install(server.publisher());
        vendetta_agents::agents::harness_plugins::install(&server.path, server.publisher());
        vendetta_projects::projects::registry::install(server.publisher());
        vendetta_people::people::sandboxes::host_calls::install(server.publisher());
        #[cfg(test)]
        {
            *REPORTER.lock().unwrap() = Some(std::sync::Arc::new(server.reporter_connect()));
        }
        // `hello` answers with this executable's hash: read it now, off any
        // connection's first call.
        vendetta_instance::Builder::new()
            .name("build-hash".into())
            .spawn(|| {
                vendetta_people::people::sharing::build();
            })?;
        Ok(server)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Publishes events from elsewhere in the worker, such as its sandboxes'.
    pub(crate) fn publisher(&self) -> Box<dyn Fn(&Event) + Send + Sync> {
        let hub = self.hub.clone();
        Box::new(move |event| hub.lock().unwrap().publish(event))
    }

    /// What the coordinator's link needs of this worker: connections served
    /// as the owner's, its own listing events to pass on, and a way to tell
    /// its subscribers of other workers' changes.
    pub(crate) fn fleet_hooks(&self) -> crate::worker::fleet::Hooks {
        // A deletion here reaches the coordinator's app's chats too.
        vendetta_agents::agents::deletion::on_deleted(crate::worker::fleet::tell_deleted);
        let (tap, events) = std::sync::mpsc::sync_channel(256);
        self.hub.lock().unwrap().fleet_tap = Some(tap);
        let (hub, tmux_socket, supervision, stop) = (
            self.hub.clone(),
            self.tmux_socket.clone(),
            self.supervision.clone(),
            self.stop.clone(),
        );
        let connect = Box::new(move || -> Result<UnixStream> {
            let (near, far) = UnixStream::pair()?;
            let (hub, tmux_socket, supervision, stop) = (
                hub.clone(),
                tmux_socket.clone(),
                supervision.clone(),
                stop.clone(),
            );
            vendetta_instance::Builder::new()
                .name("coordinator-connection".into())
                .spawn(move || {
                    if let Err(error) = serve_as(
                        far,
                        &tmux_socket,
                        &hub,
                        std::process::id(),
                        &supervision,
                        &stop,
                        true,
                    ) {
                        eprintln!("Coordinator: a channel it opened: {error:#}");
                    }
                })?;
            Ok(near)
        });
        let hub = self.hub.clone();
        crate::worker::fleet::Hooks {
            connect,
            events: Mutex::new(events),
            deliver: Box::new(move |event| hub.lock().unwrap().deliver_event(event)),
        }
    }

    /// A test's sandbox reporter in this process: its connections, served
    /// as the reporter's.
    #[cfg(test)]
    fn reporter_connect(&self) -> Box<dyn Fn() -> std::io::Result<UnixStream> + Send + Sync> {
        let (hub, tmux_socket, supervision, stop) = (
            self.hub.clone(),
            self.tmux_socket.clone(),
            self.supervision.clone(),
            self.stop.clone(),
        );
        Box::new(move || {
            let (near, far) = UnixStream::pair()?;
            let (hub, tmux_socket, supervision, stop) = (
                hub.clone(),
                tmux_socket.clone(),
                supervision.clone(),
                stop.clone(),
            );
            vendetta_instance::Builder::new()
                .name("reporter-connection".into())
                .spawn(move || {
                    let Ok(writer) = far.try_clone() else { return };
                    let peer = Peer {
                        pid: std::process::id(),
                        relayed: None,
                        supervision,
                        reporter: true,
                    };
                    let (writer, reader) = (Arc::new(Mutex::new(writer)), BufReader::new(far));
                    let _ =
                        serve_connection(writer, reader, &tmux_socket, &hub, peer, &stop, false);
                })?;
            Ok(near)
        })
    }

    /// What another person's link needs of this worker: its events, its
    /// prompts and scans, and its tmux server.
    pub(crate) fn peer_context(
        &self,
        tmux_socket: PathBuf,
    ) -> vendetta_people::people::peers::Context {
        let (prompts, scans) = {
            let hub = self.hub.lock().unwrap();
            (hub.prompts.clone(), hub.scans.clone())
        };
        let hub = self.hub.clone();
        let subscribe: vendetta_people::people::peers::Subscribe =
            Arc::new(move |topics: Vec<Topic>| {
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
        vendetta_people::people::peers::Context {
            tmux_socket,
            subscribe,
            publish: Arc::from(self.publisher()),
            prompts,
            scans,
        }
    }

    /// The worker's own actions for desktop-wide keys, listed before any plugin's.
    pub(crate) fn offer_actions(&self, actions: Vec<vendetta_protocol::Action>) {
        let mut hub = self.hub.lock().unwrap();
        hub.actions
            .insert(OWN_ACTIONS, ("vendetta".into(), actions));
        hub.publish(&Event::Actions);
    }

    /// Offer a notification to the HUD and the plugins that read them,
    /// through `notifications`; its id, while any connection subscribes.
    pub(crate) fn notify(&self, notice: rpc_plugins::Notification) -> Option<u64> {
        self.hub.lock().unwrap().notify(notice)
    }

    /// Whether any connection reads notifications, such as the HUD or ntfy.
    pub(crate) fn notifications_wanted(&self) -> bool {
        self.hub.lock().unwrap().notifications_wanted()
    }

    /// Whether any connection follows the activity feed.
    pub(crate) fn activity_wanted(&self) -> bool {
        self.hub.lock().unwrap().activity_wanted()
    }

    /// Adds what an agent did to the activity feed, while a connection follows it.
    pub(crate) fn record_activity(&self, entry: vendetta_protocol::rpc::activity::ActivityEntry) {
        let mut hub = self.hub.lock().unwrap();
        if hub.activity_wanted() {
            let seq = hub.activity.push(entry);
            hub.publish(&Event::Activity { seq });
        }
    }

    /// The alert of notification `id` is due: plugins that deliver alerts
    /// push it now. Gone from the newest [`NOTIFICATIONS`], it is not sent.
    pub(crate) fn push(&self, id: u64, push: rpc_plugins::Push) {
        let mut hub = self.hub.lock().unwrap();
        if let Some(notice) = hub.notifications.iter_mut().find(|notice| notice.id == id) {
            notice.push = Some(push);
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
    /// `vendetta alert` sounds, and a HUD notification.
    pub(crate) fn owner_alert(&self) -> vendetta_projects::projects::reconcile::Alerter {
        let hub = self.hub.clone();
        Arc::new(move |title: &str, text: &str| {
            let now = chrono::Utc::now().timestamp_millis();
            if let Ok(text) = crate::worker::alerts::text(text) {
                let mut locked = hub.lock().unwrap();
                if locked
                    .alerts
                    .add(
                        text.clone(),
                        vendetta_protocol::rpc::alerts::Sound::default(),
                        now,
                        vendetta_protocol::rpc::alerts::Origin {
                            kind: vendetta_protocol::rpc::alerts::OriginKind::Process,
                            name: "vendetta".into(),
                            conversation_key: None,
                        },
                        now,
                    )
                    .is_ok()
                {
                    locked.alerts.fire(now);
                    locked.publish(&Event::Alerts);
                }
                locked.notify(rpc_plugins::Notification {
                    agent: title.to_owned(),
                    event: "error".into(),
                    text,
                    ..rpc_plugins::Notification::default()
                });
            }
        })
    }

    /// Starts `watch_agents` on demand: the reconciler watches only while
    /// a trusted project file declares an agent, and drops it otherwise.
    pub(crate) fn agent_watcher(&self) -> vendetta_projects::projects::reconcile::Watcher {
        let hub = self.hub.clone();
        Arc::new(move || {
            let (sender, receiver) = mpsc::sync_channel(8);
            hub.lock().unwrap().watchers.push(sender);
            receiver
        })
    }

    /// Agent listings as they change, keeping the scan running without plugins.
    /// The worker's newest scan, for in-process readers whose listings may be
    /// a moment old, as subscribed connections' are.
    pub(crate) fn scans(&self) -> vendetta_agents::agents::handle::SharedScan {
        self.hub.lock().unwrap().scans.clone()
    }

    pub(crate) fn watch_agents(&self) -> Receiver<Listing> {
        let (sender, receiver) = mpsc::sync_channel(8);
        self.hub.lock().unwrap().watchers.push(sender);
        receiver
    }

    fn bind(path: PathBuf, tmux_socket: PathBuf, supervision: Supervision) -> Result<Self> {
        let directory = path.parent().context("Control socket has no directory")?;
        vendetta_protocol::private_directory(
            directory,
            "Control socket directory must be a private directory owned by you",
        )?;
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
            vendetta_instance::Builder::new()
                .name("control-events".into())
                .spawn(move || publish_loop(&tmux_socket, &hub, &stop))?
        };
        // Whether sent prompts landed asks their harnesses, which the scan
        // loop never waits on.
        let fates = {
            let (stop, hub) = (stop.clone(), hub.clone());
            vendetta_instance::Builder::new()
                .name("harness-fates".into())
                .spawn(move || fates_loop(&hub, &stop))?
        };
        let acceptor = {
            let (stop, connections, hub) = (stop.clone(), connections.clone(), hub.clone());
            let (tmux_socket, supervision) = (tmux_socket.clone(), supervision.clone());
            vendetta_instance::Builder::new()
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
            tmux_socket,
            supervision,
            hub,
            stop,
            connections,
            threads: vec![publisher, fates, acceptor],
            _lock: lock,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // A connection waiting on the host would hold the stop until its call's time.
        vendetta_people::people::sandboxes::host_calls::close();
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

fn current_uid() -> u32 {
    vendetta_protocol::process::uid()
}

/// The connected peer's pid and uid, as recorded by the kernel.
fn peer(stream: &UnixStream) -> Result<(u32, u32)> {
    vendetta_protocol::process::peer(stream)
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
        if let Ok(thread) = vendetta_instance::Builder::new()
            .name("control-connection".into())
            .spawn(move || {
                // A connection the worker ends on purpose says why in its log;
                // a client that hung up is no news.
                if let Err(error) = serve(stream, &tmux_socket, &hub, pid, &supervision, &stop)
                    && !error.downcast_ref::<std::io::Error>().is_some_and(|error| {
                        matches!(
                            error.kind(),
                            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                        )
                    })
                {
                    eprintln!("Control: closed the connection of pid {pid}: {error:#}");
                }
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

/// An oversized reply is an ordinary error; dropping the connection would
/// make a read the caller can never complete look like a lost mutation.
/// A coordinator's plugin other than its app and ntfy, relayed for its
/// `secret_config` calls alone, as `coordinator-NAME` with no role.
fn serve_coordinator_secrets(
    writer: Writer,
    mut reader: BufReader<UnixStream>,
    name: &str,
    stop: &AtomicBool,
) -> Result<()> {
    while let Some(frame) = vendetta_protocol::read_frame(&mut reader)? {
        let Frame::Request { id, method, params } = frame else {
            continue;
        };
        let result = match method.as_str() {
            "hello" => Ok(serde_json::to_value(Welcome {
                protocol: PROTOCOL,
                tmux_socket: Default::default(),
                build: vendetta_people::people::sharing::build_info(),
            })?),
            vendetta_protocol::secrets::SECRET_CONFIG => {
                let peer = writer.lock().unwrap().try_clone()?;
                let who = vendetta_secrets::Who::Plugin {
                    name: name.to_owned(),
                    approves: false,
                    apps: false,
                };
                while_connected(&peer, stop, |stop| {
                    vendetta_secrets::methods::serve(
                        vendetta_people::secrets::worker(),
                        &method,
                        params,
                        Ok(who),
                        stop,
                    )
                })
            }
            _ => Err(anyhow::anyhow!(
                "{method} is not served to the coordinator's {name}"
            )),
        };
        respond(&writer, id, result)?;
    }
    Ok(())
}

fn respond(writer: &Writer, id: u64, result: Result<Value>) -> Result<()> {
    let frame = Frame::response(id, result, "Control response exceeds the frame limit");
    vendetta_protocol::write_frame(&mut *writer.lock().unwrap(), &frame)
}

fn serve(
    stream: UnixStream,
    tmux_socket: &Path,
    hub: &Arc<Mutex<Hub>>,
    peer_pid: u32,
    supervision: &Supervision,
    stop: &AtomicBool,
) -> Result<()> {
    serve_as(stream, tmux_socket, hub, peer_pid, supervision, stop, false)
}

/// One connection. `coordinator`: the coordinator's link, which relays
/// other workers' owner calls here; it sees this worker's own agents and
/// sandboxes, never what this worker got from the coordinator or its people.
fn serve_as(
    stream: UnixStream,
    tmux_socket: &Path,
    hub: &Arc<Mutex<Hub>>,
    peer_pid: u32,
    supervision: &Supervision,
    stop: &AtomicBool,
    coordinator: bool,
) -> Result<()> {
    let writer: Writer = Arc::new(Mutex::new(stream.try_clone()?));
    let reader = BufReader::new(stream);
    let peer = Peer {
        pid: peer_pid,
        relayed: None,
        supervision: supervision.clone(),
        #[cfg(test)]
        reporter: false,
    };
    serve_connection(writer, reader, tmux_socket, hub, peer, stop, coordinator)
}

/// Who calls on a connection: the kernel's peer, checked against the
/// worker's registrations on every privileged call, or on a coordinator's
/// relayed channel its plugin, served here with that plugin's rights.
#[derive(Clone)]
struct Peer {
    pid: u32,
    relayed: Option<vendetta_plugins::Supervised>,
    supervision: Supervision,
    /// The sandbox's reporter, in this worker's process: only a test runs one here.
    #[cfg(test)]
    reporter: bool,
}

impl Peer {
    fn supervised(&self) -> Option<vendetta_plugins::Supervised> {
        match &self.relayed {
            Some(relayed) => Some(relayed.clone()),
            None => self.supervision.supervised(self.pid),
        }
    }

    fn plugin(&self) -> Option<String> {
        self.supervised().map(|(name, _)| name)
    }

    /// A relayed plugin never serves a harness.
    fn harness_plugin(&self) -> Option<(String, String)> {
        match self.relayed {
            Some(_) => None,
            None => self.supervision.harness_plugin(self.pid),
        }
    }

    /// Refuses `method` unless the peer is a supervised plugin whose
    /// manifest grants it the role `has` reads (docs/plugins.md, "Roles").
    fn role(
        &self,
        method: &str,
        role: &str,
        has: fn(&vendetta_plugins::Manifest) -> bool,
    ) -> Result<()> {
        ensure!(
            self.supervised()
                .is_some_and(|(_, manifest)| has(&manifest)),
            "{method} is only available to the supervised plugin that {role}"
        );
        Ok(())
    }
}

/// How long a connection waits with no request before it lets go of its
/// last scan ([`Control::release_idle`]): past the longest window a read
/// reuses one in, a terminal's kept panes' 30 s.
const IDLE_RELEASE: Duration = Duration::from_secs(60);

/// Whether `stream` has something to read, or has closed, within `wait`.
fn readable_within(stream: &UnixStream, wait: Duration) -> bool {
    use std::os::fd::AsRawFd;
    let mut fd = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let milliseconds = i32::try_from(wait.as_millis()).unwrap_or(i32::MAX);
    // SAFETY: one valid pollfd for an open descriptor, for the call's length.
    let ready = unsafe { libc::poll(&mut fd, 1, milliseconds) };
    // An error or interruption reads at once, as before.
    ready != 0
}

fn serve_connection(
    writer: Writer,
    mut reader: BufReader<UnixStream>,
    tmux_socket: &Path,
    hub: &Arc<Mutex<Hub>>,
    peer: Peer,
    stop: &AtomicBool,
    coordinator: bool,
) -> Result<()> {
    let supervision = &peer.supervision.clone();
    let Some(Frame::Request { id, method, params }) = vendetta_protocol::read_frame(&mut reader)?
    else {
        bail!("Control connection must start with a request");
    };
    if method != "hello" {
        return respond(&writer, id, Err(anyhow::anyhow!("hello must come first")));
    }
    // A coordinator's relay hello also carries the references its
    // `coordinator.toml` names (docs/protocol.md, "Coordinator").
    let mut params = params;
    let references = params
        .as_object_mut()
        .filter(|_| coordinator)
        .and_then(|fields| fields.remove("references"))
        .map(serde_json::from_value::<Vec<vendetta_protocol::secrets::ConfigReference>>)
        .transpose()
        .context("references is a list of config references")?;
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
            build: vendetta_people::people::sharing::build_info(),
        })?),
    )?;
    // The coordinator's own plugin, relayed: its connection follows on this
    // channel, hello first, served here as `coordinator-NAME` with its rights.
    if coordinator && let Some(plugin) = hello.plugin.strip_prefix("relay:") {
        if let Some(references) = references {
            vendetta_people::secrets::worker().set_coordinator_references(references);
        }
        let name = crate::worker::relay::name(plugin);
        // Any other plugin of the coordinator's reads its `{ secret }` values here alone.
        let Some(manifest) = vendetta_base::link::wire::relayed(plugin) else {
            return serve_coordinator_secrets(writer, reader, &name, stop);
        };
        let relayed = Peer {
            pid: std::process::id(),
            relayed: Some((name.clone(), manifest)),
            supervision: supervision.clone(),
            #[cfg(test)]
            reporter: false,
        };
        let served = serve_connection(writer, reader, tmux_socket, hub, relayed, stop, false);
        supervision.forget_health(&name);
        return served;
    }
    // The kernel-recorded peer is checked on every privileged call, against the
    // worker's own registrations.
    // Inside a sandbox, the host's link acts for the owner, whose own rights
    // the host checked before forwarding.
    #[cfg(test)]
    let in_process = peer.reporter;
    #[cfg(not(test))]
    let in_process = false;
    let reporter = in_process
        || (peer.relayed.is_none()
            && vendetta_people::people::sandboxes::report::is_reporter(peer.pid));
    let (prompts, scans) = {
        let hub = hub.lock().unwrap();
        (hub.prompts.clone(), hub.scans.clone())
    };
    let mut control = Control::new(vendetta_agents::terminals::terminal::open(Some(
        tmux_socket.to_path_buf(),
    ))?)
    .supervised({
        let peer = peer.clone();
        move || reporter || peer.plugin().is_some()
    })
    .relays_owner({
        let peer = peer.clone();
        move || {
            reporter
                || peer
                    .supervised()
                    .is_some_and(|(_, manifest)| manifest.approves_secrets)
        }
    })
    .owner(if reporter || coordinator {
        vendetta_agents::agents::owner::Owner::Always
    } else {
        vendetta_agents::agents::owner::Owner::Gate(Arc::new(
            vendetta_agents::agents::owner::Gate::new(peer.pid),
        ))
    })
    .peer(peer.pid)
    .sandbox_link(reporter)
    .coordinator_link(coordinator)
    .prompts(prompts)
    .sharing_scans(scans);
    // The supervised plugin calling `method`, refused to any other caller.
    let supervised = |method: &str| {
        peer.plugin()
            .with_context(|| format!("{method} is only available to supervised plugins"))
    };
    // A supervised plugin publishing UI, never in the worker's own name.
    let ui_plugin = |method: &str| {
        let plugin = supervised(method)?;
        ensure!(
            plugin != vendetta_plugins::ui::WORKER,
            "{method}: the name {plugin} is the worker's own"
        );
        Ok::<_, anyhow::Error>(plugin)
    };
    let mut subscription: Option<(u64, JoinHandle<()>)> = None;
    let connection = CONNECTIONS.fetch_add(1, Ordering::Relaxed);
    let mut proxy_reported = false;
    let mut git_reported = false;
    let mut shares_reported = false;
    let mut tools_reported = false;
    let mut declared_providers = false;
    let mut published_ui = false;
    let mut declared_services = false;
    let mut declared_harness = false;
    let mut tailnet_reported = false;
    let mut exposed_public = false;
    let mut annotated = false;
    let result = (|| -> Result<()> {
        loop {
            // Idle past every window that reuses the last scan, the
            // connection lets go of it until its next request.
            if reader.buffer().is_empty() && !readable_within(reader.get_ref(), IDLE_RELEASE) {
                control.release_idle();
            }
            let Some(frame) = vendetta_protocol::read_frame(&mut reader)? else {
                break;
            };
            let Frame::Request { id, method, params } = frame else {
                bail!("Control clients may only send requests");
            };
            // The coordinator's proxies ask what this worker's own would,
            // answered as theirs (docs/dev/coordinator-proxies.md).
            let (method, params, as_proxy) = if method == "proxy_call" {
                match crate::worker::proxies::proxy_call(coordinator, params) {
                    Ok((method, params, plugin)) => (method, params, Some(plugin)),
                    Err(error) => {
                        respond(&writer, id, Err(error))?;
                        continue;
                    }
                }
            } else {
                (method, params, None)
            };
            // A state-changing command under a request ID asked before is
            // answered with its first result, and runs nothing.
            let mut params = params;
            let ticket = match crate::control::requests::begin(&method, &mut params) {
                Ok(None) => None,
                Ok(Some(crate::control::requests::Begin::Run(ticket))) => Some(ticket),
                Ok(Some(crate::control::requests::Begin::Answer(answer))) => {
                    respond(&writer, id, answer)?;
                    continue;
                }
                Err(error) => {
                    respond(&writer, id, Err(error))?;
                    continue;
                }
            };
            let result = match method.as_str() {
                "hello" => Err(anyhow::anyhow!("hello was already sent")),
                "subscribe" if subscription.is_none() => {
                    let subscribe: Subscribe = serde_json::from_value(params)?;
                    if subscribe.topics.contains(&Topic::AgentLifecycle) && peer.plugin().is_none()
                    {
                        Err(anyhow::anyhow!(
                            "agent_lifecycle is only for supervised plugins"
                        ))
                    } else {
                        subscription = Some(subscribe_events(hub, &writer, subscribe)?);
                        done()
                    }
                }
                "subscribe" => Err(anyhow::anyhow!("Already subscribed")),
                // Inside a sandbox, an agent's secret call: its host decides.
                method if vendetta_people::people::sandboxes::secrets::forwards(method) => {
                    (|| -> Result<Value> {
                        let caller = control.call("caller_identity", json!({}))?;
                        vendetta_people::people::sandboxes::secrets::forward(
                            method,
                            params,
                            &caller,
                            |call| hub.lock().unwrap().publish(&Event::HostCall { call }),
                        )
                    })()
                }
                // A subscriber's read is of the watcher's newest scan while it
                // is current: a listing right after an `agents` event is of the
                // scan that published it, and a launch or stop through the
                // worker, or a changed status record as the watcher publishes
                // its event, makes it stale. A connection that hears no events,
                // such as a command run right after an agent reported, reads
                // afresh. A supervised plugin hears events on a connection of
                // its own, so its listings of history and idle status, asked
                // after an event, read that scan too; its other calls scan as
                // their own guards need. The coordinator's link relays other
                // workers' owner reads of this one's agents, as an app's own
                // connection would ask them after an event, each with the
                // listing that names the agent for it: on a scan up to a
                // second old, whatever but a launch changed since.
                method
                    if crate::control::methods::reads_recent_scan(method)
                        && (subscription.is_some()
                            || coordinator
                            || (peer.plugin().is_some()
                                && matches!(method, "list_history" | "idle_agent_status"))) =>
                {
                    control.read(|control| control.call(method, params))
                }
                "send_image" => send_image(&mut control, params),
                "report_health" => report_health(peer.plugin(), supervision, params),
                "report_dictation" => report_dictation(hub, peer.plugin(), connection, params),
                "dictation_state" => dictation_state(hub, params),
                "set_actions" => set_actions(hub, peer.plugin(), connection, params),
                "hold_alerts" => hold_alerts(hub, peer.plugin(), connection, params),
                "report_shown" => report_shown(hub, peer.plugin(), params),
                "actions" => actions(hub, params),
                "set_harness" => (|| -> Result<Value> {
                    let (plugin, start) = peer.harness_plugin().context(
                        "set_harness is only available to the supervised plugin that serves a harness",
                    )?;
                    vendetta_agents::agents::harness_plugins::bounded(&params["declaration"])?;
                    let args: rpc_plugins::SetHarness =
                        arguments(params).context("Invalid declaration")?;
                    vendetta_agents::agents::harness_plugins::set(
                        &plugin,
                        peer.pid,
                        &start,
                        connection,
                        args.declaration,
                    )?;
                    declared_harness = true;
                    // An accepted declaration is the harness plugin's health.
                    supervision.report(&plugin, "running")?;
                    done()
                })(),
                "set_providers" => (|| -> Result<Value> {
                    let plugin = supervised("set_providers")?;
                    let args: rpc_plugins::SetProviders = arguments(params)?;
                    vendetta_people::people::connections::set(
                        connection,
                        &plugin,
                        &serde_json::to_value(args.providers)?,
                    )?;
                    declared_providers = true;
                    vendetta_people::people::connections::plumb(
                        &vendetta_protocol::state_directory(),
                        &vendetta_people::people::connections::sandboxes(),
                    );
                    done()
                })(),
                "ui_set_contributions" => (|| -> Result<Value> {
                    let plugin = ui_plugin("ui_set_contributions")?;
                    let args: vendetta_protocol::rpc::ui::UiSetContributions =
                        serde_json::from_value(params)?;
                    published_ui = true;
                    if vendetta_plugins::ui::set_contributions(
                        connection,
                        &plugin,
                        &serde_json::to_value(&args.contributions)?,
                        &serde_json::to_value(&args.on_demand)?,
                        &serde_json::to_value(&args.fresh)?,
                    )? {
                        hub.lock().unwrap().publish(&Event::Ui { plugin });
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "ui_set_page" => (|| -> Result<Value> {
                    let plugin = ui_plugin("ui_set_page")?;
                    let args: vendetta_protocol::rpc::ui::UiSetPage =
                        serde_json::from_value(params)?;
                    published_ui = true;
                    if vendetta_plugins::ui::set_page(
                        connection,
                        &plugin,
                        &serde_json::to_value(&args)?,
                    )? {
                        hub.lock().unwrap().publish(&Event::Ui { plugin });
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "ui_remove_page" => (|| -> Result<Value> {
                    let plugin = ui_plugin("ui_remove_page")?;
                    let args: vendetta_protocol::rpc::ui::UiRemovePage =
                        serde_json::from_value(params)?;
                    if vendetta_plugins::ui::remove_page(connection, &plugin, &args.page) {
                        hub.lock().unwrap().publish(&Event::Ui { plugin });
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "ui_page_keys" => (|| -> Result<Value> {
                    ui_plugin("ui_page_keys")?;
                    let args: vendetta_protocol::rpc::ui::UiPageKeys =
                        serde_json::from_value(params)?;
                    if crate::plugins::page_letters::set_taken(args.taken.into_iter().collect())? {
                        hub.lock().unwrap().publish(&Event::Ui {
                            plugin: vendetta_plugins::ui::WORKER.to_owned(),
                        });
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "ui_contributions" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::UiContributions =
                        serde_json::from_value(params)?;
                    let mut list = vendetta_plugins::ui::contributions();
                    crate::plugins::page_letters::give(&mut list);
                    Ok(serde_json::to_value(list)?)
                })(),
                // A refusal answers the call; the connection keeps serving.
                "ui_page" => (|| -> Result<Value> {
                    let args: vendetta_protocol::rpc::ui::UiPage = serde_json::from_value(params)?;
                    let (plugin, page) = (args.plugin.as_str(), args.page.as_str());
                    // The Secrets page: whom `secret_audit` serves alone.
                    if plugin == vendetta_plugins::ui::WORKER
                        && page == vendetta_secrets::page::PAGE
                    {
                        let who = secrets_caller(&mut control, &peer, reporter)
                            .map_err(|why| anyhow::anyhow!("owner_only: {why}"))?;
                        vendetta_secrets::page::may_read(vendetta_people::secrets::worker(), &who)?;
                    }
                    // The MCP gateway's: the owner's, built now.
                    if plugin == vendetta_plugins::ui::WORKER && crate::tools::page::ours(page) {
                        vendetta_people::people::admin::require_admin("ui_page")?;
                        control.require_owner("ui_page")?;
                        crate::tools::page::opened(page);
                        if crate::worker::own_ui::republish()? {
                            hub.lock().unwrap().publish(&Event::Ui {
                                plugin: vendetta_plugins::ui::WORKER.to_owned(),
                            });
                        }
                    }
                    // Plugins: the owner's, its index read again once old.
                    if plugin == vendetta_plugins::ui::WORKER
                        && page == crate::plugins::install::page::PAGE
                    {
                        vendetta_people::people::admin::require_admin("ui_page")?;
                        control.require_owner("ui_page")?;
                        crate::plugins::install::page::opened();
                    }
                    // Workflows: the owner's, its index read again once old.
                    if plugin == vendetta_plugins::ui::WORKER
                        && page == vendetta_projects::workflows::page::PAGE
                    {
                        vendetta_people::people::admin::require_admin("ui_page")?;
                        control.require_owner("ui_page")?;
                        vendetta_projects::workflows::page::opened();
                    }
                    // A page built again on each whole read: ask, and wait for
                    // the plugin to set it once more.
                    if args.since.is_none()
                        && let Some(sets) = vendetta_plugins::ui::fresh(plugin, page)
                    {
                        want_page(hub, plugin, page, || {
                            vendetta_plugins::ui::fresh(plugin, page).is_some_and(|now| now == sets)
                        });
                    }
                    // A page its plugin builds on request: ask, and wait for it.
                    if vendetta_plugins::ui::wanted(plugin, page) {
                        want_page(hub, plugin, page, || {
                            vendetta_plugins::ui::wanted(plugin, page)
                        });
                    }
                    Ok(serde_json::to_value(vendetta_plugins::ui::read_page(
                        plugin, page, args.since,
                    )?)?)
                })(),
                // Any caller of this user's, agents included: the apps act
                // through the plugin serving them, which checks the device's context.
                "ui_call" => (|| -> Result<Value> {
                    let asked: vendetta_protocol::rpc::ui::UiCall = serde_json::from_value(params)?;
                    let params = serde_json::to_value(&asked)?;
                    let caller = control.call("caller_identity", json!({}))?;
                    // The worker's own nodes: it answers them itself.
                    if asked.plugin == vendetta_plugins::ui::WORKER {
                        // The MCP gateway's pages are the owner's alone: refused
                        // before anything of the page is looked up.
                        if asked.page.as_deref().is_some_and(crate::tools::page::ours) {
                            vendetta_people::people::admin::require_admin("ui_call")?;
                            control.require_owner("ui_call")?;
                        }
                        let (page, action, args) = vendetta_plugins::ui::worker_action(&params)?;
                        // The coordinator's own app changes the shared layer: a
                        // flip goes back for its coordinator to apply, never here.
                        if peer.plugin().as_deref()
                            == Some(vendetta_base::settings::edit::COORDINATOR_APP)
                            && let Some(answer) = vendetta_base::settings::edit::for_coordinator(
                                &page, &action, &args,
                            )
                        {
                            vendetta_people::people::admin::require_admin("ui_call")?;
                            control.require_owner_decision("ui_call")?;
                            return Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Passed(
                                answer?,
                            ))?);
                        }
                        let answer = if page == vendetta_secrets::page::PAGE
                            && [
                                vendetta_base::settings::edit::OVERRIDE_HERE,
                                vendetta_base::settings::edit::RESET_TO_SHARED,
                            ]
                            .contains(&action.as_str())
                        {
                            // Override here and Reset to shared on a chat
                            // plugin's `secret_approvals`: the owner's.
                            vendetta_people::people::admin::require_admin("ui_call")?;
                            control.require_owner_decision("ui_call")?;
                            let done = vendetta_base::settings::edit::act(
                                &action,
                                &args,
                                &vendetta_people::secrets::config_path(),
                            )
                            .unwrap_or_else(|| anyhow::bail!("ui_unknown: no action {action}"))?;
                            vendetta_secrets::page::refresh(vendetta_people::secrets::worker());
                            done
                        } else if page == vendetta_secrets::page::PAGE {
                            // As the caller the secret_* methods find, never the worker.
                            let who = secrets_caller(&mut control, &peer, reporter)
                                .map_err(|why| anyhow::anyhow!("owner_only: {why}"))?;
                            let secrets = vendetta_people::secrets::worker();
                            let status = vendetta_secrets::page::cached_status();
                            let answer = vendetta_secrets::page::act(
                                secrets,
                                &who,
                                &action,
                                &args,
                                status.as_ref(),
                            )?;
                            vendetta_secrets::page::refresh(secrets);
                            answer
                        } else if crate::tools::page::ours(&page) {
                            let fields = asked
                                .context
                                .as_ref()
                                .and_then(|context| context.get("fields"))
                                .cloned()
                                .unwrap_or_default();
                            crate::tools::page::act(&mut control, &action, &args, &fields)?
                        } else if page == crate::plugins::install::page::PAGE {
                            // What runs as the owner: their terminal, or a plugin
                            // relaying their decisions (the apps, Telegram, Discord).
                            vendetta_people::people::admin::require_admin("ui_call")?;
                            control.require_owner_decision("ui_call")?;
                            let fields = &params["context"]["fields"];
                            crate::plugins::install::page::act(&action, &args, fields)?
                        } else if page == vendetta_projects::workflows::page::PAGE {
                            // The owner's, as the workflow_* methods are.
                            vendetta_people::people::admin::require_admin("ui_call")?;
                            control.require_owner_decision("ui_call")?;
                            let fields = &params["context"]["fields"];
                            vendetta_projects::workflows::page::act(&action, &args, fields)?
                        } else if page == vendetta_people::claude_login::PAGE {
                            // Override here and Reset to shared on `[claude] login`.
                            vendetta_people::people::admin::require_admin("ui_call")?;
                            control.require_owner_decision("ui_call")?;
                            vendetta_base::settings::edit::act(
                                &action,
                                &args,
                                &vendetta_people::secrets::config_path(),
                            )
                            .unwrap_or_else(|| anyhow::bail!("ui_unknown: no action {action}"))?
                        } else {
                            anyhow::bail!("ui_unknown: no page {page}");
                        };
                        if crate::worker::own_ui::republish()? {
                            hub.lock().unwrap().publish(&Event::Ui {
                                plugin: vendetta_plugins::ui::WORKER.to_owned(),
                            });
                        }
                        return Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Passed(
                            answer,
                        ))?);
                    }
                    let (call, plugin, answer, time) =
                        vendetta_plugins::ui::begin(&params, caller)?;
                    hub.lock().unwrap().publish(&Event::UiCall { call, plugin });
                    let answer = vendetta_plugins::ui::wait(call, &answer, time)?;
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Passed(
                        answer,
                    ))?)
                })(),
                // A supervised plugin prompts an agent in its own name: the
                // chat shows the prompt as its, never as the owner's.
                "plugin_prompt" => (|| -> Result<Value> {
                    let plugin = supervised("plugin_prompt")?;
                    let args: rpc_plugins::PluginPrompt = arguments(params)?;
                    let label = match args.label.as_deref() {
                        Some(label) => {
                            let label = label.trim();
                            ensure!(
                                !label.is_empty()
                                    && label.chars().count() <= 40
                                    && !label.chars().any(char::is_control),
                                "plugin_prompt's label is 1 to 40 characters, one line"
                            );
                            label.to_owned()
                        }
                        None => plugin,
                    };
                    control.send_as_plugin(&args.id, &args.text, &label, args.require_idle)
                })(),
                // Any caller of this user's, agents included: a plugin's own
                // command, with who asks as the socket's peer shows it.
                "plugin_call" => (|| -> Result<Value> {
                    let args: rpc_plugins::PluginCall = arguments(params)?;
                    let caller = control.call("caller_identity", json!({}))?;
                    // Inside a sandbox, a plugin that runs on the host: its host answers.
                    if vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV)
                        .is_some()
                        && !vendetta_plugins::ui::runs(&args.plugin)
                    {
                        let payload = json!({"plugin": args.plugin, "action": args.action,
                            "args": args.args, "caller": vendetta_people::people::sandboxes::inside::with_place(caller)});
                        ensure!(
                            payload.to_string().len() <= 80 * 1024,
                            "plugin_call args: at most 64 KiB"
                        );
                        let (call, answer) =
                            vendetta_people::people::sandboxes::host_calls::begin(payload)?;
                        hub.lock().unwrap().publish(&Event::HostCall { call });
                        return vendetta_people::people::sandboxes::host_calls::wait(call, &answer);
                    }
                    let (call, plugin, answer) =
                        vendetta_plugins::ui::begin_command(&serde_json::to_value(&args)?, caller)?;
                    hub.lock().unwrap().publish(&Event::UiCall { call, plugin });
                    vendetta_plugins::ui::wait(call, &answer, vendetta_plugins::ui::COMMAND_TIME)
                })(),
                // In a sandbox, its host's link calls the services that take it.
                vendetta_people::people::remote_services::METHOD => (|| -> Result<Value> {
                    ensure!(reporter, "{method} is only for this sandbox's host");
                    let peer = writer.lock().unwrap().try_clone()?;
                    while_connected(&peer, stop, |stop| {
                        vendetta_people::people::remote_services::serve(
                            vendetta_protocol::Remote::Host,
                            params,
                            stop,
                        )
                        .map(vendetta_protocol::rpc::ui::Passed)
                        .and_then(|answer| Ok(serde_json::to_value(answer)?))
                    })
                })(),
                // In a sandbox, its host's link reads and answers plugin commands.
                "host_take" | "host_reply" | "host_calls" => (|| -> Result<Value> {
                    ensure!(reporter, "{method} is only for this sandbox's host");
                    if method == "host_calls" {
                        let _: vendetta_protocol::rpc::ui::HostCalls =
                            serde_json::from_value(params)?;
                        return Ok(serde_json::to_value(
                            vendetta_protocol::rpc::ui::HostCallList {
                                calls: vendetta_people::people::sandboxes::host_calls::untaken(),
                            },
                        )?);
                    }
                    if method == "host_take" {
                        let args: vendetta_protocol::rpc::ui::HostTake =
                            serde_json::from_value(params)?;
                        let taken =
                            vendetta_people::people::sandboxes::host_calls::take(args.call)?;
                        let taken: vendetta_protocol::rpc::ui::HostCall =
                            serde_json::from_value(taken)?;
                        return Ok(serde_json::to_value(taken)?);
                    }
                    let args: vendetta_protocol::rpc::ui::HostReply =
                        serde_json::from_value(params)?;
                    let result = replied(args.result, args.error);
                    vendetta_people::people::sandboxes::host_calls::reply(args.call, result)?;
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "ui_take" => (|| -> Result<Value> {
                    supervised("ui_take")?;
                    let args: vendetta_protocol::rpc::ui::UiTake = serde_json::from_value(params)?;
                    let taken = vendetta_plugins::ui::take(connection, args.call)?;
                    let taken: vendetta_protocol::rpc::ui::Taken = serde_json::from_value(taken)?;
                    Ok(serde_json::to_value(taken)?)
                })(),
                "ui_reply" => (|| -> Result<Value> {
                    supervised("ui_reply")?;
                    let args: vendetta_protocol::rpc::ui::UiReply = serde_json::from_value(params)?;
                    let result = replied(args.result, args.error);
                    vendetta_plugins::ui::reply(connection, args.call, result)?;
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "provider_inherits" => (|| -> Result<Value> {
                    let _: rpc_plugins::ProviderInherits = arguments(params)?;
                    answer(vendetta_people::people::connections::inherits())
                })(),
                "set_services" => (|| -> Result<Value> {
                    let plugin = supervised("set_services")?;
                    let args: rpc_plugins::SetServices = arguments(params)?;
                    // The coordinator's plugin serves the coordinator, never this
                    // worker's plugins: only which of its chats are bound to a
                    // conversation, under its own name, so a deletion here
                    // deletes its chats too (docs/dev/coordinator-apps.md, "Relay").
                    if plugin.starts_with("coordinator-")
                        && !args.services.iter().all(|service| {
                            service.name == plugin
                                && service.events.is_empty()
                                && service.methods.iter().all(|method| {
                                    method.name == vendetta_protocol::services::BOUND_TOPICS
                                })
                        })
                    {
                        return done();
                    }
                    vendetta_plugins::services::set(connection, &plugin, &args.services)?;
                    declared_services = true;
                    hub.lock().unwrap().publish(&Event::Services);
                    done()
                })(),
                "services" => (|| -> Result<Value> {
                    let _: rpc_plugins::ListServices = arguments(params)?;
                    answer(vendetta_plugins::services::listing())
                })(),
                vendetta_protocol::secrets::SECRET_CALLER => (|| -> Result<Value> {
                    let agent = (!reporter && secrets_plugin(&peer).is_none())
                        .then(|| control.calling_agent())
                        .flatten()
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "owner_only: secret_caller is for agents of this worker"
                            )
                        })?;
                    let process_key = agent["process_key"].as_str().unwrap_or_default();
                    vendetta_secrets::methods::serve_caller(
                        vendetta_people::secrets::worker(),
                        &params,
                        process_key,
                    )
                })(),
                vendetta_protocol::secrets::SECRET_FILL => (|| -> Result<Value> {
                    let secrets = vendetta_people::secrets::worker();
                    let filler = !reporter
                        && secrets_plugin(&peer).is_none()
                        && control.not_agent_check().is_ok()
                        && filler_process(secrets, peer.pid);
                    if !filler {
                        anyhow::bail!(
                            "owner_only: secret_fill is for the systemd units (macOS: launchd jobs) [secrets] fillers names, run by no agent"
                        );
                    }
                    let args = vendetta_secrets::methods::fill_args(params)?;
                    let agent = secrets
                        .caller_process(&args.caller)
                        .and_then(|key| caller_agent(&mut control, &key))
                        .map(|(_, agent)| agent)
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "secrets_denied: the caller token names no running agent of this worker"
                            )
                        })?;
                    let peer = writer.lock().unwrap().try_clone()?;
                    while_connected(&peer, stop, |stop| {
                        vendetta_secrets::methods::serve_fill(secrets, &agent, args, stop)
                    })
                })(),
                method if vendetta_secrets::methods::serves(method) => {
                    let who = secrets_caller(&mut control, &peer, reporter);
                    let peer = writer.lock().unwrap().try_clone()?;
                    while_connected(&peer, stop, |stop| {
                        vendetta_secrets::methods::serve(
                            vendetta_people::secrets::worker(),
                            method,
                            params,
                            who,
                            stop,
                        )
                    })
                }
                // Whoever the method names: checked here, from the kernel's peer.
                "service_call" => (|| -> Result<Value> {
                    if let Some(at) = params.get("at").filter(|at| !at.is_null()) {
                        serde_json::from_value::<vendetta_protocol::At>(at.clone()).context(
                            "at is {sandbox: NAME}, {sandboxes: \"all\"}, or {person: NAME}",
                        )?;
                    }
                    let args: rpc_plugins::CallService = arguments(params)?;
                    let (service, method) = (args.service.as_str(), args.method.as_str());
                    let deadline = args.deadline_ms.map(Duration::from_millis);
                    // Another worker's copy: a sandbox's, every sandbox's, or a person's.
                    if let Some(at) = &args.at {
                        control.owner_check().map_err(|why| {
                            anyhow::anyhow!(
                                "service_refused: only supervised plugins and the owner call another worker's services: {why}"
                            )
                        })?;
                        return vendetta_people::people::remote_services::call(
                            at,
                            service,
                            method,
                            args.args.clone(),
                            deadline,
                        );
                    }
                    // A person's plugins may use the admin's copy.
                    if let Some(plugin) = peer.plugin()
                        && let Some(route) =
                            vendetta_people::people::shared_services::route(service, method)
                    {
                        let publish = |event: &Event| hub.lock().unwrap().publish(event);
                        let peer = writer.lock().unwrap().try_clone()?;
                        let caller = vendetta_protocol::Caller {
                            kind: vendetta_protocol::CallerKind::Plugin,
                            plugin: Some(plugin),
                            on_behalf: None,
                        };
                        return while_connected(&peer, stop, |stop| {
                            vendetta_people::people::shared_services::call(
                                route,
                                service,
                                method,
                                args.args.clone(),
                                deadline,
                                stop,
                                |args, stop| {
                                    vendetta_plugins::services::call(
                                        &publish, service, method, args, caller, deadline, stop,
                                    )
                                },
                            )
                        });
                    }
                    let allowed =
                        vendetta_plugins::services::callers(service, method).map_err(|error| {
                            let config = vendetta_base::config::load_current().ok();
                            starting(service, error, config.as_ref().map(|c| &c.plugins))
                        })?;
                    let plugin = as_proxy.map(str::to_owned).or_else(|| peer.plugin());
                    let caller = service_caller(&mut control, plugin, &allowed).map_err(|why| {
                        anyhow::anyhow!(
                            "service_refused: {service} {method} is not for this caller{why}"
                        )
                    })?;
                    let publish = |event: &Event| hub.lock().unwrap().publish(event);
                    let peer = writer.lock().unwrap().try_clone()?;
                    while_connected(&peer, stop, |stop| {
                        vendetta_plugins::services::call(
                            &publish,
                            service,
                            method,
                            args.args.clone(),
                            caller,
                            deadline,
                            stop,
                        )
                    })
                })(),
                "service_take" => (|| -> Result<Value> {
                    supervised("service_take")?;
                    let args: rpc_plugins::TakeServiceCall = arguments(params)?;
                    answer(vendetta_plugins::services::take(connection, args.call)?)
                })(),
                "service_reply" => (|| -> Result<Value> {
                    supervised("service_reply")?;
                    let args: rpc_plugins::ReplyServiceCall = arguments(params)?;
                    let result = match args.error {
                        Some(error) => Err(error.chars().take(400).collect()),
                        None => Ok(args.result),
                    };
                    vendetta_plugins::services::reply(connection, args.call, result)?;
                    done()
                })(),
                // A change in what a plugin's service serves, for the events
                // its declaration names.
                "raise_event" => (|| -> Result<Value> {
                    supervised("raise_event")?;
                    let args: rpc_plugins::RaiseEvent = arguments(params)?;
                    let kind = args.kind.as_str();
                    ensure!(
                        vendetta_plugins::services::raises(connection, kind),
                        "raise_event: no service of this plugin's raises {kind:?}"
                    );
                    let event = match kind {
                        "tasks" => Event::Tasks,
                        _ => bail!("raise_event: {kind:?} is not a plugin's to raise"),
                    };
                    hub.lock().unwrap().publish(&event);
                    done()
                })(),
                // A plugin's own schedules, by its name as the id's prefix.
                "schedule_upsert" | "schedule_remove" => (|| -> Result<Value> {
                    let plugin = supervised(&method)?;
                    if method == "schedule_upsert" {
                        let args: rpc_plugins::UpsertSchedule = arguments(params)?;
                        answer(vendetta_scheduler::plugin_upsert(
                            &vendetta_projects::scheduling::Worker,
                            &plugin,
                            args.schedule,
                        )?)
                    } else {
                        let args: rpc_plugins::RemoveSchedule = arguments(params)?;
                        answer(rpc_plugins::Removed {
                            removed: vendetta_scheduler::plugin_remove(
                                &vendetta_projects::scheduling::Worker,
                                &plugin,
                                &args.id,
                            )?,
                        })
                    }
                })(),
                // A leased plugin asks before a write its lease guards.
                "lease_fence" => (|| -> Result<Value> {
                    let plugin = supervised("lease_fence")?;
                    let _: vendetta_protocol::rpc::ui::LeaseFence = serde_json::from_value(params)?;
                    let job = vendetta_base::config::load_current()
                        .ok()
                        .and_then(|config| {
                            config
                                .plugins
                                .get(&plugin)
                                .and_then(|p| p.lease_job(&plugin))
                        });
                    if let Some(job) = job {
                        crate::worker::leases::fence(&job)?;
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "provider_targets" => (|| -> Result<Value> {
                    supervised("provider_targets")?;
                    let args: rpc_plugins::ProviderTargets = arguments(params)?;
                    let provider = args.provider.as_str();
                    ensure!(
                        vendetta_people::people::connections::git_hosts()
                            .iter()
                            .any(|(id, _)| id == provider),
                        "provider_targets: {provider} serves no git host"
                    );
                    answer(vendetta_people::people::connections::targets(
                        provider,
                        &vendetta_protocol::state_directory(),
                        &vendetta_people::people::connections::sandboxes(),
                    ))
                })(),
                // The Claude login synced through the coordinator (#39): the proxy's only.
                "claude_sync" => (|| -> Result<Value> {
                    proxy_role(&peer, as_proxy, "claude_sync")?;
                    let args = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        crate::worker::credentials::claude_sync(&args)?,
                    )?)
                })(),
                "claude_push" => (|| -> Result<Value> {
                    proxy_role(&peer, as_proxy, "claude_push")?;
                    let args = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        crate::worker::credentials::claude_push(&args)?,
                    )?)
                })(),
                "proxy_targets" => (|| -> Result<Value> {
                    proxy_role(&peer, as_proxy, "proxy_targets")?;
                    let _: vendetta_protocol::rpc::ui::ProxyTargets =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_people::claude_proxy::targets_value(if as_proxy.is_some() {
                            vendetta_base::logins::Login::Coordinator
                        } else {
                            vendetta_base::logins::Login::Own
                        })?,
                    )?)
                })(),
                "proxy_report" => (|| -> Result<Value> {
                    proxy_role(&peer, as_proxy, "proxy_report")?;
                    let args: vendetta_protocol::rpc::ui::ProxyReport =
                        serde_json::from_value(params)
                            .context("proxy_report takes {source, targets}")?;
                    if !crate::worker::proxies::counts(
                        as_proxy,
                        vendetta_base::proxies::CLAUDE_PLUGIN,
                    ) {
                        return Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?);
                    }
                    vendetta_people::claude_proxy::report(&args, as_proxy.is_some())?;
                    proxy_reported = as_proxy.is_none();
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                // Names, descriptions, and states of the admin's skills and
                // MCP servers; never a definition.
                "tools_targets" => (|| -> Result<Value> {
                    tools_role(&peer, "tools_targets")?;
                    let _: vendetta_protocol::rpc::ui::ToolsTargets =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(crate::tools::targets_value()?)?)
                })(),
                // A gateway session's caller: only a live agent of that
                // very target, so a sandbox can't name another's agent.
                "tools_caller" => (|| -> Result<Value> {
                    tools_role(&peer, "tools_caller")?;
                    let args: vendetta_protocol::rpc::ui::ToolsCaller =
                        serde_json::from_value(params)
                            .context("tools_caller takes {target, token}")?;
                    let named = vendetta_people::secrets::worker()
                        .caller_process(&args.token)
                        .and_then(|key| caller_agent(&mut control, &key))
                        .is_some_and(|(place, _)| place == args.target);
                    anyhow::ensure!(
                        named,
                        "secrets_denied: the caller token names no running agent of {}",
                        args.target
                    );
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "tools_report" => (|| -> Result<Value> {
                    tools_role(&peer, "tools_report")?;
                    let args: vendetta_protocol::rpc::ui::ToolsReport =
                        serde_json::from_value(params).context("tools_report takes {targets}")?;
                    let in_use = crate::tools::in_use_all();
                    let changed = crate::tools::report(&args)?;
                    tools_reported = true;
                    if changed && crate::tools::in_use_all() != in_use {
                        hub.lock().unwrap().publish(&Event::Sharing);
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                // Names, states, and counts only; never a definition.
                "tools_status" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::ToolsStatus =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(crate::tools::status())?)
                })(),
                // Another worker's picker asks whether this one offers its gateway.
                "tools_offered" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::ToolsOffered =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Offered {
                        offered: crate::tools::offered(),
                    })?)
                })(),
                "share_items_report" => (|| -> Result<Value> {
                    tools_role(&peer, "share_items_report")?;
                    let args: vendetta_protocol::rpc::ui::ShareItemsReport =
                        serde_json::from_value(params)
                            .context("share_items_report takes {skills, mcp, fleet?}")?;
                    let changed = vendetta_people::people::sharing::reported::report(
                        serde_json::to_value(&args)?,
                    )?;
                    shares_reported = true;
                    if changed {
                        let mut hub = hub.lock().unwrap();
                        hub.publish(&Event::People);
                        hub.publish(&Event::ProxyTargets);
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                // Names, states, and counts only; never a token.
                "claude_login" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::ClaudeLogin =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_people::claude_proxy::status_answer(),
                    )?)
                })(),
                "git_targets" => (|| -> Result<Value> {
                    git_proxy_role(&peer, as_proxy, "git_targets")?;
                    let _: vendetta_protocol::rpc::ui::GitTargets = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_people::git_proxy::targets_value()?,
                    )?)
                })(),
                "git_report" => (|| -> Result<Value> {
                    git_proxy_role(&peer, as_proxy, "git_report")?;
                    let args: vendetta_protocol::rpc::ui::GitReport =
                        serde_json::from_value(params)
                            .context("git_report takes {source, targets}")?;
                    if !crate::worker::proxies::counts(as_proxy, vendetta_base::proxies::GIT_PLUGIN)
                    {
                        return Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?);
                    }
                    vendetta_people::git_proxy::report(&args)?;
                    git_reported = as_proxy.is_none();
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "picture_targets" => (|| -> Result<Value> {
                    pictures_role(&peer, "picture_targets")?;
                    let args: vendetta_protocol::rpc::ui::PictureTargets =
                        serde_json::from_value(params)
                            .context("picture_targets takes {style, since?}")?;
                    use vendetta_agents::agents::pictures;
                    // Targets come from what listings showed; until one did, list once.
                    if pictures::generation() == 0 {
                        control.call("list_agents", json!({}))?;
                        control.call("list_history", json!({}))?;
                    }
                    let generation = pictures::generation();
                    if args.since == Some(generation) {
                        return Ok(serde_json::to_value(
                            vendetta_protocol::rpc::ui::PictureTargetList {
                                targets: Vec::new(),
                                generation,
                                unchanged: true,
                            },
                        )?);
                    }
                    let (targets, generation) = pictures::targets(&args.style)?;
                    Ok(serde_json::to_value(
                        vendetta_protocol::rpc::ui::PictureTargetList {
                            targets,
                            generation,
                            unchanged: false,
                        },
                    )?)
                })(),
                // A pass's pictures at once: one `agents` and `history` for all of them.
                "picture_report" => (|| -> Result<Value> {
                    pictures_role(&peer, "picture_report")?;
                    let args: vendetta_protocol::rpc::ui::PictureReport =
                        serde_json::from_value(params)
                            .context("picture_report takes {style, pictures}")?;
                    ensure!(
                        args.pictures.len() <= 64,
                        "picture_report takes at most 64 pictures"
                    );
                    use base64::Engine as _;
                    let mut changed = false;
                    let pictures = args
                        .pictures
                        .iter()
                        .map(|drawn| {
                            let kept = base64::engine::general_purpose::STANDARD
                                .decode(&drawn.png)
                                .context("png is base64")
                                .and_then(|png| {
                                    vendetta_agents::agents::pictures::report(
                                        &drawn.conversation_key,
                                        &args.style,
                                        &png,
                                    )
                                });
                            let (id, error) = match kept {
                                Ok((id, new)) => {
                                    changed |= new;
                                    (Some(id), None)
                                }
                                Err(error) => (None, Some(format!("{error:#}"))),
                            };
                            vendetta_protocol::rpc::ui::PictureKept {
                                conversation_key: drawn.conversation_key.clone(),
                                id,
                                error,
                            }
                        })
                        .collect();
                    if changed && vendetta_agents::agents::pictures::drawing() {
                        let mut hub = hub.lock().unwrap();
                        hub.publish(&Event::Agents);
                        hub.publish(&Event::History);
                    }
                    Ok(serde_json::to_value(
                        vendetta_protocol::rpc::ui::PicturesKept { pictures },
                    )?)
                })(),
                "picture_read" => (|| -> Result<Value> {
                    supervised("picture_read")?;
                    let args: vendetta_protocol::rpc::ui::PictureRead =
                        serde_json::from_value(params).context("picture_read takes {id}")?;
                    use base64::Engine as _;
                    let png = vendetta_agents::agents::pictures::read(&args.id)?;
                    Ok(serde_json::to_value(
                        vendetta_protocol::rpc::ui::PicturePng {
                            png: base64::engine::general_purpose::STANDARD.encode(png),
                        },
                    )?)
                })(),
                // Terminals, states, and counts only; never a token.
                "git_login" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::GitLogin = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_people::git_proxy::status_answer(),
                    )?)
                })(),
                // One-line notes for agents' chats, such as a reload for new tools.
                "agent_notes" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::AgentNotes = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_agents::agents::annotations::notes(),
                    )?)
                })(),
                "agent_note" => (|| -> Result<Value> {
                    let plugin = supervised("agent_note")?;
                    let args: vendetta_protocol::rpc::ui::AgentNote =
                        serde_json::from_value(params)?;
                    vendetta_agents::agents::annotations::plugin_note(&plugin, &args)?;
                    hub.lock().unwrap().publish(&Event::Notes);
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                // Held while this connection lasts.
                "annotate_agents" => (|| -> Result<Value> {
                    let plugin = supervised("annotate_agents")?;
                    let args: vendetta_protocol::rpc::ui::AnnotateAgents =
                        serde_json::from_value(params)?;
                    if vendetta_agents::agents::annotations::set(
                        connection,
                        &plugin,
                        &serde_json::to_value(&args)?,
                    )? {
                        annotated = true;
                        let mut hub = hub.lock().unwrap();
                        hub.publish(&Event::Agents);
                        hub.publish(&Event::History);
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                // Which of the admin's names each person and sandbox has of its own.
                "share_clash_names" => (|| -> Result<Value> {
                    tools_role(&peer, "share_clash_names")?;
                    let _: vendetta_protocol::rpc::ui::ShareClashNames =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_people::people::sharing::reported::clash_names(),
                    )?)
                })(),
                "share_clashes_report" => (|| -> Result<Value> {
                    tools_role(&peer, "share_clashes_report")?;
                    let args: vendetta_protocol::rpc::ui::ShareClashesReport = serde_json::from_value(params).context(
                        "share_clashes_report takes {clashes: [{person, sandbox, skills, mcp}]}",
                    )?;
                    // A clash changes what a target gets and what its list shows.
                    if vendetta_people::people::sharing::reported::clashes_report(
                        &serde_json::to_value(&args)?,
                    )? {
                        let mut hub = hub.lock().unwrap();
                        hub.publish(&Event::ProxyTargets);
                        hub.publish(&Event::Sharing);
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                // A sandbox about to start: the proxies read their targets now,
                // not at their next pass, so the sockets and gitconfig are there.
                "proxy_sync" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::ProxySync = serde_json::from_value(params)?;
                    vendetta_people::people::connections::plumb(
                        &vendetta_protocol::state_directory(),
                        &vendetta_people::people::connections::sandboxes(),
                    );
                    hub.lock().unwrap().publish(&Event::ProxyTargets);
                    hub.lock().unwrap().publish(&Event::Sandboxes);
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "expose_targets" => (|| -> Result<Value> {
                    expose_role(&peer, "expose_targets")?;
                    let _: vendetta_protocol::rpc::ui::ExposeTargets =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_people::people::tailnet::targets_value()?,
                    )?)
                })(),
                "expose_report" => (|| -> Result<Value> {
                    expose_role(&peer, "expose_report")?;
                    let args: vendetta_protocol::rpc::ui::ExposeReport =
                        serde_json::from_value(params)
                            .context("expose_report takes {node, targets}")?;
                    vendetta_people::people::tailnet::report(&args)?;
                    tailnet_reported = true;
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                // A plugin's public path, served while this connection lives.
                "expose_public" => (|| -> Result<Value> {
                    let plugin = supervised("expose_public")?;
                    ensure!(
                        !plugin.starts_with("coordinator-"),
                        "expose_public: the coordinator's plugins are served where it runs"
                    );
                    let args: vendetta_protocol::rpc::ui::ExposePublic =
                        serde_json::from_value(params)
                            .context("expose_public takes {name, port, path}")?;
                    exposed_public = true;
                    if vendetta_people::people::tailnet::expose_public(connection, &plugin, &args)?
                    {
                        hub.lock().unwrap().publish(&Event::ExposeTargets);
                    }
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "public_address" => (|| -> Result<Value> {
                    let plugin = supervised("public_address")?;
                    let args: vendetta_protocol::rpc::ui::PublicAddress =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_people::people::tailnet::public_address(&plugin, &args.name),
                    )?)
                })(),
                // Addresses and states only.
                "tailnet" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::Tailnet = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_people::people::tailnet::status_answer(),
                    )?)
                })(),
                // The app endpoint's address in use, for its plugin, pages, and instances.
                "app_address" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::AppAddress = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_people::people::tailnet::app_address(),
                    )?)
                })(),
                // A person added or removed: the plugin reads its targets now.
                "expose_sync" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::ui::ExposeSync = serde_json::from_value(params)?;
                    hub.lock().unwrap().publish(&Event::ExposeTargets);
                    Ok(serde_json::to_value(vendetta_protocol::rpc::ui::Done {})?)
                })(),
                "test_notification" => (|| -> Result<Value> {
                    let _: rpc_plugins::TestNotification = arguments(params)?;
                    answer(test_notification(hub, stop))
                })(),
                // Read and apply config.toml now, as when it changes.
                "config_reload" => (|| -> Result<Value> {
                    let _: rpc_plugins::ConfigReload = arguments(params)?;
                    answer(crate::worker::config_reload::ask()?)
                })(),
                "deliver_notifications" => {
                    deliver_notifications(hub, peer.plugin(), connection, params)
                }
                "notification_delivered" => notification_delivered(hub, peer.plugin(), params),
                // Held while this connection lasts; the plugin sets it again on its next.
                "set_command_mode" => (|| -> Result<Value> {
                    supervised("set_command_mode")?;
                    let args: vendetta_protocol::rpc::agents::SetCommandMode =
                        serde_json::from_value(params)?;
                    ensure!(
                        !args.device.is_empty() && args.device.len() <= 128,
                        "Name the device"
                    );
                    let devices = vendetta_agents::agents::command_feed::set(
                        connection,
                        &args.device,
                        args.on,
                    );
                    Ok(serde_json::to_value(
                        vendetta_protocol::rpc::agents::CommandMode {
                            on: args.on,
                            devices,
                        },
                    )?)
                })(),
                // How many devices are in command mode now.
                "command_mode" => (|| -> Result<Value> {
                    let _: rpc_plugins::CommandModeDevices = arguments(params)?;
                    answer(rpc_plugins::DeviceCount {
                        devices: vendetta_agents::agents::command_feed::devices(),
                    })
                })(),
                // The owner speaks to the Master: what the feed holds goes with their words.
                "command_feed_take" => (|| -> Result<Value> {
                    supervised("command_feed_take")?;
                    let _: vendetta_protocol::rpc::agents::CommandFeedTake =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        vendetta_protocol::rpc::agents::CommandFeedNotice {
                            notice: vendetta_agents::agents::command_feed::take(),
                        },
                    )?)
                })(),
                "notifications" => (|| -> Result<Value> {
                    let _: rpc_plugins::ListNotifications = arguments(params)?;
                    let local = serde_json::to_value(rpc_plugins::Notifications {
                        notifications: hub.lock().unwrap().notifications.iter().cloned().collect(),
                    })?;
                    // The coordinator's ntfy delivers the fleet's; this worker's plugins its own.
                    let relayed = peer
                        .plugin()
                        .is_some_and(|plugin| plugin.starts_with("coordinator-"));
                    Ok(if relayed {
                        crate::worker::fleet::notifications(local)
                    } else {
                        local
                    })
                })(),
                "alert" => alert(hub, &mut control, &peer, params),
                "agent_key" => agent_key(&mut control, peer.pid, params),
                "cancel_alert" => cancel_alert(hub, params),
                "alerts" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::alerts::ListAlerts = arguments(params)?;
                    let local = serde_json::to_value(vendetta_protocol::rpc::alerts::Alerts {
                        alerts: hub
                            .lock()
                            .unwrap()
                            .alerts
                            .list()
                            .into_iter()
                            .cloned()
                            .collect(),
                    })?;
                    // The coordinator's link asks for this worker's own alone.
                    Ok(if coordinator {
                        local
                    } else {
                        crate::worker::fleet::alerts(local)
                    })
                })(),
                "activity" => (|| -> Result<Value> {
                    // Inside a sandbox, its host's link reads it too, to route
                    // its agents' turns, questions, and exits there.
                    if !reporter {
                        supervised("activity")?;
                    }
                    let read: vendetta_protocol::rpc::activity::ActivityRead =
                        serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        hub.lock().unwrap().activity.after(read.after),
                    )?)
                })(),
                "live_set" => live_set(hub, &mut control, &peer, params),
                "live_end" => live_end(hub, &mut control, &peer, params),
                "live" => (|| -> Result<Value> {
                    let _: vendetta_protocol::rpc::alerts::ListLive = arguments(params)?;
                    let local =
                        serde_json::to_value(vendetta_protocol::rpc::alerts::LiveActivities {
                            activities: hub
                                .lock()
                                .unwrap()
                                .live
                                .list()
                                .into_iter()
                                .cloned()
                                .collect(),
                        })?;
                    Ok(if coordinator {
                        local
                    } else {
                        crate::worker::fleet::live(local)
                    })
                })(),
                "prompts" => (|| -> Result<Value> {
                    let args: rpc_plugins::ListPrompts = arguments(params)?;
                    let prompts = hub.lock().unwrap().prompts.clone();
                    let conversation = args.conversation_key.as_deref();
                    let mut listed = match conversation {
                        Some(key) => prompts.lock().unwrap().list_for(key),
                        None => prompts.lock().unwrap().list(),
                    };
                    listed.extend(
                        vendetta_people::people::sandboxes::route::sandbox_prompts()
                            .into_iter()
                            .filter(|prompt| {
                                conversation.is_none_or(|key| prompt.conversation_key == key)
                            }),
                    );
                    answer(rpc_plugins::Prompts { prompts: listed })
                })(),
                // Any caller: it says only where the caller itself shows.
                "chooser_shown" => (|| {
                    let args: vendetta_protocol::rpc::desktop::ChooserShown =
                        serde_json::from_value(params)?;
                    crate::chooser::choosers::show(connection, peer.pid, args.client)?;
                    hub.lock().unwrap().publish(&Event::Choosers);
                    done()
                })(),
                // Any caller, as anyone may press the Master key: a chooser
                // only selects its Master.
                "chooser_focus_master" => (|| {
                    let args: vendetta_protocol::rpc::desktop::ChooserFocusMaster =
                        serde_json::from_value(params)?;
                    let chooser =
                        crate::chooser::choosers::in_viewport(control.terminals(), &args.viewport)?;
                    if let Some(pid) = chooser {
                        hub.lock().unwrap().publish(&Event::FocusMaster { pid });
                    }
                    Ok(json!({"forwarded": chooser.is_some()}))
                })(),
                "canvas_color" => {
                    let result = control.call(&method, params);
                    if result.is_ok() {
                        hub.lock().unwrap().publish(&Event::Canvas);
                    }
                    result
                }
                _ => control.call(&method, params),
            };
            if let Some(ticket) = ticket {
                ticket.finish(&result);
            }
            // An outcome the worker cannot know, such as a sandbox's link
            // ending after the call was written, is not answered: the client
            // sees the connection end, which it treats as uncertain.
            if let Err(error) = &result
                && vendetta_protocol::uncertain(error)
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
    // This worker's own Claude proxy ended: its report goes; the coordinator's stays.
    if proxy_reported {
        vendetta_people::claude_proxy::forget();
    }
    if git_reported && !crate::worker::proxies::elsewhere(vendetta_base::proxies::GIT_PLUGIN) {
        vendetta_people::git_proxy::forget();
    }
    if shares_reported && vendetta_people::people::sharing::reported::forget() {
        hub.publish(&Event::People);
    }
    if tools_reported {
        crate::tools::forget();
    }
    if tailnet_reported {
        vendetta_people::people::tailnet::forget();
    }
    if exposed_public && vendetta_people::people::tailnet::forget_public(connection) {
        hub.publish(&Event::ExposeTargets);
    }
    if annotated && vendetta_agents::agents::annotations::forget(connection) {
        hub.publish(&Event::Agents);
        hub.publish(&Event::History);
    }
    hub.shown.holders.remove(&connection);
    vendetta_agents::agents::command_feed::forget(connection);
    if crate::chooser::choosers::hide(connection) {
        hub.publish(&Event::Choosers);
    }
    if published_ui && let Some(plugin) = vendetta_plugins::ui::forget(connection) {
        hub.publish(&Event::Ui { plugin });
    }
    if declared_services && vendetta_plugins::services::forget(connection) {
        hub.publish(&Event::Services);
    }
    if declared_harness && vendetta_agents::agents::harness_plugins::disconnected(connection) {
        hub.publish(&Event::Harnesses);
    }
    hub.deliverers.remove(&connection);
    if declared_providers && vendetta_people::people::connections::forget(connection) {
        vendetta_people::people::connections::plumb(
            &vendetta_protocol::state_directory(),
            &vendetta_people::people::connections::sandboxes(),
        );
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

/// A service no plugin serves yet whose plugin, by its name, is enabled: it
/// is starting, or starting again, and will serve it; callers may wait for
/// it rather than take it for one that is not set up.
fn starting(
    service: &str,
    unknown: anyhow::Error,
    plugins: Option<&vendetta_plugins::Plugins>,
) -> anyhow::Error {
    starting_where(service, unknown, plugins, |binary| binary.exists())
}

/// [`starting`], with `exists` saying whether a plugin's binary is installed.
fn starting_where(
    service: &str,
    unknown: anyhow::Error,
    plugins: Option<&vendetta_plugins::Plugins>,
    exists: impl Fn(&std::path::Path) -> bool,
) -> anyhow::Error {
    let starting = unknown
        .to_string()
        .starts_with("service_unknown: no service")
        && plugins.is_some_and(|plugins| {
            vendetta_plugins::enabled_plugins_where(plugins, &exists)
                .any(|(name, _)| name == service)
        });
    if starting {
        anyhow::anyhow!("service_starting: {service}'s plugin is starting")
    } else {
        unknown
    }
}

/// A typed `ui_reply`'s or `host_reply`'s answer: its error, cut to 400
/// characters, or its result.
fn replied(result: Option<Value>, error: Option<String>) -> std::result::Result<Value, String> {
    match error {
        Some(error) => Err(error.chars().take(400).collect()),
        None => Ok(result.unwrap_or_default()),
    }
}

/// Asks `plugin` for `page` and waits, at most the UI's wanted time, while
/// `waiting` holds.
fn want_page(hub: &Arc<Mutex<Hub>>, plugin: &str, page: &str, waiting: impl Fn() -> bool) {
    hub.lock().unwrap().publish(&Event::UiWanted {
        plugin: plugin.to_owned(),
        page: page.to_owned(),
    });
    let start = std::time::Instant::now();
    while waiting() && start.elapsed() < vendetta_plugins::ui::WANTED_TIME {
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// A live supervised peer as secrets' caller: its name, whether it
/// holds `approves_secrets`, and whether it is also the app plugin
/// (`serves_apps`), which alone changes the policy.
fn secrets_plugin(peer: &Peer) -> Option<vendetta_secrets::Who> {
    peer.supervised()
        .map(|(name, manifest)| vendetta_secrets::Who::Plugin {
            name,
            approves: manifest.approves_secrets,
            apps: manifest.approves_secrets && manifest.serves_apps,
        })
}

/// A listed agent as secrets' caller.
pub(crate) fn agent_ref(agent: &Value) -> vendetta_protocol::secrets::AgentRef {
    let text = |name: &str| {
        agent[name]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    vendetta_protocol::secrets::AgentRef {
        conversation_key: text("conversation_key")
            .or_else(|| text("process_key"))
            .unwrap_or_default(),
        title: text("title"),
        provider: text("provider"),
        project: text("project"),
        sandbox: None,
        person: None,
    }
}

/// The running agent of this worker's with `process_key`, which a caller
/// token names: its process's pid and start time are in the key, so a
/// token ends with its process.
fn live_agent(
    control: &mut Control,
    process_key: &str,
) -> Option<vendetta_protocol::secrets::AgentRef> {
    let listing = control.call("list_agents", json!({})).ok()?;
    listing["agents"]
        .as_array()?
        .iter()
        .find(|agent| agent["process_key"].as_str() == Some(process_key))
        .map(agent_ref)
}

/// The running agent a caller token's key names, and the tools target it
/// runs in: this worker's own (`agents`), or a sandbox's of the admin's
/// (`sandbox:NAME`), while its link lists it.
pub(crate) fn caller_agent(
    control: &mut Control,
    key: &str,
) -> Option<(String, vendetta_protocol::secrets::AgentRef)> {
    if vendetta_protocol::sandbox_identity(key).is_some() {
        return vendetta_people::people::sandboxes::secrets::caller(key)
            .map(|(sandbox, agent)| (format!("sandbox:{sandbox}"), agent));
    }
    live_agent(control, key)
        .map(|agent| (vendetta_people::claude_proxy::HOST_TOOLS.to_owned(), agent))
}

/// Whether process `pid` runs in a filler `[secrets] fillers` names: on
/// Linux the systemd user unit its cgroup names (`brave-mcp.service`); on
/// macOS a launchd job of this user's by its label: the job's own process or
/// one it started, as a unit holds every process it starts.
fn filler_process(secrets: &vendetta_secrets::Secrets, pid: u32) -> bool {
    if cfg!(target_os = "macos") {
        return secrets.fillers().iter().any(|label| {
            launchd_job_pid(label)
                .is_some_and(|job| vendetta_protocol::process::descendant(pid, job))
        });
    }
    systemd_unit(pid).is_some_and(|unit| secrets.filler(&unit))
}

/// The systemd unit a process runs in, from its cgroup (`brave-mcp.service`).
fn systemd_unit(pid: u32) -> Option<String> {
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let path = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?;
    path.rsplit('/')
        .find(|part| part.ends_with(".service"))
        .map(str::to_owned)
}

/// The running process of this user's launchd job `label`, from `launchctl
/// print gui/UID/LABEL`, bounded.
fn launchd_job_pid(label: &str) -> Option<u32> {
    use std::io::Read;
    use std::time::{Duration, Instant};
    let valid = !label.is_empty()
        && label.len() <= 128
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !valid {
        return None;
    }
    let uid = vendetta_protocol::process::uid();
    for domain in ["gui", "user"] {
        let mut child = vendetta_instance::command("launchctl")
            .arg("print")
            .arg(format!("{domain}/{uid}/{label}"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        if !status.is_some_and(|status| status.success()) {
            continue;
        }
        let mut text = String::new();
        let _ = child
            .stdout
            .take()?
            .take(256 * 1024)
            .read_to_string(&mut text);
        if let Some(pid) = launchd_pid(&text) {
            return Some(pid);
        }
    }
    None
}

/// The job's own `pid = N` in `launchctl print`'s output: at its top level,
/// one tab in, never a nested section's.
fn launchd_pid(text: &str) -> Option<u32> {
    text.lines()
        .filter_map(|line| line.strip_prefix('\t'))
        .filter(|line| !line.starts_with(['\t', ' ']))
        .find_map(|line| line.strip_prefix("pid = "))
        .and_then(|pid| pid.trim().parse().ok())
        .filter(|pid| *pid > 1)
}

/// Who calls a `secret_*` method: a supervised plugin by its live manifest,
/// else the nearest agent, else the owner's terminal (never a plugin let
/// through as the owner), or why none.
fn secrets_caller(
    control: &mut Control,
    peer: &Peer,
    sandbox_link: bool,
) -> Result<vendetta_secrets::Who, String> {
    if sandbox_link {
        return Err("a sandbox's link does not serve secrets yet".into());
    }
    if let Some(plugin) = secrets_plugin(peer) {
        return Ok(plugin);
    }
    if let Some(agent) = control.calling_agent() {
        return Ok(vendetta_secrets::Who::Agent(agent_ref(&agent)));
    }
    control
        .terminal_owner_check()
        .map(|()| vendetta_secrets::Who::Owner)
        .map_err(|why| why.to_string())
}

/// Only the plugin that exposes (its manifest's `exposes`) reads its targets
/// and reports.
fn expose_role(peer: &Peer, method: &str) -> Result<()> {
    peer.role(method, "exposes", |manifest| manifest.exposes)
}

/// Only the plugin that proxies (its manifest's `proxies`) reads its targets
/// and reports.
fn proxy_role(peer: &Peer, as_proxy: Option<&str>, method: &str) -> Result<()> {
    if as_proxy == Some(vendetta_base::proxies::CLAUDE_PLUGIN) {
        return Ok(());
    }
    peer.role(method, "proxies", |manifest| manifest.proxies)
}

/// Only the plugin that shares tools (`shares_tools`) reads its targets and
/// reports.
fn tools_role(peer: &Peer, method: &str) -> Result<()> {
    peer.role(method, "shares_tools", |manifest| manifest.shares_tools)
}

/// Only the plugin that draws pictures (`draws_pictures`) reads its targets
/// and reports.
fn pictures_role(peer: &Peer, method: &str) -> Result<()> {
    peer.role(method, "draws_pictures", |manifest| manifest.draws_pictures)
}

/// Only the plugin that proxies git (`proxies_git`) reads its targets and
/// reports.
fn git_proxy_role(peer: &Peer, as_proxy: Option<&str>, method: &str) -> Result<()> {
    if as_proxy == Some(vendetta_base::proxies::GIT_PLUGIN) {
        return Ok(());
    }
    peer.role(method, "proxies_git", |manifest| manifest.proxies_git)
}

/// The first kind of caller a method allows that this peer is: a supervised
/// plugin, the owner, the configured Master or one under it, then
/// anyone. The Master is looked up only when nothing before it matched; why
/// it could not be, when nothing matched, follows the refusal.
fn service_caller(
    control: &mut Control,
    plugin: Option<String>,
    allowed: &[CallerKind],
) -> Result<Caller, String> {
    let caller = |kind, plugin| Caller {
        kind,
        plugin,
        on_behalf: None,
    };
    if allowed.contains(&CallerKind::Plugin) && plugin.is_some() {
        return Ok(caller(CallerKind::Plugin, plugin));
    }
    let mut why = String::new();
    if allowed.contains(&CallerKind::Owner) {
        match control.owner_check() {
            Ok(()) => return Ok(caller(CallerKind::Owner, None)),
            Err(refusal) => why = format!(": owner_only: {refusal}"),
        }
    }
    if allowed.contains(&CallerKind::Master) {
        let project = control.master_project().unwrap_or_default();
        match control.caller_is_master(project) {
            Ok(true) => return Ok(caller(CallerKind::Master, None)),
            Ok(false) => {
                why = ": only the configured Master or a process it runs; same-user processes are not a security boundary".into();
            }
            Err(error) => why = format!(": {error:#}"),
        }
    }
    if allowed.contains(&CallerKind::Any) {
        return Ok(caller(CallerKind::Any, None));
    }
    Err(why)
}

use vendetta_protocol::rpc::plugins as rpc_plugins;

/// A method's arguments as its wire type; none given reads as `{}`.
fn arguments<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
    let params = if params.is_null() { json!({}) } else { params };
    Ok(serde_json::from_value(params)?)
}

/// A method's answer as the control socket carries it.
fn answer(answer: impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(answer)?)
}

/// The answer of a method that only says it was done.
fn done() -> Result<Value> {
    answer(rpc_plugins::Done {})
}

/// Only the supervised process itself can describe its health; the name comes
/// from the worker's own registration, never from the request.
fn report_health(
    plugin: Option<String>,
    supervision: &Supervision,
    params: Value,
) -> Result<Value> {
    let plugin = plugin.context("report_health is only available to supervised plugins")?;
    let health: rpc_plugins::ReportHealth = arguments(params)?;
    supervision.report(&plugin, &health.state)?;
    done()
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
    let report: rpc_plugins::ReportDictation = arguments(params)?;
    ensure!(
        report.state.as_ref().is_none_or(Dictation::valid),
        "The dictation report is out of bounds"
    );
    let mut hub = hub.lock().unwrap();
    hub.dictation = report
        .state
        .map(|state| (connection, state, Instant::now()));
    hub.publish(&Event::Dictation);
    done()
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
    let request: rpc_plugins::SetActions = arguments(params)?;
    ensure!(
        request.actions.len() <= vendetta_protocol::MAX_ACTIONS
            && request.actions.iter().all(vendetta_protocol::Action::valid),
        "Name each action as namespace:action, with a command to run"
    );
    let mut hub = hub.lock().unwrap();
    if request.actions.is_empty() {
        hub.actions.remove(&connection);
    } else {
        hub.actions.insert(connection, (plugin, request.actions));
    }
    hub.publish(&Event::Actions);
    done()
}

/// A supervised plugin that shows agents' replies, such as the app, holds
/// their alerts while its connection lasts, so a push never arrives before
/// what it announces.
fn hold_alerts(
    hub: &Mutex<Hub>,
    plugin: Option<String>,
    connection: u64,
    params: Value,
) -> Result<Value> {
    plugin.context("hold_alerts is only available to supervised plugins")?;
    let _: rpc_plugins::HoldAlerts = arguments(params)?;
    hub.lock().unwrap().shown.holders.insert(connection);
    done()
}

/// A supervised plugin showed this conversation as listed at `updated_ms`:
/// its replies, question, or approval as of that listing.
fn report_shown(hub: &Mutex<Hub>, plugin: Option<String>, params: Value) -> Result<Value> {
    plugin.context("report_shown is only available to supervised plugins")?;
    let report: rpc_plugins::ReportShown = arguments(params)?;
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
    done()
}

/// Every action offered, the worker's first, for the plugin that binds keys
/// to them.
fn actions(hub: &Mutex<Hub>, params: Value) -> Result<Value> {
    let _: rpc_plugins::ListActions = arguments(params)?;
    let hub = hub.lock().unwrap();
    let own = hub.actions.get(&OWN_ACTIONS).into_iter();
    let actions = own
        .chain(hub.actions.range(..OWN_ACTIONS).map(|(_, offered)| offered))
        .flat_map(|(plugin, actions)| {
            actions
                .iter()
                .map(move |action| rpc_plugins::OfferedAction {
                    plugin: plugin.clone(),
                    name: action.name.clone(),
                    run: action.run.clone(),
                    description: action.description.clone(),
                })
        })
        .collect();
    answer(rpc_plugins::Actions { actions })
}

/// A test alert, `vendetta notify test`'s: shown in the HUD, pushed by every
/// plugin that delivers alerts, waiting up to [`crate::worker::notifications::TEST_WAIT`]
/// for each to say whether it delivered it. One that never says failed.
fn test_notification(hub: &Mutex<Hub>, stop: &AtomicBool) -> rpc_plugins::Deliveries {
    let wait = crate::worker::notifications::TEST_WAIT;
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
        let id = hub.notify(rpc_plugins::Notification {
            agent: "Vendetta".into(),
            event: "test".into(),
            text: "Notification delivery is working.".into(),
            push: Some(rpc_plugins::Push {
                title: "Vendetta · Test notification".into(),
                body: "Notification delivery is working.".into(),
                chat: None,
                expires_ms,
                test: true,
            }),
            ..rpc_plugins::Notification::default()
        });
        if let Some(id) = id {
            hub.tests.insert(id, deliverers);
        }
        id
    };
    let Some(id) = id else {
        return rpc_plugins::Deliveries::default();
    };
    loop {
        let mut locked = hub.lock().unwrap();
        let answered = locked
            .tests
            .get(&id)
            .is_none_or(|deliveries| deliveries.values().all(Option::is_some));
        if answered || Instant::now() >= deadline || stop.load(Ordering::Acquire) {
            let deliveries = locked.tests.remove(&id).unwrap_or_default();
            return rpc_plugins::Deliveries {
                deliveries: deliveries
                    .into_iter()
                    .map(|(plugin, delivered)| rpc_plugins::TestDelivery {
                        plugin,
                        delivered: delivered == Some(true),
                    })
                    .collect(),
            };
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
    params: Value,
) -> Result<Value> {
    let plugin = plugin.context("deliver_notifications is only available to supervised plugins")?;
    let _: rpc_plugins::DeliverNotifications = arguments(params)?;
    hub.lock().unwrap().deliverers.insert(connection, plugin);
    done()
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
    let report: rpc_plugins::NotificationDelivered = arguments(params)?;
    if let Some(delivered) = hub
        .lock()
        .unwrap()
        .tests
        .get_mut(&report.id)
        .and_then(|deliveries| deliveries.get_mut(&plugin))
    {
        *delivered = Some(report.delivered);
    }
    done()
}

/// Who an alert or a Live Activity belongs to (docs/protocol.md, "Alerts"):
/// the agent among the peer and its ancestors, matched to a listed agent by
/// pid and start time; else the agent `agent` names (a live one alone when
/// `live_only`); else the supervised plugin; else the peer's process.
fn credit(
    control: &mut Control,
    peer: &Peer,
    agent: Option<&str>,
    live_only: bool,
) -> Result<vendetta_protocol::rpc::alerts::Origin> {
    let listing = control.call("list_agents", json!({}))?;
    let agents = listing["agents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    Ok(crate::worker::origin::credit(
        crate::worker::origin::Caller {
            peer: peer.pid,
            plugin: peer.plugin(),
            agent,
        },
        agents,
        &crate::control::methods::ancestors(peer.pid),
        vendetta_agents::agents::discovery::process_start,
        || {
            control
                .call("list_history", json!({"limit": 2000}))
                .ok()
                .and_then(|history| history["entries"].as_array().cloned())
                .unwrap_or_default()
        },
        live_only,
    ))
}

/// Sets an alert for whom [`credit`] finds: an agent's lands in its chat,
/// any other in the root chat. One due now fires at once. Subscribers hear
/// of it either way.
fn alert(hub: &Mutex<Hub>, control: &mut Control, peer: &Peer, params: Value) -> Result<Value> {
    let request: vendetta_protocol::rpc::alerts::SetAlert = arguments(params)?;
    let text = crate::worker::alerts::text(&request.text)?;
    let now = chrono::Utc::now().timestamp_millis();
    let at_ms = crate::worker::alerts::time(request.at_ms, now)?;
    let origin = credit(control, peer, request.agent.as_deref(), false)?;
    let mut hub = hub.lock().unwrap();
    let alert = hub.alerts.add(text, request.sound, at_ms, origin, now)?;
    hub.alerts.fire(now);
    hub.publish(&Event::Alerts);
    answer(vendetta_protocol::rpc::alerts::AlertSet {
        id: alert.id,
        at_ms: alert.at_ms,
        conversation_key: alert.conversation_key,
        origin: alert.origin,
    })
}

/// The conversation of the agent among the peer and its ancestors.
fn agent_key(control: &mut Control, peer: u32, params: Value) -> Result<Value> {
    let _: vendetta_protocol::rpc::alerts::AgentKey = serde_json::from_value(params)?;
    let listing = control.call("list_agents", json!({}))?;
    let agents = listing["agents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let conversation_key = crate::worker::alerts::caller(
        peer,
        &crate::control::methods::ancestors(peer),
        agents,
        vendetta_agents::agents::discovery::process_start,
    )
    .context("No agent runs this command; `vendetta agent key` works only inside an agent")?;
    Ok(serde_json::to_value(
        vendetta_protocol::rpc::alerts::AgentKeyReply { conversation_key },
    )?)
}

/// Cancels a pending alert by its ID, so it never sounds.
fn cancel_alert(hub: &Mutex<Hub>, params: Value) -> Result<Value> {
    let request: vendetta_protocol::rpc::alerts::CancelAlert = arguments(params)?;
    let mut hub = hub.lock().unwrap();
    let alert = hub
        .alerts
        .cancel(request.id, chrono::Utc::now().timestamp_millis())?;
    hub.publish(&Event::Alerts);
    answer(vendetta_protocol::rpc::alerts::AlertCancelled { id: alert.id })
}

fn dictation_state(hub: &Mutex<Hub>, params: Value) -> Result<Value> {
    let _: rpc_plugins::ReadDictation = arguments(params)?;
    answer(match &hub.lock().unwrap().dictation {
        Some((_, state, at)) => rpc_plugins::DictationState {
            state: Some(state.clone()),
            age_ms: u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX),
        },
        None => rpc_plugins::DictationState::default(),
    })
}

fn send_image(control: &mut Control, params: Value) -> Result<Value> {
    let request: rpc_plugins::SendImage = arguments(params)?;
    ensure!(
        (1..=10).contains(&request.images.len()),
        "Image batches hold one to ten images"
    );
    let images = request
        .images
        .iter()
        .map(|image| crate::control::methods::decode_image(&image.mime_type, &image.data))
        .collect::<Result<Vec<_>>>()?;
    // A sandbox's or another worker's agent takes the same validated batch
    // through its sandbox or the coordinator.
    if control.sandbox_handles().get(&request.id).is_some()
        || control.peer_handles().get(&request.id).is_some()
        || control.fleet_target(&request.id).is_some()
    {
        return control.call("send_image", serde_json::to_value(&request)?);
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
        // A plugin hears of every agent already running as it subscribes.
        if subscribe.topics.contains(&Topic::AgentLifecycle) {
            for agent in hub.running.values() {
                if queue.try_send(Event::AgentStarted(agent.clone())).is_err() {
                    overflowed.store(true, Ordering::Release);
                }
            }
        }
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
    let thread = vendetta_instance::Builder::new()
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
        if vendetta_protocol::write_frame(&mut *writer.lock().unwrap(), &frame).is_err() {
            break;
        }
    }
}

/// What the publisher last observed for one agent's transcript.
struct Transcript {
    session_id: String,
    provider: String,
    path: Option<PathBuf>,
    resolved: Instant,
    /// The agent's state at the last lookup: a turn starting may have made
    /// the transcript a lookup missed.
    state: String,
    stamp: Option<(u64, u64, i64, i64)>,
}

#[derive(Default)]
struct Observed {
    agents: Option<u64>,
    listing: Option<Listing>,
    transcripts: HashMap<String, Transcript>,
    history: Option<u64>,
    history_changes: vendetta_base::file_wake::Changes,
    deletions: Option<u64>,
    deletion_changes: vendetta_base::file_wake::Changes,
    statuses: Option<u64>,
    names: Option<u64>,
    teams: Option<u64>,
    mutes: Option<u64>,
    kept: Option<u64>,
    projects: Option<u64>,
    config: Option<u64>,
    schedules: Option<u64>,
    scanned: Option<Instant>,
}

impl Observed {
    /// What wakes the loop when written: the folders of the live agents'
    /// transcripts, and the status records'. Nothing while nobody listens.
    fn watched(&self) -> HashSet<PathBuf> {
        self.transcripts
            .values()
            .filter_map(|transcript| transcript.path.as_deref()?.parent())
            .map(Path::to_path_buf)
            .chain(
                self.statuses
                    .is_some()
                    .then(vendetta_agents::agents::hooks::directory),
            )
            .collect()
    }
}

/// Follows each sent prompt until it lands, a tick at a time, and says when
/// one is added or withdrawn: a host linked to this worker in a sandbox reads
/// them again.
fn fates_loop(hub: &Mutex<Hub>, stop: &AtomicBool) {
    let heartbeat = vendetta_protocol::Heartbeat::new("Prompt fates", Duration::from_secs(120));
    let mut added = 0;
    while !stop.load(Ordering::Acquire) {
        heartbeat.beat();
        let prompts = hub.lock().unwrap().prompts.clone();
        let now = prompts.lock().unwrap().revision();
        if vendetta_agents::agents::prompts::refresh(&prompts) || now != added {
            hub.lock().unwrap().publish(&Event::Prompts);
        }
        added = now;
        vendetta_agents::agents::prompts::save(&prompts);
        thread::sleep(FILE_TICK);
    }
}

fn publish_loop(tmux_socket: &Path, hub: &Mutex<Hub>, stop: &AtomicBool) {
    vendetta_agents::agents::harness_link::forbid_calls_on_this_thread();
    let mut control = None;
    let mut observed = Observed::default();
    let mut wake = vendetta_base::file_wake::Wake::new();
    wake.records(&vendetta_agents::agents::hooks::directory());
    // The last pass that looked at everything; one a transcript write wakes
    // between ticks looks at transcripts alone.
    let mut swept: Option<Instant> = None;
    let heartbeat =
        vendetta_protocol::Heartbeat::new("Control socket scan", Duration::from_secs(120));
    while !stop.load(Ordering::Acquire) {
        heartbeat.beat();
        let started = Instant::now();
        let full = swept
            .is_none_or(|at| started.duration_since(at) + Duration::from_millis(5) >= FILE_TICK);
        if full {
            swept = Some(started);
            fire_alerts(hub);
        }
        if hub.lock().unwrap().active() {
            if control.is_none() {
                let scans = hub.lock().unwrap().scans.clone();
                control =
                    vendetta_agents::terminals::terminal::open(Some(tmux_socket.to_path_buf()))
                        .ok()
                        .map(|host| (Control::new(host.clone()).publishing_scans(scans), host));
            }
            if let Some((control, host)) = control.as_mut() {
                let written = wake.written();
                let events = if full {
                    scan(control, host.as_ref(), &mut observed)
                } else if !written.is_empty() {
                    status_events(control, host.as_ref(), &mut observed, &written)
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
            hub.lock().unwrap().running.clear();
        }
        wake.watch(&observed.watched());
        let tick = swept.unwrap_or(started) + FILE_TICK;
        wake.sleep(started + WAKE_GAP, tick);
    }
}

/// Fires the alerts that came due, ends Live Activities past their age, and
/// tells subscribers.
fn fire_alerts(hub: &Mutex<Hub>) {
    let mut hub = hub.lock().unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    if hub.alerts.fire(now) {
        hub.publish(&Event::Alerts);
    }
    if hub.live.sweep(now, None) {
        hub.publish(&Event::Live);
    }
}

/// Who a Live Activity request comes from, as [`credit`] finds it, a live
/// agent alone by `agent`: an activity ends with its agent.
fn live_caller(
    control: &mut Control,
    peer: &Peer,
    agent: Option<&str>,
) -> Result<crate::worker::live::Caller> {
    Ok(crate::worker::live::Caller(credit(
        control, peer, agent, true,
    )?))
}

fn live_set(hub: &Mutex<Hub>, control: &mut Control, peer: &Peer, params: Value) -> Result<Value> {
    let set: vendetta_protocol::rpc::alerts::LiveSet = arguments(params)?;
    let caller = live_caller(control, peer, set.agent.as_deref())?;
    let mut hub = hub.lock().unwrap();
    let activity = answer(
        hub.live
            .set(&caller, set, chrono::Utc::now().timestamp_millis())?,
    )?;
    hub.publish(&Event::Live);
    Ok(activity)
}

fn live_end(hub: &Mutex<Hub>, control: &mut Control, peer: &Peer, params: Value) -> Result<Value> {
    let end: vendetta_protocol::rpc::alerts::LiveEnd = arguments(params)?;
    let caller = live_caller(control, peer, end.agent.as_deref())?;
    let mut hub = hub.lock().unwrap();
    let activity = hub
        .live
        .end(&caller, end, chrono::Utc::now().timestamp_millis())?;
    hub.publish(&Event::Live);
    answer(activity)
}

fn fingerprint(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The scheduler's state and its record of itself, by inode, size, and
/// modification time.
fn schedules_stamp() -> u64 {
    let directory = vendetta_protocol::state_directory().join("schedules");
    fingerprint(&["state.json", "worker.json"].map(|name| {
        fs::metadata(directory.join(name))
            .ok()
            .map(|meta| (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
    }))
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

/// What a status record says that matters, by its file's inode, size, and
/// modification time: a file not rewritten is not read again. None for a
/// JSON file that is not a status record.
type Said = Option<(
    vendetta_agents::agents::discovery::State,
    Option<bool>,
    String,
    String,
    i64,
)>;
type Stamp = (u64, u64, i64, i64);
/// Each folder's records as last read, by file name.
type Read = HashMap<PathBuf, BTreeMap<std::ffi::OsString, (Stamp, Said)>>;
vendetta_instance::instance_local! {
    static READ: Mutex<Option<Read>> = Mutex::new(None);
}

/// Status records without their liveness heartbeats: a change here is an
/// observed agent transition and warrants discovery before the next cadence.
fn status_stamp(path: &Path) -> u64 {
    let names: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    statuses_read(path, names, true)
}

/// [`status_stamp`] after only `names` were written, as the records folder's
/// wake names them: the same stamp, without listing the folder.
fn status_stamp_of(path: &Path, names: &std::collections::BTreeSet<std::ffi::OsString>) -> u64 {
    statuses_read(path, names.iter().cloned(), false)
}

/// Reads `names` again where rewritten, forgetting the rest when `all` lists
/// the whole folder, and stamps what every record says.
fn statuses_read(
    path: &Path,
    names: impl IntoIterator<Item = std::ffi::OsString>,
    all: bool,
) -> u64 {
    let mut read = READ.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let read = read
        .get_or_insert_with(HashMap::new)
        .entry(path.to_owned())
        .or_default();
    let mut seen = HashSet::new();
    for name in names {
        if Path::new(&name).extension().is_none_or(|s| s != "json") {
            continue;
        }
        let file = path.join(&name);
        let Ok(meta) = fs::symlink_metadata(&file) else {
            read.remove(&name);
            continue;
        };
        let stamp = (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec());
        seen.insert(name.clone());
        if read.get(&name).is_some_and(|(known, _)| *known == stamp) {
            continue;
        }
        let said: Said = fs::read(&file)
            .ok()
            .and_then(|raw| {
                serde_json::from_slice::<vendetta_harness::status::HookRecord>(&raw).ok()
            })
            .map(|record| {
                (
                    record.state,
                    record.question_pending,
                    record.session_id,
                    record.detail,
                    record.updated_ms,
                )
            });
        read.insert(name, (stamp, said));
    }
    if all {
        read.retain(|name, _| seen.contains(name));
    }
    let entries: Vec<_> = read
        .iter()
        .filter_map(|(name, (_, said))| {
            let said = said.as_ref()?;
            Some((name, &said.0, said.1, &said.2, &said.3, said.4))
        })
        .collect();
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
            trace(format_args!("{key} changed"));
            events.push(Event::Transcript {
                process_key: key.clone(),
            });
        }
    }
    events
}

fn scan(control: &mut Control, host: &Terminals, observed: &mut Observed) -> Vec<Event> {
    let mut events = Vec::new();
    let statuses = changed(
        &mut observed.statuses,
        status_stamp(&vendetta_agents::agents::hooks::directory()),
    );
    // A new name retitles live agents and recorded conversations at once.
    let names = changed(
        &mut observed.names,
        fingerprint(&vendetta_agents::agents::names::stamp()),
    );
    // A team change places live agents and recorded conversations at once.
    let teams = changed(
        &mut observed.teams,
        fingerprint(&vendetta_agents::agents::teams::stamp()),
    );
    if teams {
        events.push(Event::Teams);
    }
    // So does muting.
    let mutes = changed(
        &mut observed.mutes,
        fingerprint(&vendetta_agents::agents::mutes::stamp()),
    );
    // And keeping, or making ephemeral.
    let kept = changed(
        &mut observed.kept,
        fingerprint(&(
            vendetta_agents::agents::kept::stamp(),
            vendetta_agents::agents::kept::EPHEMERAL.stamp(),
        )),
    );
    // And a project file's agents.
    let projects = changed(
        &mut observed.projects,
        vendetta_agents::agents::bindings::generation(),
    );
    if projects {
        events.push(Event::ProjectFiles);
    }
    // The scheduler's records and runs, rewritten as they change, and its
    // record of itself, written as it starts.
    if changed(&mut observed.schedules, schedules_stamp()) {
        events.push(Event::Schedules);
    }
    // A changed `[auto_delete]` dates exited conversations anew.
    let config = changed(
        &mut observed.config,
        fingerprint(&vendetta_agents::agents::auto_delete::stamp().ok()),
    );
    // What changes a listing makes every scan before it stale for reads.
    if statuses || names || teams || mutes || kept || projects {
        crate::control::methods::invalidate_scans();
    }
    if statuses {
        settle_statuses(observed);
    }
    let due = observed
        .scanned
        .is_none_or(|at| at.elapsed() >= agent_scan());
    if statuses || names || teams || mutes || kept || projects || due {
        // A changed status record alone, between scans: its process is read
        // afresh, the rest of `/proc` as the last scan found it.
        let status_only = statuses && !(names || teams || mutes || kept || projects || due);
        control.reuse_process_table(status_only.then(agent_scan));
        if !status_only {
            observed.scanned = Some(Instant::now());
        }
        scan_agents(control, host, observed, &mut events);
        control.reuse_process_table(None);
    }
    resolve_pending(observed);
    events.extend(transcript_events(observed));
    // Hundreds of journals: listed again only after a change in the folder.
    if (observed
        .history_changes
        .maybe(&vendetta_agents::agents::history::directory())
        && changed(
            &mut observed.history,
            directory_stamp(&vendetta_agents::agents::history::directory()),
        ))
        || names
        || teams
        || mutes
        || kept
        || projects
        || config
    {
        events.push(Event::History);
    }
    let lifecycle = vendetta_agents::agents::lifecycle::directory().join("lifecycle");
    if observed.deletion_changes.maybe(&lifecycle)
        && changed(&mut observed.deletions, directory_stamp(&lifecycle))
    {
        events.push(Event::Deletions);
    }
    events
}

/// Waits for records written with a changed one, so agents changing
/// together are one scan, and stamps them all.
fn settle_statuses(observed: &mut Observed) {
    thread::sleep(STATUS_SETTLE);
    observed.statuses = Some(status_stamp(&vendetta_agents::agents::hooks::directory()));
}

/// A pass status records' writes wake between ticks: a heartbeat alone reads
/// the records written and stops there; a change in what one says reads its
/// agent again at once, as the next tick would.
fn status_events(
    control: &mut Control,
    host: &Terminals,
    observed: &mut Observed,
    written: &vendetta_base::file_wake::Written,
) -> Vec<Event> {
    let mut events = Vec::new();
    let directory = vendetta_agents::agents::hooks::directory();
    let stamp = if written.lost {
        status_stamp(&directory)
    } else {
        status_stamp_of(&directory, &written.names)
    };
    if changed(&mut observed.statuses, stamp) {
        crate::control::methods::invalidate_scans();
        settle_statuses(observed);
        control.reuse_process_table(Some(agent_scan()));
        scan_agents(control, host, observed, &mut events);
        control.reuse_process_table(None);
        resolve_pending(observed);
    }
    events.extend(transcript_events(observed));
    events
}

/// A listed agent as `agent_started` tells of it, when its process is this
/// sandbox's and still the one listed.
fn agent_lifecycle(agent: &Value) -> Option<vendetta_protocol::AgentLifecycle> {
    let process_key = agent["process_key"].as_str()?;
    let (_, provider, pid, start) = vendetta_protocol::process_identity(process_key)?;
    if start.is_empty() || vendetta_protocol::process::process_start(pid) != start {
        return None;
    }
    let text = |key: &str| agent[key].as_str().unwrap_or_default().to_owned();
    let shown = !text("pane").is_empty();
    Some(vendetta_protocol::AgentLifecycle {
        pid,
        start_time: start.to_owned(),
        process_key: process_key.to_owned(),
        conversation_key: text("conversation_key"),
        provider: provider.to_owned(),
        cwd: text("cwd"),
        project: text("project"),
        terminal: if shown {
            text("server_key")
        } else {
            String::new()
        },
    })
}

fn scan_agents(
    control: &mut Control,
    host: &Terminals,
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
    observed.transcripts.retain(|key, _| {
        let keep = live.contains(key.as_str());
        if !keep {
            trace(format_args!("{key} dropped: not listed"));
        }
        keep
    });
    for agent in &agents {
        let (Some(key), Some(provider), Some(session_id)) = (
            agent["process_key"].as_str(),
            agent["provider"].as_str(),
            agent["session_id"].as_str(),
        ) else {
            continue;
        };
        let Some(provider) = vendetta_base::harnesses::id_of(provider).filter(|provider| {
            vendetta_agents::agents::harness::capabilities(provider).transcripts
        }) else {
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
                provider: provider.to_owned(),
                path: None,
                resolved: Instant::now(),
                state: String::new(),
                stamp: None,
            });
        let state = agent["state"].as_str().unwrap_or_default();
        if transcript.session_id != session_id
            || transcript.path.is_none() && resolve_again(transcript, state)
        {
            transcript.session_id = session_id.to_owned();
            transcript.resolved = Instant::now();
            transcript.state = state.to_owned();
            transcript.path = transcript_path(key, provider, session_id);
            trace(format_args!(
                "{key} looked up at scan ({state}): {}",
                if transcript.path.is_some() {
                    "found"
                } else {
                    "missed"
                }
            ));
        }
        if transcript.path.is_none() {
            transcript.path = located(key, session_id);
            if transcript.path.is_some() {
                trace(format_args!("{key} found by its harness at scan"));
            }
        }
    }
}

/// Transcripts no lookup found yet, between agent scans: a harness's answer
/// is taken as soon as it came, and a miss is looked up again on its own
/// schedule rather than at the next agent scan, so a reply written meanwhile
/// is seen as it is written.
fn resolve_pending(observed: &mut Observed) {
    for (key, transcript) in &mut observed.transcripts {
        if transcript.path.is_some() || transcript.session_id.is_empty() {
            continue;
        }
        transcript.path = located(key, &transcript.session_id);
        if transcript.path.is_some() {
            trace(format_args!("{key} found by its harness"));
        } else if resolve_again(transcript, &transcript.state) {
            transcript.resolved = Instant::now();
            transcript.path = transcript_path(key, &transcript.provider, &transcript.session_id);
            trace(format_args!(
                "{key} looked up again ({}): {}",
                transcript.state,
                if transcript.path.is_some() {
                    "found"
                } else {
                    "missed"
                }
            ));
        }
    }
}

/// A line on stderr about following live agents' transcripts, when
/// `VENDETTA_TRANSCRIPT_TRACE` is set: by process key and time only.
fn trace(what: std::fmt::Arguments) {
    vendetta_instance::instance_local! {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    }
    if *ON.get_or_init(|| vendetta_instance::var_os("VENDETTA_TRANSCRIPT_TRACE").is_some()) {
        eprintln!(
            "transcript {} {what}",
            chrono::Utc::now().timestamp_millis()
        );
    }
}

/// Whether a transcript no lookup found yet is looked up again: once the
/// agent's state changes, as when the turn that writes it starts, each
/// [`RESOLVE_RUNNING`] while it runs, and each [`RESOLVE_RETRY`] otherwise.
fn resolve_again(transcript: &Transcript, state: &str) -> bool {
    let every = if state == "running" {
        RESOLVE_RUNNING
    } else {
        RESOLVE_RETRY
    };
    transcript.state != state || transcript.resolved.elapsed() >= every
}

/// Transcripts the harnesses found for live agents, by process key: the
/// conversation asked for, the answer once there is one, and whether it was
/// asked again while the harness looked, so a miss is looked for once more.
type Locating = HashMap<String, Asked>;
vendetta_instance::instance_local! {
    static LOCATING: Mutex<Option<Locating>> = Mutex::new(None);
}

struct Asked {
    session: String,
    answer: Option<Option<PathBuf>>,
    again: bool,
}

/// The transcript the harness found for this agent's conversation, once it
/// answered.
fn located(process_key: &str, session_id: &str) -> Option<PathBuf> {
    let mut locating = LOCATING.lock().unwrap();
    let locating = locating.get_or_insert_with(HashMap::new);
    match locating.get(process_key) {
        Some(asked) if asked.session == session_id && asked.answer.is_some() => {
            locating.remove(process_key)?.answer?
        }
        _ => None,
    }
}

/// Asks the agent's harness for its transcript on the `harness-calls`
/// thread; [`located`] takes the answer.
fn locate_later(process_key: &str, provider: &str, session_id: &str) {
    let (session, provider) = (session_id.to_owned(), provider.to_owned());
    locate_with(process_key, session_id, move || {
        vendetta_agents::agents::harness::resolve_session_file(&provider, &session, None)
            .ok()
            .flatten()
    });
}

/// [`locate_later`] with `find` as the harness's lookup. Asked while the
/// harness still looks, it looks once more should that miss: the file may
/// have been written since it began (a turn's first reply). An unread miss
/// is replaced by a new look; an unread find stands.
fn locate_with(
    process_key: &str,
    session_id: &str,
    find: impl Fn() -> Option<PathBuf> + Send + 'static,
) {
    let mut locating = LOCATING.lock().unwrap();
    let locating = locating.get_or_insert_with(HashMap::new);
    if let Some(asked) = locating
        .get_mut(process_key)
        .filter(|asked| asked.session == session_id)
    {
        match asked.answer {
            None => {
                asked.again = true;
                return;
            }
            Some(Some(_)) => return,
            Some(None) => {}
        }
    }
    locating.insert(
        process_key.to_owned(),
        Asked {
            session: session_id.to_owned(),
            answer: None,
            again: false,
        },
    );
    let (key, session) = (process_key.to_owned(), session_id.to_owned());
    let queued = vendetta_agents::agents::harness_link::later(move || {
        loop {
            let found = find();
            let mut locating = LOCATING.lock().unwrap();
            let Some(asked) = locating
                .get_or_insert_with(HashMap::new)
                .get_mut(&key)
                .filter(|asked| asked.session == session)
            else {
                return;
            };
            if found.is_none() && std::mem::take(&mut asked.again) {
                trace(format_args!(
                    "{key} looked for again: asked while its harness looked"
                ));
                continue;
            }
            asked.answer = Some(found);
            return;
        }
    });
    if !queued {
        locating.remove(process_key);
    }
}

fn transcript_path(process_key: &str, provider: &str, session_id: &str) -> Option<PathBuf> {
    let (server, _, pid, start) = crate::control::methods::process_identity(process_key)?;
    let recorded =
        vendetta_agents::agents::history::session_file(server, provider, pid, start, session_id);
    if recorded.is_none() {
        locate_later(process_key, provider, session_id);
    }
    recorded
}

#[cfg(test)]
mod plugin_prompt_tests;
#[cfg(test)]
mod services_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
vendetta_instance::instance_local! {
    /// This instance's worker's connections for a test's sandbox reporter.
    static REPORTER: Mutex<Option<std::sync::Arc<vendetta_people::people::sandboxes::report::Connect>>> =
        Mutex::new(None);
}

/// How a test's sandbox reporter in this instance reaches its worker, once
/// the worker serves.
#[cfg(test)]
pub(crate) fn reporter_connect() -> Option<vendetta_people::people::sandboxes::report::Connect> {
    let connect = REPORTER.lock().unwrap().clone()?;
    Some(Box::new(move || connect()))
}
