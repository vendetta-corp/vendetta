//! The app's loopback WebSocket endpoint. Every connection must pair with a
//! one-time code or present a device token before it sees or sends anything.
//! TLS and reachability come from a private proxy such as `tailscale serve`.
use crate::app::{Attachment, AttachmentKind, Hub, OwnerInput};
use crate::app_devices::Store;
use crate::app_wire as wire;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use muxscope_protocol::rpc::teams::{EphemeralAgents, KeepAgents, MuteAgents, Teams};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    io::ErrorKind,
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket,
    handshake::server::{ErrorResponse, Request, Response},
    protocol::WebSocketConfig,
};

pub(crate) const PATH: &str = "/v1";
const MAX_CONNECTIONS: usize = 8;
const MAX_MESSAGE_BYTES: usize = 48 * 1024 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(10);
/// How long a connection waits on its socket before it sends what the hub
/// queued for it: replies and events wait for this at most.
const SLICE: Duration = Duration::from_millis(10);
const PING: Duration = Duration::from_secs(20);
const IDLE: Duration = Duration::from_secs(70);
#[cfg(not(test))]
const REVALIDATE: Duration = Duration::from_secs(5);
#[cfg(test)]
const REVALIDATE: Duration = Duration::from_millis(200);
/// Request calls running at once, across all connections; more wait their turn.
const MAX_CALLS: usize = 8;
/// Calls waiting across all connections; past it a request is refused `busy`.
const MAX_WAITING: usize = 128;
/// Calls one connection may have waiting, so one device cannot starve others.
const MAX_WAITING_PER_CONNECTION: usize = 32;
/// Narrations read at once, across all connections.
const MAX_NARRATIONS: usize = 2;
/// Bounds a single scheduler or hub call; the hub adapter itself stops at 15 seconds.
/// The accept loop never blocks: it polls a nonblocking listener.
const ACCEPT_WATCH: Duration = Duration::from_secs(60);
/// A connection's pass: past a worker call's [`CALL_TIMEOUT`] and a write's 10 s.
const CONNECTION_WATCH: Duration = Duration::from_secs(120);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The most chats whose screens one `screens` asks for.
const SCREENS: usize = 24;
/// A manual run launches or resumes an agent and waits for its prompt.
const RUN_TIMEOUT: Duration = Duration::from_secs(180);
/// Failed authentications tolerated per window before all attempts wait.
const FAILURES: usize = 10;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

pub(crate) struct Options {
    pub directory: PathBuf,
    pub control: PathBuf,
    /// Keep each chat's place in a team current from the worker's `teams`,
    /// and devices' project files from its `project_files`.
    pub teams: bool,
    /// `[plugins.messaging.voice] max_seconds`.
    pub voice_max_seconds: u32,
    /// `[plugins.messaging.narration.rewrite]`.
    pub rewrite: Option<crate::narration::RewriteSettings>,
    /// `[master] project`, empty without a Master.
    pub master_project: String,
    /// `[master] kept`, the project kept for a Master that is off.
    pub kept_project: String,
}

struct Shared {
    hub: Arc<Hub>,
    /// The voice that reads replies aloud, while the speech service offers
    /// one: this worker's, or, for a person without one, the admin's.
    narrator: Mutex<Option<Arc<crate::narration::Narrator>>>,
    /// `[plugins.messaging.narration.rewrite]`, for each narrator.
    rewrite: Option<crate::narration::RewriteSettings>,
    /// The worker's providers layer version, once it answered `providers`.
    providers_version: std::sync::atomic::AtomicU32,
    directory: PathBuf,
    store: Store,
    control: PathBuf,
    /// A plugin serves tasks, as `services` last said.
    tasks: AtomicBool,
    /// The web client's canonical folder, when one is served.
    web: Option<PathBuf>,
    client: Mutex<Option<Arc<muxscope_protocol::Client>>>,
    calls: Mutex<Calls>,
    narrations: AtomicUsize,
    failures: Mutex<VecDeque<Instant>>,
    /// Every connection thread, app and media.
    active: AtomicUsize,
    /// WebSocket and web client connections, up to `MAX_CONNECTIONS`.
    app_active: AtomicUsize,
    /// Media streams, up to `app_media::CONNECTIONS`.
    media_active: AtomicUsize,
    media_urls: Mutex<crate::app_media::Grants>,
    /// Owner videos uploading, by device.
    uploads: Mutex<crate::app_upload::Uploads>,
    /// The VAPID public key browsers subscribe with, while Web Push is on.
    web_push_key: Option<String>,
    /// This person is the admin, as the worker's `people` last said.
    admin: AtomicBool,
    /// `[master] project`, empty without a Master.
    master_project: String,
    stop: Arc<AtomicBool>,
}

static CONNECTIONS: AtomicU64 = AtomicU64::new(1);

impl Shared {
    fn narrator(&self) -> Option<Arc<crate::narration::Narrator>> {
        self.narrator.lock().unwrap().clone()
    }

    fn features(&self) -> wire::Features {
        wire::Features {
            personal_hub: self.tasks.load(Ordering::Relaxed),
            narration: self.narrator().is_some(),
            narration_rewrite: self.narrator().is_some_and(|narrator| narrator.rewrites()),
            transcription: self
                .hub
                .transcription
                .load(std::sync::atomic::Ordering::Relaxed),
            voice_max_seconds: self
                .hub
                .voice_max_seconds
                .load(std::sync::atomic::Ordering::Relaxed),
            web_push_key: self.web_push_key.clone(),
            admin: self.admin.load(Ordering::Acquire),
            providers: Some(self.providers_version.load(Ordering::Acquire))
                .filter(|version| *version > 0),
            master_project: Some(self.master_project.clone()).filter(|project| !project.is_empty()),
        }
    }
}

pub(crate) fn start(
    settings: &crate::AppSettings,
    options: &Options,
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
) -> Result<std::net::SocketAddr> {
    ensure!(
        settings.listen.ip().is_loopback(),
        "plugins.messaging.app.listen must be a loopback address; publish it privately with a proxy"
    );
    let listener = TcpListener::bind(settings.listen).context("Bind the app endpoint")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    if let Some(apns) = &settings.apns {
        let sender = crate::apns::start(
            apns.clone(),
            crate::app_devices::store_for(&options.directory),
            stop.clone(),
        )?;
        hub.lock().push.push(sender);
    }
    let web_push_key = if settings.web_push.enabled {
        let vapid = Arc::new(crate::web_push::Vapid::load_or_create(&options.directory)?);
        let key = vapid.public_key();
        let sender = crate::web_push::start(
            settings.web_push.clone(),
            crate::web_push::subject(&settings.web_push, &settings.public_url),
            vapid,
            crate::app_devices::store_for(&options.directory),
            stop.clone(),
        )?;
        hub.lock().push.push(sender);
        Some(key)
    } else {
        None
    };
    // The speech service's voice: asked now, and again by `watch_voice`, as
    // the speech plugin, or a person's link to the admin, comes and goes.
    let narrator = crate::narration::offered(&options.control).map(|piece_chars| {
        Arc::new(crate::narration::narrator(
            &options.control,
            &options.directory,
            options.rewrite.as_ref(),
            piece_chars,
        ))
    });
    let web = crate::app_web::root(settings.web.as_deref())?;
    {
        let mut state = hub.lock();
        state.has_master = !options.master_project.is_empty();
        state.kept_master = options.kept_project.clone();
    }
    hub.voice_max_seconds.store(
        options.voice_max_seconds,
        std::sync::atomic::Ordering::Relaxed,
    );
    let shared = Arc::new(Shared {
        hub,
        narrator: Mutex::new(narrator),
        rewrite: options.rewrite.clone(),
        providers_version: std::sync::atomic::AtomicU32::new(0),
        directory: options.directory.clone(),
        store: crate::app_devices::store_for(&options.directory),
        control: options.control.clone(),
        tasks: AtomicBool::new(tasks_served(&options.control)),
        web,
        client: Mutex::new(None),
        calls: Mutex::new(Calls::default()),
        narrations: AtomicUsize::new(0),
        failures: Mutex::new(VecDeque::new()),
        active: AtomicUsize::new(0),
        app_active: AtomicUsize::new(0),
        media_active: AtomicUsize::new(0),
        media_urls: Mutex::new(Default::default()),
        uploads: Mutex::new(crate::app_upload::Uploads::open(
            options.directory.join("uploads"),
        )?),
        web_push_key,
        admin: AtomicBool::new(false),
        master_project: options.master_project.clone(),
        stop,
    });
    // Unit tests' stand-in workers record every call; the watcher's would be among them.
    #[cfg(not(test))]
    sharing::watch(shared.clone())?;
    watch_voice(shared.clone())?;
    watch_tasks(shared.clone())?;
    if options.teams {
        watch_teams(shared.clone())?;
        watch_project_files(shared.clone())?;
    }
    serve(listener, shared)?;
    Ok(address)
}

/// A task list is rechecked this often even without a core event, in case one
/// was missed while reconnecting.
const TASK_RECHECK: Duration = Duration::from_secs(60);

/// Sends every connected device the hub's tasks as soon as they change
/// anywhere: Telegram, Master, another device, or the vault itself. The core
/// announces vault changes; this reads the list and sends it if it differs.
fn watch_tasks(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-tasks".into())
        .spawn(move || {
            let mut last: Option<String> = None;
            let mut events: Option<muxscope_protocol::Client> = None;
            let mut checked = Instant::now();
            while !shared.stop.load(Ordering::Acquire) {
                // Listens only while a plugin serves tasks.
                if !shared.tasks.load(Ordering::Relaxed) {
                    events = None;
                    last = None;
                    thread::sleep(Duration::from_secs(1));
                    continue;
                }
                if events
                    .as_ref()
                    .is_none_or(muxscope_protocol::Client::closed)
                {
                    events = muxscope_protocol::Client::connect(&shared.control, "messaging")
                        .and_then(|client| {
                            client.subscribe(&[muxscope_protocol::Topic::Tasks])?;
                            Ok(client)
                        })
                        .ok();
                    if events.is_none() {
                        thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                }
                let changed = match events
                    .as_ref()
                    .map(|client| client.next_event(Duration::from_secs(1)))
                {
                    Some(Ok(Some(_))) => true,
                    Some(Ok(None)) => checked.elapsed() >= TASK_RECHECK,
                    _ => {
                        events = None;
                        continue;
                    }
                };
                if !changed {
                    continue;
                }
                checked = Instant::now();
                if shared.active.load(Ordering::Acquire) == 0 {
                    // Nobody to tell; a device asks for tasks when it connects.
                    last = None;
                    continue;
                }
                let frame = tasks(&shared);
                if frame["available"] != true {
                    continue;
                }
                let mut stable = frame.clone();
                stable["as_of"] = Value::Null;
                let fingerprint = stable.to_string();
                if last.as_ref() != Some(&fingerprint) {
                    last = Some(fingerprint);
                    shared.hub.lock().emit(frame);
                    shared.hub.changed.notify_all();
                }
            }
        })?;
    Ok(())
}

/// Sends every connected device the project files as soon as the core says
/// they changed (a file found, edited, or trusted, or a declared agent's
/// state), as a `project_files` event, when the list differs from the last.
fn watch_project_files(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-project-files".into())
        .spawn(move || {
            let mut last: Option<String> = None;
            let mut events: Option<muxscope_protocol::Client> = None;
            let mut checked = Instant::now();
            while !shared.stop.load(Ordering::Acquire) {
                if events
                    .as_ref()
                    .is_none_or(muxscope_protocol::Client::closed)
                {
                    events = muxscope_protocol::Client::connect(&shared.control, "messaging")
                        .and_then(|client| {
                            client.subscribe(&[muxscope_protocol::Topic::ProjectFiles])?;
                            Ok(client)
                        })
                        .ok();
                    if events.is_none() {
                        thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                }
                let changed = match events
                    .as_ref()
                    .map(|client| client.next_event(Duration::from_secs(1)))
                {
                    Some(Ok(Some(_))) => true,
                    Some(Ok(None)) => checked.elapsed() >= TASK_RECHECK,
                    _ => {
                        events = None;
                        continue;
                    }
                };
                if !changed {
                    continue;
                }
                checked = Instant::now();
                if shared.active.load(Ordering::Acquire) == 0 {
                    last = None;
                    continue;
                }
                let Some(frame) = project_files(&shared) else {
                    continue;
                };
                let fingerprint = frame.to_string();
                if last.as_ref() != Some(&fingerprint) {
                    last = Some(fingerprint);
                    shared.hub.lock().emit(frame);
                    shared.hub.changed.notify_all();
                }
            }
        })?;
    Ok(())
}

/// The `project_files` event: every project file and its agents' states.
fn project_files(shared: &Shared) -> Option<Value> {
    let listed = client(shared)
        .ok()?
        .call_timeout("project_files", json!({}), CALL_TIMEOUT)
        .ok()?;
    let files: Vec<wire::ProjectFile> = serde_json::from_value(listed["files"].clone()).ok()?;
    Some(json!({"type": "project_files", "files": files}))
}

/// Chats are rechecked this often even without a core event: a manager's
/// chat appears after its team does.
const TEAM_RECHECK: Duration = Duration::from_secs(2);

/// Keeps each chat's place in a team current: whether it manages one, and
/// its manager's chat. The core announces team changes, and the teams are
/// read again only then or after subscribing; chats bound since are caught
/// by the recheck of the app routers' state files.
fn watch_teams(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-teams".into())
        .spawn(move || {
            let mut events: Option<muxscope_protocol::Client> = None;
            let mut teams: Option<Value> = None;
            let mut stamp: Option<u64> = None;
            let mut checked: Option<Instant> = None;
            while !shared.stop.load(Ordering::Acquire) {
                if events
                    .as_ref()
                    .is_none_or(muxscope_protocol::Client::closed)
                {
                    events = muxscope_protocol::Client::connect(&shared.control, "messaging")
                        .and_then(|client| {
                            client.subscribe(&[muxscope_protocol::Topic::Teams])?;
                            Ok(client)
                        })
                        .ok();
                    if events.is_none() {
                        thread::sleep(Duration::from_secs(5));
                        continue;
                    }
                    // A change while unsubscribed went unannounced.
                    teams = None;
                }
                match events
                    .as_ref()
                    .map(|client| client.next_event(Duration::from_millis(500)))
                {
                    Some(Ok(Some(_))) => teams = None,
                    Some(Ok(None))
                        if teams.is_some()
                            && checked.is_some_and(|at| at.elapsed() < TEAM_RECHECK) =>
                    {
                        continue;
                    }
                    Some(Ok(None)) => {}
                    _ => {
                        events = None;
                        continue;
                    }
                }
                checked = Some(Instant::now());
                let read = teams.is_none();
                if read {
                    let Some(Ok(listed)) = events
                        .as_ref()
                        .map(|client| client.request_timeout(&Teams {}, CALL_TIMEOUT))
                    else {
                        events = None;
                        continue;
                    };
                    teams = Some(listed);
                }
                let current = state_stamp(&shared);
                if !read && stamp == Some(current) {
                    continue;
                }
                stamp = Some(current);
                let Some(teams) = &teams else {
                    continue;
                };
                let placements = placements(&bindings(&shared), teams);
                shared.hub.lock().set_teams(placements);
                shared.hub.changed.notify_all();
            }
        })?;
    Ok(())
}

/// Names, sizes, and modification times of the app routers' state files,
/// where [`bindings`] reads the chats.
fn state_stamp(shared: &Shared) -> u64 {
    use std::hash::{Hash, Hasher};
    use std::os::unix::fs::MetadataExt;
    let mut files: Vec<_> = std::fs::read_dir(&shared.directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("messaging-app-") && name.ends_with(".json")) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            Some((
                name,
                meta.ino(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec(),
            ))
        })
        .collect();
    files.sort();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    files.hash(&mut hasher);
    hasher.finish()
}

/// Each bound chat's place in the core's `teams`.
fn placements(
    bindings: &std::collections::HashMap<String, Value>,
    teams: &Value,
) -> std::collections::HashMap<String, crate::app::Placement> {
    let chats: std::collections::HashMap<&str, &str> = bindings
        .iter()
        .filter_map(|(topic, binding)| {
            Some((binding["conversation_key"].as_str()?, topic.as_str()))
        })
        .collect();
    let mut placements: std::collections::HashMap<String, crate::app::Placement> =
        std::collections::HashMap::new();
    for team in teams["teams"].as_array().into_iter().flatten() {
        if let Some(topic) = team["manager"].as_str().and_then(|key| chats.get(key)) {
            placements.entry((*topic).to_owned()).or_default().manager = true;
        }
    }
    for (member, managers) in teams["managers"].as_object().into_iter().flatten() {
        let Some(topic) = chats.get(member.as_str()) else {
            continue;
        };
        placements.entry((*topic).to_owned()).or_default().managers = managers
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|key| chats.get(key.as_str()?))
            .map(|topic| (*topic).to_owned())
            .collect();
    }
    placements
}

fn serve(listener: TcpListener, shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-accept".into())
        .spawn(move || {
            let heartbeat = muxscope_protocol::Heartbeat::new("App accept", ACCEPT_WATCH);
            while !shared.stop.load(Ordering::Acquire) {
                heartbeat.beat();
                match listener.accept() {
                    Ok((stream, _)) => {
                        if shared.active.fetch_add(1, Ordering::AcqRel)
                            >= MAX_CONNECTIONS + crate::app_media::CONNECTIONS
                        {
                            shared.active.fetch_sub(1, Ordering::AcqRel);
                            continue;
                        }
                        let shared = shared.clone();
                        let spawned = thread::Builder::new().name("app-connection".into()).spawn({
                            let shared = shared.clone();
                            move || {
                                let _ = connection(stream, &shared);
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
    Ok(())
}

fn throttled(shared: &Shared) -> bool {
    let mut failures = shared.failures.lock().unwrap_or_else(|p| p.into_inner());
    while failures
        .front()
        .is_some_and(|at| at.elapsed() > FAILURE_WINDOW)
    {
        failures.pop_front();
    }
    failures.len() >= FAILURES
}

fn fail(shared: &Shared) {
    let mut failures = shared.failures.lock().unwrap_or_else(|p| p.into_inner());
    failures.push_back(Instant::now());
}

/// Whether a media URL's token still grants its copy: unexpired, and its
/// device still paired.
fn media_granted(shared: &Shared, token: &str) -> bool {
    let Some(grant) = shared
        .media_urls
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(token, crate::app_devices::now_ms())
    else {
        return false;
    };
    shared.store.read().is_ok_and(|devices| {
        devices
            .devices
            .iter()
            .any(|record| record.id == grant.device)
    })
}

/// The file a media URL's token grants, while its device is paired.
fn media_lookup(shared: &Shared, token: &str) -> crate::app_media::Found {
    use crate::app_media::Found;
    let now = crate::app_devices::now_ms();
    let Some(grant) = shared
        .media_urls
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(token, now)
    else {
        return Found::Missing;
    };
    let paired = shared.store.read().is_ok_and(|devices| {
        devices
            .devices
            .iter()
            .any(|record| record.id == grant.device)
    });
    if !paired {
        return Found::Missing;
    }
    match shared.hub.media().open_file(&grant.blob) {
        Some((file, meta)) => Found::File {
            file,
            meta,
            etag: grant.blob.clone(),
            expires_ms: grant.expires_ms,
        },
        None => Found::Gone,
    }
}

/// Frames at least this long go deflated.
const DEFLATE_FROM: usize = 2048;
/// The most content keys a client lists as already held.
const MAX_KNOWN: usize = 10_000;

fn send(socket: &mut WebSocket<TcpStream>, value: &Value) -> Result<()> {
    send_text(socket, value.to_string())
}

/// A frame as JSON text, or, when it is long enough to gain, that text
/// deflated (RFC 1951) in a binary frame.
fn send_text(socket: &mut WebSocket<TcpStream>, text: String) -> Result<()> {
    if text.len() >= DEFLATE_FROM {
        use flate2::{Compression, write::DeflateEncoder};
        use std::io::Write;
        let mut encoder =
            DeflateEncoder::new(Vec::with_capacity(text.len() / 4), Compression::default());
        encoder.write_all(text.as_bytes())?;
        socket.send(Message::binary(encoder.finish()?))?;
    } else {
        socket.send(Message::text(text))?;
    }
    Ok(())
}

/// One event goes as it is; several go as one `events` frame up to `seq`.
/// `copies` are [`crate::app::State::copies`] of `events`, taken with them.
fn send_events(
    socket: &mut WebSocket<TcpStream>,
    events: &[Arc<String>],
    seq: u64,
    copies: &std::collections::HashMap<String, Option<Value>>,
) -> Result<()> {
    match events {
        [] => Ok(()),
        [event] => send_text(socket, event.as_str().to_owned()),
        _ => send_text(socket, crate::app::batch(events, seq, copies).to_string()),
    }
}

fn read_json(socket: &mut WebSocket<TcpStream>) -> Result<Option<Value>> {
    match socket.read() {
        Ok(Message::Text(text)) => Ok(Some(
            serde_json::from_str(text.as_str()).context("Invalid app message")?,
        )),
        Ok(Message::Close(_)) => bail!("closed"),
        Ok(_) => Ok(None),
        Err(tungstenite::Error::Io(error))
            if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

// The callback signature is fixed by tungstenite.
#[allow(clippy::result_large_err)]
fn only_endpoint(request: &Request, response: Response) -> Result<Response, ErrorResponse> {
    if request.uri().path() == PATH {
        Ok(response)
    } else {
        let mut reject = ErrorResponse::new(Some("Not found".into()));
        *reject.status_mut() = tungstenite::http::StatusCode::NOT_FOUND;
        Err(reject)
    }
}

/// Holds one of a bounded number of slots while alive.
struct Slot<'a>(&'a AtomicUsize);

impl<'a> Slot<'a> {
    fn take(counter: &'a AtomicUsize, limit: usize) -> Option<Self> {
        if counter.fetch_add(1, Ordering::AcqRel) >= limit {
            counter.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self(counter))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn connection(stream: TcpStream, shared: &Arc<Shared>) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(HANDSHAKE))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    stream.set_nodelay(true)?;
    // Players open several media streams; they never take the app's slots.
    if crate::app_media::is_media(&stream)? {
        let Some(_slot) = Slot::take(&shared.media_active, crate::app_media::CONNECTIONS) else {
            return crate::app_media::busy(stream);
        };
        let served = crate::app_media::serve(
            stream,
            |token| media_lookup(shared, token),
            |token| media_granted(shared, token),
        );
        // A player cancelling a request closes its connection: only the rest is news.
        if let Err(error) = &served
            && !crate::app_media::reader_left(error)
        {
            eprintln!("app media response ended early: {error:#}");
        }
        return served;
    }
    let Some(_slot) = Slot::take(&shared.app_active, MAX_CONNECTIONS) else {
        return Ok(());
    };
    // A plain page request gets the web client's files; it still holds one of the
    // connection slots, and both its head and its response are time-bounded.
    if let Some(root) = &shared.web
        && let Some(head) = crate::app_web::page_request(&stream)?
    {
        return crate::app_web::serve(stream, root, head);
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let mut socket = tungstenite::accept_hdr_with_config(stream, only_endpoint, Some(config))?;
    if throttled(shared) {
        thread::sleep(Duration::from_secs(1));
        let _ = send(
            &mut socket,
            &json!({"type":"error","code":"busy","message":"Too many failed attempts; try again shortly"}),
        );
        return Ok(());
    }
    let deadline = Instant::now() + HANDSHAKE;
    let hello = loop {
        ensure!(Instant::now() < deadline, "Handshake timed out");
        if let Some(value) = read_json(&mut socket)? {
            break value;
        }
    };
    let (device, epoch, cursor) = match hello["type"].as_str() {
        Some("pair") => {
            let code = hello["code"].as_str().unwrap_or_default();
            let name = hello["device_name"].as_str().unwrap_or("iPhone");
            match shared.store.redeem(code, name) {
                Ok((device, token)) => {
                    send(
                        &mut socket,
                        &json!({"type":"paired","device":device,"token":token}),
                    )?;
                    (device, String::new(), 0)
                }
                Err(error) => {
                    fail(shared);
                    let _ = send(
                        &mut socket,
                        &json!({"type":"error","code":"pairing","message":error.to_string()}),
                    );
                    return Ok(());
                }
            }
        }
        Some("hello") => {
            let token = hello["token"].as_str().unwrap_or_default();
            let device = shared
                .store
                .read()?
                .authenticate(token)
                .map(|device| device.id.clone());
            let Some(device) = device else {
                fail(shared);
                let _ = send(
                    &mut socket,
                    &json!({"type":"error","code":"unauthorized","message":"This device is not paired"}),
                );
                return Ok(());
            };
            (
                device,
                hello["epoch"].as_str().unwrap_or_default().to_owned(),
                hello["cursor"]
                    .as_str()
                    .and_then(|cursor| cursor.parse().ok())
                    .or_else(|| hello["cursor"].as_u64())
                    .unwrap_or(0),
            )
        }
        _ => {
            fail(shared);
            return Ok(());
        }
    };
    let _ = shared.store.update(|devices| {
        if let Some(record) = devices.devices.iter_mut().find(|d| d.id == device) {
            record.last_seen_ms = crate::app_devices::now_ms();
        }
        Ok(())
    });
    let id = CONNECTIONS.fetch_add(1, Ordering::Relaxed);
    let handshake = Handshake {
        epoch,
        cursor,
        known: hello["known"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_KNOWN)
            .filter_map(|key| {
                key.as_str()
                    .filter(|key| key.len() <= 64)
                    .map(str::to_owned)
            })
            .collect(),
    };
    {
        let mut state = shared.hub.lock();
        state.open.insert(id);
        state.devices.insert(id, device.clone());
    }
    // What the owner's journal shows of the link: never content or errors' text.
    let short: String = device.chars().take(8).collect();
    let opened = Instant::now();
    eprintln!("app connection {id} of device {short} opened");
    let result = session(&mut socket, shared, id, &device, &handshake);
    eprintln!(
        "app connection {id} of device {short} ended after {}s: {}",
        opened.elapsed().as_secs(),
        ending(&result)
    );
    {
        let mut state = shared.hub.lock();
        state.foreground.remove(&id);
        state.devices.remove(&id);
        state.open.remove(&id);
        state.direct.retain(|item| item.connection != id);
    }
    // Its calls still waiting are dropped unrun.
    shared
        .calls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .waiting
        .retain(|(connection, _)| *connection != id);
    let _ = socket.close(None);
    let _ = socket.flush();
    result
}

/// Why a session ended, as one of a few fixed phrases.
fn ending(result: &Result<()>) -> &'static str {
    let Err(error) = result else {
        return "closed";
    };
    if error.to_string() == "Idle app connection" {
        return "no frame from the app for 70s";
    }
    match error.downcast_ref::<tungstenite::Error>() {
        Some(tungstenite::Error::Io(io))
            if matches!(io.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
        {
            "a write timed out"
        }
        Some(tungstenite::Error::Io(_)) => "the connection failed",
        Some(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => "closed",
        // What iOS does to a suspended app's socket: the TCP connection ends
        // without a close frame.
        Some(tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        )) => "the app left without closing",
        Some(tungstenite::Error::Protocol(_)) => "a protocol error",
        _ => "an error",
    }
}

/// What a client's first frame asked for.
struct Handshake {
    /// Where it resumes from.
    epoch: String,
    cursor: u64,
    /// Content keys of messages it holds, for a snapshot to leave out.
    known: HashSet<String>,
}

fn session(
    socket: &mut WebSocket<TcpStream>,
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    handshake: &Handshake,
) -> Result<()> {
    let Handshake {
        epoch,
        cursor,
        known,
    } = handshake;
    let cursor = *cursor;
    socket.get_ref().set_read_timeout(Some(SLICE))?;
    let (first, missed, copies, mut cursor) = {
        let state = shared.hub.lock();
        match state.events_after(epoch, cursor) {
            Some(events) => {
                let welcome = wire::Welcome {
                    epoch: state.epoch.clone(),
                    seq: state.seq,
                    device: device.to_owned(),
                    features: shared.features(),
                };
                let copies = state.copies(&events, true);
                (wire::frame("welcome", &welcome), events, copies, state.seq)
            }
            None => {
                let snapshot = state.snapshot(device, shared.features(), known);
                (
                    wire::frame("snapshot", &snapshot),
                    Vec::new(),
                    std::collections::HashMap::new(),
                    state.seq,
                )
            }
        }
    };
    send(socket, &first)?;
    send_events(socket, &missed, cursor, &copies)?;
    let mut epoch = shared.hub.lock().epoch.clone();
    let mut last_frame = Instant::now();
    let mut last_ping = Instant::now();
    let mut last_check = Instant::now();
    // Each pass waits on bounded reads, writes, and synchronous handling; a
    // longer call runs on its own thread.
    let heartbeat = muxscope_protocol::Heartbeat::new("App connection", CONNECTION_WATCH);
    while !shared.stop.load(Ordering::Acquire) {
        heartbeat.beat();
        match read_json(socket) {
            Ok(Some(value)) => {
                last_frame = Instant::now();
                let reply = handle(shared, connection, device, &value);
                if let Some(reply) = reply {
                    send(socket, &reply)?;
                }
            }
            Ok(None) => {}
            Err(error) => {
                if error.to_string() == "closed" {
                    return Ok(());
                }
                // Malformed JSON is reported; transport errors end the session.
                if error.downcast_ref::<serde_json::Error>().is_some()
                    || error.to_string() == "Invalid app message"
                {
                    send(
                        socket,
                        &json!({"type":"error","code":"invalid","message":"Invalid message"}),
                    )?;
                    continue;
                }
                return Err(error);
            }
        }
        if last_frame.elapsed() > IDLE {
            bail!("Idle app connection");
        }
        if last_ping.elapsed() > PING {
            socket.send(Message::Ping(Vec::new().into()))?;
            last_ping = Instant::now();
        }
        if last_check.elapsed() > REVALIDATE {
            last_check = Instant::now();
            if !shared
                .store
                .read()?
                .devices
                .iter()
                .any(|record| record.id == device)
            {
                let _ = send(
                    socket,
                    &json!({"type":"error","code":"unauthorized","message":"This device was revoked"}),
                );
                return Ok(());
            }
        }
        let (events, copies, direct, resync) = {
            let mut state = shared.hub.lock();
            if state.epoch != epoch {
                epoch = state.epoch.clone();
            }
            let direct: Vec<Value> = {
                let mut mine = Vec::new();
                state.direct.retain(|item| {
                    if item.connection == connection {
                        mine.push(item.payload.clone());
                        false
                    } else {
                        true
                    }
                });
                mine
            };
            match state.events_after(&epoch, cursor) {
                Some(events) => {
                    cursor = state.seq;
                    let copies = state.copies(&events, false);
                    (events, copies, direct, None)
                }
                None => {
                    cursor = state.seq;
                    let snapshot = state.snapshot(device, shared.features(), known);
                    (
                        Vec::new(),
                        std::collections::HashMap::new(),
                        direct,
                        Some(wire::frame("snapshot", &snapshot)),
                    )
                }
            }
        };
        if let Some(snapshot) = resync {
            send(socket, &snapshot)?;
        }
        send_events(socket, &events, cursor, &copies)?;
        for payload in direct {
            send(socket, &payload)?;
        }
        socket.flush()?;
    }
    Ok(())
}

/// The most chats one `read` marks.
const MAX_READS: usize = 2000;

fn topic_arg(value: &Value) -> Result<Option<String>> {
    match &value["topic"] {
        Value::Null => Ok(None),
        Value::String(topic) => Ok(Some(topic.clone())),
        _ => bail!("Invalid topic"),
    }
}

fn handle(shared: &Arc<Shared>, connection: u64, device: &str, value: &Value) -> Option<Value> {
    let kind = value["type"].as_str().unwrap_or_default();
    let result = (|| -> Result<Option<Value>> {
        match kind {
            "ping" => Ok(Some(json!({"type":"pong"}))),
            // A client's copy a `progress` event did not apply to.
            "get_message" => {
                let request: wire::GetMessage =
                    serde_json::from_value(value.clone()).context("Invalid message request")?;
                ensure!(
                    !request.id.is_empty() && request.id.len() <= 64,
                    "Missing message ID"
                );
                Ok(Some(
                    shared.hub.lock().message_copy(request.topic, &request.id),
                ))
            }
            "send" => {
                let client_id = value["client_id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 64)
                    .context("Missing client message ID")?
                    .to_owned();
                let outcome = (|| -> Result<String> {
                    let attachments = attachments(shared, device, &value["attachments"])?;
                    shared.hub.submit(OwnerInput {
                        client_id: client_id.clone(),
                        topic: topic_arg(value)?,
                        text: value["text"]
                            .as_str()
                            .filter(|text| !text.trim().is_empty())
                            .map(|text| with_references(shared, text, &value["mentions"]))
                            .transpose()?,
                        reply_to: value["reply_to"].as_str().map(str::to_owned),
                        attachments,
                        page: match &value["page"] {
                            Value::Null => None,
                            Value::String(blob) => Some(blob.clone()),
                            _ => bail!("Invalid page"),
                        },
                        marks: match &value["marks"] {
                            Value::Null => Vec::new(),
                            Value::Array(marks) if marks.len() <= crate::marks::MAX_MARKS => {
                                serde_json::from_value(value["marks"].clone())
                                    .context("Invalid marks")?
                            }
                            _ => bail!("Send 1 to {} marks", crate::marks::MAX_MARKS),
                        },
                    })
                })();
                Ok(Some(match outcome {
                    Ok(id) => json!({"type":"sent","client_id":client_id,"id":id}),
                    Err(error) => {
                        let mut failed = json!({"type":"send_failed","client_id":client_id});
                        explain(&mut failed, &error);
                        failed
                    }
                }))
            }
            "upload_start" | "upload_chunk" => {
                let upload = value["upload"].as_str().unwrap_or_default().to_owned();
                let status = (|| -> Result<wire::UploadStatus> {
                    if kind == "upload_start" {
                        let start: wire::UploadStart =
                            serde_json::from_value(value.clone()).context("Invalid upload")?;
                        return shared.uploads().start(device, start);
                    }
                    let chunk: wire::UploadChunk =
                        serde_json::from_value(value.clone()).context("Invalid upload piece")?;
                    ensure!(
                        chunk.data.len() <= crate::app_upload::MAX_CHUNK / 3 * 4 + 4,
                        "Upload pieces are at most 4 MiB"
                    );
                    let bytes = STANDARD
                        .decode(&chunk.data)
                        .context("Invalid upload encoding")?;
                    shared
                        .uploads()
                        .chunk(device, chunk.offset, &chunk.upload, &bytes)
                })();
                let status = status.unwrap_or_else(|error| wire::UploadStatus {
                    upload,
                    received: 0,
                    size: 0,
                    chunk: crate::app_upload::CHUNK,
                    complete: false,
                    message: Some(format!("{error:#}")),
                });
                let mut reply = serde_json::to_value(status)?;
                reply["type"] = json!("upload_status");
                Ok(Some(reply))
            }
            "upload_cancel" => {
                let cancel: wire::UploadCancel =
                    serde_json::from_value(value.clone()).context("Invalid upload")?;
                shared.uploads().cancel(device, &cancel.upload);
                Ok(None)
            }
            "press" => {
                let message = value["message"].as_str().context("Missing message")?;
                let data = value["data"].as_str().context("Missing choice")?;
                shared
                    .hub
                    .press(connection, topic_arg(value)?, message, data)?;
                Ok(None)
            }
            "read" => {
                let marker = |value: &Value| -> Result<(Option<String>, u64)> {
                    let upto = value["upto"]
                        .as_str()
                        .and_then(|id| id.parse().ok())
                        .context("Invalid read marker")?;
                    Ok((topic_arg(value)?, upto))
                };
                // One chat, or `reads`: many at once, as a project's Mark as Read.
                let reads = match value["reads"].as_array() {
                    Some(list) => {
                        ensure!(
                            list.len() <= MAX_READS,
                            "Too many chats to mark read at once"
                        );
                        list.iter().map(marker).collect::<Result<Vec<_>>>()?
                    }
                    None => vec![marker(value)?],
                };
                shared.hub.lock().mark_reads(&reads)?;
                shared.hub.changed.notify_all();
                Ok(None)
            }
            "fetch" => {
                let id = value["blob"].as_str().context("Missing attachment")?;
                if crate::media_store::is_pinned(id) {
                    let media = shared.hub.media();
                    let meta = media
                        .meta(id)
                        .context("The attachment is no longer available")?;
                    ensure!(
                        meta.mime.starts_with("image/"),
                        "Use media for videos, audio, and uploaded files"
                    );
                    let (bytes, meta) = media
                        .read_image(id)
                        .context("The attachment is no longer available")?;
                    return Ok(Some(json!({
                        "type":"blob","blob":id,"mime":meta.mime,"file_name":meta.name,
                        "data":STANDARD.encode(bytes),
                    })));
                }
                let blob = if id.starts_with("avatar-") {
                    shared.hub.lock().avatar(id)
                } else {
                    let (held, pages) = {
                        let state = shared.hub.lock();
                        (state.blobs.get(id).cloned(), state.pages.clone())
                    };
                    held.or_else(|| crate::app::stored_page(id, &pages))
                }
                .context("The attachment is no longer available")?;
                Ok(Some(json!({
                    "type":"blob","blob":id,"mime":blob.mime,"file_name":blob.file_name,
                    "duration":blob.duration,"owner":blob.owner,"topic":blob.topic,
                    "data":STANDARD.encode(blob.bytes.as_slice()),
                })))
            }
            "media" => {
                let request = value["request"]
                    .as_str()
                    .filter(|request| !request.is_empty() && request.len() <= 64)
                    .context("Missing request")?;
                let blob = value["blob"].as_str().unwrap_or_default();
                let found = crate::media_store::is_pinned(blob)
                    .then(|| shared.hub.media().meta(blob).cloned())
                    .flatten();
                let Some(meta) = found else {
                    // Gone only for a copy kept once and removed since.
                    let mut refused = json!({"type":"media_result","request":request,"ok":false});
                    if shared.hub.media().was_removed(blob) {
                        refused["gone"] = json!(true);
                        refused["message"] = json!("This media is no longer kept");
                    } else {
                        refused["message"] = json!("Unknown media");
                    }
                    return Ok(Some(refused));
                };
                let (token, expires_ms) = shared
                    .media_urls
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .issue(device, blob, crate::app_devices::now_ms())?;
                let name = crate::app_media::url_name(&meta);
                Ok(Some(json!({
                    "type":"media_result","request":request,"ok":true,
                    "url":crate::app_media::url(&token, &name),"expires_ms":expires_ms,
                })))
            }
            "presence" => {
                let mut state = shared.hub.lock();
                if value["foreground"] == true {
                    state.foreground.insert(connection, topic_arg(value)?);
                } else {
                    state.foreground.remove(&connection);
                }
                Ok(None)
            }
            "push_token" => {
                let token = value["token"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                ensure!(
                    crate::app_devices::valid_push_token(&token),
                    "Invalid push token"
                );
                let sandbox = value["sandbox"].as_bool().unwrap_or(false);
                let bundle = value["bundle"]
                    .as_str()
                    .filter(|bundle| !bundle.is_empty())
                    .map(str::to_owned);
                ensure!(
                    bundle.as_deref().is_none_or(crate::apns::valid_bundle),
                    "Invalid bundle identifier"
                );
                shared.store.update(|devices| {
                    // A token belongs to exactly one paired device.
                    for record in devices.devices.iter_mut() {
                        if record.push.as_ref().is_some_and(|push| push.token == token) {
                            record.push = None;
                        }
                    }
                    let record = devices
                        .devices
                        .iter_mut()
                        .find(|record| record.id == device)
                        .context("This device was revoked")?;
                    record.push = Some(crate::app_devices::PushToken {
                        token: token.clone(),
                        sandbox,
                        bundle: bundle.clone(),
                    });
                    Ok(())
                })?;
                Ok(Some(json!({"type":"push_registered"})))
            }
            "web_push_subscribe" => {
                let key = shared
                    .web_push_key
                    .as_deref()
                    .context("Web push is off on this server")?;
                // A subscription made with an older key would only be refused.
                ensure!(
                    value["key"].as_str() == Some(key),
                    "The subscription is for another server key"
                );
                let subscription = crate::web_push::Subscription::parse(&value["subscription"])?;
                shared.store.update(|devices| {
                    // A subscription belongs to exactly one paired device.
                    for record in devices.devices.iter_mut() {
                        if record
                            .web_push
                            .as_ref()
                            .is_some_and(|known| known.endpoint == subscription.endpoint)
                        {
                            record.web_push = None;
                        }
                    }
                    let record = devices
                        .devices
                        .iter_mut()
                        .find(|record| record.id == device)
                        .context("This device was revoked")?;
                    record.web_push = Some(subscription.clone());
                    Ok(())
                })?;
                Ok(Some(json!({"type":"web_push_registered"})))
            }
            "web_push_unsubscribe" => {
                shared.store.update(|devices| {
                    if let Some(record) = devices
                        .devices
                        .iter_mut()
                        .find(|record| record.id == device)
                    {
                        record.web_push = None;
                    }
                    Ok(())
                })?;
                Ok(Some(json!({"type":"web_push_unregistered"})))
            }
            "tasks" => Ok(Some(tasks(shared))),
            "narrate" => {
                let request = value["request"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 64)
                    .context("Missing request ID")?
                    .to_owned();
                let text = value["text"].as_str().context("Missing text")?;
                let narrator = shared
                    .narrator()
                    .context("No voice service is configured")?;
                // A rewrite reads the reply whole; otherwise only its prose is read.
                let text = if narrator.rewrites() {
                    text.to_owned()
                } else {
                    crate::narration::speakable(text)
                };
                ensure!(
                    !text.trim().is_empty(),
                    "This reply has nothing to read aloud"
                );
                ensure!(
                    text.chars().count() <= crate::narration::MAX_TEXT_CHARS,
                    "This reply is too long to read aloud"
                );
                spawn_narration(shared, narrator, connection, request, text)?;
                Ok(None)
            }
            "queue" => {
                let request = value["request"].as_str().unwrap_or_default().to_owned();
                let topic = value["topic"]
                    .as_str()
                    .context("Only agent chats have a queue")?;
                let id = value["id"]
                    .as_str()
                    .map(str::parse::<u64>)
                    .transpose()
                    .context("Invalid queued message")?;
                let text = value["text"]
                    .as_str()
                    .map(|text| with_references(shared, text, &value["mentions"]))
                    .transpose()?;
                let added = shared.hub.lock().edit_queue(
                    topic,
                    value["action"].as_str().unwrap_or_default(),
                    id,
                    text.as_deref(),
                    value["index"].as_u64().map(|index| index as usize),
                )?;
                shared.hub.changed.notify_all();
                Ok(Some(
                    json!({"type":"queue_result","request":request,"ok":true,
                               "id":added.map(|id| id.to_string())}),
                ))
            }
            "timer" => {
                cancel_timer(shared, connection, value)?;
                Ok(None)
            }
            "page" => {
                let request = value["request"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 64)
                    .context("Missing request ID")?
                    .to_owned();
                let mut reply = json!({"type":"page_result","request":request});
                match page_request(shared, value["action"].as_str(), &value["args"]) {
                    Ok(data) => {
                        reply["ok"] = json!(true);
                        if let Some(data) = data {
                            reply["data"] = data;
                        }
                    }
                    Err(error) => {
                        reply["ok"] = json!(false);
                        explain(&mut reply, &error);
                    }
                }
                Ok(Some(reply))
            }
            "people" | "projects" | "shares" | "jobs" | "claude_login" | "providers" => {
                let request = value["request"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 64)
                    .context("Missing request ID")?
                    .to_owned();
                sharing::request(shared, connection, kind, request, value)?;
                Ok(None)
            }
            "schedule" | "task" | "agents" => {
                let request = value["request"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 64)
                    .context("Missing request ID")?
                    .to_owned();
                let action = value["action"].as_str().unwrap_or_default();
                if kind == "agents" && matches!(action, "stop" | "interrupt") {
                    let conversation = stop_args(shared, &value["args"], action)?;
                    let topic = value["args"]["topic"].as_str().map(str::to_owned);
                    let stop = action == "stop";
                    spawn_request(
                        shared,
                        connection,
                        kind,
                        request,
                        action.to_owned(),
                        move |worker| {
                            if stop {
                                stop_agent(worker, &conversation)
                            } else {
                                let done = interrupt_turn(worker, &conversation)?;
                                // The chat keeps where its turn was cut short, for every device and reload.
                                let mut state = worker.hub.lock();
                                if state.mark_interrupted(&topic) {
                                    drop(state);
                                    worker.hub.changed.notify_all();
                                }
                                Ok(done)
                            }
                        },
                    )?;
                    return Ok(None);
                }
                if kind == "agents" && action == "mute" {
                    let arguments = mute_args(shared, &value["args"])?;
                    spawn_request(
                        shared,
                        connection,
                        kind,
                        request,
                        action.to_owned(),
                        move |worker| mute(worker, arguments),
                    )?;
                    return Ok(None);
                }
                if kind == "agents" && action == "ephemeral" {
                    let arguments = ephemeral_args(shared, &value["args"])?;
                    spawn_request(
                        shared,
                        connection,
                        kind,
                        request,
                        action.to_owned(),
                        move |worker| ephemeral(worker, arguments),
                    )?;
                    return Ok(None);
                }
                if kind == "agents"
                    && action == "create"
                    && value["args"]["attachments"]
                        .as_array()
                        .is_some_and(|list| !list.is_empty())
                {
                    let (arguments, first) =
                        create_with_attachments(shared, device, &value["args"])?;
                    spawn_request(
                        shared,
                        connection,
                        kind,
                        request,
                        action.to_owned(),
                        move |worker| create_and_send(worker, arguments, first),
                    )?;
                    return Ok(None);
                }
                if kind == "agents" && action == "delete" {
                    let conversation = chat_or_key(shared, &value["args"], "delete")?;
                    spawn_request(
                        shared,
                        connection,
                        kind,
                        request,
                        action.to_owned(),
                        move |worker| delete_agent(worker, &conversation),
                    )?;
                    return Ok(None);
                }
                if kind == "agents" && action == "keep" {
                    let arguments = keep_args(shared, &value["args"])?;
                    spawn_request(
                        shared,
                        connection,
                        kind,
                        request,
                        action.to_owned(),
                        move |worker| keep(worker, arguments),
                    )?;
                    return Ok(None);
                }
                if kind == "agents" && action == "screens" {
                    let wanted = screen_args(shared, &value["args"])?;
                    spawn_request(
                        shared,
                        connection,
                        kind,
                        request,
                        action.to_owned(),
                        move |worker| screens(worker, &wanted),
                    )?;
                    return Ok(None);
                }
                if kind == "agents" && action == "avatar" {
                    set_avatar(shared, &value["args"])?;
                    return Ok(Some(
                        json!({"type":"agents_result","request":request,"action":action,
                               "ok":true,"value":{}}),
                    ));
                }
                let (method, arguments) = if kind == "schedule" {
                    schedule_call(action, &value["args"])?
                } else if kind == "agents" && action == "rename" {
                    ("rename_agent", rename_args(shared, &value["args"])?)
                } else if kind == "agents" && action == "assign" {
                    ("assign_agents", assign_args(shared, &value["args"])?)
                } else if kind == "agents" && action == "release" {
                    ("release_agents", release_args(shared, &value["args"])?)
                } else if kind == "agents" && action == "managers" {
                    ("set_managers", managers_args(shared, &value["args"])?)
                } else if kind == "agents" && action == "create" {
                    ("create_agent", create_args(shared, &value["args"])?)
                } else if kind == "agents" && action == "info" {
                    ("agent_info", info_args(shared, &value["args"])?)
                } else if kind == "agents" && action == "commands" {
                    ("agent_commands", info_args(shared, &value["args"])?)
                } else if kind == "agents" && action == "team_choices" {
                    ("team", team_args(shared, &value["args"])?)
                } else if kind == "agents" && action == "set_team_choice" {
                    (
                        "set_team_choice",
                        set_team_choice_args(shared, &value["args"])?,
                    )
                } else if kind == "agents" {
                    agents_call(action, &value["args"])?
                } else {
                    ensure!(
                        shared.tasks.load(Ordering::Relaxed),
                        "No plugin serves tasks"
                    );
                    ensure!(action == "mutate", "Unsupported task action");
                    (
                        "service_call",
                        tasks_call(muxscope_protocol::tasks::TASK_MUTATE, value["args"].clone()),
                    )
                };
                spawn_call(
                    shared,
                    connection,
                    kind,
                    request,
                    action.to_owned(),
                    method,
                    arguments,
                )?;
                Ok(None)
            }
            _ => bail!("Unsupported request"),
        }
    })();
    match result {
        Ok(reply) => reply,
        // Busy ran nothing, so a client may ask again; any other refusal is final.
        Err(error) => Some(json!({"type":"error",
            "code": if error.is::<Busy>() { "busy" } else { "request" },
            "request":kind,"id":value["request"],"message":error.to_string()})),
    }
}

/// One page action: `pin {topic, blob}` and `unpin {topic, page}` change a
/// chat's pins, and every device gets its `topic` event; `open {page}`
/// answers with the page's current blob, title, and chat; `load {blob}` and
/// `save {blob, data}` read and replace the page's saved JSON, `load`
/// answering with the saved value or `null`.
fn page_request(shared: &Shared, action: Option<&str>, args: &Value) -> Result<Option<Value>> {
    let text = |key: &str| args[key].as_str().with_context(|| format!("Missing {key}"));
    match action {
        Some("pin") => {
            shared.hub.lock().pin_page(text("topic")?, text("blob")?)?;
            shared.hub.changed.notify_all();
            Ok(None)
        }
        Some("unpin") => {
            shared
                .hub
                .lock()
                .unpin_page(text("topic")?, text("page")?)?;
            shared.hub.changed.notify_all();
            Ok(None)
        }
        Some("open") => shared.hub.lock().open_page(text("page")?).map(Some),
        Some("load") => {
            let pages = shared.hub.lock().pages.clone();
            crate::app::load_page_state(&pages, text("blob")?).map(Some)
        }
        Some("save") => {
            let pages = shared.hub.lock().pages.clone();
            ensure!(args.get("data").is_some(), "Missing data");
            crate::app::save_page_state(&pages, text("blob")?, &args["data"])?;
            Ok(None)
        }
        _ => bail!("Unsupported page action"),
    }
}

/// The shared control connection, reopened after it closes.
fn client(shared: &Shared) -> Result<Arc<muxscope_protocol::Client>> {
    let mut client = shared.client.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(current) = client.as_ref().filter(|client| !client.closed()) {
        return Ok(current.clone());
    }
    let connected = Arc::new(muxscope_protocol::Client::connect(
        &shared.control,
        "messaging",
    )?);
    *client = Some(connected.clone());
    Ok(connected)
}

/// The scheduler tool behind an app action. Personal hub reminders stay out
/// of reach: the core hides and refuses them for every schedule tool.
fn schedule_call(action: &str, args: &Value) -> Result<(&'static str, Value)> {
    let method = match action {
        "list" => "scheduler_status",
        "history" => "schedule_history",
        "create" => "create_schedule",
        "update" => "update_schedule",
        "enable" => "enable_schedule",
        "disable" => "disable_schedule",
        "run" => "run_schedule",
        "delete" => "delete_schedule",
        "start" => "start_scheduler",
        "preview" => "preview_schedule",
        _ => bail!("Unsupported schedule action"),
    };
    let arguments = match args {
        Value::Null => json!({}),
        Value::Object(_) => args.clone(),
        _ => bail!("Schedule arguments must be an object"),
    };
    Ok((method, arguments))
}

/// The agent tool behind an app action: projects to start in, history of live
/// and exited conversations, starting a new agent, resuming an exited one, the
/// overview, and the canvas. History handles stay valid on this plugin's shared control connection.
fn agents_call(action: &str, args: &Value) -> Result<(&'static str, Value)> {
    let method = match action {
        "projects" => "list_tmux_sessions",
        "options" => "launch_options",
        "history" => "list_history",
        "create" => "create_agent",
        "resume" => "resume_agent",
        "overview" => "overview",
        "project_files" => "project_files",
        "trust_project" => "trust_project",
        "start_declared" => "start_declared",
        "approve_project_item" => "approve_project_item",
        "canvas" => "canvas",
        "canvas_move" => "canvas_move",
        "canvas_tidy" => "canvas_tidy",
        "canvas_color" => "canvas_color",
        _ => bail!("Unsupported agent action"),
    };
    let mut arguments = match args {
        Value::Null => json!({}),
        Value::Object(_) => args.clone(),
        _ => bail!("Agent arguments must be an object"),
    };
    if matches!(action, "canvas" | "canvas_move") {
        let sizes: Vec<wire::CanvasSize> = match &args["sizes"] {
            Value::Null => Vec::new(),
            sizes => serde_json::from_value(sizes.clone()).context("Invalid canvas sizes")?,
        };
        arguments = json!({ "sizes": sizes });
    }
    if matches!(action, "canvas" | "canvas_move" | "canvas_tidy") {
        let exited = match &args["exited"] {
            Value::Null => false,
            exited => exited.as_bool().context("Invalid canvas exited flag")?,
        };
        arguments["exited"] = json!(exited);
    }
    if action == "canvas_move" {
        let moves: Vec<wire::CanvasMove> =
            serde_json::from_value(args["moves"].clone()).context("Invalid canvas moves")?;
        arguments["moves"] = json!(moves);
    }
    if action == "canvas_color" {
        let project = args["project"].as_str().context("Missing canvas project")?;
        let color = args["color"].as_u64().context("Missing canvas color")?;
        arguments = json!({ "project": project, "color": color });
        if let Some(person) = args["person"].as_str() {
            arguments["person"] = json!(person);
        }
    }
    Ok((method, arguments))
}

/// A chat's slash commands: the agent's, less those this router handles
/// itself, and the router's own that work from the app.
fn chat_commands(value: &Value) -> Value {
    let agent = value["commands"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    json!({
        "live": value["live"].as_bool().unwrap_or(false),
        "commands": crate::router::commands::app_commands(
            value["provider"].as_str().unwrap_or_default(),
            agent,
        ),
    })
}

/// The app router's binding of a chat to its conversation.
fn chat_binding(shared: &Shared, topic: &str) -> Option<Value> {
    bindings(shared)
        .remove(topic)
        .filter(|binding| binding["conversation_key"].as_str().is_some())
}

/// A stop names the conversation behind an app chat. A chat whose router
/// operation is still in progress or uncertain is left alone, as `/stop` does.
/// The conversation behind a chat to `stop` or `interrupt`.
fn stop_args(shared: &Shared, args: &Value, action: &str) -> Result<String> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    let binding = chat_binding(shared, topic)
        .with_context(|| format!("That chat has no agent to {action}"))?;
    ensure!(
        binding["pending"].is_null(),
        "This chat has an operation in progress. Nothing was {}; try again shortly.",
        if action == "stop" {
            "stopped"
        } else {
            "interrupted"
        }
    );
    Ok(binding["conversation_key"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

/// A chat whose screen `screens` asks for: its conversation when it has
/// one, and the screen's hash the client already has.
struct Wanted {
    topic: String,
    conversation: Option<String>,
    hash: Option<String>,
}

/// The chats whose screens `screens` asks for: each topic, its conversation
/// when it has one, and the screen's hash the client already has.
fn screen_args(shared: &Shared, args: &Value) -> Result<Vec<Wanted>> {
    let topics = args["topics"].as_array().context("Missing chats")?;
    ensure!(topics.len() <= SCREENS, "At most {SCREENS} screens at once");
    let bindings = bindings(shared);
    topics
        .iter()
        .map(|wanted| {
            let topic = wanted["topic"].as_str().context("Missing chat")?.to_owned();
            let conversation = bindings
                .get(&topic)
                .and_then(|binding| binding["conversation_key"].as_str())
                .map(str::to_owned);
            let hash = wanted["hash"].as_str().map(str::to_owned);
            Ok(Wanted {
                topic,
                conversation,
                hash,
            })
        })
        .collect()
}

/// Each chat's terminal screen through the worker's `screen`, without its
/// lines while the client's hash is current. Reads only, so nothing here is
/// uncertain.
fn screens(worker: &Shared, wanted: &[Wanted]) -> Result<Value> {
    let client = client(worker)?;
    let listed = client.call_timeout("list_agents", json!({}), CALL_TIMEOUT)?;
    let agents = listed["agents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut screens = Vec::new();
    for Wanted {
        topic,
        conversation,
        hash,
    } in wanted
    {
        let mut screen = wire::Screen {
            topic: topic.clone(),
            hash: None,
            cols: None,
            rows: None,
            lines: None,
            unavailable: None,
        };
        let running: Vec<&Value> = agents
            .iter()
            .filter(|agent| {
                conversation
                    .as_deref()
                    .is_some_and(|key| agent["conversation_key"] == key)
            })
            .collect();
        let agent = match running.as_slice() {
            [agent] => *agent,
            _ => {
                screen.unavailable = Some("not_live".into());
                screens.push(screen);
                continue;
            }
        };
        if !has_terminal(agent) {
            screen.unavailable = Some("no_terminal".into());
            screens.push(screen);
            continue;
        }
        match client.call_timeout("screen", json!({"id": agent["id"]}), CALL_TIMEOUT) {
            Ok(value) => {
                let current = value["hash"].as_str().map(str::to_owned);
                if current.is_some() && current != *hash {
                    screen.cols = value["cols"].as_u64().and_then(|n| u32::try_from(n).ok());
                    screen.rows = value["rows"].as_u64().and_then(|n| u32::try_from(n).ok());
                    screen.lines = Some(serde_json::from_value(value["lines"].clone())?);
                }
                screen.hash = current;
            }
            Err(error) => {
                if error
                    .downcast_ref::<muxscope_protocol::Uncertain>()
                    .is_some()
                {
                    forget_client(worker);
                }
                screen.unavailable = Some("error".into());
            }
        }
        screens.push(screen);
    }
    Ok(json!({ "screens": screens }))
}

/// Sets a chat's picture: `{topic, emoji}`, `{topic, image, mime}` with the
/// image in base64, or `{topic}` alone to remove it.
fn set_avatar(shared: &Shared, args: &Value) -> Result<()> {
    use crate::app::{MAX_AVATAR_BYTES, Picture};
    let topic = args["topic"]
        .as_str()
        .context("Only agent chats have a picture")?;
    let picture = match (&args["emoji"], &args["image"]) {
        (Value::Null, Value::Null) => None,
        (Value::String(emoji), Value::Null) => {
            Some(Picture::Emoji(crate::app::avatar_emoji(emoji)?))
        }
        (Value::Null, Value::String(data)) => {
            ensure!(
                data.len() <= MAX_AVATAR_BYTES.div_ceil(3) * 4,
                "A chat picture must be at most 512 KiB"
            );
            let bytes = STANDARD.decode(data).context("Invalid picture encoding")?;
            let mime = args["mime"].as_str().context("Missing picture type")?;
            Some(Picture::Image(crate::app::avatar_image(mime, bytes)?))
        }
        _ => bail!("A chat picture is an emoji or an image"),
    };
    shared.hub.lock().set_avatar(topic, picture)?;
    shared.hub.changed.notify_all();
    Ok(())
}

/// A rename names the conversation behind an app chat, or one `history` lists.
fn rename_args(shared: &Shared, args: &Value) -> Result<Value> {
    let name = args["name"].as_str().context("Missing name")?;
    let conversation = match args["topic"].as_str() {
        Some(topic) => chat_binding(shared, topic)
            .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
            .context("That chat has no conversation to name")?,
        None => args["conversation_key"]
            .as_str()
            .filter(|key| !key.is_empty())
            .context("Missing chat")?
            .to_owned(),
    };
    Ok(json!({"conversation_key": conversation, "name": name}))
}

/// The worker's `mute_agents` for the conversation behind a chat.
fn mute_args(shared: &Shared, args: &Value) -> Result<MuteAgents> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    let muted = args["muted"].as_bool().context("Missing muted")?;
    let conversation = chat_binding(shared, topic)
        .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
        .context("That chat has no agent to mute")?;
    Ok(MuteAgents {
        agents: vec![conversation],
        muted,
    })
}

/// Mutes or unmutes the agent behind a chat. The router hears of it from the
/// worker, and every device gets the chat's `topic` event from there.
fn mute(shared: &Shared, arguments: MuteAgents) -> Result<Value> {
    let reply = client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
    let conversation = reply
        .agents
        .into_iter()
        .next()
        .context("Invalid mute receipt")?;
    Ok(json!({"conversation_key": conversation, "muted": reply.muted}))
}

/// The worker's `keep_agents` for the conversation behind a chat, or one
/// `history` lists.
fn keep_args(shared: &Shared, args: &Value) -> Result<KeepAgents> {
    let kept = args["kept"].as_bool().context("Missing kept")?;
    let conversation = chat_or_key(shared, args, "keep")?;
    Ok(KeepAgents {
        agents: vec![conversation],
        kept,
    })
}

/// Keeps a conversation from auto-delete, or no longer. The router hears of
/// it from the worker, and every device gets the chat's `topic` event from
/// there.
fn keep(shared: &Shared, arguments: KeepAgents) -> Result<Value> {
    let reply = client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
    let conversation = reply
        .agents
        .into_iter()
        .next()
        .context("Invalid keep receipt")?;
    Ok(json!({"conversation_key": conversation, "kept": reply.kept}))
}

/// The owner's Delete, confirmed in the app where it was offered: the
/// worker's `delete_agent` stops the agent, if live and idle, and deletes its
/// conversation with every chat and topic, as `/delete` does; its files stay.
/// A refusal changed nothing and comes back as the error. On a connection of
/// its own, since waiting for the exit takes a while.
fn delete_agent(shared: &Shared, conversation: &str) -> Result<Value> {
    // Another person's agent: only they delete it.
    ensure!(
        muxscope_protocol::peer_identity(conversation).is_none(),
        "sharer_only: Only the person who shares this project can delete its agents. Nothing was deleted."
    );
    let reply = muxscope_protocol::Client::connect(&shared.control, "messaging")?.call_timeout(
        "delete_agent",
        json!({"agent": conversation}),
        RUN_TIMEOUT,
    )?;
    if reply["rejected"] == true {
        let reason = reply["reason"].as_str().unwrap_or("It was refused");
        bail!("{reason}. Nothing was deleted.");
    }
    ensure!(reply["deleted"] == true, "Invalid deletion receipt");
    Ok(json!({"conversation_key": reply["agent"]}))
}

/// A new agent's first message, checked: its caption, its photos (also in
/// the worker's arguments), documents, or a voice note to transcribe.
struct FirstMessage {
    text: Option<String>,
    attachments: Vec<Attachment>,
}

/// `create` with attachments: everything checked here, before anything
/// starts, with `send`'s limits. Photos go to the worker's `create_agent`
/// with the first message; documents and a voice note are handled in
/// [`create_and_send`].
fn create_with_attachments(
    shared: &Shared,
    device: &str,
    args: &Value,
) -> Result<(Value, FirstMessage)> {
    ensure!(
        args["manager"] != true,
        "A manager's first message is its request"
    );
    ensure!(
        args["placement"] != "terminal",
        "A first message needs the project's Agents tab, not a terminal window"
    );
    let attachments = attachments(shared, device, &args["attachments"])?;
    ensure!(
        attachments
            .iter()
            .all(|attachment| attachment.marks.is_empty()),
        "A new agent's first message has no marks"
    );
    ensure!(attachments.len() <= 10, "At most ten attachments");
    let text = args["prompt"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned);
    let voice = attachments
        .iter()
        .any(|attachment| attachment.kind == AttachmentKind::Voice);
    ensure!(
        !voice || (attachments.len() == 1 && text.is_none()),
        "A voice note must be sent on its own"
    );
    ensure!(
        attachments
            .iter()
            .filter(|attachment| attachment.kind == AttachmentKind::Document)
            .map(|attachment| attachment.bytes.len())
            .sum::<usize>()
            <= 40 * 1024 * 1024,
        "Documents exceed the combined 40 MiB limit"
    );
    let images: Vec<Value> = attachments
        .iter()
        .filter(|attachment| attachment.kind == AttachmentKind::Photo)
        .map(|attachment| {
            json!({"mime_type": attachment.mime, "data": STANDARD.encode(&attachment.bytes)})
        })
        .collect();
    let mut arguments = create_args(shared, args)?;
    if let Some(fields) = arguments.as_object_mut() {
        fields.remove("attachments");
        if !images.is_empty() {
            fields.insert("images".into(), json!(images));
        }
    }
    Ok((arguments, FirstMessage { text, attachments }))
}

/// Starts the agent with its first message as a chat's send would deliver
/// it: a voice note transcribed and documents saved privately, the prompt
/// naming them, before anything starts. Once the message went, its chat shows
/// it as the owner's when the chat appears. The agent runs whatever becomes
/// of the message.
fn create_and_send(worker: &Shared, mut arguments: Value, first: FirstMessage) -> Result<Value> {
    let mut transcript = None;
    if let Some(voice) = first
        .attachments
        .iter()
        .find(|attachment| attachment.kind == AttachmentKind::Voice)
    {
        let client = client(worker)?;
        let transcriber =
            muxscope_transcription::Worker::offered(&client, worker.control.clone(), "messaging")?
                .context("Voice needs transcription, which is not set up")?;
        let max_seconds = worker
            .hub
            .voice_max_seconds
            .load(std::sync::atomic::Ordering::Relaxed);
        let heard = muxscope_transcription::Transcriber::transcribe_up_to(
            &transcriber,
            muxscope_transcription::Audio::from_bytes(voice.bytes.clone())?,
            max_seconds,
            &worker.stop,
        )?;
        ensure!(
            !heard.text.trim().is_empty(),
            "Nothing was heard in the voice note"
        );
        arguments["prompt"] = json!(heard.text);
        transcript = Some(heard.text);
    }
    // Documents as a chat's send gives them: private files in the app
    // router's cache, the prompt naming each after its quoted metadata.
    let mut written = Vec::new();
    let documents: Vec<&Attachment> = first
        .attachments
        .iter()
        .filter(|attachment| {
            matches!(
                attachment.kind,
                AttachmentKind::Document | AttachmentKind::Video
            )
        })
        .collect();
    if !documents.is_empty() {
        let mut cache = crate::photo_cache::Cache::new(worker.directory.join(format!(
            "messaging-app-{}-{}.media",
            crate::app::ACCOUNT,
            crate::app::OWNER
        )))?;
        let mut entries = Vec::new();
        for document in documents {
            let path = match &document.video {
                Some(staged) => cache.put_file(
                    staged.path(),
                    document.kind == AttachmentKind::Video,
                    &document.mime,
                    document.file_name.as_deref(),
                )?,
                None => cache.put_document(&document.bytes, document.file_name.as_deref())?,
            };
            written.push(path.clone());
            // The caption belongs to the first attachment, as in an album.
            let caption = std::ptr::eq(document, &first.attachments[0])
                .then_some(first.text.as_deref())
                .flatten();
            entries.push(crate::router::document_entry(
                if document.kind == AttachmentKind::Video {
                    "Current video"
                } else {
                    "Current document"
                },
                document.file_name.as_deref(),
                Some(&document.mime),
                caption,
                &path,
            )?);
        }
        arguments["prompt"] = json!(crate::router::with_documents(
            &entries,
            first.text.as_deref().unwrap_or_default()
        ));
        arguments["files"] = json!(true);
    }
    let created = muxscope_protocol::Client::connect(&worker.control, "messaging")
        .and_then(|client| client.call_timeout("create_agent", arguments, RUN_TIMEOUT));
    let mut value = match created {
        Ok(value) => value,
        Err(error) => {
            // Refused, as for a project machine: no agent reads them. An
            // uncertain call may have started one that does.
            if !muxscope_protocol::uncertain(&error) {
                for path in written {
                    let _ = std::fs::remove_file(path);
                }
            }
            return Err(error);
        }
    };
    if value["prompted"] == true
        && let Some(conversation) = value["conversation_key"].as_str()
    {
        worker.hub.expect_first(
            conversation.to_owned(),
            crate::app::FirstMessage {
                text: first.text,
                transcript,
                attachments: first.attachments,
                ts_ms: crate::app_devices::now_ms(),
                at: std::time::Instant::now(),
            },
        );
    }
    if let Some(conversation) = value["conversation_key"].as_str()
        && let Some(topic) = chats(worker).remove(conversation)
    {
        value["topic"] = json!(topic);
    }
    Ok(value)
}

/// An owner's attachments, checked and measured as `send` takes them; a
/// video, or a document that names an upload, is the device's complete
/// upload, staged to keep.
fn attachments(shared: &Shared, device: &str, list: &Value) -> Result<Vec<Attachment>> {
    let mut attachments = Vec::new();
    let mut uploaded_bytes = 0u64;
    for attachment in list.as_array().into_iter().flatten() {
        let kind = match attachment["kind"].as_str() {
            Some("photo") => AttachmentKind::Photo,
            Some("voice") => AttachmentKind::Voice,
            Some("document") => AttachmentKind::Document,
            Some("video") => AttachmentKind::Video,
            _ => bail!("Unsupported attachment"),
        };
        if let Some(upload) = attachment["upload"].as_str() {
            ensure!(
                matches!(kind, AttachmentKind::Video | AttachmentKind::Document),
                "Only videos and documents are uploaded"
            );
            let checked = shared.uploads().checked(device, upload)?;
            ensure!(
                checked.video == (kind == AttachmentKind::Video),
                "That upload is not a {}",
                if checked.video { "document" } else { "video" }
            );
            uploaded_bytes += checked.meta.size;
            ensure!(
                uploaded_bytes <= MAX_SEND_UPLOAD_BYTES,
                "Uploads exceed the combined 1 GiB limit"
            );
            let directory = shared.hub.media().directory().to_path_buf();
            let staged = crate::media_store::Store::stage_upload(
                &directory,
                &checked.path,
                &checked.sha,
                &checked.meta,
            )?;
            attachments.push(Attachment {
                kind,
                mime: checked.meta.mime.clone(),
                bytes: Vec::new(),
                file_name: checked.meta.name.clone(),
                duration: None,
                marks: Vec::new(),
                video: Some(staged),
            });
            continue;
        }
        let mime = attachment["mime"]
            .as_str()
            .unwrap_or("application/octet-stream")
            .to_owned();
        let bytes = STANDARD
            .decode(attachment["data"].as_str().unwrap_or_default())
            .context("Invalid attachment encoding")?;
        crate::app::validate_upload(kind, &mime, &bytes)?;
        // A recording's length is what the server measures, never what the
        // device declares: here, before the chat's lock.
        let duration = match kind {
            AttachmentKind::Voice => Some(crate::app::measure_voice(&bytes, &shared.stop)?),
            _ => attachment["duration"].as_u64().map(|d| d as u32),
        };
        attachments.push(Attachment {
            kind,
            mime,
            bytes,
            file_name: attachment["file_name"]
                .as_str()
                .filter(|name| name.len() <= 255 && !name.contains(['/', '\0']))
                .map(str::to_owned),
            duration,
            marks: match &attachment["marks"] {
                Value::Null => Vec::new(),
                marks => serde_json::from_value::<Vec<u32>>(marks.clone())
                    .ok()
                    .filter(|marks| marks.len() <= crate::marks::MAX_MARKS)
                    .context("Invalid picture marks")?,
            },
            video: None,
        });
    }
    Ok(attachments)
}

/// The conversation behind a chat, or the one `history` lists by its key.
fn chat_or_key(shared: &Shared, args: &Value, what: &str) -> Result<String> {
    match args["topic"].as_str() {
        Some(topic) => chat_binding(shared, topic)
            .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
            .with_context(|| format!("That chat has no conversation to {what}")),
        None => Ok(args["conversation_key"]
            .as_str()
            .filter(|key| !key.is_empty())
            .context("Missing chat")?
            .to_owned()),
    }
}

/// The worker's `ephemeral_agents` for the conversation behind a chat, or
/// one `history` lists.
fn ephemeral_args(shared: &Shared, args: &Value) -> Result<EphemeralAgents> {
    let ephemeral = args["ephemeral"].as_bool().context("Missing ephemeral")?;
    Ok(EphemeralAgents {
        agents: vec![chat_or_key(shared, args, "make ephemeral")?],
        ephemeral,
    })
}

/// Makes a conversation ephemeral, or no longer; every device gets the
/// chat's `topic` event once the router hears of it from the worker.
fn ephemeral(shared: &Shared, arguments: EphemeralAgents) -> Result<Value> {
    let reply = client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
    let conversation = reply
        .agents
        .into_iter()
        .next()
        .context("Invalid ephemeral receipt")?;
    Ok(json!({"conversation_key": conversation, "ephemeral": reply.ephemeral}))
}

/// The conversations behind app chats, in order, for the team actions.
fn chat_conversations(shared: &Shared, topics: &Value, what: &str) -> Result<Vec<String>> {
    let topics = topics
        .as_array()
        .with_context(|| format!("Missing {what}"))?;
    ensure!(topics.len() <= 64, "At most 64 chats at once");
    let bindings = bindings(shared);
    topics
        .iter()
        .map(|topic| {
            let topic = topic.as_str().context("Invalid chat")?;
            bindings
                .get(topic)
                .and_then(|binding| binding["conversation_key"].as_str())
                .map(str::to_owned)
                .context("A chosen chat has no agent conversation")
        })
        .collect()
}

/// A new agent, or a new manager with the chats it is to manage.
fn create_args(shared: &Shared, args: &Value) -> Result<Value> {
    let mut arguments = match args {
        Value::Null => json!({}),
        Value::Object(_) => args.clone(),
        _ => bail!("Agent arguments must be an object"),
    };
    if let Some(members) = arguments
        .as_object_mut()
        .and_then(|args| args.remove("members"))
    {
        arguments["members"] = json!(chat_conversations(shared, &members, "chats")?);
    }
    // A project group: a received shared project starts the agent at its
    // sharer's, which checks the share's role.
    if let Some(group) = arguments
        .as_object_mut()
        .and_then(|args| args.remove("group"))
    {
        let group = group.as_str().context("Invalid project group")?;
        let project = shared
            .hub
            .lock()
            .group(group)
            .map(str::to_owned)
            .context("That project is no longer listed")?;
        match crate::split_shared_project(&project) {
            Some((name, person)) => {
                arguments["person"] = json!(person);
                arguments["project"] = json!(name);
            }
            None => arguments["project"] = json!(project),
        }
    }
    Ok(arguments)
}

/// The chats to put under the manager behind a chat.
fn assign_args(shared: &Shared, args: &Value) -> Result<Value> {
    let manager = chat_conversations(shared, &json!([args["manager"]]), "manager")?;
    let members = chat_conversations(shared, &args["members"], "chats")?;
    Ok(json!({"manager": manager[0], "members": members}))
}

/// The chats to take out of one manager's team, or out of every team, or
/// whose teams to dissolve.
fn release_args(shared: &Shared, args: &Value) -> Result<Value> {
    let mut call = json!({"agents": chat_conversations(shared, &args["topics"], "chats")?});
    if !args["manager"].is_null() {
        call["manager"] =
            json!(chat_conversations(shared, &json!([args["manager"]]), "manager")?[0]);
    }
    Ok(call)
}

/// A chat's managers, set to exactly these chats.
fn managers_args(shared: &Shared, args: &Value) -> Result<Value> {
    let agent = chat_conversations(shared, &json!([args["topic"]]), "chat")?;
    let managers = chat_conversations(shared, &args["managers"], "managers")?;
    Ok(json!({"agent": agent[0], "managers": managers}))
}

/// The manager behind a chat, for its team's model and effort.
fn team_args(shared: &Shared, args: &Value) -> Result<Value> {
    let manager = chat_conversations(shared, &json!([args["topic"]]), "manager")?;
    Ok(json!({"manager": manager[0]}))
}

/// What the agents of the manager behind a chat run with, for one provider.
fn set_team_choice_args(shared: &Shared, args: &Value) -> Result<Value> {
    let manager = chat_conversations(shared, &json!([args["topic"]]), "manager")?;
    let provider = args["provider"].as_str().context("Missing provider")?;
    let choice: wire::LaunchChoice = serde_json::from_value(json!({
        "model": args["model"], "effort": args["effort"],
    }))
    .context("Invalid model or effort")?;
    Ok(json!({"manager": manager[0], "provider": provider,
        "model": choice.model, "effort": choice.effort}))
}

/// The conversation behind a chat, for `agent_info` and `agent_commands`.
fn info_args(shared: &Shared, args: &Value) -> Result<Value> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    let conversation = bindings(shared)
        .get(topic)
        .and_then(|binding| binding["conversation_key"].as_str())
        .map(str::to_owned)
        .context("That chat has no conversation")?;
    Ok(json!({ "conversation_key": conversation }))
}

/// Runs one scheduler or hub call off the connection thread and answers that
/// connection alone. A call is sent once: a reply lost after the request went
/// out is reported as uncertain, and the owner decides what happens next.
fn spawn_call(
    shared: &Arc<Shared>,
    connection: u64,
    kind: &str,
    request: String,
    action: String,
    method: &'static str,
    arguments: Value,
) -> Result<()> {
    let timeout =
        if method == "run_schedule" || (method == "create_agent" && arguments["manager"] == true) {
            RUN_TIMEOUT
        } else {
            CALL_TIMEOUT
        };
    // A new manager's brief waits for it to take input; on a connection of
    // its own, so the app's other calls do not wait behind it.
    let alone = method == "create_agent" && arguments["manager"] == true;
    spawn_request(shared, connection, kind, request, action, move |worker| {
        let mut value = if alone {
            muxscope_protocol::Client::connect(&worker.control, "messaging")?
                .call_timeout(method, arguments, timeout)?
        } else {
            client(worker)?.call_timeout(method, arguments, timeout)?
        };
        if method == "schedule_history" {
            link_chats(
                worker,
                &mut value["history"],
                |run| &run["receipt"]["conversation_key"],
            );
        } else if method == "list_history" {
            link_chats(
                worker,
                &mut value["entries"],
                |entry| &entry["conversation_key"],
            );
            value = json!({"entries": history_entries(&value["entries"])});
        } else if method == "list_tmux_sessions" {
            value = json!({"sessions": projects(&value["sessions"])});
        } else if method == "launch_options" {
            value = json!(
                serde_json::from_value::<wire::LaunchOptions>(value)
                    .context("Invalid launch options")?
            );
        } else if method == "agent_commands" {
            value = chat_commands(&value);
        } else if method == "team" || method == "set_team_choice" {
            value = json!(
                serde_json::from_value::<wire::TeamChoices>(json!({"choices": value["choices"]}))
                    .context("Invalid team choices")?
            );
        } else if method == "overview" {
            let chats = chats(worker);
            for key in ["attention", "running", "ready", "ended"] {
                link_chats_of(
                    worker,
                    &chats,
                    &mut value[key],
                    |agent| &agent["conversation_key"],
                );
            }
            value = json!(overview(&value));
        } else if method == "canvas" {
            link_chats(
                worker,
                &mut value["windows"],
                |window| &window["conversation_key"],
            );
            value = json!(canvas(&value));
        }
        Ok(value)
    })
}

/// Runs one request's `work` off the connection thread and answers that
/// connection alone with `{kind}_result`. An error marked
/// `muxscope_protocol::Uncertain` reached the core with an unknown outcome:
/// it is reported as uncertain, never retried, and the control connection is
/// reopened for the next request.
fn spawn_request(
    shared: &Arc<Shared>,
    connection: u64,
    kind: &str,
    request: String,
    action: String,
    work: impl FnOnce(&Shared) -> Result<Value> + Send + 'static,
) -> Result<()> {
    let reply_type = format!("{kind}_result");
    spawn_reply(shared, connection, move |worker| {
        let mut payload = json!({"type":reply_type,"request":request,"action":action});
        match work(worker) {
            Ok(value) => {
                payload["ok"] = json!(true);
                payload["value"] = value;
            }
            Err(error) => {
                let uncertain = error
                    .downcast_ref::<muxscope_protocol::Uncertain>()
                    .is_some();
                if uncertain {
                    forget_client(worker);
                }
                payload["ok"] = json!(false);
                payload["uncertain"] = json!(uncertain);
                explain(&mut payload, &error);
            }
        }
        payload
    })
}

/// A failure's `message`, and for a machine refusal its `reason` with the
/// worker's sentence as the message.
fn explain(payload: &mut Value, error: &anyhow::Error) {
    let text = error.to_string();
    match wire::Refusal::parse(&text) {
        Some((reason, sentence)) => {
            payload["reason"] = json!(reason);
            payload["message"] = json!(sentence);
        }
        None => payload["message"] = json!(text),
    }
}

type Call = Box<dyn FnOnce(&Shared) -> Value + Send>;

/// Request calls: those running, at most [`MAX_CALLS`], and those waiting
/// their turn in order, at most [`MAX_WAITING`].
#[derive(Default)]
struct Calls {
    running: usize,
    waiting: VecDeque<(u64, Call)>,
}

/// Refused only when the queue is full: the request ran nothing, and a client
/// may ask again. Sent as an `error` with `code: "busy"`.
#[derive(Debug)]
struct Busy;

impl std::fmt::Display for Busy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Too many requests at once; try again shortly")
    }
}

impl std::error::Error for Busy {}

/// Runs `work` off the connection thread, among at most [`MAX_CALLS`] at
/// once, else after those queued before it, and answers that connection
/// alone with what it returns. A closed connection's queued calls never run.
fn spawn_reply(
    shared: &Arc<Shared>,
    connection: u64,
    work: impl FnOnce(&Shared) -> Value + Send + 'static,
) -> Result<()> {
    let mut calls = shared.calls.lock().unwrap_or_else(|p| p.into_inner());
    if calls.running >= MAX_CALLS {
        let mine = calls
            .waiting
            .iter()
            .filter(|(id, _)| *id == connection)
            .count();
        if calls.waiting.len() >= MAX_WAITING || mine >= MAX_WAITING_PER_CONNECTION {
            return Err(Busy.into());
        }
        calls.waiting.push_back((connection, Box::new(work)));
        return Ok(());
    }
    calls.running += 1;
    drop(calls);
    let worker = shared.clone();
    let first: Call = Box::new(work);
    let spawned = thread::Builder::new()
        .name("app-call".into())
        .spawn(move || run_calls(&worker, connection, first));
    if spawned.is_err() {
        shared
            .calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .running -= 1;
        bail!("Could not start the request");
    }
    Ok(())
}

/// Runs a call, then each waiting one in turn, until none waits.
fn run_calls(shared: &Shared, connection: u64, call: Call) {
    let mut next = Some((connection, call));
    while let Some((connection, call)) = next.take() {
        // A connection that closed while its call waited has nobody to answer.
        if shared.hub.lock().is_open(connection) {
            let payload = call(shared);
            shared.hub.lock().reply(connection, payload);
            shared.hub.changed.notify_all();
        }
        let mut calls = shared.calls.lock().unwrap_or_else(|p| p.into_inner());
        next = calls.waiting.pop_front();
        if next.is_none() {
            calls.running -= 1;
        }
    }
}

/// The owner cancels a running timer the chat shows: the worker cancels its
/// alert, and the chat's `edit` follows from the router. One that rang or was
/// cancelled is refused, as is one not shown in the chat a request names.
fn cancel_timer(shared: &Arc<Shared>, connection: u64, value: &Value) -> Result<()> {
    let request = value["request"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 64)
        .context("Missing request ID")?
        .to_owned();
    let refuse = |message: String| {
        shared.hub.lock().reply(
            connection,
            json!({"type":"timer_result","request":request,"ok":false,"message":message}),
        );
        shared.hub.changed.notify_all();
        Ok(())
    };
    if value["action"] != "cancel" {
        return refuse("Unsupported timer action".into());
    }
    let Some(id) = value["id"].as_str().and_then(|id| id.parse::<u64>().ok()) else {
        return refuse("Invalid timer".into());
    };
    let shown = shared.hub.lock().timer(id);
    let chat = match &value["topic"] {
        Value::String(topic) => Some(Some(topic.clone())),
        _ => None,
    };
    match shown {
        Some((topic, _, _)) if chat.as_ref().is_some_and(|chat| *chat != topic) => {
            return refuse("That timer is not in this chat".into());
        }
        Some((_, _, wire::TimerState::Running)) => {}
        Some((_, _, wire::TimerState::Done)) => return refuse("That timer already rang".into()),
        Some((_, _, wire::TimerState::Cancelled)) => {
            return refuse("That timer was already cancelled".into());
        }
        None => return refuse("That timer is not in any chat".into()),
    }
    let answer = request.clone();
    spawn_reply(shared, connection, move |worker| {
        let mut payload = json!({"type":"timer_result","request":answer});
        match client(worker)
            .and_then(|client| client.call_timeout("cancel_alert", json!({"id": id}), CALL_TIMEOUT))
        {
            Ok(_) => payload["ok"] = json!(true),
            Err(error) => {
                payload["ok"] = json!(false);
                payload["message"] = if muxscope_protocol::uncertain(&error) {
                    forget_client(worker);
                    json!("The cancel's outcome is unknown; check the timer before trying again.")
                } else {
                    json!(error.to_string())
                };
            }
        }
        payload
    })
}

/// Drops the shared control connection after a lost reply, so the next
/// request opens a fresh one.
/// A send's uploaded videos and documents together.
const MAX_SEND_UPLOAD_BYTES: u64 = 1024 * 1024 * 1024;

impl Shared {
    fn uploads(&self) -> std::sync::MutexGuard<'_, crate::app_upload::Uploads> {
        self.uploads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn forget_client(shared: &Shared) {
    *shared.client.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Stops the live agent behind a chat with the core's guarded shutdown, the
/// one `/stop` and the chooser use: exact identity, no open question or
/// approval, one SIGTERM, and confirmed exit. All calls share one control
/// connection, since agent handles belong to it. Nothing is typed into the
/// agent's terminal or added to the chat, and nothing is retried; the router
/// sees the exit as any other and marks the chat exited.
fn stop_agent(shared: &Shared, conversation: &str) -> Result<Value> {
    // Another person's agent: only they stop it, and nothing is sent.
    ensure!(
        muxscope_protocol::peer_identity(conversation).is_none(),
        "sharer_only: Only the person who shares this project can stop its agents. Nothing was stopped."
    );
    let client = client(shared)?;
    let id = chat_agent(shared, &client, conversation, "Nothing was stopped.")?;
    // Record restorable metadata before the process exits, so a later prompt
    // in the chat resumes the conversation.
    look(shared, &client, "list_history", "Nothing was stopped.")?;
    let uncertain = || {
        anyhow::Error::new(muxscope_protocol::Uncertain(
            "The stop's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let receipt = client
        .call_timeout(
            "close_agent",
            json!({"id": id, "guard_state": true}),
            CALL_TIMEOUT,
        )
        .map_err(|_| uncertain())?;
    if receipt["id"] != id {
        return Err(uncertain());
    }
    if receipt["terminated"] == true {
        return Ok(json!({}));
    }
    if receipt["rejected"] != true {
        return Err(uncertain());
    }
    bail!(
        "Nothing was stopped: the agent has a question or approval open, or it changed. Resolve it in the agent's terminal first."
    )
}

/// One read-only worker call; a lost reply drops the shared connection, and
/// the error ends with `undone`, such as "Nothing was stopped.".
fn look(
    shared: &Shared,
    client: &muxscope_protocol::Client,
    method: &str,
    undone: &str,
) -> Result<Value> {
    client
        .call_timeout(method, json!({}), CALL_TIMEOUT)
        .map_err(|error| {
            if error
                .downcast_ref::<muxscope_protocol::Uncertain>()
                .is_some()
            {
                forget_client(shared);
            }
            anyhow::anyhow!("{error}. {undone}")
        })
}

/// The exact live agent behind a chat's conversation, with no question or
/// approval open. Each refusal ends with `undone`.
fn chat_agent(
    shared: &Shared,
    client: &muxscope_protocol::Client,
    conversation: &str,
    undone: &str,
) -> Result<String> {
    let listed = look(shared, client, "list_agents", undone)?;
    let agents = listed["agents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let matching = |field: &str, value: &Value| {
        agents
            .iter()
            .filter(|agent| !value.is_null() && agent[field] == *value)
            .count()
    };
    let agent = match agents
        .iter()
        .filter(|agent| agent["conversation_key"] == conversation)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => bail!("This chat's agent is not running. {undone}"),
        [agent] => *agent,
        _ => bail!("Several agents run this conversation. {undone}"),
    };
    let id = agent["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .with_context(|| format!("The agent's identity is unavailable. {undone}"))?;
    ensure!(
        matching("id", &agent["id"]) == 1 && matching("process_key", &agent["process_key"]) == 1,
        "The agent's identity is ambiguous. {undone}"
    );
    ensure!(
        agent["state"] != "approval",
        "An approval is waiting in the agent's terminal; resolve it there first. {undone}"
    );
    ensure!(
        agent["question_pending"] != true,
        "A question is waiting; answer or cancel it first. {undone}"
    );
    Ok(id.to_owned())
}

/// Ends the running turn of the live agent behind a chat through the core's
/// `interrupt_agent`, as Escape does: natively for Claude, omp, and OpenCode,
/// Ctrl+C in the terminal for others. The agent keeps running; nothing is
/// added to the chat (its caller marks the newest message), and nothing is retried.
fn interrupt_turn(shared: &Shared, conversation: &str) -> Result<Value> {
    const UNDONE: &str = "Nothing was interrupted.";
    let client = client(shared)?;
    let id = chat_agent(shared, &client, conversation, UNDONE)?;
    let uncertain = || {
        anyhow::Error::new(muxscope_protocol::Uncertain(
            "The interrupt's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let receipt = client
        .call_timeout("interrupt_agent", json!({"id": id}), CALL_TIMEOUT)
        .map_err(|_| uncertain())?;
    if receipt["id"] != id.as_str() {
        return Err(uncertain());
    }
    if receipt["interrupt_sent"] == true {
        return Ok(json!({}));
    }
    if receipt["rejected"] != true {
        return Err(uncertain());
    }
    if receipt["reason"] == "not_running" {
        bail!("The agent isn't working on a turn. {UNDONE}");
    }
    bail!("The agent didn't take the interrupt; its turn may have just ended. {UNDONE}")
}

/// The app router's bound topics: each conversation's provider and key by
/// chat ID.
fn bindings(shared: &Shared) -> std::collections::HashMap<String, Value> {
    const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;
    let mut chats = std::collections::HashMap::new();
    let entries = std::fs::read_dir(&shared.directory)
        .into_iter()
        .flatten()
        .flatten();
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with("messaging-app-") && name.ends_with(".json"))
            || entry
                .metadata()
                .map_or(true, |meta| meta.len() > MAX_STATE_BYTES)
        {
            continue;
        }
        let Ok(state) = std::fs::read(entry.path())
            .map_err(anyhow::Error::from)
            .and_then(|bytes| Ok(serde_json::from_slice::<Value>(&bytes)?))
        else {
            continue;
        };
        for topic in state["topics"].as_array().into_iter().flatten() {
            if topic["deleted"] == true || topic["superseded"] == true {
                continue;
            }
            if let Some(thread) = topic["destination"]["thread"].as_str() {
                chats.insert(thread.to_owned(), topic.clone());
            }
        }
    }
    chats
}

/// Adds `topic` to each item whose conversation has a chat in the app, from the
/// app router's own bindings, so a schedule run or history entry opens its chat.
fn link_chats(shared: &Shared, items: &mut Value, key: impl Fn(&Value) -> &Value) {
    link_chats_of(shared, &chats(shared), items, key);
}

/// Each app chat by the conversation it is bound to, from the app routers'
/// state files: read once for every list a reply links.
fn chats(shared: &Shared) -> std::collections::HashMap<String, String> {
    bindings(shared)
        .into_iter()
        .filter_map(|(thread, topic)| {
            Some((topic["conversation_key"].as_str()?.to_owned(), thread))
        })
        .collect()
}

/// [`link_chats`] with the chats already read.
fn link_chats_of(
    shared: &Shared,
    chats: &std::collections::HashMap<String, String>,
    items: &mut Value,
    key: impl Fn(&Value) -> &Value,
) {
    let hub = shared.hub.lock();
    for item in items.as_array_mut().into_iter().flatten() {
        let chat = key(item)
            .as_str()
            .and_then(|key| chats.get(key))
            .filter(|thread| hub.topic(thread).is_some_and(|topic| !hub.hidden(topic)))
            .cloned();
        if let Some(chat) = chat {
            item["topic"] = json!(chat);
        }
    }
}

/// The message as sent: the owner's text, then a references block telling the
/// agent how to find each agent chat or hub task the text names with `@`.
/// Mentions are `{kind: "agent", id: chat}` or `{kind: "task", id}`.
fn with_references(shared: &Shared, text: &str, mentions: &Value) -> Result<String> {
    let mentions = mentions.as_array().map(Vec::as_slice).unwrap_or_default();
    if mentions.is_empty() {
        return Ok(text.to_owned());
    }
    ensure!(mentions.len() <= 32, "Too many mentions");
    let chats = bindings(shared);
    let tasks = if mentions.iter().any(|mention| mention["kind"] == "task") {
        tasks(shared)
    } else {
        Value::Null
    };
    let mut lines: Vec<String> = Vec::new();
    for mention in mentions {
        let id = mention["id"].as_str().context("Invalid mention")?;
        let (name, reference) = match mention["kind"].as_str() {
            Some("agent") => {
                let hub = shared.hub.lock();
                let meta = hub.topic(id).context("A mentioned chat no longer exists")?;
                let topic = hub.wire_topic(meta);
                let project = meta
                    .group
                    .as_ref()
                    .and_then(|group| hub.group(group))
                    .map(crate::project_label);
                let binding = chats.get(id);
                let field = |key: &str| {
                    binding
                        .and_then(|binding| binding[key].as_str())
                        .filter(|value| !value.is_empty())
                };
                let mut reference = String::from("Muxscope agent");
                if let Some(project) = project.filter(|project| !project.is_empty()) {
                    let project = project.as_ref();
                    reference.push_str(&format!(" in project {project}"));
                }
                if let Some(provider) = field("provider") {
                    reference.push_str(&format!(" ({provider})"));
                }
                if let Some(key) = field("conversation_key") {
                    reference.push_str(&format!(", conversation_key {key}"));
                }
                (topic.title, reference)
            }
            Some("task") => {
                let task = tasks["tasks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|task| task["id"] == id)
                    .context("A mentioned task is unavailable")?;
                let mut reference = format!("personal hub task {id}");
                let projects: Vec<&str> = task["project_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if !projects.is_empty() {
                    reference.push_str(&format!(" in project {}", projects.join(", ")));
                }
                (
                    task["title"].as_str().unwrap_or_default().to_owned(),
                    reference,
                )
            }
            _ => bail!("Invalid mention"),
        };
        let line = format!("- @{name}: {reference}");
        if !name.is_empty() && text.contains(&format!("@{name}")) && !lines.contains(&line) {
            lines.push(line);
        }
    }
    Ok(if lines.is_empty() {
        text.to_owned()
    } else {
        format!("{text}\n\nMuxscope references:\n{}", lines.join("\n"))
    })
}

/// History as the app lists it: clean titles, live agents first (running
/// ones before the rest), then by recent activity.
fn history_entries(entries: &Value) -> Vec<wire::HistoryEntry> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut entries: Vec<wire::HistoryEntry> = entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let provider = text(&entry["provider"]);
            Some(wire::HistoryEntry {
                id: entry["id"].as_str()?.to_owned(),
                title: display_title(&entry["title"], &provider),
                project: entry["project"]
                    .as_str()
                    .filter(|project| !project.is_empty())
                    .or(entry["tmux_session"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                provider,
                state: match (entry["exited"].as_bool(), entry["state"].as_str()) {
                    (Some(true), _) => wire::TopicState::Exited,
                    (_, Some("running")) => wire::TopicState::Running,
                    (_, Some("idle")) => wire::TopicState::Idle,
                    (_, Some("input")) => wire::TopicState::Question,
                    (_, Some("approval")) => wire::TopicState::Approval,
                    _ if entry["starting"] == true => wire::TopicState::Starting,
                    _ => wire::TopicState::Unknown,
                },
                updated_ms: entry["updated_ms"].as_i64().unwrap_or_default(),
                topic: entry["topic"].as_str().map(str::to_owned),
                conversation_key: text(&entry["conversation_key"]),
                kept: entry["kept"].as_bool().unwrap_or(false),
                ephemeral: entry["ephemeral"] == true,
                deletes_ms: entry["deletes_ms"].as_i64(),
                machine: crate::app_wire::machine_from_entry(entry),
                declared: crate::app_wire::declared_from_entry(entry),
                shared: None,
            })
        })
        .collect();
    entries.sort_by_key(|entry| {
        let exited = entry.state == wire::TopicState::Exited;
        let idle = entry.state != wire::TopicState::Running;
        (exited, !exited && idle, std::cmp::Reverse(entry.updated_ms))
    });
    entries
}

/// A clean title, or the provider's name when the agent has none.
fn display_title(title: &Value, provider: &str) -> String {
    let title = wire::clean_title(title.as_str().unwrap_or_default(), None);
    if !title.is_empty() {
        return title;
    }
    let mut chars = provider.chars();
    chars.next().map_or_else(
        || "Agent".into(),
        |first| first.to_uppercase().chain(chars).collect(),
    )
}

/// An agent's state as the app names it.
fn app_state(state: &Value) -> wire::TopicState {
    match state.as_str().unwrap_or_default() {
        "running" => wire::TopicState::Running,
        "idle" => wire::TopicState::Idle,
        "question" => wire::TopicState::Question,
        "approval" => wire::TopicState::Approval,
        "exited" => wire::TopicState::Exited,
        "starting" => wire::TopicState::Starting,
        _ => wire::TopicState::Unknown,
    }
}

/// Whether the worker can read the agent's screen: its host pane, or a
/// running machine's own terminal (`screen` reaches it through the machine;
/// a machine agent's host tmux fields are always empty).
fn has_terminal(agent: &Value) -> bool {
    match crate::app_wire::machine_from_entry(agent) {
        Some(machine) => machine.state == wire::MachineState::Running && agent["exited"] != true,
        None => !agent["pane"].as_str().unwrap_or_default().is_empty(),
    }
}

/// An agent's newest messages, as the overview and canvas send them.
fn peek(value: &Value) -> Vec<wire::OverviewMessage> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|message| wire::OverviewMessage {
            owner: message["owner"] == true,
            response: message["response"] == true,
            text: message["text"].as_str().unwrap_or_default().to_owned(),
            ts_ms: message["ts_ms"].as_i64().unwrap_or_default(),
        })
        .collect()
}

/// The worker's canvas as the app shows it: clean titles, app states, each
/// window's chat that `link_chats` found, and no terminal handles.
fn canvas(value: &Value) -> wire::Canvas {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let int = |value: &Value| {
        value
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .unwrap_or_default()
    };
    let size = |value: &Value| {
        value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or_default()
    };
    let items = |value: &Value| value.as_array().cloned().unwrap_or_default();
    wire::Canvas {
        as_of_ms: value["as_of_ms"].as_i64().unwrap_or_default(),
        windows: items(&value["windows"])
            .iter()
            .map(|window| {
                let provider = text(&window["provider"]);
                wire::CanvasWindow {
                    key: text(&window["key"]),
                    title: display_title(&window["title"], &provider),
                    project: text(&window["project"]),
                    provider,
                    state: app_state(&window["state"]),
                    detail: text(&window["detail"]),
                    updated_ms: window["updated_ms"].as_i64().unwrap_or_default(),
                    topic: window["topic"].as_str().map(str::to_owned),
                    conversation_key: text(&window["conversation_key"]),
                    parent: window["parent"].as_str().map(str::to_owned),
                    x: int(&window["x"]),
                    y: int(&window["y"]),
                    w: size(&window["w"]),
                    h: size(&window["h"]),
                    terminal: has_terminal(window),
                    exited: window["exited"].as_bool().unwrap_or_default(),
                    kept: window["kept"].as_bool().unwrap_or_default(),
                    ephemeral: window["ephemeral"] == true,
                    deletes_ms: window["deletes_ms"].as_i64(),
                    machine: crate::app_wire::machine_from_entry(window),
                    peek: peek(&window["peek"]),
                    shared: serde_json::from_value(window["shared"].clone()).ok(),
                }
            })
            .collect(),
        notes: items(&value["notes"])
            .iter()
            .filter(|note| note["kind"] == "schedule")
            .map(|note| wire::CanvasNote {
                key: text(&note["key"]),
                kind: wire::NoteKind::Schedule,
                id: text(&note["id"]),
                title: text(&note["title"]),
                detail: text(&note["detail"]),
                project: text(&note["project"]),
                x: int(&note["x"]),
                y: int(&note["y"]),
                w: size(&note["w"]),
                h: size(&note["h"]),
            })
            .collect(),
        frames: items(&value["frames"])
            .iter()
            .map(|frame| wire::CanvasFrame {
                project: text(&frame["project"]),
                state: match frame["state"].as_str().unwrap_or_default() {
                    "attention" => wire::FrameState::Attention,
                    "running" => wire::FrameState::Running,
                    "ready" => wire::FrameState::Ready,
                    _ => wire::FrameState::Unknown,
                },
                color: size(&frame["color"]),
                parent: frame["parent"].as_str().map(str::to_owned),
                x: int(&frame["x"]),
                y: int(&frame["y"]),
                w: size(&frame["w"]),
                h: size(&frame["h"]),
                person: frame["person"].as_str().map(str::to_owned),
                shared_by: frame["shared_by"].as_str().map(str::to_owned),
            })
            .collect(),
        colors: items(&value["colors"])
            .iter()
            .filter_map(|entry| {
                Some(wire::CanvasColor {
                    project: entry["project"].as_str()?.to_owned(),
                    person: entry["person"].as_str().map(str::to_owned),
                    color: u32::try_from(entry["color"].as_u64()?)
                        .ok()
                        .filter(|color| *color < 12)?,
                })
            })
            .collect(),
    }
}

/// The worker's overview as the app shows it: clean titles, app states, and
/// each agent's chat that `link_chats` found.
fn overview(value: &Value) -> wire::Overview {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let count =
        |value: &Value| u32::try_from(value.as_u64().unwrap_or_default()).unwrap_or(u32::MAX);
    let millis = |value: &Value| value.as_i64();
    let items = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let agents = |key: &str| -> Vec<wire::OverviewAgent> {
        items(&value[key])
            .iter()
            .map(|agent| {
                let provider = text(&agent["provider"]);
                wire::OverviewAgent {
                    id: text(&agent["id"]),
                    title: display_title(&agent["title"], &provider),
                    project: text(&agent["project"]),
                    provider,
                    state: app_state(&agent["state"]),
                    detail: text(&agent["detail"]),
                    updated_ms: agent["updated_ms"].as_i64().unwrap_or_default(),
                    topic: agent["topic"].as_str().map(str::to_owned),
                    conversation_key: text(&agent["conversation_key"]),
                    kept: agent["kept"].as_bool().unwrap_or_default(),
                    ephemeral: agent["ephemeral"] == true,
                    deletes_ms: agent["deletes_ms"].as_i64(),
                    machine: crate::app_wire::machine_from_entry(agent),
                    declared: crate::app_wire::declared_from_entry(agent),
                    shared: None,
                    peek: peek(&agent["peek"]),
                }
            })
            .collect()
    };
    let schedule = |schedule: &Value| wire::OverviewSchedule {
        id: text(&schedule["id"]),
        provider: text(&schedule["provider"]),
        project: text(&schedule["project"]),
        prompt: text(&schedule["prompt"]),
        reminder: schedule["reminder"] == true,
        file: schedule["file"] == true,
        next_ms: millis(&schedule["next_ms"]),
        problem: match schedule["status"].as_str() {
            Some("failed") => Some(wire::ScheduleProblem::Failed),
            Some("uncertain") => Some(wire::ScheduleProblem::Uncertain),
            Some("recovery") => Some(wire::ScheduleProblem::Recovery),
            _ => None,
        },
        at_ms: millis(&schedule["at_ms"]),
    };
    let schedules = &value["schedules"];
    let tasks = &value["tasks"];
    wire::Overview {
        as_of_ms: value["as_of_ms"].as_i64().unwrap_or_default(),
        attention: agents("attention"),
        running: agents("running"),
        ready: agents("ready"),
        ended: agents("ended"),
        projects: items(&value["projects"])
            .iter()
            .map(|project| wire::OverviewProject {
                name: text(&project["name"]),
                attention: count(&project["attention"]),
                running: count(&project["running"]),
                ready: count(&project["ready"]),
                person: project["person"].as_str().map(str::to_owned),
                shared_by: project["shared_by"].as_str().map(str::to_owned),
            })
            .collect(),
        schedules: wire::OverviewSchedules {
            available: schedules["available"] == true,
            worker_running: schedules["worker_running"] == true,
            paused: count(&schedules["paused"]),
            next: items(&schedules["next"]).iter().map(schedule).collect(),
            problems: items(&schedules["problems"]).iter().map(schedule).collect(),
        },
        tasks: wire::OverviewTasks {
            available: tasks["available"] == true,
            timezone: text(&tasks["timezone"]),
            pending: count(&tasks["pending"]),
            items: items(&tasks["items"])
                .iter()
                .map(|task| wire::OverviewTask {
                    id: text(&task["id"]),
                    title: text(&task["title"]),
                    project: task["project"].as_str().map(str::to_owned),
                    due_ms: millis(&task["due_ms"]),
                    all_day: task["all_day"] == true,
                    deadline: task["deadline"] == true,
                    overdue: task["overdue"] == true,
                })
                .collect(),
        },
        project_files: serde_json::from_value(value["project_files"].clone()).unwrap_or_default(),
    }
}

/// Projects a new agent can start in, once each and by name.
fn projects(sessions: &Value) -> Vec<wire::Project> {
    let mut projects: Vec<wire::Project> = Vec::new();
    for session in sessions.as_array().into_iter().flatten() {
        let (Some(name), Some(cwd)) = (
            session["tmux_session_name"].as_str(),
            session["cwd"].as_str(),
        ) else {
            continue;
        };
        if !name.is_empty() && !projects.iter().any(|project| project.name == name) {
            projects.push(wire::Project {
                name: name.into(),
                cwd: cwd.into(),
            });
        }
    }
    // The worker's order: most recently used first, as the chooser ranks them.
    projects
}

/// How often the worker's providers are read again for devices.
const PROVIDERS_RECHECK: Duration = Duration::from_secs(2);

/// Keeps the features devices see current: narration comes and goes with the
/// speech service's offer, asked every [`crate::VOICE_RECHECK`], and
/// transcription with the router's answer; any change reaches every device
/// as a `features` event, so none reconnects for it.
fn watch_voice(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-voice".into())
        .spawn(move || {
            let mut shown = serde_json::to_string(&shared.features()).unwrap_or_default();
            let mut checked = Instant::now();
            let mut providers_shown = String::new();
            let mut providers_checked = Instant::now() - Duration::from_secs(60);
            while !shared.stop.load(Ordering::Acquire) {
                thread::sleep(Duration::from_secs(1));
                if checked.elapsed() >= crate::VOICE_RECHECK {
                    checked = Instant::now();
                    shared
                        .tasks
                        .store(tasks_served(&shared.control), Ordering::Relaxed);
                    let offered = crate::narration::offered(&shared.control);
                    let mut narrator = shared.narrator.lock().unwrap();
                    match (offered, narrator.is_some()) {
                        (Some(piece_chars), false) => {
                            *narrator = Some(Arc::new(crate::narration::narrator(
                                &shared.control,
                                &shared.directory,
                                shared.rewrite.as_ref(),
                                piece_chars,
                            )));
                        }
                        // A reading under way keeps the narrator it started with.
                        (None, true) => *narrator = None,
                        _ => {}
                    }
                }
                // The person's providers, as the worker lists them: every few
                // seconds, so a code shown, a connection made, or what the
                // admin gives reaches every device as a `providers` event.
                if providers_checked.elapsed() >= PROVIDERS_RECHECK {
                    providers_checked = Instant::now();
                    if let Ok(listed) = client(&shared).and_then(|worker| {
                        worker.call_timeout("providers", json!({}), CALL_TIMEOUT)
                    }) {
                        let version = listed["version"].as_u64().unwrap_or(0) as u32;
                        shared.providers_version.store(version, Ordering::Release);
                        let text = listed.to_string();
                        if text != providers_shown {
                            providers_shown = text;
                            let mut frame = listed;
                            frame["type"] = json!("providers");
                            shared.hub.lock().emit(frame);
                            shared.hub.changed.notify_all();
                        }
                    }
                }
                let features = shared.features();
                let text = serde_json::to_string(&features).unwrap_or_default();
                if text != shown {
                    shown = text;
                    shared
                        .hub
                        .lock()
                        .emit(json!({"type": "features", "features": features}));
                    shared.hub.changed.notify_all();
                }
            }
        })?;
    Ok(())
}

/// Reads text aloud with the configured voice service, off the connection
/// thread, and answers that connection alone with each piece's audio as it
/// is ready; a closed connection ends the reading.
fn spawn_narration(
    shared: &Arc<Shared>,
    narrator: Arc<crate::narration::Narrator>,
    connection: u64,
    request: String,
    text: String,
) -> Result<()> {
    if shared.narrations.fetch_add(1, Ordering::AcqRel) >= MAX_NARRATIONS {
        shared.narrations.fetch_sub(1, Ordering::AcqRel);
        return Err(Busy.into());
    }
    let worker = shared.clone();
    let spawned = thread::Builder::new()
        .name("app-narration".into())
        .spawn(move || {
            let mut parts = 0;
            let result = narrator.narrate(&text, &worker.stop, &mut |audio, length| {
                let part = json!({"type":"narration_part","request":request,"index":parts,
                                  "mime":audio.mime,"data":STANDARD.encode(&audio.bytes),
                                  "length":(length * 10.0).round() / 10.0});
                ensure!(worker.hub.lock().reply(connection, part), "The app left");
                worker.hub.changed.notify_all();
                parts += 1;
                Ok(())
            });
            let payload = match result {
                Ok(()) => json!({"type":"narration_result","request":request,"ok":true,
                                 "parts":parts}),
                Err(error) => json!({"type":"narration_result","request":request,"ok":false,
                                     "message":error.to_string()}),
            };
            worker.hub.lock().reply(connection, payload);
            worker.hub.changed.notify_all();
            worker.narrations.fetch_sub(1, Ordering::AcqRel);
        });
    if spawned.is_err() {
        shared.narrations.fetch_sub(1, Ordering::AcqRel);
        bail!("Could not start the request");
    }
    Ok(())
}

/// Whether a plugin serves the `tasks` service now.
fn tasks_served(control: &std::path::Path) -> bool {
    muxscope_protocol::Client::connect(control, "messaging")
        .and_then(|client| client.call_timeout("services", json!({}), CALL_TIMEOUT))
        .is_ok_and(|listed| {
            listed["services"].as_array().is_some_and(|services| {
                services
                    .iter()
                    .any(|service| service["name"] == muxscope_protocol::tasks::SERVICE)
            })
        })
}

/// A call to the `tasks` service.
pub(crate) fn tasks_call(method: &str, args: Value) -> Value {
    json!({"service": muxscope_protocol::tasks::SERVICE, "method": method, "args": args})
}

/// The personal hub's active tasks for the Master's task view, with each
/// task's hash so an edit conflicts instead of overwriting a newer version.
fn tasks(shared: &Shared) -> Value {
    if !shared.tasks.load(Ordering::Relaxed) {
        return json!({"type":"tasks","available":false,"message":"No plugin serves tasks"});
    }
    let result = client(shared).and_then(|client| {
        client.call_timeout(
            "service_call",
            tasks_call(muxscope_protocol::tasks::PROJECTION, json!({})),
            CALL_TIMEOUT,
        )
    });
    match result {
        Ok(projection) if projection["complete"] == true => {
            const FIELDS: [&str; 13] = [
                "id",
                "hash",
                "title",
                "details",
                "status",
                "priority",
                "scheduled",
                "deadline",
                "snoozed_until",
                "next_reminder",
                "reminder_times",
                "project_ids",
                "updated_at",
            ];
            let tasks: Vec<Value> = projection["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|task| {
                    FIELDS
                        .iter()
                        .filter_map(|field| Some((field.to_string(), task.get(*field)?.clone())))
                        .collect::<serde_json::Map<_, _>>()
                        .into()
                })
                .collect();
            json!({"type":"tasks","available":true,"tasks":tasks,
                   "timezone":projection["timezone"],"as_of":projection["as_of"],
                   "project_names":projection["project_names"],
                   "pending":projection["pending"].as_array().map_or(0, Vec::len)})
        }
        // A partly unreadable vault is never shown as a shorter list.
        Ok(_) => {
            json!({"type":"tasks","available":false,"message":"Some personal tasks could not be read"})
        }
        Err(error) => {
            if error
                .downcast_ref::<muxscope_protocol::Uncertain>()
                .is_some()
            {
                *shared.client.lock().unwrap_or_else(|p| p.into_inner()) = None;
            }
            json!({"type":"tasks","available":false,"message":"Personal tasks are unavailable right now"})
        }
    }
}

mod sharing;
#[cfg(test)]
mod tests;
