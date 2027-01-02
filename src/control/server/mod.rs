//! The worker's control socket: every `Control` tool for local plugins, plus
//! change events. Each connection owns a `Control`, so handles and guards
//! behave exactly as they do for an in-process caller.

mod auth;
mod connection;
mod dispatch;
pub(crate) use dispatch::{is_local_ui_plugin, local_plugin_offers};
mod hub;
mod list_order;
#[cfg(test)]
mod plugin_prompt_tests;
mod scan;
#[cfg(test)]
mod services_tests;
mod session;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use auth::{agent_ref, caller_agent, tools_caller};
#[cfg(test)]
pub(crate) use hub::agent_key;
pub(crate) use hub::{listing_published, overview_published, published, tasks_published};
#[cfg(test)]
pub(crate) use scan::held_events;
pub(crate) use scan::{agent_scan, held_until};

#[cfg(test)]
use {
    crate::control::methods::Control,
    auth::launchd_pid,
    connection::{Writer, end_connections, serve_as},
    dispatch::starting_where,
    hub::NOTIFICATIONS,
    scan::{
        Asked, LOCATING, Observed, RESOLVE_RETRY, RESOLVE_RUNNING, Read, Transcript, locate_with,
        located, resolve_again, resolve_pending, status_events, status_stamp, status_stamp_of,
        tick_statuses, transcript_events,
    },
    serde_json::{Value, json},
    std::{collections::HashMap, io::BufReader, os::unix::fs::MetadataExt},
    vendetta_agents::terminals::terminal::Terminal,
    vendetta_base::conduit::{Conduit, Reply, respond},
    vendetta_protocol::{Frame, PROTOCOL},
};

use auth::Peer;
use connection::{
    Connections, Label, POOL_GROW_AFTER, POOL_KEEP, POOL_QUICK, POOL_WARM, Shared, accept_loop,
};
use hub::{Hub, OWN_ACTIONS, Sink, Subscriber};
use scan::{fates_loop, publish_loop};
use session::IDLE_RELEASE;

use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::ErrorKind,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use vendetta_agents::agents::{handle::Listing, owner::Refusal};
use vendetta_base::conduit::{Outgoing, QUEUE};
use vendetta_base::park;
use vendetta_plugins::Supervision;
use vendetta_protocol::{
    Event, Topic, WORKER_STARTING,
    rpc::{group_chats::HARNESS as GROUP, plugins as rpc_plugins},
};
vendetta_instance::instance_local! {
    /// Numbers each connection, so the one that reported a dictation owns it.
    pub(super) static CONNECTIONS: AtomicU64 = AtomicU64::new(0);
}
vendetta_instance::instance_local! {
    /// The call each connection is answering, with its caller's pid and when
    /// it began: a stop held up by one names it.
    static UNDER_WAY: Mutex<BTreeMap<u64, UnderWayCall>> =
        Mutex::new(BTreeMap::new());
}
vendetta_instance::instance_local! {
    /// Set as the worker begins to stop: calls that wait on an agent end at
    /// their next look instead of holding the stop (see [`ensure_serving`]).
    static STOPPING: AtomicBool = AtomicBool::new(false);
}

/// The worker begins to stop: calls waiting on an agent end now.
pub(crate) fn begin_stop() {
    STOPPING.store(true, Ordering::Release);
}

/// Whether the worker is stopping.
pub(crate) fn stopping() -> bool {
    STOPPING.load(Ordering::Acquire)
}

/// Fails with `worker_stopping` while the worker stops, so a waiting call
/// ends at once and its caller calls again once the worker is back.
pub(crate) fn ensure_serving() -> Result<()> {
    ensure!(
        !stopping(),
        "worker_stopping: the worker is restarting; call again once it is back"
    );
    Ok(())
}

vendetta_instance::instance_local! {
    /// Until when a worker just started may list fewer agents than run: it finds their
    /// terminals and harnesses first. `None` once the watcher's scan had them all.
    static LISTING: Mutex<Option<Instant>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    /// When the worker started.
    static STARTED: Mutex<Option<Instant>> = Mutex::new(None);
}

/// How long after a worker's start a manager of its may still come up, started
/// by its project's file: `VENDETTA_TEST_MANAGERS_START_MS` in a test.
const MANAGERS_START: Duration = Duration::from_secs(3 * 60);

/// Whether an agent that is not running may only not run yet.
pub(crate) fn agents_may_start() -> bool {
    let within = vendetta_protocol::deadline("MANAGERS_START", MANAGERS_START);
    let started = *STARTED.lock().unwrap();
    started.is_some_and(|started| started.elapsed() < within)
}

/// The worker starts: its agents are listed soon, or a terminal or harness is not coming.
pub(crate) fn begin_listing() {
    let by = Instant::now() + vendetta_protocol::starting_limit();
    *LISTING.lock().unwrap() = Some(by);
    *STARTED.lock().unwrap() = Some(Instant::now());
    vendetta_agents::agents::harness_plugins::await_declared(by);
}

/// The start under way as a listing begins, for [`listed`].
pub(super) fn start_now() -> Option<Instant> {
    *LISTING.lock().unwrap()
}

/// A listing with every terminal and harness in it is done, begun during `start`: one begun
/// before says nothing of a later start.
pub(super) fn listed(start: Option<Instant>) {
    let mut listing = LISTING.lock().unwrap();
    if *listing == start {
        *listing = None;
    }
}

/// Whether a listing begun now may lack agents that run.
pub(crate) fn listing_partial() -> bool {
    LISTING
        .lock()
        .unwrap()
        .is_some_and(|until| Instant::now() < until)
}

/// Fails with `worker_starting` until then: a caller the worker does not know may be an
/// agent's, to call again. Asked before the caller is looked for, so none falls between.
pub(crate) fn ensure_listed() -> Result<()> {
    ensure!(
        !listing_partial(),
        "{WORKER_STARTING}: {}",
        Refusal::Starting
    );
    Ok(())
}

thread_local! {
    /// The connection whose call this thread answers, while it does.
    static ANSWERING: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}
/// A call under way.
struct UnderWayCall {
    method: String,
    /// The caller's.
    pid: u32,
    since: Instant,
    /// The calls it makes in turn, innermost last.
    within: Vec<String>,
    /// The connection's thread, answering it.
    thread: thread::ThreadId,
}
/// How long a stop waits on the control server before it names the calls
/// still under way.
const SLOW_STOP: Duration = Duration::from_secs(1);

/// A call under way on `connection`, listed until it is answered.
pub(super) struct UnderWay(u64);

impl UnderWay {
    pub(super) fn begin(connection: u64, method: &str, pid: u32) -> Self {
        UNDER_WAY.lock().unwrap().insert(
            connection,
            UnderWayCall {
                method: method.to_owned(),
                pid,
                since: Instant::now(),
                within: Vec::new(),
                thread: thread::current().id(),
            },
        );
        ANSWERING.set(Some(connection));
        Self(connection)
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        ANSWERING.set(None);
        UNDER_WAY.lock().unwrap().remove(&self.0);
    }
}

/// A call the worker makes while answering one, listed under it until it
/// returns: a stop held up names where the call waits.
pub(crate) struct Within(Option<u64>);

impl Within {
    pub(crate) fn enter(method: &str) -> Self {
        let mut calls = UNDER_WAY.lock().unwrap();
        // The answered call itself, entered on its way in, is not one it makes.
        let call = ANSWERING.get().and_then(|connection| {
            calls
                .get_mut(&connection)
                .filter(|call| !(call.within.is_empty() && call.method == method))
                .map(|call| (connection, call))
        });
        Self(call.map(|(connection, call)| {
            call.within.push(method.to_owned());
            connection
        }))
    }
}

impl Drop for Within {
    fn drop(&mut self) {
        if let Some(connection) = self.0
            && let Some(call) = UNDER_WAY.lock().unwrap().get_mut(&connection)
        {
            call.within.pop();
        }
    }
}

/// Whether `thread` is answering a read: one a stop need not wait on, as its
/// caller, whose connection the stop ended, can no longer hear the answer.
pub(super) fn reading(thread: thread::ThreadId) -> bool {
    UNDER_WAY.lock().unwrap().values().any(|call| {
        call.thread == thread && crate::control::methods::reads_recent_scan(&call.method)
    })
}

/// Each call under way: its method, its caller's pid and program, and for how long.
pub(crate) fn under_way() -> Vec<String> {
    UNDER_WAY
        .lock()
        .unwrap()
        .values()
        .map(
            |UnderWayCall {
                 method,
                 pid,
                 since,
                 within,
                 ..
             }| {
                let program = vendetta_protocol_rt::process::info(*pid)
                    .map(|(_, name)| name)
                    .unwrap_or_default();
                format!(
                    "{method} from pid {pid} {}for {:.1} s{}",
                    match program.as_str() {
                        "" => String::new(),
                        program => format!("({program}) "),
                    },
                    since.elapsed().as_secs_f64(),
                    match within.as_slice() {
                        [] => String::new(),
                        within => format!(", in {}", within.join(" > ")),
                    }
                )
            },
        )
        .collect()
}

pub(crate) struct Server {
    path: PathBuf,
    hub: Arc<Mutex<Hub>>,
    stop: Arc<AtomicBool>,
    context: Arc<Shared>,
    park: Arc<park::Park<connection::Connection>>,
    threads: Vec<JoinHandle<()>>,
    _lock: File,
}

impl Server {
    pub(crate) fn start(tmux_socket: PathBuf, supervision: Supervision) -> Result<Self> {
        let server = Self::bind(
            vendetta_protocol_rt::socket_path()?,
            tmux_socket,
            supervision,
        )?;
        // The relay and schedules run here record their prompts with the rest.
        let prompts = server.hub.lock().unwrap().prompts.clone();
        prompts
            .lock()
            .unwrap()
            .remember_in(vendetta_protocol_rt::state_directory());
        vendetta_agents::agents::prompts::install(prompts);
        // Commands asked again under their request ID run once.
        crate::control::requests::install(crate::control::requests::open_worker());
        // The worker's own service calls announce themselves here.
        vendetta_plugins::services::install(server.publisher());
        crate::worker::fleet::install_shared_services();
        vendetta_people::people::page_names::install_workers(|| {
            let workers = crate::worker::fleet::enrolled().into_iter();
            workers.map(|(_, name)| name).collect()
        });
        let publish = server.publisher();
        vendetta_people::secrets::worker().install(
            Box::new(move |event| {
                if let vendetta_protocol::Event::Secrets { changed } = event
                    && changed.iter().any(|what| {
                        use vendetta_protocol::secrets::Changed;
                        matches!(what, Changed::Policy | Changed::Providers)
                    })
                {
                    crate::worker::plugin_keys::changed();
                }
                publish(event);
            }),
            stopping,
        );
        vendetta_agents::agents::harness_plugins::install(&server.path, server.publisher());
        vendetta_projects::projects::registry::install(server.publisher());
        vendetta_agents::agents::bindings::install(
            vendetta_projects::projects::registry::name,
            vendetta_projects::projects::registry::bindings_elsewhere,
        );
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
        let (context, park) = (self.context.clone(), self.park.clone());
        let connect = Box::new(move || -> Result<UnixStream> {
            let (near, far) = UnixStream::pair()?;
            let peer = Peer {
                pid: std::process::id(),
                start: vendetta_protocol_rt::process::process_start(std::process::id()),
                relayed: None,
                supervision: context.supervision.clone(),
                #[cfg(test)]
                reporter: false,
            };
            park.add(connection::Connection::new(
                far,
                &context,
                peer,
                true,
                None,
                Label::Coordinator,
            )?);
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
        let (context, park) = (self.context.clone(), self.park.clone());
        Box::new(move || {
            let (near, far) = UnixStream::pair()?;
            let peer = Peer {
                pid: std::process::id(),
                start: vendetta_protocol_rt::process::process_start(std::process::id()),
                relayed: None,
                supervision: context.supervision.clone(),
                reporter: true,
            };
            let connection =
                connection::Connection::new(far, &context, peer, false, None, Label::Reporter)
                    .map_err(std::io::Error::other)?;
            park.add(connection);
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
                        pid: None,
                        topics: topics.into_iter().chain([Topic::Resync]).collect(),
                        sink: Sink::Channel {
                            queue,
                            overflowed: overflowed.clone(),
                        },
                    },
                );
                drop(hub);
                list_order::stir();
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
        let told = self.owner_told(false, None);
        Arc::new(move |title: &str, text: &str| told(title, text, None))
    }

    /// Tells the owner something about a project, targeting that project in the apps.
    pub(crate) fn owner_project_alert(&self) -> vendetta_projects::projects::reconcile::Alerter {
        let told = self.owner_told(false, None);
        Arc::new(move |project: &str, text: &str| {
            let target = (!project.is_empty() && project != "Vendetta").then(|| {
                vendetta_protocol::rpc::alerts::Target {
                    kind: "project".into(),
                    name: Some(project.to_owned()),
                }
            });
            told("Vendetta", text, target);
        })
    }

    /// Tells the owner something of a group chat, which opens from it.
    pub(crate) fn owner_group_alert(
        &self,
    ) -> Box<dyn Fn(vendetta_group_host::Alert) + Send + Sync> {
        let told = self.owner_told(false, None);
        Box::new(move |alert: vendetta_group_host::Alert| {
            let target = vendetta_protocol::rpc::alerts::Target {
                kind: GROUP.into(),
                name: Some(alert.group),
            };
            let text = format!("{}: {}", alert.title, alert.text);
            told(&alert.title, &text, Some(target));
        })
    }

    /// [`Self::owner_alert`], posted in every chat platform's root chat too.
    pub(crate) fn owner_notice(&self) -> vendetta_secrets::Tell {
        let told = self.owner_told(true, None);
        Arc::new(move |text: &str| told("Vendetta", text, None))
    }

    fn owner_told(
        &self,
        posted: bool,
        default_target: Option<vendetta_protocol::rpc::alerts::Target>,
    ) -> impl Fn(&str, &str, Option<vendetta_protocol::rpc::alerts::Target>) + Send + Sync + use<>
    {
        let hub = self.hub.clone();
        move |title: &str, text: &str, target: Option<vendetta_protocol::rpc::alerts::Target>| {
            let now = chrono::Utc::now().timestamp_millis();
            let target = target.or_else(|| default_target.clone());
            let of_group = target.as_ref().is_some_and(|target| target.kind == GROUP);
            if let Ok(text) = crate::worker::alerts::text(text) {
                let mut locked = hub.lock().unwrap();
                let added = locked.alerts.add(
                    text.clone(),
                    vendetta_protocol::rpc::alerts::Sound::default(),
                    now,
                    vendetta_protocol::rpc::alerts::Origin {
                        kind: vendetta_protocol::rpc::alerts::OriginKind::Process,
                        name: "vendetta".into(),
                        conversation_key: None,
                        computer: crate::worker::coordinator::own_name()
                            .or_else(|| Some(vendetta_protocol_rt::programs::host_name())),
                        target,
                    },
                    now,
                );
                if let Ok(alert) = added {
                    if posted {
                        locked.alerts.post(alert.id);
                    }
                    locked.alerts.fire(now);
                    locked.publish(&Event::Alerts);
                }
                if of_group {
                    locked.notify_of_group(title, &text);
                    return;
                }
                locked.notify(rpc_plugins::Notification {
                    agent: title.to_owned(),
                    event: "error".into(),
                    text,
                    ..rpc_plugins::Notification::default()
                });
            }
        }
    }

    /// Starts `watch_agents` on demand: the reconciler watches only while
    /// a trusted project file declares an agent, and drops it otherwise.
    pub(crate) fn agent_watcher(&self) -> vendetta_projects::projects::reconcile::Watcher {
        let hub = self.hub.clone();
        Arc::new(move || {
            let (sender, receiver) = mpsc::channel();
            hub.lock().unwrap().watchers.push(sender);
            list_order::stir();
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
        let (sender, receiver) = mpsc::channel();
        self.hub.lock().unwrap().watchers.push(sender);
        list_order::stir();
        receiver
    }

    fn bind(path: PathBuf, tmux_socket: PathBuf, supervision: Supervision) -> Result<Self> {
        let directory = path.parent().context("Control socket has no directory")?;
        vendetta_protocol_rt::private_directory(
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
        STOPPING.store(false, Ordering::Release);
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
        // Fleet listings it may read never hold up the scan, nor stopping:
        // it ends after the read under way, unwaited.
        {
            let (stop, hub, tmux_socket) = (stop.clone(), hub.clone(), tmux_socket.clone());
            vendetta_instance::Builder::new()
                .name("list-order".into())
                .spawn(move || list_order::list_loop(&tmux_socket, &hub, &stop))?;
        }
        let outgoing = Arc::new(Outgoing::default());
        let writer = outgoing.start("control-subscriber")?;
        let context = Arc::new(Shared {
            tmux_socket,
            hub: hub.clone(),
            supervision,
            stop: stop.clone(),
            outgoing,
            connections,
        });
        // A connection holds a thread only while it is answered.
        let pool = park::Pool::new(
            "control-connection",
            POOL_KEEP,
            POOL_WARM,
            POOL_QUICK,
            vendetta_protocol::timer("CONTROL_POOL_GROW", POOL_GROW_AFTER),
            usize::MAX,
            true,
        );
        let park = park::Park::new(pool.clone(), IDLE_RELEASE)?;
        let poller = {
            let park = park.clone();
            vendetta_instance::Builder::new()
                .name("control-poll".into())
                .spawn(move || park.run())?
        };
        let acceptor = {
            let (context, park) = (context.clone(), park.clone());
            vendetta_instance::Builder::new()
                .name("control-accept".into())
                .spawn(move || accept_loop(&listener, &context, &park, poller, &pool))?
        };
        Ok(Self {
            path,
            hub,
            stop,
            context,
            park,
            threads: vec![publisher, fates, acceptor, writer],
            _lock: lock,
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        begin_stop();
        vendetta_agents::agents::prompts::stir();
        list_order::stir();
        // A connection waiting on the host would hold the stop until its call's time.
        vendetta_people::people::sandboxes::host_calls::close();
        // Wake the blocking accept, then every connection's reader.
        let _ = UnixStream::connect(&self.path);
        for (_, stream) in self.context.connections.lock().unwrap().drain() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        let started = std::time::Instant::now();
        let mut named = false;
        for thread in self.threads.drain(..) {
            while !named && !thread.is_finished() {
                if started.elapsed() >= SLOW_STOP {
                    named = true;
                    for call in under_way() {
                        eprintln!("Stopping: waiting on the control call {call}");
                    }
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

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
