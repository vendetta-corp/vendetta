//! `vendetta coordinator run`: the control socket clients reach it on, and
//! the WebSocket on `listen` that workers dial. Each worker connection is one
//! link: its first line is `hello`, `join`, or `leave`, and after a `welcome`
//! it stays open, pinged both ways, until it ends, goes silent, or the worker
//! is removed. Everything a connection says is untrusted until its token checks.

use super::{Line, Own, enroll::Invites, leases::Leases, registry::Registry};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufReader, ErrorKind},
    net::{TcpListener, TcpStream},
    os::unix::net::{UnixListener, UnixStream},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicI32, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket, handshake::server::ErrorResponse, protocol::WebSocketConfig,
};
use vendetta_protocol::{
    Event, Frame, Subscribe, Topic, Welcome,
    rpc::coordinator::{
        CoordinatorInvite, CoordinatorRemove, ListReleases, ListReleasesReply, ListWorkers,
        ListWorkersReply, RolloutStart, RolloutStatus, RolloutStatusReply, WorkerSetIcon,
    },
};

/// How long a new connection has to say its first line.
const FIRST_LINE: Duration = Duration::from_secs(10);
/// How often a link's loop looks up from its socket while nothing comes.
pub const TICK: Duration = Duration::from_millis(500);
/// A client that reads nothing this long loses its connection.
const WRITE_DEADLINE: Duration = Duration::from_secs(5);
/// Control connections at once.
const MAX_CONTROL: usize = 64;
/// Worker connections at once, linked or arriving.
const MAX_LINKS: usize = 256;
/// How often a link looks at its worker's proxy folders.
const FOLDERS: Duration = Duration::from_secs(1);

pub struct Coordinator {
    pub registry: Registry,
    pub invites: Invites,
    pub leases: Leases,
    pub credentials: super::credentials::Credentials,
    pub rollouts: super::rollout::Rollouts,
    pub router: super::route::Router,
    pub master: super::master::Master,
    /// The coordinator's plugins: their connections are relayed (`plugins.rs`).
    pub supervision: vendetta_plugins::Supervision,
    pub shared: super::shared::Stores,
    /// Plugins installed where they are enabled (`installs.rs`), shared with
    /// the app's relay, which records the owner's confirmation.
    pub installs: Arc<super::installs::Installs>,
    pub projects: super::projects::Projects,
    pub schedules: super::schedules::Schedules,
    /// The proxies `coordinator.toml` runs, told each worker at its welcome.
    pub proxies: super::Proxies,
    /// The worker whose own Antigravity login serves the fleet, by name.
    pub agy_worker: Option<String>,
    /// Each worker's targets of them, as it last answered (`proxies.rs`).
    pub proxy_targets: super::proxies::Targets,
    /// Its own app's address, which a worker asks for (`coordinator_app`).
    pub app_url: Option<String>,
    /// `[[shared]]` and `[[placement]]`, told every link (`settings.rs`).
    pub settings: super::settings::SharedSettings,
    /// The `{ secret }` references `coordinator.toml`'s plugin tables name,
    /// told the worker each relayed connection goes to (`plugins.rs`).
    pub references: Vec<vendetta_protocol::secrets::ConfigReference>,
}

impl Coordinator {
    /// What each schedule's target is found from now.
    pub(crate) fn schedule_fleet(&self) -> super::schedules::Fleet {
        super::schedules::Fleet {
            names: self
                .registry
                .list()
                .into_iter()
                .map(|worker| (worker.name, worker.id))
                .collect(),
            master: self.master.resolve(&self.registry).map(|master| master.id),
            holders: self
                .leases
                .all()
                .into_iter()
                .filter(|grant| !grant.holder.is_empty())
                .map(|grant| (grant.job, grant.holder))
                .collect(),
        }
    }
}

/// Control connections subscribed to events.
#[derive(Default)]
struct Subscribers(Mutex<Vec<(Weak<Connection>, Vec<Topic>)>>);

impl Subscribers {
    fn publish(&self, event: &Event) {
        let topic = event.topic();
        let mut subscribers = self.0.lock().unwrap();
        subscribers.retain(|(connection, _)| connection.strong_count() > 0);
        for (connection, topics) in subscribers.iter() {
            if topics.contains(&topic)
                && let Some(connection) = connection.upgrade()
            {
                connection.event(event.clone());
            }
        }
    }
}

/// A control connection's writing half: answers, and events numbered in
/// order. A write that fails ends the connection.
pub(super) struct Connection {
    writer: Mutex<UnixStream>,
    seq: AtomicU64,
}

impl Connection {
    pub(super) fn new(stream: &UnixStream) -> Result<Arc<Self>> {
        stream.set_write_timeout(Some(WRITE_DEADLINE))?;
        Ok(Arc::new(Self {
            writer: Mutex::new(stream.try_clone()?),
            seq: AtomicU64::new(0),
        }))
    }

    pub(super) fn write(&self, frame: &Frame) {
        let mut writer = self.writer.lock().unwrap();
        if vendetta_protocol::write_frame(&mut *writer, frame).is_err() {
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
    }

    pub(super) fn event(&self, event: Event) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        self.write(&Frame::Event { seq, event });
    }
}

/// `vendetta coordinator run`: [`serve`] as its own process, which any panic
/// and SIGTERM, SIGINT, or SIGHUP end.
pub fn run() -> Result<()> {
    vendetta_protocol::exit_on_panic();
    stop_on_signals();
    serve()
}

/// The coordinator of the calling thread's folders, until a signal or [`stop`].
/// Its listeners and loops outlive it; only a test runs it without [`run`].
pub fn serve() -> Result<()> {
    let config = super::Config::load(&super::config_path())?;
    let state = super::state_directory();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&state)
        .with_context(|| format!("Make {}", state.display()))?;
    let socket_path = super::socket_path()?;
    let control = bind_control(&socket_path)?;
    let listener = TcpListener::bind(config.coordinator.listen)
        .with_context(|| format!("Listen on {}", config.coordinator.listen))?;
    let address = listener.local_addr()?;
    let subscribers = Arc::new(Subscribers::default());
    let coordinator = Arc::new(Coordinator {
        registry: Registry::open(
            state.join("workers.json"),
            vendetta_people::people::sharing::build_info(),
            {
                let subscribers = subscribers.clone();
                Box::new(move |event| subscribers.publish(event))
            },
        )?,
        invites: Invites::default(),
        leases: Leases::open(state.join("leases.json"), super::now_ms())?,
        credentials: super::credentials::Credentials::open(state.join("credentials"))?,
        rollouts: super::rollout::Rollouts::open(&state, config.coordinator.updates.clone())?,
        router: super::route::Router::default(),
        projects: super::projects::Projects::open(state.join("projects.json"))?,
        master: super::master::Master::new(
            super::config_path(),
            config.coordinator.master_worker.clone(),
        ),
        supervision: vendetta_plugins::Supervision::default(),
        references: vendetta_secrets::policy::coordinator_references(&config.plugins),
        shared: super::shared::Stores::open(&state)?,
        installs: Arc::new(super::installs::Installs::open(
            state.join("installs.json"),
        )?),
        schedules: super::schedules::Schedules::open(state.join("schedules.json"))?,
        proxies: super::proxies::offered(&config.plugins),
        agy_worker: super::proxies::agy_worker(&config.plugins),
        proxy_targets: Default::default(),
        app_url: super::app_url(&config.plugins),
        settings: super::settings::SharedSettings::new(
            super::config_path(),
            config.shared.clone(),
            config.placement.clone(),
        ),
    });
    {
        let coordinator = coordinator.clone();
        vendetta_instance::Builder::new()
            .name("coordinator control".into())
            .spawn(move || accept_control(control, coordinator, subscribers))?;
    }
    {
        let coordinator = coordinator.clone();
        vendetta_instance::Builder::new()
            .name("coordinator link".into())
            .spawn(move || accept_links(listener, coordinator))?;
    }
    {
        let coordinator = coordinator.clone();
        vendetta_instance::Builder::new()
            .name("coordinator rollout".into())
            .spawn(move || {
                let heartbeat = vendetta_protocol::Heartbeat::new(
                    "Coordinator rollout",
                    Duration::from_secs(900),
                );
                loop {
                    heartbeat.beat();
                    coordinator.rollouts.tick(&coordinator.registry);
                    thread::sleep(TICK);
                }
            })?;
    }
    super::plugins::copy_devices(coordinator.clone())?;
    // Its plugins relay to a worker: they start once the first one links.
    super::plugins::plugins(&config)?;
    {
        let (coordinator, config, socket_path) =
            (coordinator.clone(), config.clone(), socket_path.clone());
        vendetta_instance::Builder::new()
            .name("coordinator plugins".into())
            .spawn(move || {
                while coordinator.router.all().is_empty() {
                    thread::sleep(Duration::from_millis(100));
                }
                // The app starts with the Master's worker's devices, if it tells them soon;
                // without an app the plugins start at once.
                super::plugins::wait_adopted(if config.plugins.contains_key("app") {
                    Duration::from_secs(10)
                } else {
                    Duration::ZERO
                });
                match super::plugins::start(&config, &socket_path, &coordinator.supervision) {
                    // Kept for the coordinator's life: dropping it ends them.
                    Ok(supervisor) => loop {
                        let _ = &supervisor;
                        thread::park();
                    },
                    Err(error) => {
                        eprintln!("Coordinator: its plugins did not start: {error:#}");
                        std::process::exit(1);
                    }
                }
            })?;
    }
    eprintln!(
        "Coordinator running (pid {}): workers link at ws://{address}/v1/worker, control socket {}",
        std::process::id(),
        socket_path.display()
    );
    let heartbeat = vendetta_protocol::Heartbeat::new("Coordinator", Duration::from_secs(60));
    loop {
        heartbeat.beat();
        if let Some(signal) = stopping() {
            // Said, so a coordinator that ended is never a mystery in its log.
            eprintln!("Coordinator: stopping on {signal}");
            return Ok(());
        }
        coordinator.master.refresh();
        coordinator.settings.refresh();
        // The Master or a lease moved, or a worker left: schedules follow.
        if let Err(error) = coordinator
            .schedules
            .retarget(&coordinator.schedule_fleet())
        {
            eprintln!("Coordinator: moving schedules: {error:#}");
        }
        // In short steps, so a signal stops it at once, never a poll later:
        // a coordinator started right after must not find this one still up.
        let until = Instant::now() + super::master::every();
        while stopping().is_none() && Instant::now() < until {
            thread::sleep(STOP_CHECK);
        }
    }
}

/// How soon the main loop sees a signal.
const STOP_CHECK: Duration = Duration::from_millis(50);

/// The signal that asked the coordinator to stop, if one did.
static STOP: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_stop(signal: i32) {
    STOP.store(signal, Ordering::Release);
}

/// SIGTERM, SIGINT, and SIGHUP stop the coordinator, which says which:
/// a terminal or session that closes ends it with a line, not in silence.
fn stop_on_signals() {
    // SAFETY: the handler only stores to an atomic.
    unsafe {
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::signal(signal, on_stop as *const () as libc::sighandler_t);
        }
    }
}

#[cfg(feature = "test-hooks")]
vendetta_instance::instance_local! {
    /// [`stop`] asked this instance's coordinator to stop.
    static STOPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
}

/// Has the calling thread's instance's [`serve`] return within [`STOP_CHECK`]:
/// a test's, whose coordinator runs in its own process.
#[cfg(feature = "test-hooks")]
pub fn stop() {
    STOPPED.store(true, Ordering::Release);
}

fn stopping() -> Option<&'static str> {
    #[cfg(feature = "test-hooks")]
    if STOPPED.load(Ordering::Acquire) {
        return Some("stop");
    }
    match STOP.load(Ordering::Acquire) {
        0 => None,
        libc::SIGTERM => Some("SIGTERM"),
        libc::SIGINT => Some("SIGINT"),
        libc::SIGHUP => Some("SIGHUP"),
        _ => Some("a signal"),
    }
}

use std::os::unix::fs::DirBuilderExt;

/// The control socket, unless a coordinator of this state answers on it already.
fn bind_control(path: &std::path::Path) -> Result<UnixListener> {
    let parent = path.parent().context("A socket has a folder")?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    vendetta_protocol::bind_private_socket(path, "A coordinator")
}

fn accept_control(
    listener: UnixListener,
    coordinator: Arc<Coordinator>,
    subscribers: Arc<Subscribers>,
) {
    let open = Arc::new(AtomicU64::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if open.load(Ordering::Acquire) >= MAX_CONTROL as u64 {
            continue;
        }
        open.fetch_add(1, Ordering::AcqRel);
        let (coordinator, subscribers, open) =
            (coordinator.clone(), subscribers.clone(), open.clone());
        let _ = vendetta_instance::Builder::new()
            .name("coordinator client".into())
            .spawn(move || {
                if let Err(error) = control_connection(stream, &coordinator, &subscribers) {
                    eprintln!("Coordinator: a client: {error:#}");
                }
                open.fetch_sub(1, Ordering::AcqRel);
            });
    }
}

fn control_connection(
    stream: UnixStream,
    coordinator: &Arc<Coordinator>,
    subscribers: &Subscribers,
) -> Result<()> {
    let (peer, uid) = vendetta_protocol::process::peer(&stream)?;
    ensure!(uid == unsafe { libc::getuid() }, "A client of another user");
    // The coordinator's own app or ntfy: relayed to a worker.
    if let Some(plugin) = coordinator.supervision.plugin(peer)
        && vendetta_base::link::wire::relayed(&plugin).is_some()
    {
        return super::plugins::relay(stream, &plugin, coordinator);
    }
    // The coordinator's Claude and git proxies: answered here.
    if let Some(plugin) = coordinator.supervision.plugin(peer)
        && super::proxies::is_proxy(&plugin)
    {
        return super::proxies::serve(stream, &plugin, coordinator);
    }
    let connection = Connection::new(&stream)?;
    let gate = vendetta_agents::agents::owner::Gate::new(peer);
    let mut reader = BufReader::new(stream);
    while let Some(frame) = vendetta_protocol::read_frame(&mut reader)? {
        let Frame::Request { id, method, params } = frame else {
            continue;
        };
        let result = (|| -> Result<Value> {
            match method.as_str() {
                "hello" => Ok(serde_json::to_value(Welcome {
                    protocol: vendetta_protocol::PROTOCOL,
                    tmux_socket: Default::default(),
                    build: coordinator.registry.build().clone(),
                })?),
                // Another plugin of the coordinator's reading a `{ secret }` its table names.
                vendetta_protocol::secrets::SECRET_CONFIG => {
                    let plugin = coordinator
                        .supervision
                        .plugin(peer)
                        .context("secret_config is a plugin's")?;
                    super::plugins::secret_config(coordinator, &plugin, params)
                }
                "subscribe" => {
                    let subscribe: Subscribe = serde_json::from_value(params)?;
                    subscribers
                        .0
                        .lock()
                        .unwrap()
                        .push((Arc::downgrade(&connection), subscribe.topics));
                    Ok(json!({}))
                }
                "list_workers" => {
                    let _: ListWorkers = serde_json::from_value(params)?;
                    let mut workers = coordinator.registry.list();
                    let sandboxes = linked_sandboxes(coordinator);
                    for worker in &mut workers {
                        worker.leases = coordinator.leases.held_by(&worker.id);
                        worker.sandboxes = sandboxes.get(&worker.id).cloned().unwrap_or_default();
                    }
                    Ok(serde_json::to_value(ListWorkersReply { workers })?)
                }
                "coordinator_invite" => {
                    owner(&gate, &method)?;
                    let invite: CoordinatorInvite = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        coordinator.invites.invite(invite.name)?,
                    )?)
                }
                "list_releases" => {
                    owner(&gate, &method)?;
                    let _: ListReleases = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(ListReleasesReply {
                        releases: coordinator.rollouts.list(),
                    })?)
                }
                "rollout_start" => {
                    owner(&gate, &method)?;
                    let start: RolloutStart = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(
                        coordinator
                            .rollouts
                            .start(&coordinator.registry, &start.revision)?,
                    )?)
                }
                "rollout_status" => {
                    let _: RolloutStatus = serde_json::from_value(params)?;
                    Ok(serde_json::to_value(RolloutStatusReply {
                        rollout: coordinator.rollouts.status(),
                    })?)
                }
                "worker_set_icon" => {
                    owner(&gate, &method)?;
                    let set: WorkerSetIcon = serde_json::from_value(params)?;
                    coordinator.registry.set_icon(&set.id, set.icon)?;
                    Ok(json!({}))
                }
                "coordinator_remove" => {
                    owner(&gate, &method)?;
                    let remove: CoordinatorRemove = serde_json::from_value(params)?;
                    remove_worker(coordinator, &remove.id)?;
                    Ok(serde_json::to_value(
                        vendetta_protocol::rpc::control::Done {},
                    )?)
                }
                _ => bail!(
                    "Unknown method {method}: this is a coordinator, which serves list_workers, worker_set_icon, coordinator_invite, coordinator_remove, list_releases, rollout_start, and rollout_status"
                ),
            }
        })();
        connection.write(&Frame::response(id, result, "The answer is too large"));
    }
    Ok(())
}

/// Each linked worker's sandboxes as its `list_sandboxes` says, `outdated`
/// when made from another image than that worker's install; one slow to
/// answer is left out.
fn linked_sandboxes(
    coordinator: &Coordinator,
) -> std::collections::HashMap<String, Vec<vendetta_protocol::rpc::coordinator::WorkerSandbox>> {
    let Ok(listed) =
        coordinator
            .router
            .handle("", "fleet_list", json!({"method": "list_sandboxes"}))
    else {
        return Default::default();
    };
    listed["workers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|worker| {
            let sandboxes = worker["result"]["sandboxes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|sandbox| sandbox["name"] != vendetta_protocol::rpc::projects::HOST)
                .map(
                    |sandbox| vendetta_protocol::rpc::coordinator::WorkerSandbox {
                        name: sandbox["name"].as_str().unwrap_or_default().to_owned(),
                        state: sandbox["state"].as_str().unwrap_or_default().to_owned(),
                        version: None,
                        outdated: sandbox["outdated"] == true,
                    },
                )
                .collect();
            Some((worker["id"].as_str()?.to_owned(), sandboxes))
        })
        .collect()
}

/// The owner, on a coordinator: a caller no agent runs (docs/dev/coordinator.md).
fn owner(gate: &vendetta_agents::agents::owner::Gate, method: &str) -> Result<()> {
    gate.not_agent()
        .map_err(|refusal| anyhow::anyhow!("{method} is the owner's: {refusal}"))
}

fn accept_links(listener: TcpListener, coordinator: Arc<Coordinator>) {
    let open = Arc::new(AtomicU64::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if open.load(Ordering::Acquire) >= MAX_LINKS as u64 {
            continue;
        }
        open.fetch_add(1, Ordering::AcqRel);
        let (coordinator, open) = (coordinator.clone(), open.clone());
        let _ = vendetta_instance::Builder::new()
            .name("coordinator worker".into())
            .spawn(move || {
                if let Err(error) = link(stream, &coordinator) {
                    eprintln!("Coordinator: a worker's link: {error:#}");
                }
                open.fetch_sub(1, Ordering::AcqRel);
            });
    }
}

pub(crate) fn websocket_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(vendetta_link::MAX_LINE))
        .max_frame_size(Some(vendetta_link::MAX_LINE))
}

pub fn send(
    socket: &mut WebSocket<impl std::io::Read + std::io::Write>,
    line: &Line,
) -> Result<()> {
    let bytes = line.to_vec()?;
    socket.send(Message::text(String::from_utf8(bytes)?))?;
    Ok(())
}

/// The next line, `None` at a timeout (the socket's read timeout) or a clean close.
pub fn receive(
    socket: &mut WebSocket<impl std::io::Read + std::io::Write>,
) -> Result<Option<Line>, Ended> {
    match socket.read() {
        Ok(Message::Text(text)) => Line::parse(text.as_bytes())
            .map(Some)
            .map_err(|error| Ended::Error(error.context("Invalid link line"))),
        Ok(Message::Close(_)) => Err(Ended::Closed),
        Ok(_) => Ok(None),
        Err(tungstenite::Error::Io(error))
            if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
        {
            Ok(None)
        }
        Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
            Err(Ended::Closed)
        }
        Err(error) => Err(Ended::Error(error.into())),
    }
}

/// Why a link's socket ended.
pub enum Ended {
    Closed,
    Error(anyhow::Error),
}

impl From<Ended> for anyhow::Error {
    fn from(ended: Ended) -> Self {
        match ended {
            Ended::Closed => anyhow::anyhow!("The link closed"),
            Ended::Error(error) => error,
        }
    }
}

/// The first line, within [`FIRST_LINE`].
pub fn first(socket: &mut WebSocket<TcpStream>) -> Result<Line> {
    let deadline = Instant::now() + FIRST_LINE;
    loop {
        if let Some(line) = receive(socket)? {
            return Ok(line);
        }
        ensure!(Instant::now() < deadline, "No first line");
    }
}

/// A link's connection as either end runs it once welcome: short reads
/// and writes, which `link::drive` takes turns with.
pub fn prepare(stream: &TcpStream) -> Result<()> {
    // Short: `drive` waits on the socket, and reads only once it has bytes.
    stream.set_read_timeout(Some(Duration::from_millis(5)))?;
    stream.set_write_timeout(Some(Duration::from_millis(50)))?;
    stream.set_nodelay(true)?;
    Ok(())
}

// tungstenite gives the handshake callback its error type.
#[allow(clippy::result_large_err)]
fn link(stream: TcpStream, coordinator: &Arc<Coordinator>) -> Result<()> {
    // Until the link runs: a first line and one-off exchanges, whole.
    stream.set_read_timeout(Some(TICK))?;
    stream.set_write_timeout(Some(vendetta_link::WRITE_DEADLINE))?;
    stream.set_nodelay(true)?;
    let callback = |request: &tungstenite::handshake::server::Request,
                    response: tungstenite::handshake::server::Response|
     -> Result<_, ErrorResponse> {
        if request.uri().path() == "/v1/worker" {
            Ok(response)
        } else {
            let mut refused = ErrorResponse::new(Some("Not found".into()));
            *refused.status_mut() = tungstenite::http::StatusCode::NOT_FOUND;
            Err(refused)
        }
    };
    let mut socket = handshake(stream, callback)?;
    let answer = |socket: &mut WebSocket<TcpStream>, own: Own| {
        let _ = send(socket, &Line::Other(own));
        let _ = socket.close(None);
        let _ = socket.flush();
    };
    let hello = match first(&mut socket)? {
        Line::Other(Own::Hello(hello)) => hello,
        Line::Other(Own::Join(join)) => {
            let own = match coordinator.invites.join(&coordinator.registry, join) {
                Ok(joined) => {
                    coordinator.credentials.workers_changed();
                    Own::Joined(joined)
                }
                Err(error) => Own::Refused {
                    error: format!("{error:#}"),
                },
            };
            answer(&mut socket, own);
            return Ok(());
        }
        Line::Other(Own::Upload {
            worker_id,
            token,
            release,
        }) => {
            let own = match coordinator.registry.authenticated(&worker_id, &token) {
                Some(record) => match coordinator.rollouts.upload(
                    &coordinator.registry,
                    &record,
                    release,
                    &mut socket,
                ) {
                    Ok(name) => Own::Uploaded { name },
                    Err(error) => Own::Refused {
                        error: format!("{error:#}"),
                    },
                },
                None => Own::Refused {
                    error: "Unknown worker or revoked token".into(),
                },
            };
            answer(&mut socket, own);
            return Ok(());
        }
        Line::Other(Own::Fetch {
            worker_id,
            token,
            revision,
        }) => {
            let fetched = match coordinator.registry.authenticated(&worker_id, &token) {
                Some(record) => coordinator.rollouts.fetch(&record, &revision, &mut socket),
                None => Err(anyhow::anyhow!("Unknown worker or revoked token")),
            };
            match fetched {
                Ok(()) => {
                    let _ = socket.close(None);
                    let _ = socket.flush();
                }
                Err(error) => answer(
                    &mut socket,
                    Own::Refused {
                        error: format!("{error:#}"),
                    },
                ),
            }
            return Ok(());
        }
        Line::Other(Own::UpdateReport {
            worker_id,
            token,
            revision,
            state,
            error,
        }) => {
            let own = if coordinator
                .registry
                .authenticated(&worker_id, &token)
                .is_some()
            {
                coordinator
                    .rollouts
                    .report(&worker_id, &revision, &state, error);
                Own::Noted
            } else {
                Own::Refused {
                    error: "Unknown worker or revoked token".into(),
                }
            };
            answer(&mut socket, own);
            return Ok(());
        }
        Line::Other(Own::Leave { worker_id, token }) => {
            let own = match coordinator
                .registry
                .leave(&worker_id, &token)
                .and_then(|()| coordinator.leases.drop_worker(&worker_id))
                .and_then(|()| coordinator.projects.drop_worker(&worker_id))
                .and_then(|()| coordinator.credentials.drop_worker(&worker_id))
            {
                Ok(()) => Own::Left,
                Err(error) => Own::Refused {
                    error: format!("{error:#}"),
                },
            };
            answer(&mut socket, own);
            return Ok(());
        }
        _ => {
            answer(
                &mut socket,
                Own::Refused {
                    error: "A link starts with hello, join, leave, upload, fetch, or update_report"
                        .into(),
                },
            );
            return Ok(());
        }
    };
    let id = hello.worker_id.clone();
    let session = match coordinator.registry.link(&hello) {
        Ok(session) => session,
        Err(error) => {
            answer(
                &mut socket,
                Own::Refused {
                    error: format!("{error:#}"),
                },
            );
            return Ok(());
        }
    };
    if let Some(plugins) = &hello.plugins_state {
        coordinator
            .installs
            .report(&id, &hello_name(coordinator, &id), plugins);
    }
    let result = session_loop(
        &mut socket,
        coordinator,
        &id,
        &hello_name(coordinator, &id),
        session,
    );
    if !coordinator.registry.holds(&id, session)
        && coordinator.registry.list().iter().all(|w| w.id != id)
    {
        answer(
            &mut socket,
            Own::Refused {
                error: "This worker was removed: join again".into(),
            },
        );
    } else {
        let _ = socket.close(None);
        let _ = socket.flush();
    }
    coordinator.registry.unlink(&id, session);
    result
}

fn handshake<C: tungstenite::handshake::server::Callback>(
    stream: TcpStream,
    callback: C,
) -> Result<WebSocket<TcpStream>> {
    let deadline = Instant::now() + FIRST_LINE;
    let mut attempt =
        tungstenite::accept_hdr_with_config(stream, callback, Some(websocket_config()));
    loop {
        match attempt {
            Ok(socket) => return Ok(socket),
            Err(tungstenite::HandshakeError::Interrupted(middle)) => {
                ensure!(Instant::now() < deadline, "The handshake took too long");
                attempt = middle.handshake();
            }
            Err(tungstenite::HandshakeError::Failure(error)) => return Err(error.into()),
        }
    }
}

fn hello_name(coordinator: &Coordinator, id: &str) -> String {
    coordinator
        .registry
        .list()
        .into_iter()
        .find(|worker| worker.id == id)
        .map(|worker| worker.name)
        .unwrap_or_default()
}

/// A linked worker: welcome, then the link both ways until it ends, goes
/// silent, or the worker is removed or relinks.
/// A call from worker `id` on a channel it opened: the fleet's (`route.rs`),
/// the projects' (`projects.rs`), or its leases' (`leases.rs`).
fn worker_call(coordinator: &Coordinator, id: &str, method: &str, params: Value) -> Result<Value> {
    if method == "fleet_master" {
        let master = coordinator
            .master
            .resolve(&coordinator.registry)
            .context("master_unknown: no worker runs the Master")?;
        return coordinator.router.master(id, &master.id, params);
    }
    if method == "fleet_chats_deleted" {
        return super::plugins::chats_deleted(coordinator, id, &params);
    }
    if method.starts_with("fleet_") {
        return coordinator.router.handle(id, method, params);
    }
    if method.starts_with("shared_") {
        return coordinator
            .shared
            .serve(id, &hello_name(coordinator, id), method, &params);
    }
    if method.starts_with("projects_") {
        // The projects a schedule runs in, which keep their records.
        let scheduled = coordinator
            .schedules
            .records()
            .1
            .into_iter()
            .filter_map(|record| Some(record.schedule.placement?.project_id))
            .collect();
        let (answer, changed) = coordinator.projects.serve(
            &coordinator.registry.list(),
            &scheduled,
            id,
            method,
            params,
        )?;
        if changed {
            coordinator
                .router
                .event(id, vendetta_protocol::Event::Projects);
        }
        return Ok(answer);
    }
    if let Some(answer) = hosts_call(coordinator, id, method, &params)? {
        return Ok(answer);
    }
    match method {
        // Asked once per link; a worker whose coordinator predates it hears
        // "Unknown method" and knows of no app.
        "coordinator_app" => return Ok(json!({ "app_url": coordinator.app_url })),
        // What its app shows of the fleet, kept for while the link is down.
        "list_workers" => {
            return Ok(serde_json::to_value(ListWorkersReply {
                workers: coordinator.registry.list(),
            })?);
        }
        // The owner's, whom the asking worker checked; a host another worker made runs agents
        // the owner did not vouch for, and sets none.
        "worker_set_icon" => {
            ensure!(
                !coordinator.registry.provisioned(id),
                "admin_only: worker {id} runs on a host another worker made, and sets no icons"
            );
            let set: WorkerSetIcon = serde_json::from_value(params)?;
            coordinator.registry.set_icon(&set.id, set.icon)?;
            return Ok(json!({}));
        }
        "schedules_commit" => {
            let fleet = coordinator.schedule_fleet();
            return Ok(serde_json::to_value(
                coordinator.schedules.commit(id, params, &fleet)?,
            )?);
        }
        "schedules_claim" => {
            let claimed = coordinator
                .schedules
                .claim(id, params)
                .inspect_err(|error| {
                    eprintln!("Coordinator: a schedule claim of worker {id}: {error:#}");
                })?;
            return Ok(json!({ "version": claimed }));
        }
        _ => {}
    }
    if let Some(answer) = super::credentials::serve(coordinator, id, method, params.clone())? {
        return Ok(answer);
    }
    let before = coordinator.leases.version();
    let result = super::leases::serve(coordinator, id, method, params);
    if coordinator.leases.version() != before {
        coordinator.registry.changed();
    }
    result
}

/// A worker's calls about the hosts it makes: an invite for one, the
/// workers it made, and removing one of those. Its own only; the worker
/// asks them for its owner alone (`crates/people/src/hosts/`).
fn hosts_call(
    coordinator: &Coordinator,
    id: &str,
    method: &str,
    params: &Value,
) -> Result<Option<Value>> {
    use vendetta_protocol::rpc::hosts::{
        CoordinatorInviteFor, CoordinatorProvisioned, CoordinatorRemoveProvisioned,
        ProvisionedWorkers,
    };
    let answer = match method {
        "coordinator_invite_for" => {
            let asked: CoordinatorInviteFor = serde_json::from_value(params.clone())?;
            ensure!(
                asked.provisioned_by == id,
                "A worker asks an invite for its own host only"
            );
            // A worker on a made host makes none itself.
            coordinator
                .registry
                .refuse_provisioned(id, "makes no hosts")?;
            serde_json::to_value(coordinator.invites.invite_for(asked.name, id)?)?
        }
        "coordinator_provisioned" => {
            let _: CoordinatorProvisioned = serde_json::from_value(params.clone())?;
            serde_json::to_value(ProvisionedWorkers {
                workers: coordinator.registry.provisioned_by(id),
            })?
        }
        "coordinator_remove_provisioned" => {
            let remove: CoordinatorRemoveProvisioned = serde_json::from_value(params.clone())?;
            let made = coordinator
                .registry
                .provisioned_by(id)
                .iter()
                .any(|worker| worker.id == remove.id);
            ensure!(made, "Worker {} is not one this worker made", remove.id);
            remove_worker(coordinator, &remove.id)?;
            json!({})
        }
        _ => return Ok(None),
    };
    Ok(Some(answer))
}

/// Removes an enrolled worker: its token refused, its leases, projects'
/// places, and sealed keys gone.
fn remove_worker(coordinator: &Coordinator, id: &str) -> Result<()> {
    ensure!(
        coordinator.registry.remove(id)?,
        "No worker {id} is enrolled"
    );
    coordinator.leases.drop_worker(id)?;
    coordinator.projects.drop_worker(id)?;
    coordinator.credentials.drop_worker(id)?;
    coordinator.installs.drop_worker(id);
    Ok(())
}

fn session_loop(
    socket: &mut WebSocket<TcpStream>,
    coordinator: &Arc<Coordinator>,
    id: &str,
    name: &str,
    session: u64,
) -> Result<()> {
    let mut master_told = coordinator.master.resolve(&coordinator.registry);
    send(
        socket,
        &Line::Other(Own::Welcome {
            worker_id: id.to_owned(),
            build: coordinator.registry.build().clone(),
            master: master_told.clone(),
            proxies: super::Proxies {
                serves_agy: coordinator.agy_worker.as_deref() == Some(name),
                ..coordinator.proxies.clone()
            },
        }),
    )?;
    socket
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(50)))?;
    let accept = {
        let (coordinator, id) = (Arc::downgrade(coordinator), id.to_owned());
        Box::new(move || -> Result<UnixStream> {
            let (near, far) = UnixStream::pair()?;
            let (coordinator, id) = (coordinator.clone(), id.clone());
            vendetta_instance::Builder::new()
                .name("coordinator fleet".into())
                .spawn(move || {
                    let _ = super::link::serve_frames(far, move |method, params| {
                        let coordinator = coordinator
                            .upgrade()
                            .context("The coordinator is stopping")?;
                        worker_call(&coordinator, &id, method, params)
                    });
                })?;
            Ok(near)
        })
    };
    let on_event = {
        let (coordinator, id) = (Arc::downgrade(coordinator), id.to_owned());
        Box::new(move |event| {
            if let Some(coordinator) = coordinator.upgrade() {
                // Its proxy targets may have changed: the proxies ask again.
                if matches!(event, Event::ProxyTargets | Event::Sandboxes) {
                    coordinator.proxy_targets.changed();
                }
                coordinator.router.event(&id, event);
            }
        })
    };
    let (link, lines) = super::link::Link::new(vendetta_link::Side::Listener, accept, on_event);
    let mut told = 0;
    // The shared stores' versions this link last heard: none yet.
    let mut shared_told: [Option<u64>; 2] = [None, None];
    let mut settings_told: Option<u64> = None;
    let mut installs_told: Option<u64> = None;
    let mut schedules_told = 0;
    let mut credentials_told = 0;
    // Its own link changed the list: it asks once linked, not again for that.
    let mut workers_told = coordinator.registry.version();
    coordinator.router.add(id, name, link.clone());
    super::proxies::linked(coordinator, id);
    let mut folders_told = super::proxies::Told::default();
    let mut folders_at = Instant::now() - FOLDERS;
    // Every other worker rereads: this one's agents joined the fleet.
    for event in [Event::Agents, Event::History, Event::Sandboxes] {
        coordinator.router.event(id, event);
    }
    prepare(socket.get_ref())?;
    let fd = std::os::fd::AsRawFd::as_raw_fd(socket.get_ref());
    let result = super::link::drive(
        socket,
        fd,
        TICK,
        &link,
        &lines,
        |other| match other {
            Own::Paired { devices, web_push } => {
                if let Err(error) =
                    super::plugins::adopt(coordinator, id, &devices, web_push.as_ref())
                {
                    eprintln!("Coordinator: {name}'s devices: {error:#}");
                }
                Ok(())
            }
            Own::PluginsState(plugins) => {
                coordinator.installs.report(id, name, &plugins);
                Ok(())
            }
            Own::Reads { reads } => {
                if let Err(error) = super::plugins::take_reads(&reads) {
                    eprintln!("Coordinator: {name}'s read markers: {error:#}");
                }
                Ok(())
            }
            // A connection to one of its own proxy targets, never another's.
            Own::Connect { s, target, socket } => {
                match target.strip_prefix("tools:") {
                    // Another gateway's, this worker's tools plugin asking.
                    Some(provider) => {
                        super::tools::pipe(coordinator, id, &link, s, provider, &socket)
                    }
                    None => super::proxies::connect(coordinator, id, &link, s, &target, &socket),
                }
                Ok(())
            }
            other => bail!("Unexpected line from a linked worker: {other:?}"),
        },
        || {
            // What this worker is told on its link: the grants when they
            // change, its part in a rollout, and the Master's worker.
            // The workers changed, as one linked or its icon: it asks again.
            let workers = coordinator.registry.version();
            if workers != workers_told {
                workers_told = workers;
                link.event(&Event::Workers);
            }
            let leases = coordinator.leases.version();
            if leases != told {
                told = leases;
                link.send(&Line::Other(Own::Leases {
                    grants: coordinator.leases.all(),
                }))?;
            }
            // Every schedule, whenever they change: the worker's cache.
            if coordinator.schedules.version() != schedules_told {
                let (version, records) = coordinator.schedules.records();
                schedules_told = version;
                link.send(&Line::Other(Own::Schedules { version, records }))?;
            }
            for own in coordinator.rollouts.take(id) {
                link.send(&Line::Other(own))?;
            }
            let credentials = coordinator.credentials.version();
            if credentials != credentials_told {
                credentials_told = credentials;
                link.send(&Line::Other(Own::Credentials {
                    versions: coordinator.credentials.versions(),
                }))?;
            }
            // The Master's worker moved: this worker hears it at once.
            let now = coordinator.master.resolve(&coordinator.registry);
            if now != master_told {
                link.send(&Line::Other(Own::Master(now.clone())))?;
                master_told = now;
            }
            // Its proxy targets' folders, for it to mirror, when they change.
            if folders_at.elapsed() >= FOLDERS {
                folders_at = Instant::now();
                if let Some(own) = folders_told.next(coordinator, id) {
                    link.send(&Line::Other(own))?;
                }
            }
            // Teams and mutes, whole, at first and whenever one changes.
            for (index, version) in coordinator.shared.versions().into_iter().enumerate() {
                if shared_told[index] != Some(version) {
                    let (store, version, value) = coordinator.shared.whole(index);
                    link.send(&Line::Other(Own::Shared {
                        store: store.to_owned(),
                        version,
                        value,
                    }))?;
                    shared_told[index] = Some(version);
                }
            }
            // Shared settings and placement rules, at first and on each change.
            if settings_told != Some(coordinator.settings.version()) {
                let held = coordinator.settings.held();
                settings_told = Some(held.version);
                link.send(&Line::Other(Own::SharedSettings {
                    version: held.version,
                    name: name.to_owned(),
                    entries: held.entries,
                    placement: held.placement,
                }))?;
            }
            // Plugins installed where enabled, at first and on each change.
            if installs_told != Some(coordinator.installs.version()) {
                let installs = coordinator.installs.whole();
                installs_told = Some(installs.version);
                link.send(&Line::Other(Own::Installs(installs)))?;
            }
            Ok(coordinator.registry.holds(id, session))
        },
    );
    coordinator.router.remove(id, &link);
    coordinator.proxy_targets.changed();
    // And again: its agents left the fleet.
    for event in [Event::Agents, Event::History, Event::Sandboxes] {
        coordinator.router.event(id, event);
    }
    result
}
