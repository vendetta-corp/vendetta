//! `vendetta coordinator run`: the control socket clients reach it on, and
//! the WebSocket on `listen` that workers dial. Each worker connection is one
//! link: its first line is `hello`, `join`, or `leave`, and after a `welcome`
//! it stays open, pinged both ways, until it ends, goes silent, or the worker
//! is removed. Everything a connection says is untrusted until its token checks.
//! No connection holds a thread while it waits: clients, links, and the
//! channels workers open are parked in pollers and served from three pools
//! ([`Pools`]).

use super::{
    Line, Own,
    clients::{Clients, Subscribers},
    enroll::Invites,
    leases::Leases,
    registry::Registry,
    session::Session,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    io::ErrorKind,
    net::{TcpListener, TcpStream},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicI32, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket, handshake::server::ErrorResponse, protocol::WebSocketConfig,
};
use vendetta_base::{
    conduit::Outgoing,
    link::Calls,
    park::{Park, Pool},
};
use vendetta_protocol::rpc::coordinator::{
    FleetCall, ListWorkersReply, PluginInstallConfirm, PluginInstallRetry, PluginInstalls,
    PluginRuns, WorkerSetIcon,
};
use vendetta_protocol::{rpc::homes::redirect, worker_identity, worker_key};

/// How long a new connection has to say its first line.
const FIRST_LINE: Duration = Duration::from_secs(10);
/// How often a link's loop looks up from its socket while nothing comes.
pub const TICK: Duration = Duration::from_millis(500);
/// Control connections at once.
const MAX_CONTROL: usize = 64;
/// Worker connections at once, linked or arriving.
const MAX_LINKS: usize = 256;
/// How often a link looks at its worker's proxy folders.
pub(super) const FOLDERS: Duration = Duration::from_secs(1);
/// Calls on the channels workers open answered at once at most: past them
/// a call waits for one to end.
const CALLS: usize = 64;
/// How long a pool's thread no job needs waits before it ends.
const POOL_KEEP: Duration = Duration::from_secs(10);
/// Threads each pool keeps however idle.
const POOL_WARM: usize = 1;
/// Threads a pool starts at once for jobs ready together; past them, one
/// more each [`POOL_GROW_AFTER`] while a job waits.
const POOL_QUICK: usize = 4;
const POOL_GROW_AFTER: Duration = Duration::from_millis(2);
/// A parked connection never lets go of anything for being idle.
const NEVER_IDLE: Duration = Duration::from_secs(365 * 24 * 3600);

/// The coordinator's threads, as many as are busy plus one kept warm each.
/// Links have a pool of their own, which also reads the channels workers
/// open and answers their `hello`: a call waiting on a worker never holds up
/// the link that brings its answer. Clients have theirs, and the channels'
/// calls theirs, capped: calls stuck on one slow worker hold up neither
/// another worker's link and channels nor any client.
struct Pools {
    links: Arc<Pool>,
    clients: Arc<Pool>,
    calls: Arc<Pool>,
}

impl Pools {
    /// Answering `calls` of the channels' calls at once at most.
    fn new(calls: usize) -> Self {
        let pool = |name, most| {
            Pool::new(
                name,
                POOL_KEEP,
                POOL_WARM,
                POOL_QUICK,
                vendetta_protocol::timer("COORDINATOR_POOL_GROW", POOL_GROW_AFTER),
                most,
                false,
            )
        };
        Self {
            links: pool("coord-link", usize::MAX),
            clients: pool("coord-cli", usize::MAX),
            calls: pool("coord-call", calls),
        }
    }
}

pub struct SuspendedPipeEntry {
    pub pipe: vendetta_link::pipes::SuspendedPipe,
    pub expires: Instant,
}

pub(super) fn suspend_ttl() -> Duration {
    vendetta_protocol::timer("PIPE_TTL", Duration::from_secs(30))
}

#[derive(Default, Serialize, Deserialize)]
struct CoordinatorHandoverMeta {
    pipes: Vec<(String, vendetta_link::pipes::SuspendedPipeMeta)>,
    known: HashMap<String, (Vec<Value>, Vec<Value>)>,
}

fn coordinator_handover_path() -> PathBuf {
    super::state_directory().join("h-co.sock")
}

pub struct Coordinator {
    pub registry: Arc<Registry>,
    pub invites: Invites,
    pub leases: Leases,
    pub credentials: super::credentials::Credentials,
    /// The state files run-once plugins go on with elsewhere (`plugin_state.rs`).
    pub plugin_state: super::plugin_state::PluginState,
    pub rollouts: super::rollout::Rollouts,
    pub router: super::route::Router,
    pub master: super::master::Master,
    /// The coordinator's plugins: their connections are relayed (`plugins.rs`).
    pub supervision: vendetta_plugins::Supervision,
    pub shared: super::shared::Stores,
    /// Plugins installed where they are enabled (`installs.rs`), shared with
    /// the app's relay, which records the owner's confirmation.
    pub installs: Arc<super::installs::Installs>,
    /// Deleted agents whose chats its app may still hold.
    pub deleted_chats: super::deleted_chats::DeletedChats,
    /// Where the chats live that were moved.
    pub homes: super::homes::Homes,
    /// The deletions that wait for a worker that is off.
    pub deletions: super::waiting_deletions::WaitingDeletions,
    /// The workers' message logs, copied.
    pub message_logs: Arc<super::message_logs::MessageLogs>,
    /// The group chats, kept here.
    pub groups: super::groups::Kept,
    /// Whether it runs an app of its own.
    pub runs_app: bool,
    /// Where that app is relayed to, while it is connected.
    pub app_relay: std::sync::Mutex<Option<super::plugins::AppRelay>>,
    /// The one worker all of a plugin's connections go to, by plugin.
    pub relays: super::plugins::Relays,
    /// Its connections that say what they are to no worker yet.
    pub app_waits: super::app::Waits,
    /// What its rows were last marked with.
    pub app_marks: Mutex<super::app::Marks>,
    pub projects: super::projects::Projects,
    /// Whose turn it is for a launch on `auto`.
    pub auto: super::auto::Auto,
    pub schedules: super::schedules::Schedules,
    /// The workers' lists joined here.
    pub joined: Arc<super::joined::Joined>,
    /// Stateful service sessions pinned to the worker that started them.
    pub sessions: vendetta_base::link::offers::Sessions,
    /// Page-letter assignments for the coordinator's app's merged contributions.
    pub page_letters: Mutex<super::app::PageLetters>,
    /// Its own plugins that hear events.
    pub(super) subscribers: Arc<Subscribers>,
    /// The coordinator stops, and its plugins ended: every link ends.
    pub(super) links_end: std::sync::atomic::AtomicBool,
    /// Where its ntfy delivers the workers' alerts (`served.rs`).
    pub delivering: super::served::Delivering,
    /// Whether it runs the tools plugin, which offers the fleet its gateway.
    pub tools: bool,
    /// What the computers that serve the proxies keep in their folders.
    pub relay: super::proxies::Relay,
    /// Each worker's targets of them, as it last answered (`proxies.rs`).
    pub proxy_targets: super::proxies::Targets,
    /// Its own app's address, which a worker asks for (`coordinator_app`).
    pub app_url: Option<String>,
    /// The web app's, where links to it open.
    pub web_address: Option<String>,
    /// `[[shared]]` and `[[placement]]`, told every link (`settings.rs`).
    pub settings: super::settings::SharedSettings,
    /// The `{ secret }` references `coordinator.toml`'s plugin tables name,
    /// told the worker each relayed connection goes to (`plugins.rs`).
    pub references: Vec<vendetta_protocol::secrets::ConfigReference>,
    /// Each plugin's command as `coordinator.toml` sets it (`coordinator-NAME`),
    /// bound into the references its plugins declare.
    pub commands: std::collections::BTreeMap<String, Vec<String>>,
    /// What its plugins declared they read and the owner confirmed
    /// (`plugin_secrets.rs`).
    pub plugin_secrets: super::plugin_secrets::State,
    /// Which of its plugins show approval cards.
    pub approvals: super::approvals::Approvals,
    /// The plugins it runs: those that need no worker at once, the relayed ones once a worker links.
    pub plugins_supervisor: Mutex<Vec<vendetta_plugins::Supervisor>>,
    pub suspended_pipes: Mutex<HashMap<(String, String), SuspendedPipeEntry>>,
    pub pipe_ready: Condvar,
    pub active_sessions: Mutex<(usize, HashMap<String, usize>)>,
    /// The channels linked workers open, answered here.
    pub calls: Arc<Calls>,
}

impl Coordinator {
    /// The linked worker that holds `plugin`'s job now.
    pub fn runs_plugin(&self, plugin: &str) -> Option<String> {
        let holder = self.leases.holder_of(plugin);
        holder.filter(|id| self.registry.linked(id))
    }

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
            homes: self.homes.fires(),
        }
    }
}

/// `vendetta coordinator run`: [`serve`] as its own process, which any panic
/// and SIGTERM, SIGINT, or SIGHUP end.
pub fn run() -> Result<()> {
    vendetta_protocol_rt::exit_on_panic();
    stop_on_signals();
    serve()
}

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

fn file_stamp(path: &std::path::Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

#[derive(Clone, PartialEq, Eq)]
struct HarnessStamp {
    worker_config: Option<FileStamp>,
    coordinator_config: Option<FileStamp>,
    kept: Vec<(String, Option<FileStamp>)>,
}

#[derive(Default)]
struct HarnessWatcher {
    last: Option<HarnessStamp>,
    checked: Option<Instant>,
}

impl HarnessWatcher {
    fn stamp() -> HarnessStamp {
        let dir = vendetta_protocol_rt::state_directory().join("harnesses");
        let mut kept: Vec<(String, Option<FileStamp>)> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let stamp = file_stamp(&entry.path());
                (name, stamp)
            })
            .collect();
        kept.sort_by(|a, b| a.0.cmp(&b.0));
        HarnessStamp {
            worker_config: file_stamp(&vendetta_base::config::default_path()),
            coordinator_config: file_stamp(&super::config_path()),
            kept,
        }
    }

    /// Loads kept harness declarations at start and reloads them when they or
    /// the config change.
    fn refresh_now(&mut self) -> bool {
        self.checked = Some(Instant::now());
        let stamp = Self::stamp();
        if self.last.as_ref() == Some(&stamp) {
            return false;
        }
        let config = vendetta_base::config::Config::load(None).unwrap_or_default();
        vendetta_agents::agents::harness_plugins::identify_kept_harnesses(&config);
        vendetta_base::harnesses::commands(config.harnesses.commands());
        self.last = Some(stamp);
        true
    }

    /// Checks for harness declaration or config changes at most once per
    /// interval so the main loop does not stat the directory on every pass.
    fn refresh(&mut self) -> bool {
        let every = vendetta_protocol::timer("COORDINATOR_HARNESSES", Duration::from_secs(5));
        if self.checked.is_some_and(|at| at.elapsed() < every) {
            return false;
        }
        self.refresh_now()
    }
}

/// The coordinator of the calling thread's folders, until a signal or [`stop`].
/// Its listeners and loops outlive it; only a test runs it without [`run`].
pub fn serve() -> Result<()> {
    let mut harnesses = HarnessWatcher::default();
    harnesses.refresh_now();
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
    // A provider plugin of the coordinator's hears its calls as a worker's does.
    vendetta_plugins::services::install({
        let subscribers = subscribers.clone();
        Box::new(move |event| subscribers.publish(event))
    });
    let pools = Pools::new(CALLS);
    let calls = Calls::start("coord-poll-fleet", pools.links.clone(), pools.calls.clone())?;
    let registry = Arc::new(Registry::open(
        state.join("workers.json"),
        vendetta_people::people::sharing::build_info(),
        {
            let subscribers = subscribers.clone();
            Box::new(move |event| subscribers.publish(event))
        },
    )?);
    let coordinator_plugins = config.tables();
    let leases = Leases::open(state.join("leases.json"), vendetta_protocol_rt::boot_now())?;
    let coordinator = Arc::new(Coordinator {
        router: super::route::Router::new(registry.clone()),
        registry,
        invites: Invites::default(),
        plugin_state: super::plugin_state::PluginState::open(
            state.join("plugin-state"),
            &leases.all(),
        )?,
        leases,
        credentials: super::credentials::Credentials::open(state.join("credentials"))?,
        rollouts: super::rollout::Rollouts::open(&state, config.coordinator.updates.clone())?,
        projects: super::projects::Projects::open(state.join("projects.json"))?,
        auto: super::auto::Auto::open(
            state.join("auto.json"),
            super::plugins::plugins(&config)?
                .get(vendetta_protocol::rpc::coordinator::PLACES)
                .is_some_and(|places| places.enabled),
        )?,
        joined: Arc::new(super::joined::Joined::open(
            state.join("plugin-offers.json"),
        )?),
        sessions: Default::default(),
        page_letters: Mutex::new(super::app::PageLetters::open(
            state.join("page-letters.json"),
        )),
        subscribers: subscribers.clone(),
        delivering: Default::default(),
        master: super::master::Master::new(
            super::config_path(),
            config.coordinator.master_worker.clone(),
        ),
        supervision: vendetta_plugins::Supervision::default(),
        references: vendetta_secrets::policy::coordinator_references(&coordinator_plugins),
        commands: vendetta_secrets::policy::coordinator_commands(&coordinator_plugins),
        shared: super::shared::Stores::open(&state)?,
        installs: Arc::new(super::installs::Installs::open(
            state.join("installs.json"),
        )?),
        deleted_chats: super::deleted_chats::DeletedChats::open(state.join("deleted-chats.json"))?,
        homes: super::homes::Homes::open(state.join("chat-homes.json"))?,
        deletions: super::waiting_deletions::WaitingDeletions::open(
            state.join("waiting-deletions.json"),
        )?,
        message_logs: Arc::new(super::message_logs::MessageLogs::open(
            state.join("message-logs"),
        )?),
        groups: super::groups::Kept::new(config.features.groups, &state),
        runs_app: vendetta_plugins::enabled_plugins(&super::plugins::plugins(&config)?)
            .any(|(name, _)| name == vendetta_plugins::APP),
        links_end: Default::default(),
        app_relay: Default::default(),
        relays: Default::default(),
        app_waits: Default::default(),
        app_marks: Default::default(),
        schedules: super::schedules::Schedules::open(state.join("schedules.json"))?,
        tools: super::proxies::tools_offered(&coordinator_plugins),
        relay: super::proxies::Relay::open(state.join("proxy-folders.json"))?,
        proxy_targets: Default::default(),
        app_url: super::app_url(config.app.as_ref()),
        web_address: super::web_address(config.app.as_ref()),
        settings: super::settings::SharedSettings::new(
            super::config_path(),
            config.shared.clone(),
            config.placement.clone(),
        ),
        plugin_secrets: super::plugin_secrets::State::open(&state)?,
        approvals: super::approvals::Approvals::open(
            &state,
            vendetta_secrets::policy::coordinator_approvals_off(&coordinator_plugins),
        )?,
        plugins_supervisor: Mutex::new(Vec::new()),
        suspended_pipes: Mutex::new(HashMap::new()),
        pipe_ready: Condvar::new(),
        active_sessions: Mutex::new((0, HashMap::new())),
        calls,
    });
    coordinator.settings.refresh();
    super::plugin_secrets::settle(&coordinator)?;
    adopt_handover(&coordinator);
    super::groups::start(&coordinator)?;
    let outgoing = Arc::new(Outgoing::default());
    outgoing.start("coord-events")?;
    let clients = Arc::new(Clients {
        park: Park::new(pools.clients, NEVER_IDLE)?,
        outgoing,
        subscribers,
        open: Arc::default(),
    });
    let (links_pool, links) = (pools.links.clone(), Park::new(pools.links, NEVER_IDLE)?);
    for (name, run) in [
        ("coord-poll-cli", {
            let park = clients.park.clone();
            Box::new(move || park.run()) as Box<dyn FnOnce() + Send>
        }),
        ("coord-poll-link", {
            let park = links.clone();
            Box::new(move || park.run())
        }),
    ] {
        vendetta_instance::Builder::new()
            .name(name.into())
            .spawn(run)?;
    }
    {
        let coordinator = coordinator.clone();
        vendetta_instance::Builder::new()
            .name("coordinator control".into())
            .spawn(move || accept_control(control, coordinator, clients))?;
    }
    {
        let coordinator = coordinator.clone();
        vendetta_instance::Builder::new()
            .name("coord-accept".into())
            .spawn(move || accept_links(listener, coordinator, links_pool, links))?;
    }
    {
        let coordinator = coordinator.clone();
        vendetta_instance::Builder::new()
            .name("coordinator rollout".into())
            .spawn(move || {
                let heartbeat = vendetta_protocol_rt::Heartbeat::new(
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
    {
        let coordinator = coordinator.clone();
        vendetta_instance::Builder::new()
            .name("coordinator deleted chats".into())
            .spawn(move || {
                coordinator
                    .deleted_chats
                    .run(|keys| super::plugins::delete_chats(&coordinator, keys));
            })?;
    }
    // What a move that ended just before it stopped still names by the old computer.
    super::homes::follow(&coordinator)?;
    {
        let coordinator = coordinator.clone();
        vendetta_instance::Builder::new()
            .name("coordinator deletions".into())
            .spawn(move || super::waiting_deletions::run(&coordinator))?;
    }
    {
        let registry = coordinator.registry.clone();
        vendetta_instance::Builder::new()
            .name("coordinator addresses".into())
            .spawn(move || check_addresses(&registry))?;
    }
    super::plugins::copy_devices(coordinator.clone())?;
    // Its password managers and `tools` need no worker and start now.
    super::plugins::plugins(&config)?;
    start_plugins(
        &coordinator,
        &config,
        &socket_path,
        super::plugins::Group::Standalone,
    );
    // Nor does the app, which waits only for devices a linked worker may bring.
    // Without one, the devices and key a worker tells are kept for when it is on.
    if coordinator.runs_app {
        let (coordinator, config, socket_path) =
            (coordinator.clone(), config.clone(), socket_path.clone());
        vendetta_instance::Builder::new()
            .name("coordinator app".into())
            .spawn(move || {
                let within = if super::plugins::devices_may_come(&coordinator) {
                    vendetta_protocol::deadline("ADOPT_DEVICES", Duration::from_secs(10))
                } else {
                    Duration::ZERO
                };
                super::plugins::wait_adopted(within);
                start_plugins(
                    &coordinator,
                    &config,
                    &socket_path,
                    super::plugins::Group::App,
                );
            })?;
    }
    // The others are relayed to a worker, and start once the first links.
    {
        let (coordinator, config, socket_path) =
            (coordinator.clone(), config.clone(), socket_path.clone());
        vendetta_instance::Builder::new()
            .name("coordinator plugins".into())
            .spawn(move || {
                while coordinator.router.all().is_empty() && stopping().is_none() {
                    thread::sleep(Duration::from_millis(100));
                }
                start_plugins(
                    &coordinator,
                    &config,
                    &socket_path,
                    super::plugins::Group::Linked,
                );
            })?;
    }
    eprintln!(
        "Coordinator running (pid {}): workers link at ws://{address}/v1/worker, control socket {}",
        std::process::id(),
        socket_path.display()
    );
    let heartbeat = vendetta_protocol_rt::Heartbeat::new("Coordinator", Duration::from_secs(60));
    let mut awaited = coordinator.registry.awaited();
    loop {
        heartbeat.beat();
        if let Some(signal) = stopping() {
            // Said, so a coordinator that ended is never a mystery in its log.
            eprintln!("Coordinator: stopping on {signal}");
            // The links outlast the plugins: the app hears of no computer that is away
            // only because this stops, and its calls on their way are answered.
            coordinator.plugins_supervisor.lock().unwrap().clear();
            coordinator.registry.stopping();
            coordinator.links_end.store(true, Ordering::Release);
            handover_on_stop(&coordinator);
            return Ok(());
        }
        coordinator.master.refresh();
        coordinator.settings.refresh();
        if !awaited.is_empty() {
            let now_awaited = coordinator.registry.awaited();
            if now_awaited != awaited {
                let done = awaited.difference(&now_awaited).any(|id| {
                    coordinator.registry.is_owner_worker(id)
                        && !coordinator.registry.linked(id)
                        && !coordinator.joined.offered_plugins(id).is_empty()
                });
                awaited = now_awaited;
                if done {
                    super::app::links_changed(&coordinator);
                }
            }
        }
        harnesses.refresh();
        if coordinator.router.quieted() {
            coordinator
                .subscribers
                .publish(&vendetta_protocol::Event::Agents);
        }
        super::app::marks_changed(&coordinator);
        super::plugins::go_back(&coordinator);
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

/// How often a linked worker's app address is checked.
const ADDRESS_CHECK: Duration = Duration::from_secs(60);
/// How soon a first miss is checked again: an app may start just after its
/// worker's link.
const ADDRESS_RETRY: Duration = Duration::from_secs(5);
/// How long an app address has to answer.
const ADDRESS_WAIT: Duration = Duration::from_secs(5);

/// A worker's app address as last checked `at`, and how many checks in a row
/// it missed.
pub(super) struct Checked {
    url: String,
    misses: u32,
    at: Instant,
}

/// Checks each linked worker's app address, a new one at once, so apps are
/// offered none where nothing serves.
/// Starts `group` of the coordinator's plugins; ends the process if it can't.
fn start_plugins(
    coordinator: &Coordinator,
    config: &super::Config,
    control: &std::path::Path,
    group: super::plugins::Group,
) {
    // Held while they start: a coordinator that stops meanwhile waits, then ends them.
    let mut supervisors = coordinator.plugins_supervisor.lock().unwrap();
    if stopping().is_some() {
        return;
    }
    match super::plugins::start(config, control, &coordinator.supervision, group) {
        Ok(supervisor) => supervisors.push(supervisor),
        Err(error) => {
            eprintln!("Coordinator: its plugins did not start: {error:#}");
            std::process::exit(1);
        }
    }
}

fn check_addresses(registry: &Registry) {
    let heartbeat =
        vendetta_protocol_rt::Heartbeat::new("Coordinator addresses", Duration::from_secs(120));
    let mut checked = HashMap::new();
    let every = (ADDRESS_CHECK, ADDRESS_RETRY);
    while stopping().is_none() {
        check_due(registry, &mut checked, every, &|| heartbeat.beat());
        heartbeat.beat();
        thread::sleep(TICK);
    }
}

/// One pass: the addresses new since `checked`, or checked `every` ago, a
/// first miss `retry` ago.
pub(super) fn check_due(
    registry: &Registry,
    checked: &mut HashMap<String, Checked>,
    (every, retry): (Duration, Duration),
    beat: &dyn Fn(),
) {
    let addresses = registry.app_addresses();
    checked.retain(|id, _| addresses.iter().any(|(linked, _)| linked == id));
    for (id, url) in addresses {
        let last = checked.get(&id).filter(|last| last.url == url);
        if last.is_some_and(|last| last.at.elapsed() < if last.misses == 1 { retry } else { every })
        {
            continue;
        }
        let misses = last.map_or(0, |last| last.misses);
        beat();
        let answered = super::client::app_answers(&url, ADDRESS_WAIT);
        let at = Instant::now();
        if let Some(answered) = answered {
            registry.address_checked(&id, &url, answered, at);
        }
        let misses = if answered == Some(false) {
            misses.saturating_add(1)
        } else {
            0
        };
        checked.insert(id, Checked { url, misses, at });
    }
}

/// How soon the main loop sees a signal.
pub(super) const STOP_CHECK: Duration = Duration::from_millis(50);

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

pub(super) fn stopping() -> Option<&'static str> {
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
    vendetta_protocol_rt::bind_private_socket(path, "A coordinator")
}

/// Accepts this account's clients: the coordinator's relayed plugins each
/// on a thread of their own (`plugins.rs`), every other parked.
fn accept_control(listener: UnixListener, coordinator: Arc<Coordinator>, clients: Arc<Clients>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if clients.open.load(Ordering::Acquire) >= MAX_CONTROL {
            continue;
        }
        let pid = match vendetta_protocol_rt::process::peer(&stream) {
            Ok((pid, uid)) if uid == unsafe { libc::getuid() } => pid,
            Ok(_) => {
                eprintln!("Coordinator: a client: A client of another user");
                continue;
            }
            Err(error) => {
                eprintln!("Coordinator: a client: {error:#}");
                continue;
            }
        };
        let plugin = coordinator.supervision.plugin(pid);
        // The coordinator's own app, on a thread of each connection's own.
        if let Some(plugin) = plugin.as_ref().filter(|plugin| {
            !super::served::serves(plugin) && vendetta_base::link::wire::relayed(plugin).is_some()
        }) {
            let (coordinator, plugin, open) =
                (coordinator.clone(), plugin.clone(), clients.open.clone());
            let outgoing = clients.outgoing.clone();
            open.fetch_add(1, Ordering::AcqRel);
            let spawned = vendetta_instance::Builder::new()
                .name("coord-app".into())
                .spawn({
                    let open = open.clone();
                    move || {
                        if let Err(error) =
                            super::app::serve(stream, &plugin, &coordinator, &outgoing)
                        {
                            eprintln!("Coordinator: a client: {error:#}");
                        }
                        open.fetch_sub(1, Ordering::AcqRel);
                    }
                });
            if spawned.is_err() {
                open.fetch_sub(1, Ordering::AcqRel);
            }
            continue;
        }
        // Every other is answered here.
        let provider = plugin
            .clone()
            .filter(|plugin| super::plugin_secrets::serves(plugin));
        let served = (plugin.clone()).filter(|plugin| super::served::serves(plugin));
        let proxy = plugin.filter(|plugin| super::proxies::is_proxy(plugin));
        if let Err(error) = clients.add(stream, pid, proxy, provider, served, &coordinator) {
            eprintln!("Coordinator: a client: {error:#}");
        }
    }
}

/// Each linked worker's sandboxes as its `list_sandboxes` says, `outdated`
/// when made from another image than that worker's install; one slow to
/// answer is left out.
pub(super) fn linked_sandboxes(
    coordinator: &Coordinator,
) -> std::collections::HashMap<String, Vec<vendetta_protocol::rpc::coordinator::WorkerSandbox>> {
    let Ok(listed) =
        coordinator
            .router
            .handle("", true, "fleet_list", json!({"method": "list_sandboxes"}))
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

/// One open connection's place among those allowed, given back when dropped,
/// so however the connection ends it counts once.
pub(super) struct Slot(Arc<AtomicUsize>);

impl Slot {
    /// A place among `max`, none while all are taken.
    fn take(open: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        open.try_update(Ordering::AcqRel, Ordering::Acquire, |held| {
            (held < max).then_some(held + 1)
        })
        .ok()?;
        Some(Self(open.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Accepts workers' connections: each says its first line on the link
/// pool, and once welcome is parked in `links`.
fn accept_links(
    listener: TcpListener,
    coordinator: Arc<Coordinator>,
    pool: Arc<Pool>,
    links: Arc<Park<Session>>,
) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        let Some(slot) = Slot::take(&open, MAX_LINKS) else {
            continue;
        };
        let (coordinator, links) = (coordinator.clone(), links.clone());
        pool.run(Box::new(move || match link(stream, &coordinator, slot) {
            Ok(Some(session)) => links.add(session),
            Ok(None) => {}
            Err(error) => eprintln!("Coordinator: a worker's link: {error:#}"),
        }));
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

/// A worker's connection up to its session: a one-off exchange answered
/// whole, or a hello welcome. An error, or none, ended it; a session ends
/// it once parked.
// tungstenite gives the handshake callback its error type.
#[allow(clippy::result_large_err)]
fn link(stream: TcpStream, coordinator: &Arc<Coordinator>, slot: Slot) -> Result<Option<Session>> {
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
    let first = first(&mut socket)?;
    let hello = match first {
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
            return Ok(None);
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
            return Ok(None);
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
            return Ok(None);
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
            return Ok(None);
        }
        Line::Other(Own::Leave { worker_id, token }) => {
            let made = coordinator.registry.provisioned(&worker_id);
            let own = match coordinator
                .registry
                .leave(&worker_id, &token)
                .map(|()| super::groups::worker_left(coordinator))
                .inspect(|()| coordinator.leases.drop_worker(&worker_id))
                .and_then(|()| drop_places(coordinator, &worker_id))
                .and_then(|()| coordinator.credentials.drop_worker(&worker_id))
                .and_then(|()| {
                    coordinator.joined.forget(&worker_id);
                    drop_shared(coordinator, &worker_id, made)
                }) {
                Ok(()) => Own::Left,
                Err(error) => Own::Refused {
                    error: format!("{error:#}"),
                },
            };
            answer(&mut socket, own);
            return Ok(None);
        }
        _ => {
            answer(
                &mut socket,
                Own::Refused {
                    error: "A link starts with hello, join, leave, upload, fetch, or update_report"
                        .into(),
                },
            );
            return Ok(None);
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
            return Ok(None);
        }
    };
    if let Some(plugins) = &hello.plugins_state
        && coordinator.registry.is_owner_worker(&id)
    {
        coordinator
            .installs
            .report(&id, &hello_name(coordinator, &id), plugins);
    }
    let peer_protocol = hello.protocol;
    Ok(Session::start(
        socket,
        coordinator,
        &id,
        &hello_name(coordinator, &id),
        session,
        peer_protocol,
        slot,
    ))
}

/// A session's link ended: told it was removed when it was, else closed.
pub(super) fn ended(
    socket: &mut WebSocket<TcpStream>,
    coordinator: &Coordinator,
    id: &str,
    session: u64,
) {
    if !coordinator.registry.holds(id, session)
        && coordinator.registry.list().iter().all(|w| w.id != id)
    {
        let _ = send(
            socket,
            &Line::Other(Own::Refused {
                error: "This worker was removed: join again".into(),
            }),
        );
    }
    let _ = socket.close(None);
    let _ = socket.flush();
    coordinator.registry.unlink(id, session);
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
    coordinator.registry.name(id).unwrap_or_default()
}

/// A call from worker `id` on a channel it opened: the fleet's (`route.rs`),
/// the projects' (`projects.rs`), or its leases' (`leases.rs`).
pub(super) fn worker_call(
    coordinator: &Coordinator,
    id: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    let answer = call_of(coordinator, id, method, params);
    if method.starts_with("shared_")
        || method.contains("deletion")
        || method == "fleet_delete_later"
    {
        super::app::marks_changed(coordinator);
    }
    answer
}

fn call_of(coordinator: &Coordinator, id: &str, method: &str, mut params: Value) -> Result<Value> {
    let contained = super::policy::admit(coordinator, id, method)?;
    // An older one asks in words of its own: it hears of its update, and why.
    if method.starts_with("fleet_") {
        coordinator.registry.current(id)?;
    }
    if method == "fleet_call" {
        return whole_call(coordinator, id, contained, params);
    }
    if method == "fleet_proxy" {
        return super::proxies::holder_call(coordinator, id, params);
    }
    if method == "fleet_pick_place" {
        let picked = super::auto::pick(coordinator, &serde_json::from_value(params)?)?;
        return Ok(serde_json::to_value(picked)?);
    }
    if method == "fleet_delete_later" {
        redirect(&mut params, |key| coordinator.homes.present(key));
        let asked = super::waiting_deletions::ask(coordinator, &serde_json::from_value(params)?)?;
        return Ok(serde_json::to_value(asked)?);
    }
    if method.starts_with("home_") {
        return super::homes::call(coordinator, id, method, params);
    }
    if method == "fleet_take_back_deletion" {
        redirect(&mut params, |key| coordinator.homes.present(key));
        return super::waiting_deletions::take_back(coordinator, params);
    }
    if method == "fleet_chats_deleted" {
        return super::plugins::chats_deleted(coordinator, id, &params);
    }
    if method.starts_with("log_") {
        return super::message_logs::call(coordinator, id, method, params);
    }
    if method.starts_with("group_") {
        return super::groups::call(coordinator, id, method, params);
    }
    if method == "fleet_list" && contained {
        return Ok(json!({"workers": []}));
    }
    if method == "fleet_list" {
        let (listing, asked) = (
            params["method"].as_str().unwrap_or_default(),
            &params["params"],
        );
        // What only shows a list never waits for it: an action says how long it may.
        let most = Duration::from_millis(params["wait_ms"].as_u64().unwrap_or_default());
        let most = most.min(super::joined::longest_wait());
        if listing == "list_agents" {
            coordinator.router.wait_for_agents(id, most);
        }
        if super::joined::Joined::holds(listing, asked) {
            // What starts by a project or its file goes by the owner's computers alone.
            let theirs = ["project_files", "list_projects"].contains(&listing);
            (coordinator.joined).wait(coordinator, listing, most, |of| {
                of != id && (!theirs || coordinator.registry.is_owner_worker(of))
            });
            let others = (coordinator.joined).others(coordinator, id, listing, asked);
            return Ok(arranged(coordinator, others));
        }
        let others = (coordinator.router).handle(id, !contained, method, params)?;
        return Ok(arranged(coordinator, others));
    }
    if method.starts_with("shared_") {
        let name = hello_name(coordinator, id);
        if contained {
            return (coordinator.shared).serve_made(id, &name, method, &params);
        }
        let made = coordinator.registry.all_provisioned();
        let answer = (coordinator.shared).serve(id, &name, Some(&made), method, &params)?;
        // It may have named a chat by where it was.
        super::homes::follow_shared(coordinator)?;
        return Ok(answer);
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
            &coordinator.registry.all_provisioned(),
            method,
            params,
        )?;
        if changed {
            coordinator
                .router
                .event(id, vendetta_protocol::Event::Projects);
            super::app::list_told(coordinator, "list_projects");
        }
        return Ok(answer);
    }
    if let Some(answer) = hosts_call(coordinator, id, method, &params)? {
        return Ok(answer);
    }
    match method {
        // Asked once per link; a worker whose coordinator predates it hears
        // "Unknown method" and knows of no app.
        "coordinator_app" => {
            return Ok(json!({
                "app_url": coordinator.app_url, "web_address": coordinator.web_address,
            }));
        }
        // What its app shows of the fleet, kept for while the link is down.
        "list_workers" => {
            let mut workers = coordinator.registry.list();
            workers.retain(|worker| !contained || worker.id == id);
            return Ok(serde_json::to_value(ListWorkersReply { workers })?);
        }
        // The owner's, whom the asking worker checked.
        "worker_set_icon" => {
            let set: WorkerSetIcon = serde_json::from_value(params)?;
            coordinator.registry.set_icon(&set.id, set.icon)?;
            return Ok(json!({}));
        }
        // The owner's or a supervised plugin's, whom the asking worker checked.
        "plugin_runs" => {
            let _: PluginRuns = serde_json::from_value(params)?;
            return Ok(serde_json::to_value(super::leases::runs(coordinator))?);
        }
        // The owner's fleet installs (`installs.rs`), whom the asking worker
        // checked at their terminal.
        "plugin_installs" => {
            let _: PluginInstalls = serde_json::from_value(params)?;
            return Ok(serde_json::to_value(coordinator.installs.whole())?);
        }
        "plugin_install_confirm" | "plugin_install_retry" => {
            let entry = if method == "plugin_install_confirm" {
                let confirm: PluginInstallConfirm = serde_json::from_value(params)?;
                coordinator.installs.confirm(confirm.id, |entry| {
                    super::installs::pin(&super::config_path(), entry)
                })?
            } else {
                let retry: PluginInstallRetry = serde_json::from_value(params)?;
                coordinator.installs.retry(retry.id)?
            };
            return Ok(serde_json::to_value(entry)?);
        }
        // The owner's save into the coordinator's `local://`, whom the asking
        // worker checked at their terminal.
        "coordinator_local_secret" => {
            return super::plugin_secrets::owner_call(coordinator, &params);
        }
        "schedules_commit" => {
            let fleet = coordinator.schedule_fleet();
            return Ok(serde_json::to_value(
                coordinator.schedules.commit(id, params, &fleet)?,
            )?);
        }
        "schedules_claim" => {
            ensure!(
                !contained || said(&params["record"]) <= MADE_RUN,
                "{}: worker {id} says too much of a run",
                vendetta_protocol::rpc::hosts::PROVISIONED_HOST
            );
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
    if let Some(answer) = super::plugin_state::serve(coordinator, id, method, &params)? {
        return Ok(answer);
    }
    let before = coordinator.leases.version();
    let result = super::leases::serve(coordinator, id, method, params);
    if coordinator.leases.version() != before {
        coordinator.registry.changed();
    }
    result
}

/// The most bytes of a run a contained worker's claim says: every worker is
/// told them.
const MADE_RUN: usize = 8 * 1024;

/// The bytes of a claim's record that are the run's.
fn said(record: &Value) -> usize {
    ["last_claimed_at", "last_outcome", "conversation"]
        .iter()
        .map(|field| record[field].to_string().len())
        .sum()
}

/// The other workers' lists, in which a chat that moved is where it is now alone.
fn arranged(coordinator: &Coordinator, mut others: Value) -> Value {
    for worker in others["workers"].as_array_mut().into_iter().flatten() {
        for list in ["agents", "entries"] {
            if let Some(rows) = worker["result"].get_mut(list).and_then(Value::as_array_mut) {
                coordinator.homes.arrange(rows);
            }
        }
    }
    others
}

/// Worker `id`'s `fleet_call`: one whole call on the worker it names. A
/// `contained` one tells a manager of its agents a team update, and no more.
fn whole_call(
    coordinator: &Coordinator,
    id: &str,
    contained: bool,
    params: Value,
) -> Result<Value> {
    let router = &coordinator.router;
    let mut call: FleetCall = match serde_json::from_value(params) {
        // What it may say is told by what it may do, before how it says it.
        Err(_) if contained => FleetCall::default(),
        call => call?,
    };
    if contained {
        let host = hello_name(coordinator, id);
        return router.team_update(&coordinator.shared, id, &host, call);
    }
    // By a key it had before, a chat that moved is reached where it is now.
    let present = |key: &str| coordinator.homes.present(key);
    if call.method == "list_history" && call.params["conversation_keys"].is_array() {
        return named_histories(coordinator, id, call);
    }
    if let Some(now) = call.key.as_deref().and_then(present) {
        call.key = Some(now);
    }
    redirect(&mut call.params, present);
    let master = coordinator.master.resolve(&coordinator.registry);
    let to = router.named(&call, master.as_ref().map(|master| master.id.as_str()))?;
    if call.method == "list_history" && coordinator.registry.name(&to).is_none() {
        return history_of_former(coordinator, &to, &call.params);
    }
    if call.method != "create_agent" {
        let deletes = (call.method == "delete_agent")
            .then(|| call.key.clone())
            .flatten();
        let lists = call.method == "list_history";
        let mut answer = router.call(id, true, &to, call)?;
        if let Some(rows) = answer.get_mut("entries").filter(|_| lists)
            && let Some(rows) = rows.as_array_mut()
        {
            coordinator.homes.arrange(rows);
        }
        if let Some(key) = deletes.filter(|_| answer["deleted"] == true) {
            coordinator.joined.deleted(&to, &key);
            coordinator
                .joined
                .tell_others(coordinator, &to, "list_history");
        }
        return Ok(answer);
    }
    // While an agent starts on a contained worker for a manager's team, that
    // worker may add it.
    let _joining = (call.params["managed_by"].as_str())
        .map(|manager| coordinator.shared.joining(&to, manager));
    // Before the call and after: one may leave, or join, while it is asked.
    let mut made = made_workers(coordinator);
    let answer = router.call(id, true, &to, call)?;
    made.extend(made_workers(coordinator));
    refuse_made_run(&made, &to, &answer)?;
    Ok(answer)
}

/// The contained workers' ids and names.
fn made_workers(coordinator: &Coordinator) -> Vec<(String, String)> {
    let records = coordinator.registry.records().into_iter();
    let made = records.filter(super::registry::Record::made);
    made.map(|record| (record.id, record.name)).collect()
}

/// Refuses the answer of worker `id`, one of the contained workers `made`, that it
/// makes a run for a launch: the launch is asked again on the place such an
/// answer names, whichever it is.
fn refuse_made_run(made: &[(String, String)], id: &str, answer: &Value) -> Result<()> {
    let made = made.iter().find(|(known, _)| known == id);
    ensure!(
        answer["job"].is_null() || answer["clone"].is_object() || made.is_none(),
        "{}: {} runs on a host another worker made, and makes no runs",
        vendetta_protocol::rpc::hosts::PROVISIONED_HOST,
        made.map_or(id, |(_, name)| name)
    );
    Ok(())
}

/// A worker's calls about the hosts it makes: an invite for one, its end, the
/// workers it made, and removing one of those. Its own only; the worker
/// asks them for its owner alone (`crates/people/src/hosts/`).
fn hosts_call(
    coordinator: &Coordinator,
    id: &str,
    method: &str,
    params: &Value,
) -> Result<Option<Value>> {
    use vendetta_protocol::rpc::hosts::{
        CoordinatorCancelInvite, CoordinatorInviteFor, CoordinatorProvisioned,
        CoordinatorRemoveProvisioned, ProvisionedWorkers,
    };
    let answer = match method {
        "coordinator_invite_for" => {
            let asked: CoordinatorInviteFor = serde_json::from_value(params.clone())?;
            ensure!(
                asked.provisioned_by == id,
                "A worker asks an invite for its own host only"
            );
            serde_json::to_value(coordinator.invites.invite_for(asked.name, id, asked.run)?)?
        }
        "coordinator_cancel_invite" => {
            let cancel: CoordinatorCancelInvite = serde_json::from_value(params.clone())?;
            coordinator.invites.cancel(&cancel.name, id);
            json!({})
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
            remove_worker(coordinator, &remove.id, false)?;
            json!({})
        }
        _ => return Ok(None),
    };
    Ok(Some(answer))
}

/// `list_history` of a worker's conversations named by its own keys, each asked of the worker that
/// has it now: a chat left out would pass for one that is gone.
fn named_histories(coordinator: &Coordinator, id: &str, call: FleetCall) -> Result<Value> {
    use vendetta_people::people::remote::add_named;
    let named = call.key.as_deref().and_then(worker_identity);
    let (of, _) = named.context("Not a worker's key")?;
    let mut on: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // Each that moved, as it is named now and as it was asked for.
    let mut moved: Vec<(String, String)> = Vec::new();
    for key in call.params["conversation_keys"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let key = key.as_str().context("Not a conversation's key")?;
        let key = match worker_identity(key) {
            Some(_) => key.to_owned(),
            None => worker_key(of, key).context("Not a conversation's key")?,
        };
        let key = match coordinator.homes.present(&key) {
            Some(now) => {
                moved.push((now.clone(), key));
                now
            }
            None => key,
        };
        let (worker, own) = worker_identity(&key).context("Not a worker's key")?;
        on.entry(worker.to_owned())
            .or_default()
            .push(own.to_owned());
    }
    let mut listing = json!({"entries": []});
    for (worker, keys) in on {
        let key = worker_key(&worker, &keys[0]);
        let mut part = call.clone();
        part.params["conversation_keys"] = json!(keys);
        let mut answer = match coordinator.registry.name(&worker) {
            None => history_of_former(coordinator, &worker, &part.params)?,
            Some(_) => coordinator
                .router
                .call(id, true, &worker, FleetCall { key, ..part })?,
        };
        if let Some(rows) = answer["entries"].as_array_mut() {
            coordinator.homes.arrange(rows);
        }
        if let Some(recorded) = answer["recorded"].as_array_mut() {
            let known = |now: &str| recorded.iter().any(|one| one["conversation_key"] == now);
            let asked = moved.iter().filter(|(now, _)| known(now));
            let asked: Vec<Value> = asked
                .map(|(_, asked)| json!({"conversation_key": asked}))
                .collect();
            recorded.extend(asked);
        }
        for field in ["entries", "recorded", "deleted"] {
            add_named(&mut listing, field, answer[field].take());
        }
        if answer["incomplete"] == true {
            listing["incomplete"] = json!(true);
        }
    }
    Ok(listing)
}

/// `list_history` of a worker that is not enrolled, `args` naming its
/// conversations by its own keys. One that left may join again with all of them,
/// so it is only away. A removed one has none any more, and each named counts as
/// deleted; nor has a run that ended.
pub(super) fn history_of_former(
    coordinator: &Coordinator,
    worker: &str,
    args: &Value,
) -> Result<Value> {
    let former = coordinator.registry.former(worker);
    let removed = former.as_ref().is_some_and(|former| former.removed);
    if let Some(former) = former.filter(|_| !removed) {
        anyhow::bail!(
            "worker_unreachable: {} left the coordinator, and has its conversations again once it joins",
            former.name
        );
    }
    let mut history = json!({"entries": []});
    if removed {
        let named = vendetta_people::people::remote::keys_in(
            args,
            &["conversation_key", "conversation_keys"],
        );
        history["deleted"] = named
            .into_iter()
            .filter_map(|key| vendetta_protocol::worker_key(worker, key))
            .map(|key| json!({"conversation_key": key}))
            .collect();
    }
    Ok(history)
}

/// Removes an enrolled worker, `by_owner` for good: its token refused, its
/// leases, projects' places, and sealed keys gone. It confirms the deletions that
/// waited for it.
pub(super) fn remove_worker(coordinator: &Coordinator, id: &str, by_owner: bool) -> Result<()> {
    let made = coordinator.registry.provisioned(id);
    ensure!(
        coordinator.registry.remove(id, by_owner)?,
        "No worker {id} is enrolled"
    );
    super::groups::worker_left(coordinator);
    coordinator.deletions.worker_removed(id)?;
    if by_owner {
        coordinator.homes.worker_removed(id)?;
    }
    coordinator.leases.drop_worker(id);
    drop_places(coordinator, id)?;
    coordinator.credentials.drop_worker(id)?;
    coordinator.installs.drop_worker(id);
    coordinator.router.forget(id);
    coordinator.joined.forget(id);
    drop_shared(coordinator, id, made)?;
    super::homes::follow(coordinator)
}

/// Worker `id`, gone, leaves nothing in the shared stores when it was `made`
/// by another. An owner's worker that joins again finds its teams there.
fn drop_shared(coordinator: &Coordinator, id: &str, made: bool) -> Result<()> {
    if made {
        coordinator.shared.drop_worker(id)?;
    }
    Ok(())
}

/// Worker `id` is no place of any project any more: the others sync theirs,
/// or they would go on offering it.
fn drop_places(coordinator: &Coordinator, id: &str) -> Result<()> {
    coordinator.projects.drop_worker(id)?;
    let changed = vendetta_protocol::Event::Projects;
    coordinator.router.event(id, changed);
    Ok(())
}

pub(super) fn take_suspended_pipe(
    coordinator: &Coordinator,
    worker_id: &str,
    pipe_id: &str,
) -> Option<SuspendedPipeEntry> {
    let deadline = Instant::now() + Duration::from_millis(500);
    let key = (worker_id.to_owned(), pipe_id.to_owned());
    loop {
        let now = Instant::now();
        {
            let mut map = coordinator.suspended_pipes.lock().unwrap();
            map.retain(|_, entry| entry.expires > now);
            let accepted = map
                .get(&key)
                .is_some_and(|entry| !super::proxies::opened_here(&entry.pipe.target));
            if accepted && let Some(entry) = map.remove(&key) {
                return Some(entry);
            }
        }
        let mut active = coordinator.active_sessions.lock().unwrap();
        let sibling_running = active.1.get(worker_id).copied().unwrap_or(0) > 1;
        if !sibling_running || Instant::now() >= deadline {
            return None;
        }
        let wait = deadline.saturating_duration_since(Instant::now());
        active = coordinator.pipe_ready.wait_timeout(active, wait).unwrap().0;
        drop(active);
    }
}

/// The suspended pipes the coordinator opened to worker `id`, which its new
/// link resumes: those of a proxy it still serves. The others end.
pub(super) fn take_opened_pipes(
    coordinator: &Coordinator,
    id: &str,
) -> Vec<vendetta_link::pipes::SuspendedPipe> {
    let mut map = coordinator.suspended_pipes.lock().unwrap();
    let keys: Vec<_> = map
        .iter()
        .filter(|((worker, _), entry)| {
            worker == id && super::proxies::opened_here(&entry.pipe.target)
        })
        .map(|(key, _)| key.clone())
        .collect();
    let now = Instant::now();
    let opened: Vec<_> = keys
        .into_iter()
        .filter_map(|key| map.remove(&key))
        .collect();
    drop(map);
    opened
        .into_iter()
        .filter(|entry| entry.expires > now)
        .map(|entry| entry.pipe)
        .filter(|pipe| {
            let plugin = super::proxies::plugin_of(&pipe.socket_name);
            super::proxies::holder(coordinator, plugin).is_some_and(|(holder, _)| holder == id)
        })
        .collect()
}

fn adopt_handover(coordinator: &Coordinator) {
    let loaded = match vendetta_handover::connect_handover(&coordinator_handover_path()) {
        Ok(Some(loaded)) => loaded,
        Ok(None) => return,
        Err(error) => {
            eprintln!("Coordinator handover: {error:#}");
            return;
        }
    };
    let (meta_bytes, fds) = loaded;
    let Ok(meta) = serde_json::from_slice::<CoordinatorHandoverMeta>(&meta_bytes) else {
        return;
    };
    coordinator.proxy_targets.import_known(meta.known);
    let expires = Instant::now() + suspend_ttl();
    let mut map = coordinator.suspended_pipes.lock().unwrap();
    for ((worker_id, pipe_meta), fd) in meta.pipes.into_iter().zip(fds) {
        let stream = UnixStream::from(fd);
        match vendetta_link::pipes::SuspendedPipe::from_parts(pipe_meta, stream) {
            Ok(pipe) => {
                let key = (worker_id, pipe.id.clone());
                map.insert(key, SuspendedPipeEntry { pipe, expires });
            }
            Err(error) => eprintln!("Coordinator handover pipe: {error:#}"),
        }
    }
}

fn handover_on_stop(coordinator: &Coordinator) {
    if vendetta_instance::current().is_some() {
        return;
    }
    for (_, _, link) in coordinator.router.all() {
        link.request_suspend();
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    {
        let mut active = coordinator.active_sessions.lock().unwrap();
        while active.0 > 0 && Instant::now() < deadline {
            let wait = deadline.saturating_duration_since(Instant::now());
            active = coordinator.pipe_ready.wait_timeout(active, wait).unwrap().0;
        }
    }
    let now = Instant::now();
    let drained: Vec<_> = coordinator
        .suspended_pipes
        .lock()
        .unwrap()
        .drain()
        .filter(|(_, entry)| entry.expires > now)
        .collect();
    if drained.is_empty() {
        return;
    }
    let known = coordinator.proxy_targets.export_known();
    let mut meta = CoordinatorHandoverMeta {
        pipes: Vec::with_capacity(drained.len()),
        known,
    };
    let mut fds: Vec<OwnedFd> = Vec::with_capacity(drained.len());
    for ((worker_id, _), entry) in drained {
        let (pipe_meta, stream) = entry.pipe.into_parts();
        meta.pipes.push((worker_id, pipe_meta));
        fds.push(OwnedFd::from(stream));
    }
    let Ok(meta_bytes) = serde_json::to_vec(&meta) else {
        return;
    };
    let raw: Vec<_> = fds.iter().map(AsRawFd::as_raw_fd).collect();
    if let Err(error) = vendetta_handover::spawn_holder(
        &coordinator_handover_path(),
        vendetta_handover::grace(),
        &meta_bytes,
        &raw,
    ) {
        eprintln!("Coordinator handover: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::{AsFd, BorrowedFd};
    use std::sync::mpsc;
    use vendetta_base::{link::Handler, park::Connection};
    use vendetta_protocol::Frame;

    /// A client answering each line with itself, as a control call is.
    struct Echo(BufReader<UnixStream>);

    impl Connection for Echo {
        fn fd(&self) -> BorrowedFd<'_> {
            self.0.get_ref().as_fd()
        }
        fn serve(&mut self) -> bool {
            let mut line = String::new();
            matches!(self.0.read_line(&mut line), Ok(1..))
                && self.0.get_mut().write_all(line.as_bytes()).is_ok()
        }
        fn idle(&mut self) {}
        fn end(self) {}
    }

    fn request(id: u64, method: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        let frame = Frame::Request {
            id,
            method: method.into(),
            params: json!({}),
        };
        vendetta_protocol::write_frame(&mut bytes, &frame).unwrap();
        bytes
    }

    fn answer(stream: &mut BufReader<UnixStream>) -> (u64, Value) {
        match vendetta_protocol::read_frame(stream).unwrap() {
            Some(Frame::Response { id, result, .. }) => (id, result.unwrap()),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn calls_stuck_on_one_worker_hold_up_no_client_nor_another_workers_hello() {
        let pools = Pools::new(2);
        let calls = Calls::start("test-fleet", pools.links.clone(), pools.calls.clone()).unwrap();
        let clients = Park::new(pools.clients.clone(), NEVER_IDLE).unwrap();
        let poller = {
            let clients = clients.clone();
            thread::spawn(move || clients.run())
        };
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let stuck: Arc<Handler> = Arc::new(move |_: &str, _| {
            let _ = released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10));
            Ok(json!("late"))
        });
        let channel = || {
            let (near, far) = UnixStream::pair().unwrap();
            near.set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            calls.serve(far, stuck.clone()).unwrap();
            BufReader::new(near)
        };
        // One worker's calls fill the pool.
        let mut slow: Vec<_> = (0..2).map(|_| channel()).collect();
        for channel in &mut slow {
            channel
                .get_mut()
                .write_all(&request(1, "fleet_slow"))
                .unwrap();
        }
        // Another worker's hello, and a client's call, are answered.
        let mut other = channel();
        other.get_mut().write_all(&request(1, "hello")).unwrap();
        let (id, hello) = answer(&mut other);
        assert_eq!(
            (id, &hello["protocol"]),
            (1, &json!(vendetta_protocol::PROTOCOL))
        );
        let (mut client, far) = UnixStream::pair().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        clients.add(Echo(BufReader::new(far)));
        client.write_all(b"list_workers\n").unwrap();
        let mut line = String::new();
        BufReader::new(&client).read_line(&mut line).unwrap();
        assert_eq!(line, "list_workers\n");
        release.send(()).unwrap();
        release.send(()).unwrap();
        for channel in &mut slow {
            assert_eq!(answer(channel), (1, json!("late")));
        }
        calls.close();
        clients.close();
        poller.join().unwrap();
    }

    #[test]
    fn coordinator_loads_and_reloads_kept_harnesses() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let cfg = dir.path().join("config");
        let harnesses_dir = state.join("vendetta").join("harnesses");
        let vendetta_cfg = cfg.join("vendetta");
        std::fs::create_dir_all(&harnesses_dir).unwrap();
        std::fs::create_dir_all(&vendetta_cfg).unwrap();
        std::fs::write(
            vendetta_cfg.join("config.toml"),
            "[plugins.harness-claude]\ncommand = [\"/bin/true\"]\n\
             [plugins.harness-codex]\ncommand = [\"/bin/true\"]\n",
        )
        .unwrap();

        let kept = |plugin: &str, id: &str, name: &str| {
            serde_json::json!({
                "v": 1,
                "plugin": plugin,
                "declaration": {
                    "id": id,
                    "name": name,
                    "icon": {"glyph": "C", "fallback": name, "color": "#ffffff"},
                    "capabilities": [],
                    "detect": {"names": [id]}
                }
            })
            .to_string()
        };

        let instance = vendetta_instance::Instance::new("coord-harnesses-test");
        instance.set_var("XDG_STATE_HOME", &state);
        instance.set_var("XDG_CONFIG_HOME", &cfg);
        instance.run(|| {
            std::fs::write(
                harnesses_dir.join("claude.json"),
                kept("harness-claude", "claude", "Claude"),
            )
            .unwrap();
            let mut watcher = HarnessWatcher::default();
            assert!(watcher.refresh_now());
            assert!(vendetta_base::harnesses::get("claude").is_some());
            assert!(vendetta_base::harnesses::get("codex").is_none());

            assert!(!watcher.refresh());
            assert!(!watcher.refresh_now());

            std::fs::write(
                harnesses_dir.join("codex.json"),
                kept("harness-codex", "codex", "Codex"),
            )
            .unwrap();
            assert!(!watcher.refresh());
            assert!(watcher.refresh_now());
            assert!(vendetta_base::harnesses::get("claude").is_some());
            assert!(vendetta_base::harnesses::get("codex").is_some());
        });
    }
}
