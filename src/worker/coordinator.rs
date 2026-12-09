//! A worker's link to its coordinator (docs/coordinator.md): with a
//! `[coordinator] url` and the id and token `join` wrote to
//! `coordinator/enrollment.json`, the worker dials the coordinator's
//! `/v1/worker`, says hello, and stays linked, pinging, and relinks with
//! backoff when the link ends. With no `[coordinator]` table it never dials,
//! and `coordinator_status` reads `off`: a worker alone works as it did.

use crate::coordinator::{Line, Own, endpoint, now_ms, serve};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    net::{TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{WebSocket, stream::MaybeTlsStream};
use vendetta_protocol::write_private;
use vendetta_protocol::{
    Event,
    rpc::coordinator::{CoordinatorStatusReply, Join, Joined, LINK_PROTOCOL, LinkHello, LinkState},
};

/// `[coordinator]` in a worker's config: which coordinator it joined.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The coordinator's address, as `vendetta coordinator join` wrote it.
    pub url: String,
}

pub fn validate(settings: &Option<Settings>) -> Result<()> {
    if let Some(settings) = settings {
        endpoint(&settings.url).context("[coordinator] url")?;
    }
    Ok(())
}

/// What `join` gave this worker: `coordinator/enrollment.json`, private.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    worker_id: String,
    token: String,
}

/// Where this worker keeps its keys and enrollment.
fn directory() -> PathBuf {
    vendetta_protocol::state_directory().join("coordinator")
}

/// This worker's id at its coordinator, while it has joined one.
pub fn worker_id() -> Option<String> {
    enrollment().map(|enrolled| enrolled.worker_id)
}

fn enrollment() -> Option<Enrollment> {
    let bytes = std::fs::read(directory().join("enrollment.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Whether this worker joined a coordinator: it then holds the projects,
/// whether or not it can be reached now.
pub fn enrolled() -> bool {
    directory().join("enrollment.json").is_file()
}

/// This worker's id at its coordinator, while it is joined to one.
pub fn enrolled_id() -> Option<String> {
    enrollment().map(|enrolled| enrolled.worker_id)
}

/// Where the Master runs, as this worker knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MasterPlace {
    /// Joined to no coordinator: this worker runs its own Master, as always.
    Alone,
    /// The coordinator chose this worker.
    Here,
    /// Another worker, by name: this one starts none.
    Elsewhere(String),
    /// Joined, but no coordinator has said yet, or none can run it: none here.
    Unknown,
}

const MASTER_FILE: &str = "master.json";

/// Where the Master runs: kept in `coordinator/master.json` from the
/// coordinator's word at each link, so it holds while the coordinator is down.
pub fn master_place() -> MasterPlace {
    type Stamp = [Option<(std::time::SystemTime, u64)>; 2];
    // Read again whenever the enrollment or the word changes: a join, a
    // leave, or the coordinator's next word counts at once.
    static LAST: Mutex<Option<(Stamp, MasterPlace)>> = Mutex::new(None);
    let stamp: Stamp = ["enrollment.json", MASTER_FILE].map(|name| {
        std::fs::metadata(directory().join(name))
            .ok()
            .and_then(|meta| Some((meta.modified().ok()?, meta.len())))
    });
    let mut last = LAST.lock().unwrap();
    if let Some((known, place)) = last.as_ref()
        && *known == stamp
    {
        return place.clone();
    }
    let place = match enrollment() {
        None => MasterPlace::Alone,
        Some(enrolled) => match told_master() {
            Some(master) if master.id == enrolled.worker_id => MasterPlace::Here,
            Some(master) => MasterPlace::Elsewhere(master.name),
            None => MasterPlace::Unknown,
        },
    };
    *last = Some((stamp, place.clone()));
    place
}

/// What the coordinator last said of the Master's worker.
fn told_master() -> Option<crate::coordinator::MasterWorker> {
    let told: Option<Option<crate::coordinator::MasterWorker>> =
        std::fs::read(directory().join(MASTER_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    told.flatten()
}

/// Whether this worker may run its own Master.
pub fn runs_master() -> bool {
    matches!(master_place(), MasterPlace::Alone | MasterPlace::Here)
}

/// Keeps what the coordinator said of the Master's worker; a change is the
/// agents' to reread, their Master marks moving with it.
fn remember_master(master: Option<crate::coordinator::MasterWorker>, publish: &dyn Fn(&Event)) {
    let path = directory().join(MASTER_FILE);
    let known: Option<Option<crate::coordinator::MasterWorker>> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    if known.as_ref() == Some(&master) {
        return;
    }
    match serde_json::to_vec(&master)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| write_private(&path, &bytes))
    {
        Ok(()) => {
            publish(&Event::Agents);
            publish(&Event::History);
            publish(&Event::Coordinator);
        }
        Err(error) => eprintln!("Coordinator link: keeping the Master's worker: {error:#}"),
    }
}

const APP_FILE: &str = "app.json";

/// What the coordinator last said of its own app, kept in `directory`.
fn told_app(directory: &Path) -> Option<String> {
    std::fs::read(directory.join(APP_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Option<String>>(&bytes).ok())
        .flatten()
}

/// Keeps what the coordinator said of its own app in `directory`: whether it changed.
fn remember_app(directory: &Path, app_url: Option<&str>) -> Result<bool> {
    if told_app(directory).as_deref() == app_url {
        return Ok(false);
    }
    write_private(&directory.join(APP_FILE), &serde_json::to_vec(&app_url)?)?;
    Ok(true)
}

/// Asks the coordinator for its own app's address, on a thread and channel
/// of its own, once per link. A coordinator that does not know the call
/// answers an error, and then there is none.
fn ask_app(link: &Arc<crate::coordinator::link::Link>, hooks: &Arc<crate::worker::fleet::Hooks>) {
    let (link, hooks) = (link.clone(), hooks.clone());
    let _ = thread::Builder::new()
        .name("coordinator app".into())
        .spawn(move || {
            let told = link
                .lease()
                .and_then(|mut lease| {
                    lease.call(
                        "coordinator_app",
                        serde_json::json!({}),
                        Duration::from_secs(20),
                    )
                })
                .map(|answer| answer["app_url"].as_str().map(str::to_owned))
                .unwrap_or_else(|error| {
                    eprintln!("Coordinator link: its app's address: {error:#}");
                    None
                });
            match remember_app(&directory(), told.as_deref()) {
                Ok(true) => (hooks.deliver)(&Event::Coordinator),
                Ok(false) => {}
                Err(error) => eprintln!("Coordinator link: keeping its app's address: {error:#}"),
            }
        });
}

/// The `[coordinator]` table of the config at `path`, read alone and often:
/// the link follows a `join` or `leave` without a restart.
fn settings(path: &Path) -> Option<Settings> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut table: toml::Table = toml::from_str(&raw).ok()?;
    table.remove("coordinator")?.try_into().ok()
}

fn config_file(config: Option<PathBuf>) -> Result<PathBuf> {
    Ok(std::path::absolute(
        config.unwrap_or_else(crate::config::default_path),
    )?)
}

static STATUS: Mutex<Option<CoordinatorStatusReply>> = Mutex::new(None);

/// `coordinator_status`.
pub fn status() -> CoordinatorStatusReply {
    let mut status = STATUS.lock().unwrap().clone().unwrap_or_default();
    status.leases = super::leases::held();
    status.master = enrollment().and_then(|_| told_master());
    status.proxies = super::proxies::told().filter(|proxies| proxies.any());
    status.app_url = enrollment().and_then(|_| told_app(&directory()));
    status.worker_name = enrollment()
        .map(|_| crate::projects::registry::me())
        .filter(|name| !name.is_empty());
    status
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

fn set(publish: &Publish, state: LinkState, url: Option<&str>, worker_id: Option<&str>) {
    let changed = {
        let mut status = STATUS.lock().unwrap();
        let current = status.clone().unwrap_or_default();
        let url = url.map(str::to_owned);
        let worker_id = worker_id.map(str::to_owned);
        if current.state == state && current.url == url && current.worker_id == worker_id {
            false
        } else {
            *status = Some(CoordinatorStatusReply {
                state,
                url,
                worker_id,
                worker_name: None,
                since_ms: (state != LinkState::Off).then(now_ms),
                leases: Vec::new(),
                master: None,
                proxies: None,
                app_url: None,
            });
            true
        }
    };
    if changed {
        publish(&Event::Coordinator);
    }
}

/// Starts the link's thread; the worker calls this once.
pub fn start(config: Option<PathBuf>, publish: Publish, hooks: crate::worker::fleet::Hooks) {
    let Ok(path) = config_file(config) else {
        return;
    };
    // Before any plugin starts: a joined worker runs leased plugins only under their lease.
    super::leases::enrolled(target(&path).as_ref().map(|(_, e)| e.worker_id.as_str()));
    thread::Builder::new()
        .name("coordinator".into())
        .spawn(move || supervise(&path, &publish, hooks))
        .expect("coordinator thread");
}

/// What the link needs to dial: the coordinator's URL and this worker's enrollment.
fn target(path: &Path) -> Option<(String, Enrollment)> {
    Some((settings(path)?.url, enrollment()?))
}

fn supervise(path: &Path, publish: &Publish, hooks: crate::worker::fleet::Hooks) {
    let hooks = Arc::new(hooks);
    let heartbeat = vendetta_protocol::Heartbeat::new("Coordinator link", Duration::from_secs(120));
    let poll = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    let mut backoff = vendetta_link::Backoff::default();
    let mut last: Option<(String, Enrollment)> = None;
    loop {
        heartbeat.beat();
        // The coordinator's proxies served while joined, gone once not;
        // and other workers' gateways reached through it.
        super::proxies::sync();
        crate::tools::fleet::sync();
        let Some((url, enrolled)) = target(path) else {
            super::leases::enrolled(None);
            set(publish, LinkState::Off, None, None);
            last = None;
            thread::sleep(poll);
            continue;
        };
        if last.as_ref() != Some(&(url.clone(), enrolled.clone())) {
            // Joined anew, or another coordinator: dial at once.
            backoff.reset();
            last = Some((url.clone(), enrolled.clone()));
            super::leases::enrolled(Some(&enrolled.worker_id));
        }
        if !backoff.ready() {
            if STATUS.lock().unwrap().as_ref().map(|s| s.state) != Some(LinkState::Unreachable) {
                set(
                    publish,
                    LinkState::Unreachable,
                    Some(&url),
                    Some(&enrolled.worker_id),
                );
            }
            thread::sleep(poll.min(backoff.wait()));
            continue;
        }
        set(
            publish,
            LinkState::Linking,
            Some(&url),
            Some(&enrolled.worker_id),
        );
        let result = linked(path, &url, &enrolled, &heartbeat, publish, &hooks, || {
            backoff.reset();
            set(
                publish,
                LinkState::Linked,
                Some(&url),
                Some(&enrolled.worker_id),
            );
        });
        super::leases::unlinked();
        if let Err(error) = &result {
            eprintln!("Coordinator link ({url}): {error:#}");
        }
        backoff.failed();
        if target(path).is_some() {
            set(
                publish,
                LinkState::Unreachable,
                Some(&url),
                Some(&enrolled.worker_id),
            );
        }
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// Opens `url`'s worker endpoint, bounded by `timeout` each step.
fn dial(url: &str, timeout: Duration) -> Result<Socket> {
    let endpoint = endpoint(url)?;
    let uri: tungstenite::http::Uri = endpoint.parse()?;
    let host = uri.host().context("No host")?;
    let port = uri
        .port_u16()
        .unwrap_or(if uri.scheme_str() == Some("wss") {
            443
        } else {
            80
        });
    let address = (host, port)
        .to_socket_addrs()?
        .next()
        .with_context(|| format!("{host} has no address"))?;
    let stream = TcpStream::connect_timeout(&address, timeout)
        .with_context(|| {
            format!("No coordinator answers at {host}:{port}: check the URL, and that `vendetta coordinator run` runs there")
        })?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.set_nodelay(true)?;
    let (socket, _) = tungstenite::client_tls_with_config(
        endpoint,
        stream,
        Some(serve::websocket_config()),
        None,
    )
    .map_err(|error| anyhow::anyhow!("The coordinator's WebSocket: {error}"))?;
    Ok(socket)
}

fn tcp(socket: &Socket) -> Result<&TcpStream> {
    Ok(match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => stream,
        MaybeTlsStream::Rustls(stream) => stream.get_ref(),
        _ => bail!("Unexpected stream"),
    })
}

fn tick(socket: &Socket, every: Duration) -> Result<()> {
    tcp(socket)?.set_read_timeout(Some(every))?;
    Ok(())
}

/// How often the link's loop runs its pass while nothing comes: lease
/// calls, events, and devices are taken there.
pub(crate) const IDLE: Duration = Duration::from_millis(50);

/// The first line a coordinator answers, within `timeout`.
fn answer(socket: &mut Socket, timeout: Duration) -> Result<Own> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(line) = receive(socket)? {
            return match line {
                Line::Other(own) => Ok(own),
                _ => bail!("The coordinator answered with no reply"),
            };
        }
        ensure!(Instant::now() < deadline, "The coordinator did not answer");
    }
}

fn receive(socket: &mut Socket) -> Result<Option<Line>> {
    Ok(serve::receive(socket)?)
}

/// One link: hello, then the link both ways until it ends, goes silent, or
/// this worker leaves or changes coordinator. `up` runs once it is welcome.
/// While it is up, this worker's listings hold the fleet's (`fleet.rs`).
fn linked(
    path: &Path,
    url: &str,
    enrolled: &Enrollment,
    heartbeat: &vendetta_protocol::Heartbeat,
    publish: &Publish,
    hooks: &Arc<crate::worker::fleet::Hooks>,
    up: impl FnOnce(),
) -> Result<()> {
    let mut socket = dial(url, Duration::from_secs(10))?;
    let build = crate::people::sharing::build_info();
    serve::send(
        &mut socket,
        &Line::Other(Own::Hello(LinkHello {
            worker_id: enrolled.worker_id.clone(),
            token: enrolled.token.clone(),
            protocol: LINK_PROTOCOL,
            version: build.version,
            revision: build.revision,
            build: build.build,
            app_url: app_url(path),
        })),
    )?;
    tick(&socket, Duration::from_millis(500))?;
    let deliver = |event: &Event| (hooks.deliver)(event);
    let master = match answer(&mut socket, Duration::from_secs(10))? {
        Own::Welcome {
            worker_id,
            master,
            proxies,
            ..
        } if worker_id == enrolled.worker_id => {
            // Its proxies serve this worker's agents and sandboxes from now on.
            super::proxies::remember(&proxies);
            master
        }
        Own::Refused { error } => bail!("The coordinator refused this worker: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    };
    serve::prepare(tcp(&socket)?)?;
    let accept = {
        let hooks = hooks.clone();
        Box::new(move || (hooks.connect)())
    };
    let on_event = {
        let hooks = hooks.clone();
        Box::new(move |event| crate::worker::fleet::delivered(&hooks, event))
    };
    let (link, lines) =
        crate::coordinator::link::Link::new(vendetta_link::Side::Dialer, accept, on_event);
    // What happened while unlinked is the fleet's to reread, not to pass on.
    while hooks.events.lock().unwrap().try_recv().is_ok() {}
    crate::worker::fleet::set_link(Some(link.clone()));
    // Kept once the link is set: a worker told another runs the Master
    // reaches it at once (`start_master`), never "the coordinator is down".
    remember_master(master, &deliver);
    // What this worker held alone before its first link joins the coordinator's.
    if let Some(upload) = crate::worker::shared::first_upload() {
        let _ = thread::Builder::new()
            .name("coordinator merge".into())
            .spawn(move || crate::worker::shared::merge(upload));
    }
    crate::worker::fleet::changed(hooks);
    crate::projects::registry::want_sync();
    ask_app(&link, hooks);
    up();
    let check = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    let mut checked = Instant::now();
    let mut devices_told = None;
    let mut reads_told = None;
    let fd = std::os::fd::AsRawFd::as_raw_fd(tcp(&socket)?);
    let result = crate::coordinator::link::drive(
        &mut socket,
        fd,
        IDLE,
        &link,
        &lines,
        |own| {
            match own {
                Own::Leases { grants } => {
                    if super::leases::told(&grants) {
                        publish(&Event::Coordinator);
                    }
                }
                Own::Credentials { versions } => super::credentials::told(versions),
                Own::Update { revision } => detached(
                    path,
                    &["update", "apply", "--revision", &revision, "--report"],
                ),
                Own::Rollback { revision } => {
                    detached(path, &["update", "rollback", "--report", &revision])
                }
                Own::Master(master) => remember_master(master, &deliver),
                Own::Devices {
                    devices,
                    revoked,
                    web_push_key,
                } => {
                    if let Err(error) =
                        crate::worker::app_devices::take(&devices, &revoked, web_push_key)
                    {
                        eprintln!("Coordinator: the app's devices: {error:#}");
                    }
                }
                Own::Shared {
                    store,
                    version,
                    value,
                } => {
                    crate::worker::shared::received(&store, version, &value);
                    // Teams and mutes show in every listing.
                    for event in [Event::Teams, Event::Agents] {
                        publish(&event);
                    }
                }
                Own::Schedules { version, records } => schedules_told(version, records),
                Own::ProxyFolders { folders } => super::proxies::folders(folders),
                // The coordinator's pipe from another gateway to this one's.
                Own::Connect { s, target, socket } => link.join_pipe(
                    s,
                    (target == crate::tools::fleet::TARGET
                        && socket == crate::tools::fleet::SOCKET)
                        .then(crate::tools::fleet::provide_socket),
                ),
                Own::Refused { error } => bail!("The coordinator ended the link: {error}"),
                other => bail!("Unexpected line from the coordinator: {other:?}"),
            }
            Ok(())
        },
        || {
            heartbeat.beat();
            // Lease calls, each on a channel of its own; the answer is the
            // leases module's to take.
            let (calls, changed) = super::leases::calls();
            if changed {
                publish(&Event::Coordinator);
            }
            for call in calls {
                lease_call(&link, call);
            }
            projects_sync(&link);
            if LEASE_ANSWERED.swap(false, std::sync::atomic::Ordering::AcqRel) {
                publish(&Event::Coordinator);
            }
            // This worker's own changes, once each per pass.
            let mut events: Vec<Event> = Vec::new();
            while let Ok(event) = hooks.events.lock().unwrap().try_recv() {
                if !events.contains(&event) {
                    events.push(event);
                }
            }
            for event in &events {
                link.event(event);
            }
            // This worker's own devices, whenever they change: the
            // coordinator adopts them.
            let now =
                crate::worker::app_devices::stamp(&vendetta_protocol::notifications_directory());
            if now != devices_told {
                if let Some((devices, web_push)) = crate::worker::app_devices::own() {
                    link.send(&Line::Other(Own::Paired { devices, web_push }))?;
                }
                devices_told = now;
            }
            // Its app's read markers, whole, whenever they change: the
            // coordinator's app reads its chats up to them. A new link sends them again.
            let own_reads = vendetta_protocol::notifications_directory()
                .join(vendetta_protocol::app_reads::OWN);
            let now = vendetta_protocol::app_reads::stamp(&own_reads);
            if now.is_some() && now != reads_told {
                let reads = vendetta_protocol::app_reads::read(&own_reads);
                link.send(&Line::Other(Own::Reads { reads }))?;
                reads_told = now;
            }
            if checked.elapsed() >= check {
                checked = Instant::now();
                // Claims made while the coordinator could not hear them.
                sync_claims();
                super::proxies::sync();
                crate::tools::fleet::sync();
                if target(path).is_none_or(|(now, again)| now != url || again != *enrolled) {
                    return Ok(false);
                }
            }
            Ok(true)
        },
    );
    crate::worker::fleet::set_link(None);
    crate::worker::shared::unlinked();
    crate::worker::fleet::changed(hooks);
    let _ = socket.close(None);
    let _ = socket.flush();
    result
}

/// This worker's app endpoint, where apps reach it while the coordinator
/// does not answer: its app plugin's `public_url` as `ws(s)://…/v1`.
fn app_url(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let table: toml::Table = toml::from_str(&raw).ok()?;
    crate::coordinator::app_url(table.get("plugins")?.as_table()?)
}

/// Files this worker's projects with the coordinator's when a sync was
/// asked for, on a thread and channel of its own, one at a time, at most
/// every [`SYNC_EVERY`]; a failed one is asked for again.
fn projects_sync(link: &Arc<crate::coordinator::link::Link>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    const SYNC_EVERY: Duration = Duration::from_millis(500);
    if RUNNING.load(Ordering::Acquire)
        || LAST
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < SYNC_EVERY)
        || !crate::projects::registry::sync_wanted()
    {
        return;
    }
    RUNNING.store(true, Ordering::Release);
    *LAST.lock().unwrap() = Some(Instant::now());
    let link = link.clone();
    let spawned = std::thread::Builder::new()
        .name("projects sync".into())
        .spawn(move || {
            let synced = crate::projects::registry::sync(&|method, params| {
                link.lease()?.call(method, params, Duration::from_secs(20))
            });
            if let Err(error) = synced {
                eprintln!("Coordinator link: projects: {error:#}");
                crate::projects::registry::want_sync();
            }
            RUNNING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::Release);
        crate::projects::registry::want_sync();
    }
}

/// The coordinator's schedules, taken into this worker's cache off the
/// link's thread: taking them may wait on a run's lock, and the first time
/// records this worker's own with the coordinator through the link.
fn schedules_told(version: u64, records: Vec<vendetta_scheduler::Record>) {
    static NEWEST: Mutex<Option<(u64, Vec<vendetta_scheduler::Record>)>> = Mutex::new(None);
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    *NEWEST.lock().unwrap() = Some((version, records));
    if BUSY.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let _ = thread::Builder::new()
        .name("schedules cache".into())
        .spawn(|| {
            use std::sync::atomic::Ordering;
            loop {
                let next = NEWEST.lock().unwrap().take();
                if let Some((version, records)) = next {
                    if let Err(error) =
                        vendetta_scheduler::cache(&crate::scheduling::Worker, version, records)
                    {
                        eprintln!("Coordinator: caching the schedules: {error:#}");
                    }
                    continue;
                }
                BUSY.store(false, Ordering::Release);
                // Told again as it finished: this thread takes that too.
                if NEWEST.lock().unwrap().is_none() || BUSY.swap(true, Ordering::AcqRel) {
                    break;
                }
            }
        });
}

/// Tells the coordinator the claims it missed, off the link's thread.
fn sync_claims() {
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if BUSY.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let _ = thread::Builder::new()
        .name("schedule claims".into())
        .spawn(|| {
            if let Err(error) = vendetta_scheduler::sync_claims(&crate::scheduling::Worker) {
                eprintln!("Coordinator: schedule claims: {error:#}");
            }
            BUSY.store(false, std::sync::atomic::Ordering::Release);
        });
}

/// A lease call's answer changed what this worker holds since the last pass.
static LEASE_ANSWERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// One lease call on a channel of its own, its answer the leases module's;
/// on a thread, since the answer comes through the pass that asked.
fn lease_call(link: &Arc<crate::coordinator::link::Link>, call: vendetta_protocol::Frame) {
    let vendetta_protocol::Frame::Request { id, method, params } = call else {
        return;
    };
    let link = link.clone();
    let _ = thread::Builder::new()
        .name("lease call".into())
        .spawn(move || {
            let (result, error) = match link
                .lease()
                .and_then(|mut lease| lease.call(&method, params, Duration::from_secs(15)))
            {
                Ok(result) => (Some(result), None),
                Err(error) => (None, Some(format!("{error:#}"))),
            };
            if super::leases::answered(id, result, error) {
                LEASE_ANSWERED.store(true, std::sync::atomic::Ordering::Release);
            }
        });
}

/// This worker's keys' public halves, base64 (`identity.rs`): its Ed25519
/// identity and its X25519 sealing key, made at its first join and kept.
fn keys() -> Result<(String, String)> {
    Ok((
        super::identity::public(&super::identity::key()?),
        super::identity::seal_public()?,
    ))
}

fn host_name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: gethostname writes at most the buffer's length.
    let ok = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0;
    let name = if ok {
        let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
        String::from_utf8_lossy(&buffer[..end]).into_owned()
    } else {
        String::new()
    };
    let name = name.split('.').next().unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        "worker".into()
    } else {
        name
    }
}

/// The config at `path` with `[coordinator] url = URL` added.
fn with_table(raw: &str, url: &str) -> String {
    let mut text = raw.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&format!(
        "[coordinator]\nurl = {}\n",
        toml::Value::String(url.to_owned())
    ));
    text
}

/// The config `raw` without its `[coordinator]` table, every other line kept.
fn without_table(raw: &str) -> String {
    let mut kept = Vec::new();
    let mut skipping = false;
    for line in raw.lines() {
        let header = line.trim_start();
        if header.starts_with('[') {
            let name = header.trim_start_matches('[').trim_start();
            skipping = name.starts_with("coordinator]")
                || name.starts_with("coordinator.")
                || name.starts_with("coordinator ]");
        }
        if !skipping {
            kept.push(line);
        }
    }
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }
    let mut text = kept.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

fn one_exchange(url: &str, own: Own) -> Result<Own> {
    exchange_within(url, own, Duration::from_secs(15))
}

/// One line to the coordinator and its answer, each step within `wait`.
fn exchange_within(url: &str, own: Own, wait: Duration) -> Result<Own> {
    let mut socket = dial(url, wait)?;
    serve::send(&mut socket, &Line::Other(own))?;
    tick(&socket, Duration::from_millis(500))?;
    let answer = answer(&mut socket, wait);
    let _ = socket.close(None);
    let _ = socket.flush();
    answer
}

/// The config `install.sh` writes where there is none.
const DEFAULT_CONFIG: &str = include_str!("../../config.example.toml");

/// `vendetta coordinator join URL CODE`.
pub fn join(
    config: Option<PathBuf>,
    url: &str,
    code: &str,
    name: Option<String>,
    tags: Vec<String>,
) -> Result<()> {
    endpoint(url)?;
    let path = config_file(config)?;
    // No config yet: the one install.sh puts there, so joining leaves the
    // defaults (a terminal to start agents in) as installing does.
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DEFAULT_CONFIG.to_owned(),
        Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
    };
    let current: toml::Table =
        toml::from_str(&raw).with_context(|| format!("Parse {}", path.display()))?;
    ensure!(
        !current.contains_key("coordinator") && enrollment().is_none(),
        "This worker has joined a coordinator already: `vendetta coordinator leave` first"
    );
    let updated = with_table(&raw, url);
    crate::config::Config::parse(&updated, &path)?;
    // Tags given here, else the worker's own `[worker] tags`.
    let tags = if tags.is_empty() {
        crate::config::Config::parse(&updated, &path)?.worker.tags
    } else {
        tags
    };
    let (identity_pub, seal_pub) = keys()?;
    let build = crate::people::sharing::build_info();
    let join = Join {
        code: code.to_owned(),
        name: name.unwrap_or_else(host_name),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        tags,
        version: build.version,
        revision: build.revision,
        build: build.build,
        identity_pub,
        seal_pub,
    };
    let Joined { worker_id, token } = match join_answer(url, &join)? {
        Own::Joined(joined) => joined,
        Own::Refused { error } => bail!("The coordinator refused: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    };
    ensure!(
        vendetta_protocol::rpc::coordinator::valid_worker_id(&worker_id),
        "The coordinator gave no worker id"
    );
    write_private(
        &directory().join("enrollment.json"),
        &serde_json::to_vec_pretty(&Enrollment {
            worker_id: worker_id.clone(),
            token,
        })?,
    )?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, updated).with_context(|| format!("Write {}", path.display()))?;
    println!("Joined {url} as worker {worker_id}; the worker links within a few seconds.");
    Ok(())
}

/// How long `join` keeps asking a coordinator that does not answer.
const JOIN_BUDGET: Duration = Duration::from_secs(45);

/// The coordinator's answer to `join`, asked again while it does not answer
/// within [`JOIN_BUDGET`]: it takes the same worker's join again with the
/// code it redeemed, so an answer lost on a loaded host costs no new code.
fn join_answer(url: &str, join: &Join) -> Result<Own> {
    let deadline = Instant::now() + JOIN_BUDGET;
    loop {
        // Dialing and answering each take at most what is left.
        let left = deadline.saturating_duration_since(Instant::now()) / 2;
        match exchange_within(
            url,
            Own::Join(join.clone()),
            left.min(Duration::from_secs(15)),
        ) {
            Err(error) if Instant::now() + Duration::from_secs(2) < deadline => {
                eprintln!("The coordinator: {error:#}; asking again");
                thread::sleep(Duration::from_secs(1));
            }
            answer => return answer,
        }
    }
}

/// `vendetta coordinator leave`.
pub fn leave(config: Option<PathBuf>) -> Result<()> {
    let path = config_file(config)?;
    let raw = std::fs::read_to_string(&path).unwrap_or_default();
    let url = settings(&path).map(|settings| settings.url);
    let enrolled = enrollment();
    ensure!(
        url.is_some() || enrolled.is_some(),
        "This worker has joined no coordinator"
    );
    let told = match (&url, &enrolled) {
        (Some(url), Some(enrolled)) => one_exchange(
            url,
            Own::Leave {
                worker_id: enrolled.worker_id.clone(),
                token: enrolled.token.clone(),
            },
        )
        .and_then(|own| match own {
            Own::Left => Ok(()),
            Own::Refused { error } => bail!("{error}"),
            other => bail!("Unexpected answer: {other:?}"),
        }),
        _ => Err(anyhow::anyhow!("no enrollment to revoke")),
    };
    if raw
        .lines()
        .any(|line| line.trim_start().starts_with("[coordinator"))
    {
        std::fs::write(&path, without_table(&raw))
            .with_context(|| format!("Write {}", path.display()))?;
    }
    let _ = std::fs::remove_file(directory().join(MASTER_FILE));
    let _ = std::fs::remove_file(directory().join(APP_FILE));
    let _ = std::fs::remove_file(directory().join("proxies.json"));
    // The schedules this worker ran are its own again; the others' go.
    if let Some(enrolled) = &enrolled
        && let Err(error) = vendetta_scheduler::left(&enrolled.worker_id)
    {
        println!("The schedules this worker ran stay as they were cached: {error:#}");
    }
    let file = directory().join("enrollment.json");
    if file.exists() {
        std::fs::remove_file(&file).with_context(|| format!("Remove {}", file.display()))?;
    }
    match told {
        Ok(()) => println!("Left the coordinator; this worker works alone."),
        Err(error) => println!(
            "This worker works alone now, but the coordinator was not told ({error:#}): run `vendetta coordinator remove` there."
        ),
    }
    Ok(())
}

/// Runs this install's `vendetta --config PATH ARGUMENTS` apart from the
/// worker, which it restarts: in a transient unit of its own when a user
/// service manager runs, so stopping the worker's unit never stops it.
fn detached(path: &Path, arguments: &[&str]) {
    let spawned = (|| -> Result<()> {
        let vendetta = crate::update::layout::Layout::new()?.bin.join("vendetta");
        let log = {
            use std::os::unix::fs::OpenOptionsExt;
            vendetta_protocol::private_state_directory(&directory())?;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(directory().join("update.log"))?
        };
        let mut command = if systemd_user() {
            let mut command = std::process::Command::new("systemd-run");
            // The worker it restarts stays when the update ends.
            command.args([
                "--user",
                "--quiet",
                "--collect",
                "--property=KillMode=process",
            ]);
            let path = directory().join("update.log");
            for stream in ["StandardOutput", "StandardError"] {
                command.arg(format!("--property={stream}=append:{}", path.display()));
            }
            for (key, value) in std::env::vars_os() {
                use std::os::unix::ffi::OsStrExt;
                if key != "TMUX" && key != "TMUX_PANE" && !value.as_bytes().contains(&b'\n') {
                    let mut assignment = std::ffi::OsString::from("--setenv=");
                    assignment.push(&key);
                    assignment.push("=");
                    assignment.push(&value);
                    command.arg(assignment);
                }
            }
            command.arg("--").arg(&vendetta);
            command
        } else {
            use std::os::unix::process::CommandExt;
            let mut command = std::process::Command::new(&vendetta);
            command.process_group(0);
            command
        };
        command
            .arg("--config")
            .arg(path)
            .args(arguments)
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .context("Start the update")?;
        Ok(())
    })();
    if let Err(error) = spawned {
        eprintln!("Coordinator link: {error:#}");
    }
}

fn systemd_user() -> bool {
    !cfg!(target_os = "macos")
        && std::process::Command::new("systemctl")
            .args(["--user", "show-environment"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

/// The coordinator this worker joined: its URL and this worker's enrollment.
fn joined(config: Option<PathBuf>) -> Result<(String, Enrollment)> {
    target(&config_file(config)?)
        .context("This worker has joined no coordinator: `vendetta coordinator join` first")
}

/// The archive's pieces on the wire.
const PIECE: usize = 1 << 20;

/// Uploads the release in `folder`, this worker's own: its name there.
pub(crate) fn upload(config: Option<PathBuf>, folder: &Path) -> Result<String> {
    let (url, enrolled) = joined(config)?;
    let release: vendetta_protocol::rpc::coordinator::Release =
        serde_json::from_slice(&std::fs::read(folder.join("release.json"))?)?;
    let mut socket = dial(&url, Duration::from_secs(30))?;
    serve::send(
        &mut socket,
        &Line::Other(Own::Upload {
            worker_id: enrolled.worker_id,
            token: enrolled.token,
            release,
        }),
    )?;
    use std::io::Read;
    let mut archive = std::fs::File::open(folder.join("files.tar.gz"))?;
    let mut piece = vec![0; PIECE];
    loop {
        let read = archive.read(&mut piece)?;
        if read == 0 {
            break;
        }
        socket.send(tungstenite::Message::binary(piece[..read].to_vec()))?;
    }
    serve::send(&mut socket, &Line::Other(Own::UploadEnd))?;
    tick(&socket, Duration::from_millis(500))?;
    let answered = answer(&mut socket, Duration::from_secs(120));
    let _ = socket.close(None);
    let _ = socket.flush();
    match answered? {
        Own::Uploaded { name } => Ok(name),
        Own::Refused { error } => bail!("The coordinator refused the release: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    }
}

/// Fetches `revision` for this platform into `into`, as `release publish` writes one.
pub(crate) fn fetch(config: Option<PathBuf>, revision: &str, into: &Path) -> Result<()> {
    let (url, enrolled) = joined(config)?;
    let mut socket = dial(&url, Duration::from_secs(30))?;
    serve::send(
        &mut socket,
        &Line::Other(Own::Fetch {
            worker_id: enrolled.worker_id,
            token: enrolled.token,
            revision: revision.to_owned(),
        }),
    )?;
    let release = match answer(&mut socket, Duration::from_secs(60))? {
        Own::Release(release) => release,
        Own::Refused { error } => bail!("The coordinator has no such release: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    };
    std::fs::create_dir_all(into)?;
    std::fs::write(into.join("release.json"), serde_json::to_vec(&release)?)?;
    use std::io::Write;
    let mut archive = std::fs::File::create(into.join("files.tar.gz"))?;
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        ensure!(
            Instant::now() < deadline,
            "The release took too long to arrive"
        );
        match socket.read() {
            Ok(tungstenite::Message::Binary(piece)) => archive.write_all(&piece)?,
            Ok(tungstenite::Message::Text(text)) => match Line::parse(text.as_bytes())? {
                Line::Other(Own::FetchEnd) => break,
                Line::Other(Own::Refused { error }) => bail!("The coordinator: {error}"),
                _ => bail!("Unexpected line while fetching"),
            },
            Ok(tungstenite::Message::Close(_)) => bail!("The coordinator closed mid-release"),
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    archive.sync_all()?;
    let _ = socket.close(None);
    let _ = socket.flush();
    Ok(())
}

/// Tells the coordinator what this worker's apply or rollback of `revision` did.
pub(crate) fn report(
    config: Option<PathBuf>,
    revision: &str,
    state: &str,
    error: Option<String>,
) -> Result<()> {
    let (url, enrolled) = joined(config)?;
    match one_exchange(
        &url,
        Own::UpdateReport {
            worker_id: enrolled.worker_id,
            token: enrolled.token,
            revision: revision.to_owned(),
            state: state.to_owned(),
            error,
        },
    )? {
        Own::Noted => Ok(()),
        Own::Refused { error } => bail!("The coordinator refused the report: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_adds_the_table_and_leave_takes_only_it() {
        let raw = "# mine\n[master]\nenabled = false\n";
        let joined = with_table(raw, "https://c.example");
        assert_eq!(
            joined,
            "# mine\n[master]\nenabled = false\n\n[coordinator]\nurl = \"https://c.example\"\n"
        );
        let mut later = joined.clone();
        later.push_str("\n[plugins.app]\nenabled = true\n");
        assert_eq!(
            without_table(&later),
            "# mine\n[master]\nenabled = false\n\n[plugins.app]\nenabled = true\n"
        );
        assert_eq!(without_table(&with_table("", "http://x")), "");
        assert_eq!(without_table(raw), raw);
    }

    #[test]
    fn joining_with_no_config_keeps_the_installed_defaults() {
        // As `join` writes it where there is no config: a terminal to start agents in.
        let joined = with_table(DEFAULT_CONFIG, "https://c.example");
        let config =
            crate::config::Config::parse(&joined, std::path::Path::new("/c/config.toml")).unwrap();
        assert!(config.plugins.contains_key("terminal-tmux"), "{joined}");
        assert!(joined.ends_with("[coordinator]\nurl = \"https://c.example\"\n"));
    }

    #[test]
    fn the_app_endpoint_is_its_public_url_as_a_websocket() {
        use crate::coordinator::app_endpoint as endpoint_of;
        assert_eq!(
            endpoint_of("https://arch.example.ts.net:8743/").as_deref(),
            Some("wss://arch.example.ts.net:8743/v1")
        );
        assert_eq!(
            endpoint_of("http://127.0.0.1:9/v1").as_deref(),
            Some("ws://127.0.0.1:9/v1")
        );
        assert_eq!(endpoint_of("ftp://x"), None);
    }

    #[test]
    fn the_coordinators_app_is_kept_until_it_changes() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        assert_eq!(told_app(directory), None);
        assert!(remember_app(directory, Some("wss://fleet-app.example/v1")).unwrap());
        assert!(!remember_app(directory, Some("wss://fleet-app.example/v1")).unwrap());
        assert_eq!(
            told_app(directory).as_deref(),
            Some("wss://fleet-app.example/v1")
        );
        assert!(remember_app(directory, None).unwrap());
        assert_eq!(told_app(directory), None);
    }

    #[test]
    fn settings_read_the_url_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(settings(&path), None);
        std::fs::write(&path, "[coordinator]\nurl = \"http://127.0.0.1:1\"\n").unwrap();
        assert_eq!(settings(&path).unwrap().url, "http://127.0.0.1:1");
        assert!(validate(&Some(Settings { url: "nope".into() })).is_err());
    }
}
