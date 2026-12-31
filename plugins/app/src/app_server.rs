//! The app's loopback WebSocket endpoint. Every connection must pair with a
//! one-time code or present a device token before it sees or sends anything.
//! TLS and reachability come from a private proxy such as `tailscale serve`.
use crate::app::{Attachment, AttachmentKind, Hub, OwnerInput};
use crate::app_devices::Store;
use crate::app_wire as wire;
use crate::backend::tasks_call;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    io::ErrorKind,
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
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
use vendetta_protocol::rpc::teams::{EphemeralAgents, KeepAgents, MuteAgents, Teams};
use vendetta_protocol_rt::QUIET;

use self::{
    agents::*, connections::*, handle::*, harnesses::*, projections::*, schedule::*, serve::*,
    session::*, voice::*, watchers::*,
};

pub(crate) const PATH: &str = "/v1";
const MAX_CONNECTIONS: usize = 8;
const MAX_MESSAGE_BYTES: usize = 48 * 1024 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(10);
/// How long a read waits once the socket was ready: a frame that has begun
/// to arrive is taken when the rest comes, on a later read.
const SLICE: Duration = Duration::from_millis(1);
/// The longest a session waits on its socket and waker before it checks its
/// ping, idleness, and device again; output wakes it at once.
const WAIT: Duration = Duration::from_millis(250);
/// How long a session woken by events waits for more of the same burst.
const COALESCE: Duration = Duration::from_millis(5);
#[cfg(not(test))]
const PING: Duration = Duration::from_secs(20);
#[cfg(test)]
const PING: Duration = Duration::from_millis(500);
/// How long a peer may send nothing at all, not even a pong to the ping above.
pub(crate) const IDLE: Duration = Duration::from_secs(70);
#[cfg(not(test))]
const REVALIDATE: Duration = Duration::from_secs(5);
#[cfg(test)]
const REVALIDATE: Duration = Duration::from_millis(200);
/// Request calls running at once, across all connections; more wait their turn.
const MAX_CALLS: usize = 8;
/// Of those, changes: a few that take minutes, as starts of agents, hold up no read.
const MAX_CHANGES: usize = 5;
/// Calls waiting across all connections; past it a request is refused `busy`.
const MAX_WAITING: usize = 128;
/// Calls one connection may have waiting, so one device cannot starve others.
const MAX_WAITING_PER_CONNECTION: usize = 32;
/// Tool calls read from a transcript at once, across all connections: each
/// scans a file, so they never take a request slot.
const MAX_TOOL_READS: usize = 3;
/// Tool calls one connection may have being read, so expanding many old calls
/// in a burst cannot hold the disk; the rest are refused `busy`.
const MAX_TOOL_READS_PER_CONNECTION: usize = 2;
/// Narrations read at once, across all connections.
const MAX_NARRATIONS: usize = 2;
/// Bounds a single scheduler or hub call; the hub adapter itself stops at 15 seconds.
/// The longest the accept loop waits for a connection.
const ACCEPT_WAIT: Duration = Duration::from_secs(5);
/// The accept loop's pass: past [`ACCEPT_WAIT`].
const ACCEPT_WATCH: Duration = Duration::from_secs(60);
/// A connection's pass: past [`frame_time`] and a write's 10 s.
const CONNECTION_WATCH: Duration = Duration::from_secs(120);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long all that one frame of a device asks of the worker takes, on its
/// connection's own thread. `VENDETTA_TEST_APP_FRAME_MS` in a test.
fn frame_time() -> Duration {
    vendetta_protocol::deadline("APP_FRAME", CALL_TIMEOUT)
}
/// What starts or ends an agent, a manual run included: past what the worker
/// gives another worker or a sandbox for it, so none is told as unknown while it runs.
/// `VENDETTA_TEST_APP_RUN_MS` in a test.
fn run_time() -> Duration {
    vendetta_protocol::deadline("APP_RUN", Duration::from_secs(190))
}
/// Failed authentications tolerated per window before all attempts wait.
const FAILURES: usize = 10;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

pub(crate) struct Options {
    pub directory: PathBuf,
    pub control: PathBuf,
    /// Keep each chat's place in a team current from the worker's `teams`,
    /// and devices' project files from its `project_files`.
    pub teams: bool,
    /// `[plugins.app.voice] max_seconds`.
    pub voice_max_seconds: u32,
    /// `[plugins.app] settle_after`, in milliseconds; none is off.
    pub settle_after_ms: Option<i64>,
    /// `[plugins.app.voice]`'s calls, when it names a provider and a brain.
    pub voice_calls: Option<crate::voice::Calls>,
    /// `[plugins.app.narration.rewrite]`.
    pub rewrite: Option<crate::narration::RewriteSettings>,
    /// The owner has a Master: `[master.start]` is set.
    pub has_master: bool,
    /// How long a connection may send nothing, not even a pong: `IDLE`.
    pub idle: Duration,
    /// Follow the worker's people, shares, plugin pages, and harnesses: off
    /// for unit tests' stand-in workers, which record every call.
    pub watch_worker: bool,
    /// The coordinator's own app (`coordinator::own_app`).
    pub coordinator: bool,
    /// A person of the host: the groups are the ones the host keeps and they are in.
    pub person: bool,
}

/// The endpoint's state, once it runs, for the service's owner methods.
static SERVED: std::sync::OnceLock<Arc<Shared>> = std::sync::OnceLock::new();

/// The service's `starts`, `delete_start`, and `ended_chats`: the owner
/// lists the starting chats, failed ones too, deletes one as the app's Delete
/// does, and lists the exited ones, from the worker's side, without a device.
pub fn chats_call(method: &str, args: &Value) -> Result<Value> {
    let shared = SERVED
        .get()
        .context("The app's endpoint is not running yet")?;
    match method {
        vendetta_chat_router::service::STARTS => Ok(json!({"starts": shared.hub.lock().starts()})),
        vendetta_protocol::services::ENDED_CHATS => {
            Ok(json!({"chats": shared.hub.lock().ended_chats()}))
        }
        vendetta_protocol::services::APP_CHATS => {
            Ok(json!({"chats": shared.hub.lock().app_chats()?}))
        }
        vendetta_chat_router::service::DELETE_START => {
            let topic = args["topic"].as_str().context("delete_start needs topic")?;
            ensure!(
                starting::starting_chat(shared, topic),
                "{topic} is not a starting chat: delete a chat with an agent with `vendetta agent delete`"
            );
            starting::delete_starting(shared, topic)
        }
        other => bail!("No method {other}"),
    }
}

struct Shared {
    hub: Arc<Hub>,
    idle: Duration,
    /// The coordinator's own app, where every key names its computer.
    coordinator: bool,
    /// `Options::person`.
    person: bool,
    /// The voice that reads replies aloud, while the speech service offers
    /// one: this worker's, or, for a person without one, the admin's.
    narrator: Mutex<Option<Arc<crate::narration::Narrator>>>,
    /// When the computer running narration is off: e.g. `"Voice runs on NAME, which is off"`.
    narration_away: Mutex<Option<String>>,
    /// When the computer running transcription is off.
    transcription_away: Mutex<Option<String>>,
    /// `[plugins.app.narration.rewrite]`, for each narrator.
    rewrite: Option<crate::narration::RewriteSettings>,
    directory: PathBuf,
    store: Store,
    control: PathBuf,
    /// A plugin serves tasks, as `services` last said.
    tasks: AtomicBool,
    /// The web app's pages, which may use this endpoint.
    pages: crate::origin::Pages,
    /// The addresses whose pages were refused, and when each was last logged.
    refused_said: Mutex<std::collections::HashMap<String, Instant>>,
    /// What a browser gets at this endpoint's own address.
    door: crate::door::Door,
    connections: Connections,
    log: log::Log,
    /// The replies devices show as they are written.
    live_text: Mutex<live_text::Texts>,
    page_saves: fleet_pages::Saves,
    calls: Mutex<Calls>,
    narrations: AtomicUsize,
    /// Tool calls being read, by connection.
    tool_reads: handle::ToolReads,
    failures: Mutex<VecDeque<Instant>>,
    /// Every connection thread, app and media.
    active: AtomicUsize,
    /// WebSocket and page connections, up to `MAX_CONNECTIONS`.
    app_active: AtomicUsize,
    /// Media streams, up to `app_media::CONNECTIONS`.
    media_active: AtomicUsize,
    media_urls: Mutex<crate::app_media::Grants>,
    /// Owner videos uploading, by device.
    uploads: Mutex<crate::app_upload::Uploads>,
    /// The VAPID public key browsers subscribe with, while Web Push is on.
    web_push_key: Option<String>,
    /// APNs is set, so the server shows Live Activities.
    live_activities: bool,
    /// What each device's Live Activities report last said, so a device
    /// reporting the same at each connection is logged once.
    live_said: Mutex<std::collections::HashMap<String, String>>,
    /// This person is the admin, as the worker's `people` last said.
    admin: AtomicBool,
    /// An install has replaced the worker's binary, as its `worker_status`
    /// last said.
    worker_outdated: AtomicBool,
    /// Plugin UI: contributions, and the pages devices have open.
    ui: Mutex<ui::Ui>,
    /// Pages devices follow, for live state.
    page_state: page_state::Live,
    /// The router's bound chats as [`bindings`] last read them, with the
    /// [`state_stamp`] of the files they came from.
    bindings: Mutex<Option<(u64, Arc<projections::CachedBindings>)>>,
    /// Voice calls' hub.
    voice: std::sync::OnceLock<Arc<crate::voice::Hub>>,
    stop: Arc<AtomicBool>,
}

static CONNECTIONS: AtomicU64 = AtomicU64::new(1);

impl Shared {
    fn narrator(&self) -> Option<Arc<crate::narration::Narrator>> {
        self.narrator.lock().unwrap().clone()
    }

    fn narration_away(&self) -> Option<String> {
        self.narration_away.lock().unwrap().clone()
    }

    fn transcription_away(&self) -> Option<String> {
        self.transcription_away.lock().unwrap().clone()
    }

    fn features(&self) -> wire::Features {
        let narration = self.narrator().is_some();
        let transcription = self
            .hub
            .transcription
            .load(std::sync::atomic::Ordering::Relaxed);
        wire::Features {
            personal_hub: self.tasks.load(Ordering::Relaxed),
            narration,
            narration_away: (!narration).then(|| self.narration_away()).flatten(),
            narration_rewrite: self.narrator().is_some_and(|narrator| narrator.rewrites()),
            transcription,
            transcription_away: (!transcription)
                .then(|| self.transcription_away())
                .flatten(),
            voice_max_seconds: self
                .hub
                .voice_max_seconds
                .load(std::sync::atomic::Ordering::Relaxed),
            web_push_key: self.web_push_key.clone(),
            live_activities: self.live_activities,
            admin: self.admin.load(Ordering::Acquire),
            voice_conversation: voice_configured(self) && self.admin.load(Ordering::Acquire),
            worker_outdated: self.admin.load(Ordering::Acquire)
                && self.worker_outdated.load(Ordering::Relaxed),
            // Each connection's session says so for its own.
            deflate_stream: false,
            send_age: true,
            live_text: true,
            restart_headless: true,
            restart_login: true,
            // Who makes groups: a person is only in those of the host.
            groups: !self.person && self.hub.groups.load(Ordering::Relaxed),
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
        "plugins.app.listen must be a loopback address; publish it privately with a proxy"
    );
    let listener = TcpListener::bind(settings.listen).context("Bind the app endpoint")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    if let Some(apns) = &settings.apns {
        let signer = crate::apns::signer(apns, stop.clone())?;
        let sender = crate::apns::start(
            apns.clone(),
            crate::app_devices::store_for(&options.directory),
            signer.clone(),
            stop.clone(),
        )?;
        hub.lock().push.push(sender);
        crate::live_activity::start(
            apns.clone(),
            crate::app_devices::store_for(&options.directory),
            signer,
            hub.clone(),
            stop.clone(),
        )?;
    }
    let web_push_key = if settings.web_push.enabled {
        let vapid = Arc::new(crate::web_push::Vapid::load_or_create(&options.directory)?);
        let key = vapid.public_key();
        // Subscriptions from before they named their key were made with this one.
        let _ = crate::app_devices::store_for(&options.directory).update(|devices| {
            for device in &mut devices.devices {
                if let Some(subscription) = &mut device.web_push
                    && subscription.key.is_none()
                {
                    subscription.key = Some(key.clone());
                }
            }
            Ok(())
        });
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
    {
        let mut state = hub.lock();
        state.has_master = options.has_master;
        if !options.coordinator {
            state.show_own_alone(saved_chats(&options.directory));
        }
        state.set_settle_after(options.settle_after_ms);
    }
    hub.voice_max_seconds.store(
        options.voice_max_seconds,
        std::sync::atomic::Ordering::Relaxed,
    );
    let shared = Arc::new(Shared {
        hub,
        idle: options.idle,
        coordinator: options.coordinator,
        person: options.person,
        narrator: Mutex::new(narrator),
        narration_away: Mutex::new(None),
        transcription_away: Mutex::new(None),
        rewrite: options.rewrite.clone(),
        directory: options.directory.clone(),
        store: crate::app_devices::store_for(&options.directory),
        control: options.control.clone(),
        tasks: AtomicBool::new(tasks_served(&options.control)),
        pages: crate::origin::Pages::new(settings.web_address.as_deref()),
        refused_said: Mutex::default(),
        door: crate::door::Door::new(&settings.public_url, settings.web_address.as_deref()),
        connections: Connections::new(options.control.clone()),
        log: log::Log::default(),
        page_saves: fleet_pages::Saves::default(),
        calls: Mutex::new(Calls::default()),
        narrations: AtomicUsize::new(0),
        tool_reads: handle::ToolReads::default(),
        failures: Mutex::new(VecDeque::new()),
        active: AtomicUsize::new(0),
        app_active: AtomicUsize::new(0),
        media_active: AtomicUsize::new(0),
        media_urls: Mutex::new(Default::default()),
        uploads: Mutex::new(crate::app_upload::Uploads::open(
            options.directory.join("uploads"),
        )?),
        web_push_key,
        live_activities: settings.apns.is_some(),
        live_said: Mutex::default(),
        admin: AtomicBool::new(false),
        worker_outdated: AtomicBool::new(false),
        ui: Mutex::new(ui::Ui::default()),
        page_state: page_state::Live::default(),
        live_text: Mutex::default(),
        bindings: Mutex::new(None),
        voice: std::sync::OnceLock::new(),
        stop,
    });
    // The service's `starts` and `delete_start` act on this endpoint's chats.
    let _ = SERVED.set(shared.clone());
    start_hub(&shared, options.voice_calls.clone())?;
    starting::resume(&shared);
    if options.watch_worker {
        people::watch(shared.clone())?;
        ui::watch(shared.clone())?;
        watch_harnesses(shared.clone())?;
        live_log::watch(shared.clone())?;
        groups::watch(shared.clone())?;
    }
    #[cfg(not(test))]
    coordinator::watch_coordinator(shared.clone())?;
    watch_voice(shared.clone())?;
    watch_tasks(shared.clone())?;
    page_state::start(shared.clone())?;
    watch_command_mode(shared.clone())?;
    if options.teams {
        watch_teams(shared.clone())?;
        watch_states(shared.clone())?;
        watch_git(shared.clone())?;
        watch_known_projects(shared.clone())?;
        watch_project_files(shared.clone())?;
    }
    serve(listener, shared)?;
    Ok(address)
}

impl Shared {
    fn uploads(&self) -> std::sync::MutexGuard<'_, crate::app_upload::Uploads> {
        self.uploads
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

mod agents;
mod connections;
pub(crate) mod coordinator;
mod fleet_pages;
mod groups;
mod handle;
mod harnesses;
mod host_groups;
mod live_log;
mod live_text;
mod log;
mod notes;
mod page_state;
mod people;
mod projections;
pub(crate) use projections::saved_chats;
mod put_away;
mod schedule;
mod serve;
mod session;
mod starting;
#[cfg(test)]
mod tests;
mod ui;
mod unsaved;
pub(crate) use unsaved::Unlogged;
mod voice;
mod watchers;
