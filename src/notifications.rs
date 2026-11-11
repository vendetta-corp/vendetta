use crate::{
    config::Config,
    control_server::{Server, Supervision},
    history::{self, Activity, Entry},
    plugins::Supervisor,
    relay::{self, Relay},
};
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::Provider;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::{Ipv4Addr, Ipv6Addr},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_secs(1);
const EXPIRY: Duration = Duration::from_secs(60);
/// How long an observed transition waits for a hook alert to supersede it.
const HOLD: Duration = Duration::from_secs(3);
/// How long a due alert waits for a plugin that shows agents' replies to
/// show what it announces, so a push never arrives before its message.
const SHOWN_WAIT: Duration = Duration::from_secs(12);
/// How often held alerts check whether their chat was shown.
const SHOWN_POLL: Duration = Duration::from_millis(100);
/// One alert per conversation within this window, whichever source saw it first.
const REPEAT: Duration = Duration::from_secs(20);
const QUEUE_LIMIT: usize = 32;
const MAX_FILES: usize = 4096;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ENTRY_BYTES: usize = 16 * 1024;
const MAX_SEEN: usize = 16_384;
const MAX_STATE_BYTES: u64 = 4096;
// State files must never follow a symlink supplied by another process.
const NOFOLLOW: i32 = libc::O_NOFOLLOW;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub desktop: bool,
    /// Offer each alert to the HUD's notifications section; kept in memory
    /// only, for any HUD that shows them.
    pub hud: bool,
    pub label: String,
    pub include_title: bool,
    /// Finished-turn alerts show the start of the agent's final reply.
    pub include_reply: bool,
    pub ntfy: Option<Ntfy>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            desktop: false,
            hud: true,
            label: String::new(),
            include_title: false,
            include_reply: false,
            ntfy: None,
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ntfy {
    pub url: String,
    #[serde(default)]
    pub token_env: Option<String>,
    /// Tapping an alert opens its chat in the Muxscope app.
    #[serde(default)]
    pub app_links: bool,
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Start one detached notification and messaging worker for this state directory.
    Start,
    /// Request a clean stop, without signalling a PID.
    Stop,
    /// Show whether the notification worker holds its process lock.
    Status,
    /// Run in the foreground (for a service manager).
    Run {
        #[arg(long, hide = true)]
        startup_id: Option<String>,
    },
    /// Send an explicit desktop/ntfy test; fail if any notification backend fails.
    Test,
    /// Inspect or retire exact messaging fences offline (`list`, or `retire
    /// --checkpoint C --revision R --operation O --without-replay`); runs
    /// `muxscope-messaging recovery`.
    #[command(disable_help_flag = true)]
    Recovery {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        arguments: Vec<String>,
    },
}

fn visible(character: char) -> bool {
    !character.is_control()
        && !matches!(character, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

pub fn validate(settings: &Settings) -> Result<()> {
    ensure!(
        (settings.label.is_empty() || !settings.label.trim().is_empty())
            && settings.label.chars().count() <= 64
            && settings.label.chars().all(visible),
        "notifications.label must be empty or contain at most 64 visible characters, without control characters"
    );
    if let Some(ntfy) = &settings.ntfy {
        validate_url(
            &ntfy.url,
            std::env::var_os("MUXSCOPE_NOTIFY_ALLOW_LOCAL_HTTP").is_some_and(|value| value == "1"),
        )?;
        if let Some(name) = &ntfy.token_env {
            ensure!(
                !name.is_empty()
                    && name.len() <= 128
                    && name.bytes().enumerate().all(|(index, byte)| byte == b'_'
                        || byte.is_ascii_alphabetic()
                        || (index > 0 && byte.is_ascii_digit())),
                "notifications.ntfy.token_env must be an environment variable name, not a token"
            );
            if let Ok(value) = std::env::var(name) {
                validate_token(&value)?;
            }
        }
    }
    Ok(())
}

fn validate_url(url: &str, local_test: bool) -> Result<()> {
    let endpoint_error = "notifications.ntfy.url must be a full HTTPS topic URL (https://host/topic), without credentials, query, fragment, or encoded characters";
    ensure!(url.len() <= 1024 && url.is_ascii(), "{endpoint_error}");
    let (scheme, rest) = url.split_once("://").context(endpoint_error)?;
    let (authority, path) = rest.split_once('/').context(endpoint_error)?;
    ensure!(
        !path.is_empty()
            && path.split('/').all(|part| !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte))),
        "{endpoint_error}"
    );
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, suffix) = rest.split_once(']').context(endpoint_error)?;
        ensure!(host.parse::<Ipv6Addr>().is_ok(), "{endpoint_error}");
        let port = if suffix.is_empty() {
            None
        } else {
            Some(suffix.strip_prefix(':').context(endpoint_error)?)
        };
        (host, port)
    } else {
        let (host, port) = authority
            .split_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)));
        ensure!(
            !host.is_empty()
                && host.len() <= 253
                && host.split('.').all(|part| !part.is_empty()
                    && part.len() <= 63
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')),
            "{endpoint_error}"
        );
        if host
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            ensure!(host.parse::<Ipv4Addr>().is_ok(), "{endpoint_error}");
        }
        (host, port)
    };
    ensure!(
        port.is_none_or(|port| !port.is_empty()
            && port.bytes().all(|byte| byte.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|port| port > 0)),
        "{endpoint_error}"
    );
    ensure!(
        scheme == "https"
            || (scheme == "http"
                && local_test
                && matches!(host, "localhost" | "127.0.0.1" | "::1")),
        "notifications.ntfy.url requires HTTPS; isolated loopback HTTP tests require MUXSCOPE_NOTIFY_ALLOW_LOCAL_HTTP=1"
    );
    Ok(())
}

fn validate_token(token: &str) -> Result<()> {
    ensure!(
        !token.is_empty()
            && token.len() <= 1024
            && token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte)),
        "notifications.ntfy.token_env must resolve to a nonempty bearer token of at most 1024 ASCII token characters (no whitespace or controls)"
    );
    Ok(())
}

pub fn command(config: Option<PathBuf>, command: Command) -> Result<()> {
    let paths = Paths::new()?;
    match command {
        Command::Stop => stop(&paths),
        Command::Status => status(&paths),
        Command::Recovery { arguments } => recovery(&arguments),
        Command::Start => {
            let settings = Config::load(config.clone())?;
            ensure_worker_enabled(&settings)?;
            start(&paths, config)
        }
        Command::Run { startup_id } => {
            muxscope_protocol::exit_on_panic();
            let settings = Config::load(config.clone())?;
            ensure_worker_enabled(&settings)?;
            run(&paths, settings, crate::config::path(config)?, startup_id)
        }
        Command::Test => {
            let settings = Config::load(config)?.notifications;
            ensure_enabled(&settings)?;
            if settings.desktop || settings.ntfy.is_some() {
                Dispatcher::new(&settings)?.test(Message {
                    title: "Muxscope · Test notification".into(),
                    body: "Notification delivery is working.".into(),
                    chat: None,
                })?;
            }
            // The HUD's alerts come from the running worker.
            if settings.hud {
                muxscope_protocol::Client::connect(
                    &muxscope_protocol::socket_path()?,
                    "notify-test",
                )
                .context("HUD alerts come from the worker; start it with `muxscope notify start`")?
                .call("test_notification", serde_json::json!({}))?;
            }
            println!("Notification test delivered through all configured backends");
            Ok(())
        }
    }
}

/// Replace this process with the messaging plugin's own offline recovery command.
fn recovery(arguments: &[String]) -> Result<()> {
    let plugin = crate::plugins::sibling("muxscope-messaging")?;
    let error = Process::new(&plugin).arg("recovery").args(arguments).exec();
    Err(error).with_context(|| format!("Run {}", plugin.display()))
}

fn ensure_enabled(settings: &Settings) -> Result<()> {
    validate(settings)?;
    ensure!(
        settings.hud || settings.desktop || settings.ntfy.is_some(),
        "No notification backend enabled; configure notifications.hud, notifications.desktop, \
         or notifications.ntfy"
    );
    Ok(())
}

/// The worker serves the chooser and plugins even with no alert backend.
fn ensure_worker_enabled(config: &Config) -> Result<()> {
    validate(&config.notifications)
}

struct Paths {
    dir: PathBuf,
}

impl Paths {
    fn new() -> Result<Self> {
        Self::at(muxscope_protocol::notifications_directory())
    }

    fn at(dir: PathBuf) -> Result<Self> {
        muxscope_protocol::private_state_directory(&dir)?;
        Ok(Self { dir })
    }

    fn open(&self, name: &str, create: bool) -> Result<File> {
        muxscope_protocol::open_state_file(&self.dir, name, create)
    }

    fn lock(&self, name: &str) -> Result<Option<File>> {
        muxscope_protocol::lock_state_file(&self.dir, name)
    }

    fn launch_lock(&self) -> Result<File> {
        muxscope_protocol::launch_lock(&self.dir)
    }

    /// The worker lock, or None while a worker holds it. `status` probes it
    /// by taking it for an instant, so only a lock held throughout a short
    /// wait means a running worker.
    fn worker_lock(&self) -> Result<Option<File>> {
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            if let Some(lock) = self.lock("worker.lock")? {
                return Ok(Some(lock));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn save(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let raw = serde_json::to_vec(value)?;
        ensure!(
            raw.len() <= MAX_STATE_BYTES as usize,
            "Notification state exceeds size limit"
        );
        let temporary = self.dir.join(format!(".{}.tmp", nonce()?));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)?;
            file.write_all(&raw)?;
            fs::rename(&temporary, self.dir.join(name))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }

    fn load<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let file = match self.open(name, false) {
            Ok(file) => file,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        ensure!(
            file.metadata()?.len() <= MAX_STATE_BYTES,
            "Notification state exceeds size limit"
        );
        let mut raw = Vec::new();
        file.take(MAX_STATE_BYTES + 1).read_to_end(&mut raw)?;
        ensure!(
            raw.len() <= MAX_STATE_BYTES as usize,
            "Notification state exceeds size limit"
        );
        Ok(Some(
            serde_json::from_slice(&raw).context("Read notification worker state")?,
        ))
    }
}

fn nonce() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[derive(Serialize, Deserialize)]
struct WorkerState {
    id: String,
    pid: u32,
    started_ms: i64,
    ready: bool,
    desktop: bool,
    ntfy: bool,
    #[serde(default)]
    plugins: BTreeMap<String, String>,
}

struct WorkerGuard<'a> {
    paths: &'a Paths,
    id: String,
    _lock: File,
}

impl Drop for WorkerGuard<'_> {
    fn drop(&mut self) {
        if self
            .paths
            .load::<WorkerState>("status.json")
            .ok()
            .flatten()
            .is_some_and(|state| state.id == self.id)
        {
            let _ = fs::remove_file(self.paths.dir.join("status.json"));
        }
        if self
            .paths
            .load::<String>("stop.json")
            .ok()
            .flatten()
            .is_some_and(|id| id == self.id)
        {
            let _ = fs::remove_file(self.paths.dir.join("stop.json"));
        }
    }
}

fn start(paths: &Paths, config: Option<PathBuf>) -> Result<()> {
    let _launch = paths.launch_lock()?;
    if paths.worker_lock()?.is_none() {
        println!(
            "Notification worker is already running; stop it before changing its configuration"
        );
        return Ok(());
    }
    let id = nonce()?;
    let log = paths.open("worker.log", true)?;
    log.set_len(0)?;
    let mut process = Process::new(std::env::current_exe()?);
    if let Some(config) = config {
        process.arg("--config").arg(config);
    }
    let mut child = process
        .args(["notify", "run", "--startup-id", &id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .process_group(0)
        .spawn()
        .context("Start notification worker")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if child.try_wait()?.is_some() {
            bail!(
                "Notification worker failed to start; inspect {}",
                paths.dir.join("worker.log").display()
            );
        }
        if paths
            .load::<WorkerState>("status.json")
            .ok()
            .flatten()
            .is_some_and(|state| state.id == id && state.pid == child.id() && state.ready)
        {
            println!("Notification worker started (PID {})", child.id());
            return Ok(());
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "Notification worker did not become ready within 10 seconds; inspect {}",
                paths.dir.join("worker.log").display()
            );
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn stop(paths: &Paths) -> Result<()> {
    let _launch = paths.launch_lock()?;
    if paths.lock("worker.lock")?.is_some() {
        println!("Notification worker is stopped");
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let state = loop {
        if let Some(state) = paths.load::<WorkerState>("status.json")? {
            break state;
        }
        ensure!(
            Instant::now() < deadline,
            "Worker holds its lock but has no readable state; no PID was signalled"
        );
        thread::sleep(Duration::from_millis(50));
    };
    paths.save("stop.json", &state.id)?;
    let deadline = if state.plugins.is_empty() {
        deadline
    } else {
        Instant::now() + Duration::from_secs(25)
    };
    loop {
        if paths.lock("worker.lock")?.is_some() {
            println!("Notification worker stopped");
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "Notification worker did not stop before its shutdown deadline; no PID was signalled"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn status(paths: &Paths) -> Result<()> {
    if paths.lock("worker.lock")?.is_some() {
        println!("Notification worker is stopped");
    } else if let Some(state) = paths.load::<WorkerState>("status.json")? {
        println!(
            "Notification worker {} (PID {}; desktop: {}; ntfy: {}; plugins: {})",
            if state.ready { "running" } else { "starting" },
            state.pid,
            state.desktop,
            state.ntfy,
            if state.plugins.is_empty() {
                "off".to_owned()
            } else {
                state
                    .plugins
                    .iter()
                    .map(|(name, health)| format!("{name}={health}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        if state.plugins.values().any(|health| health == "unavailable") {
            println!(
                "A plugin that stays unavailable logs why: see {}, or under a service \
                 manager its journal",
                paths.dir.join("worker.log").display()
            );
        }
    } else {
        println!("Notification worker starting (process lock held)");
    }
    Ok(())
}

fn run(
    paths: &Paths,
    config: Config,
    config_path: Option<PathBuf>,
    startup_id: Option<String>,
) -> Result<()> {
    let settings = config.notifications.clone();
    // Detached startup already holds this gate in its parent. Foreground startup
    // takes it itself, so start/stop cannot observe stale state during initialization.
    let mut launch = if startup_id.is_none() {
        Some(paths.launch_lock()?)
    } else {
        None
    };
    let lock = paths
        .worker_lock()?
        .context("Notification worker is already running")?;
    let id = startup_id.map_or_else(nonce, Ok)?;
    ensure!(
        id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid notification startup identifier"
    );
    let guard = WorkerGuard {
        paths,
        id: id.clone(),
        _lock: lock,
    };
    let mut state = WorkerState {
        id,
        pid: std::process::id(),
        started_ms: chrono::Utc::now().timestamp_millis(),
        ready: false,
        desktop: settings.desktop,
        ntfy: settings.ntfy.is_some(),
        plugins: BTreeMap::new(),
    };
    paths.save("status.json", &state)?;
    let dispatcher = Dispatcher::new(&settings)?;
    let supervision = Supervision::default();
    let plugins_enabled = crate::plugins::enabled_plugins(&config).next().is_some();
    let control = match Server::start(config.tmux_socket(), supervision.clone()) {
        Ok(server) => {
            server.offer_actions(crate::shortcut::actions(config_path.as_deref())?);
            if crate::personal_hub::configured(&config) {
                server.watch_tasks(config.personal_hub.vault.clone());
            }
            // Project machines: linked here, listed and reached through this socket.
            if std::env::var_os(crate::machines::INSIDE_ENV).is_none() {
                crate::machines::link::start(config_path.clone(), server.publisher());
                // People on this computer: links to their workers, and theirs to this one.
                crate::peers::start(server.peer_context(config.tmux_socket()));
                // Jobs the apps start: instances and container projects.
                crate::admin::start(server.publisher());
                // What the admin shares: each person's counts and own names.
                if crate::admin::is_admin() {
                    crate::shared_reload::start_admin(server.publisher());
                }
            }
            // This user's sessions kept in step with what the admin shares.
            crate::shared_reload::start(server.publisher());
            if let Some(transcription) = &config.transcription {
                server.serve_transcription(
                    muxscope_transcription::create(transcription)?,
                    transcription.provider(),
                );
                // People who take voice from the admin use it too.
                crate::voice_share::offer_transcription(
                    muxscope_transcription::create(transcription)?.into(),
                );
            }
            crate::voice_share::offer_narration(config.plugins.get("messaging"));
            crate::capabilities::configure(&config);
            Some(server)
        }
        Err(error) if plugins_enabled => {
            return Err(error.context("Start the control socket that plugins need"));
        }
        Err(error) => {
            eprintln!("Control socket unavailable: {error:#}");
            None
        }
    };
    let supervisor = match control.as_ref().filter(|_| plugins_enabled) {
        Some(server) => Some(Supervisor::start(
            &config,
            server.path(),
            config_path.as_deref(),
            &supervision,
        )?),
        None => None,
    };
    let mut scanner = Scanner::new(state.started_ms);
    let mut transitions = Transitions::default();
    let mut machine_budget = MachineBudget::default();
    let mut awaiting = Awaiting::default();
    let listings = control.as_ref().map(Server::watch_agents);
    // A muted member's alerts go to its manager, through the control socket.
    let relay = match &control {
        Some(_) => Some(Relay::start(config.tmux_socket())?),
        None => None,
    };
    // The owner's `[auto_delete]`, reread each pass: a pass deletes nothing while it is off.
    crate::auto_delete::start(config.tmux_socket())?;
    // Project files' declared agents and schedules, kept running and in step.
    if let Some(server) = &control {
        crate::project_reconcile::start(
            config.tmux_socket(),
            server.agent_watcher(),
            server.owner_alert(),
        )?;
    }
    let directory = history::directory();
    let heartbeat =
        muxscope_protocol::Heartbeat::new("Notification worker", Duration::from_secs(120));
    loop {
        heartbeat.beat();
        if paths
            .load::<String>("stop.json")?
            .is_some_and(|id| id == guard.id)
        {
            break;
        }
        let router = Router {
            settings: &settings,
            master: &config.master.project,
            control: control.as_ref(),
            relay: relay.as_ref(),
        };
        scanner.scan(
            &directory,
            chrono::Utc::now().timestamp_millis(),
            |entry, remaining| {
                let Some(activity) = entry.activity else {
                    return;
                };
                let key = muxscope_protocol::conversation_key(
                    &entry.boot,
                    &entry.provider,
                    entry.pid,
                    &entry.process_start,
                    &entry.session_id,
                );
                let happened = Happened {
                    process: muxscope_protocol::process_key(
                        &entry.boot,
                        &entry.provider,
                        entry.pid,
                        &entry.process_start,
                    ),
                    key: key.clone(),
                    provider: &entry.provider,
                    activity,
                    title: &entry.title,
                    project: &entry.project,
                    pane: &entry.pane,
                    session: &entry.session_id,
                    session_file: (!entry.session_file.is_empty())
                        .then(|| Path::new(&entry.session_file)),
                    detail: &entry.detail,
                    updated_ms: entry.updated_ms,
                    expiry: remaining,
                };
                if router.route(happened, &mut awaiting) {
                    transitions.alerted(Some(chat_link(&key)), Instant::now());
                }
            },
        )?;
        for listing in listings.iter().flat_map(Receiver::try_iter) {
            transitions.observe(&listing, Instant::now());
        }
        let due = transitions.due(Instant::now());
        for alert in due.iter().chain(&transitions.exits()) {
            if !machine_budget.allow(&alert.process, Instant::now()) {
                eprintln!("A machine's alerts exceed their budget; one was dropped");
                continue;
            }
            router.route(
                Happened {
                    process: alert.process.clone(),
                    key: alert.key.clone(),
                    provider: &alert.provider,
                    activity: alert.activity,
                    title: &alert.title,
                    project: &alert.project,
                    pane: &alert.pane,
                    session: &alert.session,
                    session_file: None,
                    detail: &alert.detail,
                    updated_ms: alert.updated_ms,
                    expiry: EXPIRY,
                },
                &mut awaiting,
            );
        }
        for alert in relay.iter().flat_map(Relay::returned) {
            router.alert_owner(alert, &mut awaiting);
        }
        let shown = |key: &str, updated_ms| {
            control
                .as_ref()
                .and_then(|control| control.shown(key, updated_ms))
        };
        for (message, deadline) in awaiting.released(Instant::now(), shown) {
            dispatcher.enqueue(message, deadline, None);
        }
        let plugins = supervisor
            .as_ref()
            .map(Supervisor::states)
            .unwrap_or_default();
        if !state.ready || state.plugins != plugins {
            state.plugins = plugins;
            state.ready = true;
            paths.save("status.json", &state)?;
            drop(launch.take());
        }
        thread::sleep(if awaiting.held.is_empty() {
            POLL
        } else {
            SHOWN_POLL
        });
    }
    drop(dispatcher);
    drop(supervisor);
    drop(control);
    drop(guard);
    Ok(())
}

#[derive(Hash, PartialEq, Eq)]
struct Identity {
    boot: String,
    provider: String,
    pid: u32,
    process_start: String,
    session_id: String,
    updated_ms: i64,
    activity: u8,
}

#[derive(PartialEq, Eq)]
struct Fingerprint {
    device: u64,
    inode: u64,
    length: u64,
    seconds: i64,
    nanos: i64,
}

impl Fingerprint {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            length: meta.len(),
            seconds: meta.mtime(),
            nanos: meta.mtime_nsec(),
        }
    }
}

struct Scanner {
    baseline: i64,
    files: HashMap<PathBuf, (Fingerprint, u64)>,
    generation: u64,
    seen: HashMap<Identity, i64>,
}

impl Scanner {
    fn new(baseline: i64) -> Self {
        Self {
            baseline,
            files: HashMap::new(),
            generation: 0,
            seen: HashMap::new(),
        }
    }

    fn accept(&mut self, entry: &Entry, now: i64) -> Option<Duration> {
        let activity = entry.activity?;
        // A hook can be written after this poll captured `now`. Give that race one
        // poll of clock grace rather than caching the file and losing its event.
        let age = now.saturating_sub(entry.updated_ms);
        if !activity.attention()
            || entry.updated_ms <= self.baseline
            || age < -(POLL.as_millis() as i64)
            || age >= EXPIRY.as_millis() as i64
        {
            return None;
        }
        if !Provider::parse(&entry.provider)
            .is_some_and(|provider| crate::providers::LAUNCHABLE.contains(&provider))
        {
            return None;
        }
        let bytes = [
            &entry.boot,
            &entry.server,
            &entry.provider,
            &entry.process_start,
            &entry.session_id,
            &entry.title,
            &entry.detail,
            &entry.cwd,
            &entry.session_file,
            &entry.project,
            &entry.tab,
            &entry.pane,
            &entry.tmux_session,
        ]
        .iter()
        .map(|value| value.len())
        .sum::<usize>();
        if bytes > MAX_ENTRY_BYTES || self.seen.len() >= MAX_SEEN {
            return None;
        }
        let identity = Identity {
            boot: entry.boot.clone(),
            provider: entry.provider.clone(),
            pid: entry.pid,
            process_start: entry.process_start.clone(),
            session_id: entry.session_id.clone(),
            updated_ms: entry.updated_ms,
            activity: activity as u8,
        };
        if self.seen.contains_key(&identity) {
            return None;
        }
        self.seen.insert(identity, entry.updated_ms);
        Some(EXPIRY - Duration::from_millis(age.max(0) as u64))
    }

    fn scan(
        &mut self,
        directory: &Path,
        now: i64,
        mut receive: impl FnMut(Entry, Duration),
    ) -> Result<()> {
        self.seen
            .retain(|_, updated| now.saturating_sub(*updated) < EXPIRY.as_millis() as i64);
        self.generation = self.generation.wrapping_add(1);
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.files.clear();
                return Ok(());
            }
            Err(_) => bail!(
                "Cannot read hook journals for notifications; check state directory permissions"
            ),
        };
        let mut count = 0;
        for file in entries.flatten() {
            let name = file.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !name.starts_with("hook-") || !name.ends_with(".json") {
                continue;
            }
            count += 1;
            if count > MAX_FILES {
                break;
            }
            let path = file.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let fingerprint = Fingerprint::of(&meta);
            if let Some((previous, generation)) = self.files.get_mut(&path) {
                *generation = self.generation;
                if *previous == fingerprint {
                    continue;
                }
            }
            self.files
                .insert(path.clone(), (fingerprint, self.generation));
            if meta.len() > MAX_FILE_BYTES {
                continue;
            }
            let Ok(file) = OpenOptions::new()
                .read(true)
                .custom_flags(NOFOLLOW)
                .open(path)
            else {
                continue;
            };
            if !file
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_FILE_BYTES)
            {
                continue;
            }
            let mut raw = Vec::with_capacity(meta.len() as usize);
            if file.take(MAX_FILE_BYTES + 1).read_to_end(&mut raw).is_err()
                || raw.len() > MAX_FILE_BYTES as usize
            {
                continue;
            }
            let Ok(entries) = serde_json::from_slice::<Vec<Entry>>(&raw) else {
                continue;
            };
            if entries.len() > 256 {
                continue;
            }
            for entry in entries {
                if let Some(remaining) = self.accept(&entry, now) {
                    receive(entry, remaining);
                }
            }
        }
        self.files
            .retain(|_, (_, generation)| *generation == self.generation);
        Ok(())
    }
}

/// Alerts from observed agent state, for providers whose turns record no hook
/// activity (Claude Code, Codex). A hook alert for the same conversation wins.
#[derive(Default)]
struct Transitions {
    /// The previous listing's state and pending question, by process.
    states: Option<HashMap<String, (String, bool)>>,
    /// The previous listing's agents, as an exit reports them, by process.
    listed: HashMap<String, Observed>,
    /// Agents whose process ended since the last call to `exits`.
    exited: Vec<Observed>,
    pending: Vec<(Instant, Observed)>,
    /// The latest alert by app link hash.
    recent: HashMap<String, Instant>,
}

#[derive(Clone)]
struct Observed {
    process: String,
    provider: String,
    session: String,
    project: String,
    activity: Activity,
    title: String,
    key: String,
    /// What it asks or reports, as the listing says.
    detail: String,
    /// The tmux pane it shows in; empty outside tmux.
    pane: String,
    /// The listing's time, which the app reports once it shows it.
    updated_ms: i64,
    /// A manager's turn a team update started, which alerts nobody.
    quiet: bool,
}

/// Due alerts held until a plugin that shows agents' replies, the app, shows
/// their chat as listed when they fired, or [`SHOWN_WAIT`] passes.
#[derive(Default)]
struct Awaiting {
    held: Vec<Held>,
}

struct Held {
    until: Instant,
    key: String,
    updated_ms: i64,
    message: Arc<Message>,
    deadline: Instant,
}

impl Awaiting {
    fn hold(
        &mut self,
        key: String,
        updated_ms: i64,
        message: Arc<Message>,
        deadline: Instant,
        now: Instant,
    ) {
        self.held.push(Held {
            until: now + SHOWN_WAIT,
            key,
            updated_ms,
            message,
            deadline,
        });
    }

    /// The alerts to send now, with their deadlines: shown, out of time, or
    /// with no plugin to wait for (`shown` answers none).
    fn released(
        &mut self,
        now: Instant,
        shown: impl Fn(&str, i64) -> Option<bool>,
    ) -> Vec<(Arc<Message>, Instant)> {
        let mut released = Vec::new();
        self.held.retain(|held| {
            let ready = now >= held.until || shown(&held.key, held.updated_ms) != Some(false);
            if ready {
                released.push((held.message.clone(), held.deadline));
            }
            !ready
        });
        released
    }
}

impl Transitions {
    fn observe(&mut self, listing: &[serde_json::Value], now: Instant) {
        let mut states = HashMap::new();
        let mut listed = HashMap::new();
        for agent in listing {
            let (Some(process), Some(provider), Some(key)) = (
                agent["process_key"].as_str(),
                agent["provider"].as_str(),
                agent["conversation_key"].as_str(),
            ) else {
                continue;
            };
            if !Provider::parse(provider)
                .is_some_and(|provider| crate::providers::LAUNCHABLE.contains(&provider))
            {
                continue;
            }
            let state = agent["state"].as_str().unwrap_or("").to_owned();
            let question = agent["question_pending"].as_bool().unwrap_or(false);
            let previous = self.states.as_ref().and_then(|states| states.get(process));
            if let Some((was, asked)) = previous {
                let detail = agent["detail"].as_str().unwrap_or("");
                let activity = match state.as_str() {
                    "approval" if was != "approval" => Some(Activity::Approval),
                    "input" if question && !(was == "input" && *asked) => Some(Activity::Input),
                    "idle" | "input" if was == "running" && detail != "Interrupted" => {
                        Some(if detail.starts_with("Agent error") {
                            Activity::Error
                        } else {
                            Activity::Completed
                        })
                    }
                    _ => None,
                };
                if let Some(activity) = activity {
                    self.pending.push((
                        now + HOLD,
                        Observed {
                            process: process.to_owned(),
                            provider: provider.to_owned(),
                            session: agent["session_id"].as_str().unwrap_or("").to_owned(),
                            project: agent["project"].as_str().unwrap_or("").to_owned(),
                            activity,
                            title: agent["title"].as_str().unwrap_or("").to_owned(),
                            key: key.to_owned(),
                            detail: agent["detail"].as_str().unwrap_or("").to_owned(),
                            pane: agent["pane"].as_str().unwrap_or("").to_owned(),
                            updated_ms: agent["updated_ms"].as_i64().unwrap_or(0),
                            quiet: agent["quiet"] == true,
                        },
                    ));
                }
            }
            states.insert(process.to_owned(), (state, question));
            listed.insert(
                process.to_owned(),
                Observed {
                    process: process.to_owned(),
                    provider: provider.to_owned(),
                    session: agent["session_id"].as_str().unwrap_or("").to_owned(),
                    project: agent["project"].as_str().unwrap_or("").to_owned(),
                    activity: Activity::Stopped,
                    title: agent["title"].as_str().unwrap_or("").to_owned(),
                    key: key.to_owned(),
                    detail: String::new(),
                    pane: agent["pane"].as_str().unwrap_or("").to_owned(),
                    updated_ms: 0,
                    quiet: false,
                },
            );
        }
        // An agent no longer listed exited only once its process is gone.
        let now_ms = chrono::Utc::now().timestamp_millis();
        for (process, mut agent) in std::mem::replace(&mut self.listed, listed) {
            if !states.contains_key(&process) && process_gone(&process) {
                agent.updated_ms = now_ms;
                self.exited.push(agent);
            }
        }
        // The first listing is a baseline: a restart never replays old turns.
        self.states = Some(states);
    }

    /// The agents that exited since the last call.
    fn exits(&mut self) -> Vec<Observed> {
        std::mem::take(&mut self.exited)
    }

    fn alerted(&mut self, chat: Option<String>, now: Instant) {
        if let Some(chat) = chat {
            self.recent.insert(chat, now);
        }
    }

    fn due(&mut self, now: Instant) -> Vec<Observed> {
        self.recent
            .retain(|_, at| now.saturating_duration_since(*at) < REPEAT);
        let (due, held): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(at, _)| *at <= now);
        self.pending = held;
        let mut alerts = Vec::new();
        for (_, observed) in due {
            // A quiet turn's end is no alert, nor does it hold back the next.
            if observed.quiet && observed.activity == Activity::Completed {
                continue;
            }
            let chat = chat_link(&observed.key);
            // A turn that resumed or ended within the hold was a flicker, not an alert.
            let current = self
                .states
                .as_ref()
                .and_then(|states| states.get(&observed.process));
            if self.recent.contains_key(&chat)
                || current.is_none_or(|(state, _)| state == "running")
            {
                continue;
            }
            self.recent.insert(chat, now);
            alerts.push(observed);
        }
        alerts
    }
}

struct Message {
    title: String,
    body: String,
    /// The conversation's app link hash; the key itself never leaves the machine.
    chat: Option<String>,
}

impl Message {
    #[cfg(test)]
    fn from_entry(entry: &Entry, master: &str, settings: &Settings) -> Option<Self> {
        let key = muxscope_protocol::conversation_key(
            &entry.boot,
            &entry.provider,
            entry.pid,
            &entry.process_start,
            &entry.session_id,
        );
        let reply = (settings.include_reply && entry.activity == Some(Activity::Completed))
            .then(|| {
                let hint = (!entry.session_file.is_empty()).then(|| Path::new(&entry.session_file));
                latest_reply(&entry.provider, &entry.session_id, hint)
            })
            .flatten();
        Self::from_parts(
            &entry.provider,
            entry.activity?,
            &entry.title,
            &key,
            reply.as_deref(),
            !master.is_empty() && entry.project == master,
            settings,
        )
    }

    fn from_parts(
        provider: &str,
        activity: Activity,
        title: &str,
        key: &str,
        reply: Option<&str>,
        master: bool,
        settings: &Settings,
    ) -> Option<Self> {
        let provider = provider_label(provider)?;
        let event = event_label(activity)?;
        // Master is a role, not private text, and its terminal title is often a
        // stale task name: name it, never its title.
        let name = if master {
            Some("Master".to_owned())
        } else if settings.include_title {
            Some(display_title(title)).filter(|name| !name.is_empty())
        } else {
            None
        };
        // The agent is the heading; a finished turn needs no more than its name.
        let heading = match (&name, activity) {
            (Some(name), Activity::Completed) => name.clone(),
            (Some(name), _) => format!("{name} · {event}"),
            (None, _) => format!("Muxscope · {provider} {event}"),
        };
        let mut body = reply
            .filter(|_| activity == Activity::Completed)
            .unwrap_or_default()
            .to_owned();
        if body.trim().is_empty() {
            body.clear();
            body.push_str("Open Muxscope to view the session.");
        }
        if !settings.label.is_empty() {
            body.push('\n');
            body.push_str(settings.label.trim());
        }
        Some(Self {
            title: heading,
            body,
            chat: Some(chat_link(key)),
        })
    }
}

fn provider_label(provider: &str) -> Option<&'static str> {
    Some(match Provider::parse(provider)? {
        Provider::Codex => "Codex",
        Provider::Claude => "Claude Code",
        Provider::Omp => "omp",
        Provider::OpenCode => "OpenCode",
        _ => return None,
    })
}

fn event_label(activity: Activity) -> Option<&'static str> {
    Some(match activity {
        Activity::Input => "needs input",
        Activity::Approval => "needs approval",
        Activity::Completed => "finished",
        Activity::Error => "reported an error",
        _ => return None,
    })
}

/// A terminal title without the provider status glyphs that lead it, such as ✳.
fn display_title(title: &str) -> String {
    let name: String = title
        .chars()
        .filter(|character| visible(*character))
        .skip_while(|character| !character.is_alphanumeric())
        .take(120)
        .collect();
    name.trim().to_owned()
}

enum Backend {
    Desktop {
        executable: PathBuf,
    },
    Ntfy {
        executable: PathBuf,
        url: String,
        token: Option<String>,
        app_links: bool,
    },
}

fn executable(name: &str) -> Result<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|directory| directory.join(name))
        .find(|path| {
            fs::metadata(path)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
        .with_context(|| {
            format!(
                "Notification backend requires {name} on PATH; install it or disable that backend"
            )
        })
}

/// Characters of a final reply an alert shows; ntfy and lock screens show less.
const REPLY_CHARS: usize = 400;

/// A conversation's newest final reply, when its exact transcript ends with
/// one written in the last few minutes.
#[cfg(test)]
fn last_reply(provider: &str, session_id: &str, hint: Option<&Path>) -> Option<String> {
    last_final(provider, session_id, hint).map(|(text, _)| text)
}

/// [`last_reply`] with its reference anchor, over all its text.
fn last_final(provider: &str, session_id: &str, hint: Option<&Path>) -> Option<(String, String)> {
    if session_id.is_empty() {
        return None;
    }
    let entries = crate::mcp_messages::history(provider, session_id, hint, 1, false).ok()??;
    let last = entries.last().filter(|entry| !entry.owner)?;
    if chrono::Utc::now().timestamp_millis() - last.ts_ms > 5 * 60 * 1000 {
        return None;
    }
    let anchor = last
        .anchor
        .clone()
        .unwrap_or_else(|| muxscope_protocol::reference::reply_anchor(&last.text));
    Some((last.text.clone(), anchor))
}

/// The start of a conversation's newest final reply as one plain paragraph.
#[cfg(test)]
fn latest_reply(provider: &str, session_id: &str, hint: Option<&Path>) -> Option<String> {
    last_reply(provider, session_id, hint)
        .map(|text| excerpt(&text))
        .filter(|excerpt| !excerpt.is_empty())
}

/// Characters of a reply the HUD shows, all of it but the longest.
const HUD_CHARS: usize = 4000;

/// What the HUD shows of an alert: which agent, in which project and pane,
/// what happened, and all it said or asks, in its Markdown. The worker keeps it
/// in memory only.
fn hud_notice(
    provider: &str,
    activity: Activity,
    (title, project, pane): (&str, &str, &str),
    master: bool,
    text: &str,
) -> Option<serde_json::Value> {
    let provider = provider_label(provider)?;
    let event = event_label(activity)?;
    let agent = if master {
        "Master".to_owned()
    } else {
        Some(display_title(title))
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| provider.to_owned())
    };
    let mut shown: String = text
        .trim()
        .chars()
        .filter(|character| *character == '\n' || visible(*character))
        .take(HUD_CHARS)
        .collect();
    if text.trim().chars().count() > HUD_CHARS {
        shown.push('…');
    }
    Some(
        serde_json::json!({"agent": agent, "project": project, "pane": pane,
        "provider": provider, "event": event, "text": shown}),
    )
}

/// How many alerts one machine's agents may send the owner a minute: a
/// machine's agents and states are its own to say, so they are bounded.
const MACHINE_ALERTS_PER_MINUTE: usize = 6;

#[derive(Default)]
struct MachineBudget(HashMap<String, std::collections::VecDeque<Instant>>);

impl MachineBudget {
    fn allow(&mut self, process: &str, now: Instant) -> bool {
        let Some((machine, _)) = muxscope_protocol::machine_identity(process) else {
            return true;
        };
        let sent = self.0.entry(machine.to_owned()).or_default();
        while sent
            .front()
            .is_some_and(|at| now.duration_since(*at) > Duration::from_secs(60))
        {
            sent.pop_front();
        }
        if sent.len() >= MACHINE_ALERTS_PER_MINUTE {
            return false;
        }
        sent.push_back(now);
        true
    }
}

/// Whether the process a process key names has ended.
fn process_gone(process: &str) -> bool {
    muxscope_protocol::process_identity(process).is_some_and(|(boot, _, pid, start)| {
        boot != muxscope_ui_common::process::boot_id() || crate::codex::process_start(pid) != start
    })
}

/// What an agent did that may alert: its finished turn, question, approval,
/// or error, or for its manager alone, its exit.
struct Happened<'a> {
    /// Its conversation and process keys.
    key: String,
    process: String,
    provider: &'a str,
    activity: Activity,
    title: &'a str,
    project: &'a str,
    pane: &'a str,
    session: &'a str,
    session_file: Option<&'a Path>,
    detail: &'a str,
    updated_ms: i64,
    /// How long its alert stays worth sending.
    expiry: Duration,
}

/// An alert for the owner: what the HUD shows and what is held for the
/// desktop and phone.
struct Alert {
    key: String,
    updated_ms: i64,
    message: Arc<Message>,
    hud: Option<serde_json::Value>,
    expiry: Duration,
}

/// Where an agent's alert goes: to the owner, nowhere when the owner muted
/// it, or to its manager when it is a muted team member.
struct Router<'a> {
    settings: &'a Settings,
    master: &'a str,
    control: Option<&'a Server>,
    relay: Option<&'a Relay<Alert>>,
}

impl Router<'_> {
    /// Whether the event is one that alerts.
    fn route(&self, happened: Happened, awaiting: &mut Awaiting) -> bool {
        let kind = match happened.activity {
            Activity::Completed => relay::Kind::Finished,
            Activity::Input => relay::Kind::Question,
            Activity::Approval => relay::Kind::Approval,
            Activity::Error => relay::Kind::Error,
            Activity::Stopped => relay::Kind::Exited,
            _ => return false,
        };
        let exited = kind == relay::Kind::Exited;
        if !exited
            && (provider_label(happened.provider).is_none()
                || event_label(happened.activity).is_none())
        {
            return false;
        }
        // A manager's reply to a team update alerts nobody unless it flagged it.
        if happened.activity == Activity::Completed && crate::relay::quiet(&happened.key) {
            return true;
        }
        let mutes = crate::mutes::current();
        let muted = crate::mutes::muted(&mutes, &happened.key, &happened.process);
        let manager = muted
            .then(|| {
                let teams = crate::teams::current();
                teams
                    .manager_of(&happened.key)
                    .or_else(|| teams.manager_of(&happened.process))
                    .map(str::to_owned)
            })
            .flatten();
        // The owner hears of no exit, and of nothing a muted agent with no
        // manager does.
        if muted && manager.is_none() || exited && manager.is_none() {
            return true;
        }
        let master = !self.master.is_empty() && happened.project == self.master;
        let reply = (happened.activity == Activity::Completed
            && (self.settings.include_reply || self.settings.hud || manager.is_some()))
        .then(|| last_final(happened.provider, happened.session, happened.session_file))
        .flatten();
        let (reply, anchor) =
            reply.map_or((None, String::new()), |(text, anchor)| (Some(text), anchor));
        let text = match happened.activity {
            Activity::Completed => reply.clone().unwrap_or_default(),
            _ => asked(happened.detail).to_owned(),
        };
        let alert = (!exited)
            .then(|| {
                let excerpt = reply
                    .as_deref()
                    .filter(|_| self.settings.include_reply)
                    .map(excerpt)
                    .filter(|excerpt| !excerpt.is_empty());
                let message = Message::from_parts(
                    happened.provider,
                    happened.activity,
                    happened.title,
                    &happened.key,
                    excerpt.as_deref(),
                    master,
                    self.settings,
                )?;
                let hud = self
                    .settings
                    .hud
                    .then(|| {
                        hud_notice(
                            happened.provider,
                            happened.activity,
                            (happened.title, happened.project, happened.pane),
                            master,
                            &text,
                        )
                    })
                    .flatten();
                Some(Alert {
                    key: happened.key.clone(),
                    updated_ms: happened.updated_ms,
                    message: Arc::new(message),
                    hud,
                    expiry: happened.expiry,
                })
            })
            .flatten();
        match (manager, self.relay) {
            (Some(manager), Some(relay)) => {
                let event = relay::Event {
                    manager,
                    member: happened.key.clone(),
                    process: happened.process.clone(),
                    title: if master { "Master" } else { happened.title }.to_owned(),
                    provider: happened.provider.to_owned(),
                    project: happened.project.to_owned(),
                    kind,
                    text,
                    anchor,
                    at_ms: happened.updated_ms,
                    fallback: alert,
                };
                if let Some(alert) = relay.relay(event) {
                    self.alert_owner(alert, awaiting);
                }
            }
            _ => {
                if let Some(alert) = alert {
                    self.alert_owner(alert, awaiting);
                }
            }
        }
        true
    }

    fn alert_owner(&self, alert: Alert, awaiting: &mut Awaiting) {
        if let (Some(notice), Some(control)) = (alert.hud, self.control) {
            control.notify(notice);
        }
        let now = Instant::now();
        awaiting.hold(
            alert.key,
            alert.updated_ms,
            alert.message,
            now + alert.expiry,
            now,
        );
    }
}

/// What an agent asks or reports, unless it marks the Claude bridge's own records.
fn asked(detail: &str) -> &str {
    if detail.starts_with("claude-native-") {
        ""
    } else {
        detail
    }
}

/// Markdown reduced to one plain, visible paragraph of at most REPLY_CHARS.
pub(crate) fn excerpt(text: &str) -> String {
    let text = text.replace("**", "").replace('`', "");
    let mut parts: Vec<String> = Vec::new();
    let mut row = false;
    for line in text.lines().map(str::trim) {
        // A table row reads as its cells, apart; rules and heading marks say nothing.
        if let Some(cells) = line.strip_prefix('|') {
            let cells: Vec<&str> = cells
                .trim_end_matches('|')
                .split('|')
                .map(str::trim)
                .filter(|cell| !cell.is_empty())
                .collect();
            if !cells
                .iter()
                .all(|cell| cell.chars().all(|character| matches!(character, '-' | ':')))
            {
                if row {
                    parts.push("·".into());
                }
                parts.push(cells.join(" · "));
                row = true;
            }
            continue;
        }
        row = false;
        if line.len() >= 3 && line.chars().all(|character| character == '-') {
            continue;
        }
        parts.extend(
            line.split_whitespace()
                .filter(|word| !word.chars().all(|character| character == '#'))
                .map(str::to_owned),
        );
    }
    let plain = parts.join(" ");
    let mut excerpt: String = plain
        .chars()
        .filter(|character| visible(*character))
        .take(REPLY_CHARS)
        .collect();
    if plain.chars().count() > REPLY_CHARS {
        excerpt.push('…');
    }
    excerpt
}

/// A conversation's hash, as the app and reference links match it.
fn chat_link(key: &str) -> String {
    muxscope_protocol::reference::conversation_hash(key)
}

/// The desktop's notifier: `notify-send` on Linux, AppleScript on macOS.
#[cfg(not(target_os = "macos"))]
const DESKTOP: &str = "notify-send";
#[cfg(target_os = "macos")]
const DESKTOP: &str = "osascript";

#[cfg(not(target_os = "macos"))]
fn desktop_arguments(process: &mut Process, message: &Message) {
    let body = message
        .body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    process.args([
        "--app-name=muxscope",
        "--expire-time=10000",
        "--",
        &message.title,
        &body,
    ]);
}

/// The title and body reach the script as its arguments, never as its text.
#[cfg(target_os = "macos")]
fn desktop_arguments(process: &mut Process, message: &Message) {
    process.args([
        "-e",
        "on run arguments",
        "-e",
        "display notification (item 2 of arguments) with title (item 1 of arguments)",
        "-e",
        "end run",
        "--",
        &message.title,
        &message.body,
    ]);
}

fn curl_quote(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

impl Backend {
    fn configured(settings: &Settings) -> Result<Vec<Self>> {
        let mut backends = Vec::new();
        if settings.desktop {
            backends.push(Self::Desktop {
                executable: executable(DESKTOP)?,
            });
        }
        if let Some(ntfy) = &settings.ntfy {
            let token = ntfy.token_env.as_ref().map(|name| {
                let value = std::env::var(name).with_context(|| format!("Set the bearer token in environment variable {name} before starting notifications"))?;
                validate_token(&value)?;
                Ok::<_, anyhow::Error>(value)
            }).transpose()?;
            backends.push(Self::Ntfy {
                executable: executable("curl")?,
                url: ntfy.url.clone(),
                token,
                app_links: ntfy.app_links,
            });
        }
        Ok(backends)
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Desktop { .. } => "desktop",
            Self::Ntfy { .. } => "ntfy",
        }
    }

    fn deliver(&self, message: &Message, deadline: Instant, stop: &AtomicBool) -> bool {
        let (mut process, input, timeout) = match self {
            Self::Desktop { executable } => {
                let mut process = Process::new(executable);
                desktop_arguments(&mut process, message);
                (process, None, Duration::from_secs(3))
            }
            Self::Ntfy {
                executable,
                url,
                token,
                app_links,
            } => {
                let mut process = Process::new(executable);
                // -q MUST be first: never read ~/.curlrc. No -L or actions; the only
                // click target is the opt-in app link, a hex hash under muxscope://.
                process.args([
                    "-q",
                    "--config",
                    "-",
                    "--silent",
                    "--fail",
                    "--output",
                    "/dev/null",
                    "--write-out",
                    "%{http_code}",
                    "--connect-timeout",
                    "3",
                    "--max-time",
                    "8",
                    "--max-redirs",
                    "0",
                    "--proto",
                    if url.starts_with("http://") {
                        "=http,https"
                    } else {
                        "=https"
                    },
                    "--request",
                    "POST",
                ]);
                let mut input = format!(
                    "url = \"{}\"\nheader = \"Title: {}\"\nheader = \"Content-Type: text/plain; charset=utf-8\"\ndata = \"{}\"\n",
                    curl_quote(url),
                    curl_quote(&message.title),
                    curl_quote(&message.body)
                );
                if let Some(chat) = message.chat.as_ref().filter(|_| *app_links) {
                    input.push_str(&format!(
                        "header = \"Click: muxscope://conversation/{chat}\"\n"
                    ));
                }
                if let Some(token) = token {
                    input.push_str(&format!(
                        "header = \"Authorization: Bearer {}\"\n",
                        curl_quote(token)
                    ));
                }
                // A single Linux pipe write fits without waiting for curl to consume stdin.
                if input.len() > 4096 {
                    return false;
                }
                (process, Some(input), Duration::from_secs(9))
            }
        };
        let deadline = deadline.min(Instant::now() + timeout);
        run_child(
            &mut process,
            input.as_deref(),
            deadline,
            stop,
            matches!(self, Self::Ntfy { .. }),
        )
    }
}

fn run_child(
    process: &mut Process,
    input: Option<&str>,
    deadline: Instant,
    stop: &AtomicBool,
    http: bool,
) -> bool {
    if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
        return false;
    }
    process
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if http { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::null());
    // On Linux, kill only this delivery child if its worker disappears, including
    // SIGTERM from a service manager; macOS has no such signal. The parent check
    // closes the fork/prctl race.
    let parent = std::process::id() as i32;
    unsafe {
        process.pre_exec(move || {
            #[cfg(target_os = "linux")]
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::other("Notification worker exited"));
            }
            Ok(())
        });
    }
    let Ok(mut child) = process.spawn() else {
        return false;
    };
    if let Some(input) = input {
        let written = child
            .stdin
            .take()
            .is_some_and(|mut stdin| stdin.write_all(input.as_bytes()).is_ok());
        if !written {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    }
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() || !http {
                    return status.success();
                }
                let mut code = Vec::with_capacity(4);
                return child
                    .stdout
                    .take()
                    .is_some_and(|stdout| stdout.take(4).read_to_end(&mut code).is_ok())
                    && accepted_http(&code);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            Ok(None) => {}
        }
        if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn accepted_http(code: &[u8]) -> bool {
    code.len() == 3 && code[0] == b'2' && code[1..].iter().all(u8::is_ascii_digit)
}

type Completion = mpsc::Sender<(&'static str, bool)>;
struct Job {
    message: Arc<Message>,
    deadline: Instant,
    completion: Option<Completion>,
}
struct Lane {
    name: &'static str,
    sender: SyncSender<Job>,
    thread: JoinHandle<()>,
    warned: AtomicBool,
}
struct Dispatcher {
    lanes: Vec<Lane>,
    stop: Arc<AtomicBool>,
}

fn retry(
    job: &Job,
    stop: &AtomicBool,
    mut deliver: impl FnMut(&Message, Instant, &AtomicBool) -> bool,
) -> bool {
    for attempt in 0..3 {
        if stop.load(Ordering::Relaxed) || Instant::now() >= job.deadline {
            return false;
        }
        if deliver(&job.message, job.deadline, stop) {
            return true;
        }
        if attempt < 2 {
            let wake = job
                .deadline
                .min(Instant::now() + Duration::from_millis(250 << attempt));
            while Instant::now() < wake && !stop.load(Ordering::Relaxed) {
                thread::sleep(
                    Duration::from_millis(25).min(wake.saturating_duration_since(Instant::now())),
                );
            }
        }
    }
    false
}

fn spawn_lane(
    name: &'static str,
    stop: Arc<AtomicBool>,
    deliver: impl Fn(&Message, Instant, &AtomicBool) -> bool + Send + 'static,
) -> Result<Lane> {
    let (sender, receiver): (SyncSender<Job>, Receiver<Job>) = mpsc::sync_channel(QUEUE_LIMIT);
    let thread = thread::Builder::new().name(format!("notify-{name}")).spawn(move || {
        let mut warned = false;
        while !stop.load(Ordering::Relaxed) {
            let job = match receiver.recv() {
                Ok(job) => job,
                Err(_) => break,
            };
            let success = retry(&job, &stop, &deliver);
            if !success && !stop.load(Ordering::Relaxed) && !warned {
                eprintln!("Notification {name} delivery failed or expired; attempts are bounded and further failures are silent");
                warned = true;
            }
            if let Some(completion) = job.completion { let _ = completion.send((name, success)); }
        }
    }).context("Start notification delivery thread")?;
    Ok(Lane {
        name,
        sender,
        thread,
        warned: AtomicBool::new(false),
    })
}

impl Dispatcher {
    fn new(settings: &Settings) -> Result<Self> {
        let mut dispatcher = Self {
            lanes: Vec::new(),
            stop: Arc::new(AtomicBool::new(false)),
        };
        for backend in Backend::configured(settings)? {
            dispatcher.lanes.push(spawn_lane(
                backend.name(),
                dispatcher.stop.clone(),
                move |message, deadline, stop| backend.deliver(message, deadline, stop),
            )?);
        }
        Ok(dispatcher)
    }

    fn enqueue(&self, message: Arc<Message>, deadline: Instant, completion: Option<Completion>) {
        for lane in &self.lanes {
            if lane
                .sender
                .try_send(Job {
                    message: message.clone(),
                    deadline,
                    completion: completion.clone(),
                })
                .is_err()
            {
                if !lane.warned.swap(true, Ordering::Relaxed) {
                    eprintln!(
                        "Notification {} queue full or unavailable; events dropped (further queue warnings are silent)",
                        lane.name
                    );
                }
                if let Some(completion) = &completion {
                    let _ = completion.send((lane.name, false));
                }
            }
        }
    }

    fn test(&self, message: Message) -> Result<()> {
        let (sender, receiver) = mpsc::channel();
        let deadline = Instant::now() + EXPIRY;
        self.enqueue(Arc::new(message), deadline, Some(sender));
        let mut failures = Vec::new();
        for _ in &self.lanes {
            let (name, success) = receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .context("Notification test timed out")?;
            if !success {
                failures.push(name);
            }
        }
        ensure!(
            failures.is_empty(),
            "Notification test failed for {}; check backend connectivity and credentials (delivery after an uncertain response is not exactly-once)",
            failures.join(", ")
        );
        Ok(())
    }
}

impl Drop for Dispatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for lane in self.lanes.drain(..) {
            drop(lane.sender);
            let _ = lane.thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::State;

    fn entry(activity: Option<Activity>, updated_ms: i64) -> Entry {
        Entry {
            boot: "boot".into(),
            server: "/tmp/test,socket,12,34,boot".into(),
            managed: false,
            pane: "%1".into(),
            tmux_session: "$1".into(),
            provider: "codex".into(),
            pid: 42,
            process_start: "100".into(),
            session_id: "conversation".into(),
            session_profile_id: None,
            cwd: "PRIVATE_CWD".into(),
            session_file: "PRIVATE_FILE".into(),
            exited: false,
            state: State::Approval,
            activity,
            detail: "PRIVATE_PROMPT".into(),
            updated_ms,
            title: "PRIVATE_TITLE".into(),
            project: "PRIVATE_PROJECT".into(),
            tab: "PRIVATE_TAB".into(),
        }
    }

    #[test]
    fn a_machine_sends_a_bounded_number_of_alerts() {
        let inner = muxscope_protocol::process_key("b", "claude", 7, "9");
        let machine = muxscope_protocol::machine_key("g", &inner).unwrap();
        let mut budget = MachineBudget::default();
        let now = Instant::now();
        for _ in 0..MACHINE_ALERTS_PER_MINUTE {
            assert!(budget.allow(&machine, now));
        }
        assert!(!budget.allow(&machine, now));
        assert!(
            budget.allow(&inner, now),
            "the host's own agents are not bounded"
        );
        assert!(budget.allow(&machine, now + Duration::from_secs(61)));
    }

    #[test]
    fn a_status_probe_does_not_make_a_starting_worker_quit() {
        let dir = crate::test_support::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("notifications")).unwrap();
        // A probe that holds the lock for an instant, as status does.
        let probe = paths.lock("worker.lock").unwrap().unwrap();
        let release = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            drop(probe);
        });
        let lock = paths.worker_lock().unwrap();
        release.join().unwrap();
        assert!(
            lock.is_some(),
            "a brief probe was taken for a running worker"
        );
        drop(lock);
        // A worker holding it throughout is still seen.
        let held = paths.lock("worker.lock").unwrap().unwrap();
        assert!(paths.worker_lock().unwrap().is_none());
        drop(held);
    }

    #[test]
    fn baseline_legacy_and_linked_panes_do_not_generate_notifications() {
        let mut scanner = Scanner::new(1000);
        assert!(
            scanner
                .accept(&entry(Some(Activity::Approval), 999), 1100)
                .is_none()
        );
        assert!(scanner.accept(&entry(None, 1001), 1100).is_none());
        let first = entry(Some(Activity::Approval), 1001);
        assert!(scanner.accept(&first, 1100).is_some());
        let mut linked = first.clone();
        linked.pane = "%2".into();
        linked.tmux_session = "$2".into();
        linked.title = "renamed".into();
        assert!(scanner.accept(&linked, 1100).is_none());
        linked.session_id = "another-conversation".into();
        assert!(scanner.accept(&linked, 1100).is_some());
        linked.server = "/tmp/other,12,34,boot".into();
        assert!(scanner.accept(&linked, 1100).is_none());
    }

    #[test]
    fn changed_journals_preserve_every_new_attention_transition() {
        let dir = crate::test_support::tempdir().unwrap();
        let journal = dir.path().join("hook-codex-42-100.json");
        let mut entries = vec![entry(Some(Activity::Completed), 999)];
        fs::write(&journal, serde_json::to_vec(&entries).unwrap()).unwrap();
        let mut scanner = Scanner::new(1000);
        let mut received = Vec::new();
        scanner
            .scan(dir.path(), 1000, |entry, _| {
                received.push(entry.activity.unwrap())
            })
            .unwrap();
        assert!(received.is_empty());
        entries.extend([
            entry(Some(Activity::Approval), 1001),
            entry(Some(Activity::Working), 1002),
            entry(Some(Activity::Completed), 1003),
            entry(Some(Activity::Error), 1003),
        ]);
        fs::write(&journal, serde_json::to_vec(&entries).unwrap()).unwrap();
        scanner
            .scan(dir.path(), 1004, |entry, _| {
                received.push(entry.activity.unwrap())
            })
            .unwrap();
        scanner
            .scan(dir.path(), 1005, |entry, _| {
                received.push(entry.activity.unwrap())
            })
            .unwrap();
        assert_eq!(
            received,
            [Activity::Approval, Activity::Completed, Activity::Error]
        );
        // A hook written just after the poll's timestamp must not be lost to the
        // unchanged-file cache on the next poll.
        entries.push(entry(Some(Activity::Input), 1006));
        fs::write(&journal, serde_json::to_vec(&entries).unwrap()).unwrap();
        scanner
            .scan(dir.path(), 1005, |entry, _| {
                received.push(entry.activity.unwrap())
            })
            .unwrap();
        scanner
            .scan(dir.path(), 1007, |entry, _| {
                received.push(entry.activity.unwrap())
            })
            .unwrap();
        assert_eq!(
            received,
            [
                Activity::Approval,
                Activity::Completed,
                Activity::Error,
                Activity::Input
            ]
        );
        fs::remove_file(journal).unwrap();
        scanner
            .scan(dir.path(), 62_000, |_, _| panic!("expired event replayed"))
            .unwrap();
        assert!(scanner.files.is_empty());
        assert!(scanner.seen.is_empty());
        let mut restarted = Scanner::new(1004);
        assert!(restarted.accept(&entries[1], 1005).is_none());
    }

    #[test]
    fn payload_is_private_by_default_and_title_is_explicitly_sanitized() {
        let mut event = entry(Some(Activity::Approval), 1001);
        let message = Message::from_entry(&event, "", &Settings::default()).unwrap();
        assert!(!message.title.contains("PRIVATE"));
        assert!(!message.body.contains("PRIVATE"));
        let settings = Settings {
            label: "Chosen machine label".into(),
            include_title: true,
            ..Settings::default()
        };
        event.title = format!("✳ A\r\n\t\u{202e}{}", "z".repeat(200));
        let message = Message::from_entry(&event, "", &settings).unwrap();
        assert!(!message.title.contains(&settings.label));
        let (_, label) = message.body.split_once('\n').unwrap();
        assert_eq!(label, settings.label);
        let (title, event) = message.title.split_once(" · ").unwrap();
        assert_eq!(event, "needs approval");
        assert_eq!(title.chars().count(), 120);
        assert!(title.chars().all(visible));
        assert!(title.starts_with('A'), "status glyphs dropped");
        assert!(!message.body.contains("PRIVATE"));
    }

    fn listing(agents: &[(&str, &str, bool, &str)]) -> Vec<serde_json::Value> {
        agents
            .iter()
            .map(|(process, state, question, detail)| {
                serde_json::json!({"process_key": process, "provider": "claude",
                    "conversation_key": format!("conversation-{process}"), "state": state,
                    "question_pending": question, "detail": detail, "title": "Refactor"})
            })
            .collect()
    }

    fn kinds(alerts: Vec<Observed>) -> Vec<(String, u8)> {
        alerts
            .into_iter()
            .map(|alert| (alert.process, alert.activity as u8))
            .collect()
    }

    #[test]
    fn an_agent_exits_when_it_leaves_the_listing_and_its_process_is_gone() {
        let boot = muxscope_ui_common::process::boot_id();
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let gone = muxscope_protocol::process_key(boot, "claude", dead, "1");
        let me = std::process::id();
        let alive =
            muxscope_protocol::process_key(boot, "claude", me, &crate::codex::process_start(me));
        let mut transitions = Transitions::default();
        let now = Instant::now();
        transitions.observe(
            &listing(&[(&gone, "idle", false, ""), (&alive, "idle", false, "")]),
            now,
        );
        transitions.observe(&[], now);
        let exits = transitions.exits();
        assert_eq!(
            kinds(exits.clone()),
            [(gone.clone(), Activity::Stopped as u8)]
        );
        assert_eq!(exits[0].key, format!("conversation-{gone}"));
        assert_eq!(exits[0].title, "Refactor");
        assert!(transitions.exits().is_empty(), "each exit once");
        // A process still running that a listing missed has not exited.
        transitions.observe(&listing(&[(&alive, "idle", false, "")]), now);
        transitions.observe(&[], now);
        assert!(transitions.exits().is_empty());
    }

    #[test]
    fn alerts_wait_until_their_chat_is_shown_or_the_wait_ends() {
        let start = Instant::now();
        let message = |title: &str| {
            Arc::new(Message {
                title: title.into(),
                body: String::new(),
                chat: None,
            })
        };
        let titles = |released: Vec<(Arc<Message>, Instant)>| {
            released
                .iter()
                .map(|(message, _)| message.title.clone())
                .collect::<Vec<_>>()
        };
        let mut awaiting = Awaiting::default();
        for key in ["a", "b", "c"] {
            awaiting.hold(key.into(), 10, message(key), start + EXPIRY, start);
        }
        // a's chat was shown as listed when it fired; b's only as listed before.
        let shown = |key: &str, updated_ms: i64| {
            Some(match key {
                "a" => updated_ms <= 10,
                "b" => updated_ms <= 5,
                _ => false,
            })
        };
        assert_eq!(titles(awaiting.released(start, shown)), ["a"]);
        assert!(awaiting.released(start + SHOWN_WAIT / 2, shown).is_empty());
        let late = awaiting.released(start + SHOWN_WAIT, shown);
        assert!(late.iter().all(|(_, deadline)| *deadline == start + EXPIRY));
        assert_eq!(titles(late), ["b", "c"]);
        // With no plugin that shows replies, nothing waits.
        awaiting.hold("d".into(), 10, message("d"), start + EXPIRY, start);
        assert_eq!(titles(awaiting.released(start, |_, _| None)), ["d"]);
        assert!(awaiting.held.is_empty());
    }

    #[test]
    fn a_quiet_turn_ends_without_an_alert_or_holding_back_the_next() {
        let start = Instant::now();
        let mut transitions = Transitions::default();
        let quiet = |state: &str, quiet: bool| {
            let mut agents = listing(&[("m", state, false, "")]);
            agents[0]["quiet"] = serde_json::json!(quiet);
            agents
        };
        transitions.observe(&quiet("idle", false), start);
        transitions.observe(&quiet("running", true), start);
        transitions.observe(&quiet("idle", true), start);
        assert!(transitions.due(start + HOLD).is_empty(), "quiet");
        transitions.observe(&quiet("running", false), start + HOLD);
        transitions.observe(&quiet("idle", false), start + HOLD);
        assert_eq!(
            kinds(transitions.due(start + HOLD * 2)),
            [("m".to_owned(), Activity::Completed as u8)],
            "the next turn alerts at once"
        );
    }

    #[test]
    fn observed_turns_alert_once_after_the_hold_unless_a_hook_did() {
        let start = Instant::now();
        let mut transitions = Transitions::default();
        transitions.observe(
            &listing(&[("a", "idle", false, ""), ("b", "running", false, "")]),
            start,
        );
        assert!(
            transitions.pending.is_empty(),
            "the first listing is a baseline"
        );
        transitions.observe(
            &listing(&[("a", "running", false, ""), ("b", "idle", false, "")]),
            start,
        );
        assert!(
            transitions.due(start + HOLD / 2).is_empty(),
            "held for hooks"
        );
        transitions.observe(
            &listing(&[("a", "idle", false, ""), ("b", "idle", false, "")]),
            start + HOLD / 2,
        );
        transitions.alerted(Some(chat_link("conversation-a")), start + HOLD / 2);
        assert_eq!(
            kinds(transitions.due(start + HOLD)),
            [("b".to_owned(), Activity::Completed as u8)]
        );
        assert!(
            transitions.due(start + HOLD * 2).is_empty(),
            "a's hook alert won"
        );
    }

    #[test]
    fn observed_questions_approvals_and_flickers() {
        let start = Instant::now();
        let mut transitions = Transitions::default();
        transitions.observe(
            &listing(&[
                ("a", "running", false, ""),
                ("b", "running", false, ""),
                ("c", "running", false, ""),
                ("d", "running", false, ""),
            ]),
            start,
        );
        transitions.observe(
            &listing(&[
                ("a", "input", true, ""),
                ("b", "approval", false, ""),
                ("c", "idle", false, ""),
                ("d", "idle", false, "Interrupted"),
            ]),
            start,
        );
        transitions.observe(
            &listing(&[
                ("a", "input", true, ""),
                ("b", "approval", false, ""),
                ("c", "running", false, ""),
                ("d", "idle", false, ""),
            ]),
            start,
        );
        assert_eq!(
            kinds(transitions.due(start + HOLD)),
            [
                ("a".to_owned(), Activity::Input as u8),
                ("b".to_owned(), Activity::Approval as u8)
            ],
            "c resumed within the hold and d was interrupted"
        );
        let mut codex = listing(&[("e", "running", false, "")]);
        codex[0]["provider"] = "aider".into();
        transitions.observe(&codex, start);
        codex[0]["state"] = "idle".into();
        transitions.observe(&codex, start);
        assert!(
            transitions.pending.is_empty(),
            "only launchable providers alert"
        );
    }

    #[test]
    fn hud_notices_name_the_agent_and_project_and_keep_all_it_said() {
        let notice = hud_notice(
            "claude",
            Activity::Completed,
            ("✳ Fix the build", "muxscope", "%12"),
            false,
            "## Done\n\n**Fixed** the `alert` path.\u{202e}\n- one",
        )
        .unwrap();
        assert_eq!(
            notice,
            serde_json::json!({"agent": "Fix the build", "project": "muxscope",
                "pane": "%12", "provider": "Claude Code", "event": "finished",
                "text": "## Done\n\n**Fixed** the `alert` path.\n- one"})
        );
        let master = hud_notice(
            "codex",
            Activity::Approval,
            ("stale task", "home", ""),
            true,
            "x",
        )
        .unwrap();
        assert_eq!(
            (master["agent"].as_str(), master["event"].as_str()),
            (Some("Master"), Some("needs approval"))
        );
        // Untitled, it is named by its provider; very long text is cut.
        let long = hud_notice(
            "omp",
            Activity::Input,
            ("", "p", ""),
            false,
            &"word ".repeat(1000),
        )
        .unwrap();
        assert_eq!(long["agent"], "omp");
        assert_eq!(
            long["text"].as_str().unwrap().chars().count(),
            HUD_CHARS + 1
        );
        assert!(hud_notice("aider", Activity::Completed, ("t", "p", ""), false, "x").is_none());
        assert_eq!(asked("claude-native-idle"), "");
        assert_eq!(
            asked("Permission: exec_command"),
            "Permission: exec_command"
        );
    }

    #[test]
    fn finished_alerts_show_the_reply_as_plain_text() {
        assert_eq!(
            excerpt("## Done\n\n**Fixed** the `alert` path.\u{202e}\n- one\n- two"),
            "Done Fixed the alert path. - one - two"
        );
        assert_eq!(
            excerpt("Clips:\n\n| Clip | Length |\n|---|:---:|\n| 1 | 0:04 |\n\n---\nDone"),
            "Clips: Clip · Length · 1 · 0:04 Done"
        );
        let long = excerpt(&"word ".repeat(200));
        assert_eq!(long.chars().count(), REPLY_CHARS + 1);
        assert!(long.ends_with('…'));
        let settings = Settings {
            include_title: true,
            include_reply: true,
            ..Settings::default()
        };
        let finished = Message::from_parts(
            "claude",
            Activity::Completed,
            "Refactor",
            "k",
            Some("All set."),
            false,
            &settings,
        )
        .unwrap();
        assert_eq!(
            (finished.title.as_str(), finished.body.as_str()),
            ("Refactor", "All set.")
        );
        let asked = Message::from_parts(
            "claude",
            Activity::Input,
            "Refactor",
            "k",
            Some("All set."),
            false,
            &settings,
        )
        .unwrap();
        assert_eq!(asked.title, "Refactor · needs input");
        assert!(
            !asked.body.contains("All set."),
            "only finished turns carry a reply"
        );
        let master = Message::from_parts(
            "claude",
            Activity::Completed,
            "✳ Daily Kubernetes cluster health check",
            "k",
            Some("I started a new agent."),
            true,
            &settings,
        )
        .unwrap();
        assert_eq!(master.title, "Master");
        assert_eq!(
            master.body, "I started a new agent.",
            "never Master's stale title"
        );
    }

    #[test]
    fn app_links_name_the_conversation_by_hash_alone() {
        let mut event = entry(Some(Activity::Completed), 1001);
        event.session_id = "019a-session".into();
        let chat = Message::from_entry(&event, "", &Settings::default())
            .unwrap()
            .chat
            .unwrap();
        assert_eq!(chat.len(), 32);
        assert!(
            chat.bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
        assert_eq!(
            chat,
            chat_link("muxscope:conversation:v1/5:codex/12:019a-session")
        );
        event.pid += 1;
        assert_eq!(
            Message::from_entry(&event, "", &Settings::default())
                .unwrap()
                .chat,
            Some(chat),
            "a conversation keeps its link across processes"
        );
    }

    #[test]
    fn endpoint_and_token_validation_reject_injection_and_remote_plaintext() {
        for url in [
            "https://ntfy.sh/topic",
            "https://notify.example:8443/prefix/topic",
            "https://[::1]/topic",
        ] {
            assert!(validate_url(url, false).is_ok());
        }
        for url in [
            "http://example.com/topic",
            "https://user:pass@host/topic",
            "https://host/topic?actions=x",
            "https://host/topic#fragment",
            "https://host/topic\r\nheader=x",
            "https://host/../topic",
            "https://host/%0Atopic",
            "https://host",
            "https://host:99999/topic",
            "https://-host/topic",
            "http://localhost.example/topic",
        ] {
            assert!(validate_url(url, true).is_err(), "{url}");
        }
        assert!(validate_url("http://127.0.0.1:1234/topic", false).is_err());
        assert!(validate_url("http://127.0.0.1:1234/topic", true).is_ok());
        assert!(validate_token("token_value-123=").is_ok());
        for token in ["", "x\nHeader: value", "x\"", "contains space"] {
            assert!(validate_token(token).is_err());
        }
    }

    #[test]
    fn redirects_are_not_successful_delivery_acknowledgements() {
        assert!(accepted_http(b"204"));
        assert!(!accepted_http(b"302"));
        assert!(!accepted_http(b"503"));
        assert!(!accepted_http(b""));
    }

    fn job(deadline: Instant) -> Job {
        Job {
            message: Arc::new(Message {
                title: "Test".into(),
                body: "Test".into(),
                chat: None,
            }),
            deadline,
            completion: None,
        }
    }

    #[test]
    fn retries_have_a_finite_attempt_budget_and_never_send_expired_jobs() {
        let stop = AtomicBool::new(false);
        let mut calls = 0;
        assert!(!retry(&job(Instant::now() + EXPIRY), &stop, |_, _, _| {
            calls += 1;
            false
        }));
        assert_eq!(calls, 3);
        assert!(!retry(&job(Instant::now()), &stop, |_, _, _| panic!(
            "expired delivery attempted"
        )));
        stop.store(true, Ordering::Relaxed);
        assert!(!retry(
            &job(Instant::now() + EXPIRY),
            &stop,
            |_, _, _| panic!("cancelled delivery attempted")
        ));
    }

    #[test]
    fn slow_backend_cannot_block_desktop_and_queues_are_bounded() {
        let stop = Arc::new(AtomicBool::new(false));
        let (entered, enter) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let slow = spawn_lane("ntfy-test", stop.clone(), move |_, _, _| {
            entered.send(()).unwrap();
            blocked.recv().unwrap();
            true
        })
        .unwrap();
        slow.sender.send(job(Instant::now() + EXPIRY)).unwrap();
        enter.recv_timeout(Duration::from_secs(30)).unwrap();
        for _ in 0..QUEUE_LIMIT {
            assert!(slow.sender.try_send(job(Instant::now())).is_ok());
        }
        assert!(matches!(
            slow.sender.try_send(job(Instant::now())),
            Err(mpsc::TrySendError::Full(_))
        ));
        let (delivered, delivery) = mpsc::channel();
        let fast = spawn_lane("desktop-test", stop.clone(), move |_, _, _| {
            delivered.send(()).unwrap();
            true
        })
        .unwrap();
        fast.sender.send(job(Instant::now() + EXPIRY)).unwrap();
        delivery.recv_timeout(Duration::from_secs(30)).unwrap();
        stop.store(true, Ordering::Relaxed);
        release.send(()).unwrap();
        drop(slow.sender);
        drop(fast.sender);
        slow.thread.join().unwrap();
        fast.thread.join().unwrap();
    }
}
