//! The resident worker: desktop alerts, what each alert pushes, and plugin lifetime and status.

use crate::{
    agents::relay::{self, Relay},
    chooser::history::{self, Activity, Entry},
    config::Config,
    control::server::{Server, Supervision},
    plugins::Supervisor,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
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
/// How long `vendetta notify test` waits for each plugin that delivers alerts.
pub(crate) const TEST_WAIT: Duration = Duration::from_secs(30);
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

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub(super) desktop: bool,
    pub(super) label: String,
    pub(super) include_title: bool,
    /// Finished-turn alerts show the start of the agent's final reply.
    pub(super) include_reply: bool,
}

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Start one detached worker for this state directory.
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
    /// Send a test alert to the desktop and every plugin that delivers alerts;
    /// fail if any of them fails.
    Test,
}

fn visible(character: char) -> bool {
    !character.is_control()
        && !matches!(character, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    ensure!(
        (settings.label.is_empty() || !settings.label.trim().is_empty())
            && settings.label.chars().count() <= 64
            && settings.label.chars().all(visible),
        "notifications.label must be empty or contain at most 64 visible characters, without control characters"
    );
    Ok(())
}

pub(crate) fn command(config: Option<PathBuf>, command: Command) -> Result<()> {
    let paths = Paths::new()?;
    match command {
        Command::Stop => stop(&paths),
        Command::Status => status(&paths),
        Command::Start => {
            let settings = Config::load(config.clone())?;
            ensure_worker_enabled(&settings)?;
            start(&paths, config)
        }
        Command::Run { startup_id } => {
            vendetta_protocol::exit_on_panic();
            let settings = Config::load(config.clone())?;
            ensure_worker_enabled(&settings)?;
            run(&paths, crate::config::path(config)?, startup_id)
        }
        Command::Test => {
            let config = Config::load(config)?;
            let settings = &config.notifications;
            validate(settings)?;
            let mut failed = Vec::new();
            if settings.desktop
                && Dispatcher::new(settings)?
                    .test(Message {
                        title: "Vendetta · Test notification".into(),
                        body: "Notification delivery is working.".into(),
                        chat: None,
                    })
                    .is_err()
            {
                failed.push("desktop".to_owned());
            }
            // The HUD's alerts, and every plugin's that delivers them, come from the worker.
            let tested = vendetta_protocol::Client::connect(
                &vendetta_protocol::socket_path()?,
                "notify-test",
            )
            .context("Alerts come from the worker; start it with `vendetta notify start`")?
            .call_timeout(
                "test_notification",
                serde_json::json!({}),
                TEST_WAIT + Duration::from_secs(5),
            )?;
            let deliveries = tested["deliveries"].as_array().cloned().unwrap_or_default();
            for delivery in &deliveries {
                let plugin = delivery["plugin"].as_str().unwrap_or("plugin");
                if delivery["delivered"].as_bool() != Some(true) {
                    failed.push(plugin.to_owned());
                }
            }
            // An enabled plugin that delivers alerts but is not running fails too.
            for (name, plugin) in crate::plugins::enabled_plugins(&config) {
                if plugin.manifest(name).delivers_alerts
                    && !deliveries
                        .iter()
                        .any(|delivery| delivery["plugin"] == **name)
                {
                    failed.push(format!("{name} (not running)"));
                }
            }
            ensure!(
                failed.is_empty(),
                "Notification test failed for {}; check its connectivity and credentials (delivery after an uncertain response is not exactly-once)",
                failed.join(", ")
            );
            println!("Notification test delivered through all configured backends");
            Ok(())
        }
    }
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
        Self::at(vendetta_protocol::notifications_directory())
    }

    fn at(dir: PathBuf) -> Result<Self> {
        vendetta_protocol::private_state_directory(&dir)?;
        Ok(Self { dir })
    }

    fn open(&self, name: &str, create: bool) -> Result<File> {
        vendetta_protocol::open_state_file(&self.dir, name, create)
    }

    fn lock(&self, name: &str) -> Result<Option<File>> {
        vendetta_protocol::lock_state_file(&self.dir, name)
    }

    fn launch_lock(&self) -> Result<File> {
        vendetta_protocol::launch_lock(&self.dir)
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
            "Notification worker {} (PID {}; desktop: {}; plugins: {})",
            if state.ready { "running" } else { "starting" },
            state.pid,
            state.desktop,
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

fn run(paths: &Paths, config_path: Option<PathBuf>, startup_id: Option<String>) -> Result<()> {
    // A native bridge's helper could bind no socket under a longer one; a
    // worker that never runs one, as most tests', still works.
    if let Err(error) =
        vendetta_harness::native::check_directory(&vendetta_harness::native::directory()?)
    {
        eprintln!("{error:#}");
    }
    // The file it watches: the one it loaded, else where one would be.
    let watched = match &config_path {
        Some(path) => path.clone(),
        None => std::path::absolute(crate::config::default_path())?,
    };
    let mut current = crate::worker::config_reload::Loaded::read(&watched)?;
    let triggers = crate::worker::config_reload::start(watched.clone())?;
    let config = current.config.clone();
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
        desktop: config.notifications.desktop,
        plugins: BTreeMap::new(),
    };
    paths.save("status.json", &state)?;
    let mut dispatcher = Dispatcher::new(&config.notifications)?;
    let supervision = Supervision::default();
    let plugins_enabled = crate::plugins::enabled_plugins(&config).next().is_some();
    let control = match Server::start(config.tmux_socket(), supervision.clone()) {
        Ok(server) => {
            server.offer_actions(crate::hosts::shortcut::actions(config_path.as_deref())?);
            // Project machines: linked here, listed and reached through this socket.
            if std::env::var_os(crate::people::machines::INSIDE_ENV).is_none() {
                crate::people::machines::link::start(config_path.clone(), server.publisher());
                // People on this computer: links to their workers, and theirs to this one.
                crate::people::peers::start(server.peer_context(config.tmux_socket()));
                // Jobs the apps start: instances and container projects.
                crate::people::admin::start(server.publisher());
                // What the admin shares: each person's counts and own names.
                if crate::people::admin::is_admin() {
                    crate::claude_proxy::shared_reload::start_admin(server.publisher());
                }
            }
            // This user's sessions kept in step with what the admin shares.
            crate::claude_proxy::shared_reload::start(server.publisher());
            // What the admin gives this person, on their Connections.
            crate::people::connections::start(server.publisher());
            crate::worker::serving();
            // The sharing store, whoever wrote it: `sharing` when it changed.
            crate::people::sharing::watch(server.publisher());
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
    // Plugins a reload turns on later start here too.
    let mut supervisor = match control.as_ref() {
        Some(server) => Some({
            crate::plugins::configure_harnesses(&config);
            Supervisor::start(
                &config,
                &current.raw,
                server.path(),
                config_path.as_deref(),
                &supervision,
            )?
        }),
        None => None,
    };
    let owner_alert = control.as_ref().map(Server::owner_alert);
    let mut reported: Option<String> = None;
    let mut restart = None;
    let mut scanner = Scanner::new(state.started_ms);
    let mut transitions = Transitions::resumed(
        paths.load::<Running>(RUNNING_FILE).ok().flatten(),
        chrono::Utc::now().timestamp_millis(),
    );
    let mut kept_running: Option<(Vec<String>, Instant)> = None;
    let mut machine_budget = MachineBudget::default();
    let mut awaiting = Awaiting::default();
    let listings = control.as_ref().map(Server::watch_agents);
    // A muted member's alerts go to its manager, through the control socket.
    let relay = match &control {
        Some(_) => Some(Relay::start(config.tmux_socket())?),
        None => None,
    };
    // While a device is in command mode, the Master hears of the owner's agents.
    let feed = match &control {
        Some(_) => Some(crate::agents::command_feed::Feed::start(
            config.tmux_socket(),
        )?),
        None => None,
    };
    // The owner's `[auto_delete]`, reread each pass: a pass deletes nothing while it is off.
    crate::agents::auto_delete::start(config.tmux_socket())?;
    // Private folders `vendetta secret exec` left when killed.
    crate::secrets::sweep::start()?;
    // Project files' declared agents and schedules, kept running and in step.
    if let Some(server) = &control {
        crate::projects::reconcile::start(
            config.tmux_socket(),
            server.agent_watcher(),
            server.owner_alert(),
        )?;
        crate::secrets::start(server.owner_alert(), config.tmux_socket())?;
        // The Secrets settings page; a machine's agents use their host's.
        if std::env::var_os(crate::people::machines::INSIDE_ENV).is_none() {
            let supervision = supervision.clone();
            crate::secrets::page::start(move || supervision.chat_approvers(), server.publisher());
        }
    }
    let directory = history::directory();
    crate::agents::harness_link::forbid_calls_on_this_thread();
    // `vendetta notify stop` is answered at once, not at the loop's next tick.
    let mut stopping = crate::worker::file_wake::Wake::named("stop.json");
    let state_dir = std::collections::HashSet::from([paths.dir.clone()]);
    stopping.watch(&state_dir);
    let heartbeat =
        vendetta_protocol::Heartbeat::new("Notification worker", Duration::from_secs(120));
    loop {
        heartbeat.beat();
        if paths
            .load::<String>("stop.json")?
            .is_some_and(|id| id == guard.id)
        {
            break;
        }
        for trigger in triggers.try_iter() {
            let asked = match trigger {
                crate::worker::config_reload::Trigger::Changed => None,
                crate::worker::config_reload::Trigger::Asked(reply) => Some(reply),
            };
            let result = reload(&watched, &mut current, &mut dispatcher, supervisor.as_mut());
            match &result {
                Ok(outcome) => {
                    if asked.is_some() || !outcome.sections.is_empty() {
                        eprintln!("{}", outcome.summary());
                    }
                    reported = None;
                    state.desktop = current.config.notifications.desktop;
                    if restart.is_none() {
                        restart.clone_from(&outcome.restart);
                    }
                }
                Err(error) => {
                    eprintln!("Config {} not applied: {error:#}", watched.display());
                    let text = crate::worker::config_reload::alert_text(error);
                    if reported.as_deref() != Some(text.as_str()) {
                        if let Some(alert) = &owner_alert {
                            alert("Vendetta config", &text);
                        }
                        reported = Some(text);
                    }
                }
            }
            if let Some(reply) = asked {
                let _ = reply.try_send(
                    result
                        .map(|outcome| outcome.json())
                        .map_err(|error| format!("{error:#}")),
                );
            }
        }
        if restart.is_some() {
            break;
        }
        let router = Router {
            settings: &current.config.notifications,
            master: current
                .config
                .master
                .on()
                .then_some(vendetta_protocol::CHATS),
            control: control.as_ref(),
            relay: relay.as_ref(),
            feed: feed.as_ref(),
        };
        scanner.scan(
            &directory,
            chrono::Utc::now().timestamp_millis(),
            |entry, remaining| {
                let Some(activity) = entry.activity else {
                    return;
                };
                let key = vendetta_protocol::conversation_key(
                    &entry.boot,
                    &entry.provider,
                    entry.pid,
                    &entry.process_start,
                    &entry.session_id,
                );
                let happened = Happened {
                    process: vendetta_protocol::process_key(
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
                    master: crate::agents::master_start::is_master(
                        router.master,
                        &entry.project,
                        &entry.cwd,
                    ),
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
        if transitions.states.is_some() {
            let running = transitions.running();
            if kept_running
                .as_ref()
                .is_none_or(|(kept, at)| *kept != running || at.elapsed() >= RUNNING_REFRESH)
            {
                let kept = Running {
                    saved_ms: chrono::Utc::now().timestamp_millis(),
                    processes: running.clone(),
                };
                if let Err(error) = paths.save(RUNNING_FILE, &kept) {
                    eprintln!("Running turns not kept: {error:#}");
                }
                kept_running = Some((running, Instant::now()));
            }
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
                    master: alert.master,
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
        for (message, deadline, notice) in awaiting.released(Instant::now(), shown) {
            if let (Some(id), Some(control)) = (notice, &control) {
                control.push(id, message.push(deadline));
            }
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
        let poll = if awaiting.held.is_empty() {
            POLL
        } else {
            SHOWN_POLL
        };
        stopping.watch(&state_dir);
        stopping.sleep(Instant::now(), Instant::now() + poll);
    }
    drop(dispatcher);
    drop(supervisor);
    drop(control);
    drop(guard);
    if let Some(reason) = restart {
        restart_worker(&reason)?;
    }
    Ok(())
}

/// Reads the config file and applies it, or, when it is invalid or cannot be
/// applied, changes nothing. A change only a restart applies is left to it.
fn reload(
    watched: &Path,
    current: &mut crate::worker::config_reload::Loaded,
    dispatcher: &mut Dispatcher,
    supervisor: Option<&mut Supervisor>,
) -> Result<crate::worker::config_reload::Outcome> {
    let new = crate::worker::config_reload::Loaded::read(watched)?;
    let plan = crate::worker::config_reload::Plan::new(current, &new);
    let mut outcome = crate::worker::config_reload::Outcome {
        sections: plan.sections.clone(),
        restart: plan.restart.clone(),
        ..Default::default()
    };
    if plan.sections.is_empty() || plan.restart.is_some() {
        return Ok(outcome);
    }
    // What can fail comes first, so a failure leaves everything as it was.
    let replacement = plan
        .notifications
        .then(|| Dispatcher::new(&new.config.notifications))
        .transpose()?;
    if plan.master {
        crate::agents::master_start::configure(
            &new.config.master,
            new.config.host_tmux().socket.as_deref(),
            crate::agents::master_start::config_path().map(Path::to_path_buf),
        )?;
    }
    if plan.harnesses {
        crate::agents::harnesses::configure(&new.config.harnesses);
    }
    // Cheap, and read as each reminder is set or due.
    crate::agents::relay::configure(&new.config.teams);
    if plan.launch {
        crate::agents::terminal::configure(&new.config.launch);
    }
    if let Some(replacement) = replacement {
        *dispatcher = replacement;
    }
    if plan.shared || plan.sections.contains("plugins") {
        match supervisor {
            Some(supervisor) => {
                crate::plugins::configure_harnesses(&new.config);
                (outcome.plugins, outcome.errors) =
                    supervisor.apply(&new.config, &new.raw, plan.shared);
            }
            None if crate::plugins::enabled_plugins(&new.config)
                .next()
                .is_some() =>
            {
                outcome
                    .errors
                    .push("plugins need the control socket, which is unavailable".into())
            }
            None => {}
        }
    }
    *current = new;
    Ok(outcome)
}

/// Replaces this worker with a fresh one, same executable and arguments, once
/// it has stopped its plugins and released its socket and lock.
fn restart_worker(reason: &str) -> Result<()> {
    eprintln!("Config changed ({reason}); the worker restarts to apply it");
    let current = std::env::current_exe()?;
    let text = current.to_string_lossy();
    let current = PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(&text));
    let error = Process::new(&current)
        .args(std::env::args_os().skip(1))
        .exec();
    Err(error).context("Restart the worker")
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
        if !crate::agents::harness::capabilities(&entry.provider).launchable {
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

/// The processes whose turn the last listing saw running, kept so a worker that
/// restarts, as a deploy does, tells of a turn that ended while it was down.
const RUNNING_FILE: &str = "running.json";
/// How often the kept list is rewritten while unchanged, proving it current.
const RUNNING_REFRESH: Duration = Duration::from_secs(60);
/// How old a kept list a starting worker still takes.
const RUNNING_FRESH_MS: i64 = 5 * 60_000;
/// The most running processes kept, within the state file's bound.
const RUNNING_KEPT: usize = 32;

#[derive(Default, Serialize, Deserialize)]
struct Running {
    saved_ms: i64,
    processes: Vec<String>,
}

/// Alerts from observed agent state, for harnesses whose turns record no hook
/// activity. A hook alert for the same conversation wins.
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
    /// It is the Master.
    master: bool,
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
    /// Its entry in the worker's notifications, which plugins push once due.
    notice: Option<u64>,
}

/// A due alert: its message, until when it is worth sending, and its entry
/// in the worker's notifications.
type Released = (Arc<Message>, Instant, Option<u64>);

impl Awaiting {
    fn hold(
        &mut self,
        (key, updated_ms): (String, i64),
        message: Arc<Message>,
        deadline: Instant,
        notice: Option<u64>,
        now: Instant,
    ) {
        self.held.push(Held {
            until: now + SHOWN_WAIT,
            key,
            updated_ms,
            message,
            deadline,
            notice,
        });
    }

    /// The alerts to send now, with their deadlines: shown, out of time, or
    /// with no plugin to wait for (`shown` answers none).
    fn released(
        &mut self,
        now: Instant,
        shown: impl Fn(&str, i64) -> Option<bool>,
    ) -> Vec<Released> {
        let mut released = Vec::new();
        self.held.retain(|held| {
            let ready = now >= held.until || shown(&held.key, held.updated_ms) != Some(false);
            if ready {
                released.push((held.message.clone(), held.deadline, held.notice));
            }
            !ready
        });
        released
    }
}

impl Transitions {
    /// A starting worker's: the turns its predecessor saw running, when it kept
    /// them recently, are its first listing's previous state; otherwise that
    /// listing is a baseline.
    fn resumed(kept: Option<Running>, now_ms: i64) -> Self {
        let states = kept
            .filter(|kept| (0..RUNNING_FRESH_MS).contains(&now_ms.saturating_sub(kept.saved_ms)))
            .map(|kept| {
                kept.processes
                    .into_iter()
                    .map(|process| (process, ("running".to_owned(), false)))
                    .collect()
            });
        Self {
            states,
            ..Self::default()
        }
    }

    /// The processes whose turn runs now, to keep across a restart.
    fn running(&self) -> Vec<String> {
        let mut running: Vec<String> = self
            .states
            .iter()
            .flatten()
            .filter(|(_, (state, _))| state == "running")
            .map(|(process, _)| process.clone())
            .collect();
        running.sort();
        running.truncate(RUNNING_KEPT);
        running
    }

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
            if !crate::agents::harness::capabilities(provider).launchable {
                continue;
            }
            let state = agent["state"].as_str().unwrap_or("").to_owned();
            let question = agent["question_pending"].as_bool().unwrap_or(false);
            let previous = self.states.as_ref().and_then(|states| states.get(process));
            // Unknown, as while a helper or the worker restarts, is no change:
            // the last known state holds, so a turn that ends meanwhile is told.
            if state == "unknown"
                && let Some(previous) = previous
            {
                states.insert(process.to_owned(), previous.clone());
            } else if let Some((was, asked)) = previous {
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
                        now + crate::worker::timer("ALERT_HOLD", HOLD),
                        Observed {
                            process: process.to_owned(),
                            provider: provider.to_owned(),
                            session: agent["session_id"].as_str().unwrap_or("").to_owned(),
                            project: agent["project"].as_str().unwrap_or("").to_owned(),
                            master: agent["master"] == true,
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
            states
                .entry(process.to_owned())
                .or_insert((state, question));
            listed.insert(
                process.to_owned(),
                Observed {
                    process: process.to_owned(),
                    provider: provider.to_owned(),
                    session: agent["session_id"].as_str().unwrap_or("").to_owned(),
                    project: agent["project"].as_str().unwrap_or("").to_owned(),
                    master: agent["master"] == true,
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
        // A process a listing missed while it still runs keeps its state.
        for (process, previous) in self.states.take().into_iter().flatten() {
            if !states.contains_key(&process) && !process_gone(&process) {
                states.insert(process, previous);
            }
        }
        // The first listing is a baseline, but for the turns kept running: a
        // restart never replays old turns.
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
        let repeat = crate::worker::timer("ALERT_REPEAT", REPEAT);
        self.recent
            .retain(|_, at| now.saturating_duration_since(*at) < repeat);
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
    fn from_entry(entry: &Entry, master: Option<&str>, settings: &Settings) -> Option<Self> {
        let key = vendetta_protocol::conversation_key(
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
            crate::agents::master_start::is_master(master, &entry.project, &entry.cwd),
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
            (None, _) => format!("Vendetta · {provider} {event}"),
        };
        let mut body = reply
            .filter(|_| activity == Activity::Completed)
            .unwrap_or_default()
            .to_owned();
        if body.trim().is_empty() {
            body.clear();
            body.push_str("Open Vendetta to view the session.");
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

impl Message {
    /// What plugins that deliver alerts, such as ntfy, send: private by
    /// default as `[notifications]` says, and until when it is worth sending.
    fn push(&self, deadline: Instant) -> serde_json::Value {
        let expires_ms = chrono::Utc::now().timestamp_millis()
            + i64::try_from(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis(),
            )
            .unwrap_or(i64::MAX / 2);
        serde_json::json!({"title": self.title, "body": self.body, "chat": self.chat,
            "expires_ms": expires_ms})
    }
}

fn provider_label(provider: &str) -> Option<&'static str> {
    let harness = crate::agents::harness::registry::get(provider)?;
    harness
        .capabilities
        .launchable
        .then_some(harness.declaration.name.as_str())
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

/// The desktop's notifier; plugins deliver everywhere else.
struct Desktop {
    executable: PathBuf,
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

/// Characters of a final reply an alert shows; phones and lock screens show less.
const REPLY_CHARS: usize = 400;
/// How long an alert waits for its reply's text; past it, it goes without.
const REPLY_WAIT: Duration = Duration::from_secs(2);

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
    // This loop waits on no harness: its own thread reads, for at most a while.
    let (provider, session_id, hint) = (
        provider.to_owned(),
        session_id.to_owned(),
        hint.map(Path::to_path_buf),
    );
    let entries = crate::agents::harness_link::within(REPLY_WAIT, move || {
        crate::agents::transcripts::history(&provider, &session_id, hint.as_deref(), 1, false)
    })?
    .ok()??;
    let last = entries.last().filter(|entry| !entry.owner)?;
    if chrono::Utc::now().timestamp_millis() - last.ts_ms > 5 * 60 * 1000 {
        return None;
    }
    let anchor = last
        .anchor
        .clone()
        .unwrap_or_else(|| vendetta_protocol::reference::reply_anchor(&last.text));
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
        let Some((machine, _)) = vendetta_protocol::machine_identity(process) else {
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
    vendetta_protocol::process_identity(process).is_some_and(|(boot, _, pid, start)| {
        boot != vendetta_ui_common::process::boot_id()
            || crate::agents::discovery::process_start(pid) != start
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
    /// It is the Master.
    master: bool,
    pane: &'a str,
    session: &'a str,
    session_file: Option<&'a Path>,
    detail: &'a str,
    updated_ms: i64,
    /// How long its alert stays worth sending.
    expiry: Duration,
}

/// An alert for the owner: what the HUD shows and what is held for the
/// desktop and the plugins that push it.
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
    /// The project that holds the Master, when there is one.
    master: Option<&'static str>,
    control: Option<&'a Server>,
    relay: Option<&'a Relay<Alert>>,
    feed: Option<&'a crate::agents::command_feed::Feed>,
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
        if happened.activity == Activity::Completed && crate::agents::relay::quiet(&happened.key) {
            return true;
        }
        let mutes = crate::agents::mutes::current();
        let muted = crate::agents::mutes::muted(&mutes, &happened.key, &happened.process);
        let managers: Vec<String> = if muted {
            let teams = crate::agents::teams::current();
            let mut managers = teams.managers_of(&happened.key);
            if managers.is_empty() {
                managers = teams.managers_of(&happened.process);
            }
            managers.into_iter().map(str::to_owned).collect()
        } else {
            Vec::new()
        };
        let manager = (!managers.is_empty()).then_some(());
        let master = happened.master;
        // While a device is in command mode, the Master hears of it too.
        let feed = self
            .feed
            .filter(|_| crate::agents::command_feed::devices() > 0)
            .filter(|_| {
                let teams = crate::agents::teams::current();
                let keys = [happened.key.as_str(), happened.process.as_str()];
                let scope = crate::agents::command_feed::Scope {
                    master,
                    member: keys.iter().any(|key| !teams.managers_of(key).is_empty()),
                    manager: keys.iter().any(|key| teams.is_manager(key)),
                    muted,
                };
                crate::agents::command_feed::covered(kind, scope)
            });
        // The owner hears of no exit, and of nothing a muted agent with no
        // manager does.
        if muted && manager.is_none() || exited && manager.is_none() {
            if let Some(feed) = feed {
                feed.tell(self.feed_event(&happened, kind, String::new(), String::new()));
            }
            return true;
        }
        let wanted = self.control.is_some_and(Server::notifications_wanted);
        let reply = (happened.activity == Activity::Completed
            && (self.settings.include_reply || wanted || manager.is_some() || feed.is_some()))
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
                let hud = hud_notice(
                    happened.provider,
                    happened.activity,
                    (happened.title, happened.project, happened.pane),
                    master,
                    &text,
                );
                Some(Alert {
                    key: happened.key.clone(),
                    updated_ms: happened.updated_ms,
                    message: Arc::new(message),
                    hud,
                    expiry: happened.expiry,
                })
            })
            .flatten();
        if let Some(feed) = feed {
            feed.tell(self.feed_event(&happened, kind, text.clone(), anchor.clone()));
        }
        match (manager, self.relay) {
            (Some(()), Some(relay)) => {
                // Only the owner answers an approval: it alerts them as well as the managers.
                let (alert, owner) = if kind == relay::Kind::Approval {
                    (None, alert)
                } else {
                    (alert, None)
                };
                if let Some(owner) = owner {
                    self.alert_owner(owner, awaiting);
                }
                let event = relay::Event {
                    managers,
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

    /// The event as the command feed tells the Master of it.
    fn feed_event(
        &self,
        happened: &Happened,
        kind: relay::Kind,
        text: String,
        anchor: String,
    ) -> relay::Event<()> {
        relay::Event {
            managers: Vec::new(),
            member: happened.key.clone(),
            process: happened.process.clone(),
            title: happened.title.to_owned(),
            provider: happened.provider.to_owned(),
            project: happened.project.to_owned(),
            kind,
            text,
            anchor,
            at_ms: happened.updated_ms,
            fallback: None,
        }
    }

    fn alert_owner(&self, alert: Alert, awaiting: &mut Awaiting) {
        let notice = alert
            .hud
            .zip(self.control)
            .and_then(|(notice, control)| control.notify(notice));
        let now = Instant::now();
        awaiting.hold(
            (alert.key, alert.updated_ms),
            alert.message,
            now + alert.expiry,
            notice,
            now,
        );
    }
}

/// What an agent asks or reports, unless it marks a native bridge's own
/// records (`{id}-native-{state}`).
fn asked(detail: &str) -> &str {
    let native = detail.split_once("-native-").is_some_and(|(id, state)| {
        !id.is_empty() && vendetta_harness::native::STATES.contains(&state)
    });
    if native { "" } else { detail }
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
    vendetta_protocol::reference::conversation_hash(key)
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
        "--app-name=vendetta",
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

impl Desktop {
    fn configured(settings: &Settings) -> Result<Option<Self>> {
        if !settings.desktop {
            return Ok(None);
        }
        Ok(Some(Self {
            executable: executable(DESKTOP)?,
        }))
    }

    fn deliver(&self, message: &Message, deadline: Instant, stop: &AtomicBool) -> bool {
        let mut process = Process::new(&self.executable);
        desktop_arguments(&mut process, message);
        let deadline = deadline.min(Instant::now() + Duration::from_secs(3));
        run_child(&mut process, deadline, stop)
    }
}

fn run_child(process: &mut Process, deadline: Instant, stop: &AtomicBool) -> bool {
    if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
        return false;
    }
    process
        .stdin(Stdio::null())
        .stdout(Stdio::null())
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
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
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
        if let Some(desktop) = Desktop::configured(settings)? {
            dispatcher.lanes.push(spawn_lane(
                "desktop",
                dispatcher.stop.clone(),
                move |message, deadline, stop| desktop.deliver(message, deadline, stop),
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
mod tests;
