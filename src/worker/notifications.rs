//! The resident worker: what each alert pushes, and plugin lifetime and status.

use crate::control::server::Server;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::Read,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    sync::{Arc, mpsc::Receiver},
    thread,
    time::{Duration, Instant},
};
use vendetta_agents::agents::history::{self, Activity, Entry};
use vendetta_agents::agents::relay::{self, Relay};
use vendetta_base::config::Config;
pub(crate) use vendetta_base::files::replaced_binary;
use vendetta_base::settings::notifications::visible;
pub(crate) use vendetta_base::settings::notifications::{Settings, validate};
use vendetta_base::worker_state::{Paths, WorkerState, stop};
use vendetta_plugins::Supervisor;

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
const MAX_FILES: usize = 4096;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ENTRY_BYTES: usize = 16 * 1024;
const MAX_SEEN: usize = 16_384;
// State files must never follow a symlink supplied by another process.
const NOFOLLOW: i32 = libc::O_NOFOLLOW;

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
    /// Send a test alert through every plugin that delivers alerts;
    /// fail if any of them fails.
    Test,
    /// What holds the running worker's heap: glibc's counts, then the code
    /// that allocated what is live, sampled, largest first.
    Memory {
        /// How many places to list.
        #[arg(long, default_value_t = 15)]
        top: usize,
        /// Print the worker's answer as JSON, its frames unnamed.
        #[arg(long)]
        json: bool,
    },
}

pub(crate) fn command(
    config: Option<PathBuf>,
    socket: Option<PathBuf>,
    command: Command,
) -> Result<()> {
    let paths = Paths::new()?;
    match command {
        Command::Stop => stop(&paths),
        Command::Status => status(&paths),
        Command::Start => {
            let settings = Config::load(config.clone())?;
            ensure_worker_enabled(&settings)?;
            start(&paths, config, socket)
        }
        Command::Memory { top, json } => memory(top, json),
        Command::Run { startup_id } => {
            vendetta_protocol::heap::start();
            vendetta_protocol::exit_on_panic();
            let settings = Config::load(config.clone())?;
            ensure_worker_enabled(&settings)?;
            run(&paths, vendetta_base::config::path(config)?, startup_id)
        }
        Command::Test => {
            let config = Config::load(config)?;
            let settings = &config.notifications;
            validate(settings)?;
            let mut failed = Vec::new();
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
            for (name, plugin) in vendetta_plugins::enabled_plugins(&config.plugins) {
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

/// Prints `worker_memory`: each place with its frames named by `addr2line`
/// from the binaries' symbols, the allocator's own frames left out.
fn memory(top: usize, json: bool) -> Result<()> {
    let report: vendetta_protocol::heap::Report =
        vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "notify-memory")
            .context("No worker runs; start it with `vendetta notify start`")?
            .request(&vendetta_protocol::rpc::control::WorkerMemory { top: Some(top) })?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let mb = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    println!(
        "heap: {:.1} MB in use, {:.1} MB free inside it, {:.1} MB in mappings of their own",
        mb(report.in_use),
        mb(report.free),
        mb(report.mapped)
    );
    if !report.sampling {
        println!("This worker does not sample its heap.");
        return Ok(());
    }
    let sampled: u64 = report.sites.iter().map(|site| site.bytes).sum();
    println!(
        "top {} places, {:.1} MB of the sampled heap:",
        report.sites.len(),
        mb(sampled)
    );
    let names = name_frames(&report.sites);
    for site in &report.sites {
        println!("\n{:7.1} MB  {} samples", mb(site.bytes), site.samples);
        let names: Vec<&str> = site
            .frames
            .iter()
            .map(|frame| names.get(frame).map_or(frame.as_str(), String::as_str))
            .filter(|name| !name.contains("vendetta_protocol::heap"))
            .collect();
        // What was allocated, then the Vendetta code that asked for it.
        if let Some(first) = names.first() {
            println!("    {}", shorten(first));
        }
        for name in names.iter().skip(1).filter(|name| ours(name)).take(6) {
            println!("    {}", shorten(name));
        }
    }
    Ok(())
}

/// Whether a frame is Vendetta's own code, not a library's or the standard one.
fn ours(name: &str) -> bool {
    let path = name.trim_start_matches('<');
    path.starts_with("vendetta")
}

/// A frame's name cut to one line.
fn shorten(name: &str) -> String {
    const WIDTH: usize = 160;
    if name.chars().count() <= WIDTH {
        return name.to_owned();
    }
    let cut: String = name.chars().take(WIDTH).collect();
    format!("{cut}…")
}

/// `PATH+0xADDRESS` to its function's name, each file's frames in one `addr2line`.
fn name_frames(
    sites: &[vendetta_protocol::heap::Site],
) -> std::collections::HashMap<String, String> {
    let mut by_file: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for frame in sites.iter().flat_map(|site| &site.frames) {
        if let Some((path, address)) = frame.rsplit_once('+') {
            by_file.entry(path).or_default().push(address);
        }
    }
    let mut names = std::collections::HashMap::new();
    for (path, mut addresses) in by_file {
        addresses.sort_unstable();
        addresses.dedup();
        let Ok(out) = std::process::Command::new("addr2line")
            .args(["-f", "-C", "-e", path])
            .args(&addresses)
            .stderr(std::process::Stdio::null())
            .output()
        else {
            break;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = text.lines().collect();
        for (address, pair) in addresses.iter().zip(lines.chunks(2)) {
            if pair[0] != "??" {
                names.insert(format!("{path}+{address}"), pair[0].to_owned());
            }
        }
    }
    names
}

/// The worker serves the chooser and plugins even with no alert backend.
fn ensure_worker_enabled(config: &Config) -> Result<()> {
    validate(&config.notifications)
}

/// Whether `id` has the shape [`vendetta_protocol::process::uuid`] gives:
/// lowercase hex in groups of 8-4-4-4-12.
fn valid_id(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| {
            group
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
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

/// Starts `notify run` detached, with the `--config` and `--socket` it was
/// given, so a restart from its command line starts the same worker.
fn start(paths: &Paths, config: Option<PathBuf>, socket: Option<PathBuf>) -> Result<()> {
    let _launch = paths.launch_lock()?;
    if paths.worker_lock()?.is_none() {
        println!(
            "Notification worker is already running; stop it before changing its configuration"
        );
        return Ok(());
    }
    let id = vendetta_protocol::process::uuid()?;
    let log = paths.open("worker.log", true)?;
    log.set_len(0)?;
    let mut process = Process::new(std::env::current_exe()?);
    if let Some(socket) = socket {
        process.arg("--socket").arg(socket);
    }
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

fn status(paths: &Paths) -> Result<()> {
    if paths.lock("worker.lock")?.is_some() {
        println!("Notification worker is stopped");
    } else if let Some(state) = paths.load::<WorkerState>("status.json")? {
        println!(
            "Notification worker {} (PID {}; plugins: {})",
            if state.ready { "running" } else { "starting" },
            state.pid,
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
        if let Some(installed) = replaced_binary(state.pid) {
            println!(
                "It runs a vendetta that an install has since replaced at {}: restart it to \
                 run the installed one (systemctl --user restart vendetta-notify, or vendetta \
                 notify stop, then start)",
                installed.display()
            );
        }
        let stale = vendetta_people::people::sandboxes::attach::stale_panes();
        if !stale.is_empty() {
            let pids: Vec<String> = stale.iter().map(|(pid, _)| pid.to_string()).collect();
            println!(
                "{} sandbox attach pane{} (PID {}) run{} a vendetta an install has since \
                 replaced, from a build that cannot run the installed one in place: close \
                 each pane and open its sandbox again",
                stale.len(),
                if stale.len() == 1 { "" } else { "s" },
                pids.join(", "),
                if stale.len() == 1 { "s" } else { "" },
            );
        }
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

pub(crate) fn run(
    paths: &Paths,
    config_path: Option<PathBuf>,
    startup_id: Option<String>,
) -> Result<()> {
    // A native bridge's helper could bind no socket under a longer one; a
    // worker that never runs one, as most tests', still works.
    if let Err(error) =
        vendetta_harness::native::check_directory(&vendetta_harness::native::directory()?)
    {
        eprintln!("{error:#}");
    }
    crate::plugins::install::first_party::warn_unusable_programs("the worker");
    // The file it watches: the one it loaded, else where one would be.
    let watched = match &config_path {
        Some(path) => path.clone(),
        None => std::path::absolute(vendetta_base::config::default_path())?,
    };
    let mut current = crate::worker::config_reload::Loaded::read(&watched)?;
    vendetta_base::settings::placement::warn_ignored(
        &vendetta_base::settings::placement::own_rules(&watched),
        current.config.coordinator.is_some(),
    );
    vendetta_base::placement::configure(&current.config);
    // The loop's sleep: `vendetta notify stop` (stop.json) wakes it, as do a
    // config trigger and a plugin's health, which it acts on at once.
    let mut stopping = vendetta_base::file_wake::Wake::named("stop.json");
    let nudge = stopping.nudge();
    let triggers = crate::worker::config_reload::start(watched.clone(), nudge.clone())?;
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
    let id = startup_id.map_or_else(vendetta_protocol::process::uuid, Ok)?;
    ensure!(valid_id(&id), "Invalid notification startup identifier");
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
        plugins: BTreeMap::new(),
    };
    paths.save("status.json", &state)?;
    let supervision = crate::plugins::supervision()
        .with_health_changed(std::sync::Arc::new(move || nudge.wake()));
    let plugins_enabled = vendetta_plugins::enabled_plugins(&config.plugins)
        .next()
        .is_some();
    let control = match Server::start(config.tmux_socket(), supervision.clone()) {
        Ok(server) => {
            server.offer_actions(crate::chooser::shortcut::actions(config_path.as_deref())?);
            // Project sandboxes: linked here, listed and reached through this socket.
            if vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV).is_none() {
                vendetta_people::people::sandboxes::link::start(
                    config_path.clone(),
                    server.publisher(),
                );
                // People on this host: links to their workers, and theirs to this one.
                vendetta_people::people::peers::start(server.peer_context(config.tmux_socket()));
                // Jobs the apps start: instances and sandbox projects.
                vendetta_people::people::admin::start(server.publisher());
                // The coordinator this worker joined, if any.
                crate::worker::credentials::install(server.publisher());
                vendetta_people::secrets::worker()
                    .install_synced(std::sync::Arc::new(crate::worker::credentials::Page));
                crate::worker::coordinator::start(
                    config_path.clone(),
                    server.publisher(),
                    server.fleet_hooks(),
                );
            }
            // [owner] agents_may, confirmed on a card in an agent's chat.
            vendetta_people::secrets::worker()
                .install_owner_agents(std::sync::Arc::new(crate::control::delegated::Card));
            // What the admin gives this person, on their Connections.
            crate::worker::own_ui::start(server.publisher());
            vendetta_base::serving();
            // The sharing store, whoever wrote it: `sharing` when it changed.
            vendetta_people::people::sharing::watch(server.publisher());
            // Which targets take the coordinator's Claude login: their sockets here.
            crate::worker::proxies::watch();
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
                &config.plugins,
                &current.raw,
                server.path(),
                config_path.as_deref(),
                &supervision,
                crate::builtin_commands(),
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
    let mut awaiting = Awaiting::default();
    let listings = control.as_ref().map(Server::watch_agents);
    // A muted member's alerts go to its manager, through the control socket.
    let relay = match &control {
        Some(_) => Some(Relay::start(config.tmux_socket())?),
        None => None,
    };
    // While a device is in command mode, the Master hears of the owner's agents.
    let feed = match &control {
        Some(_) => Some(vendetta_agents::agents::command_feed::Feed::start(
            config.tmux_socket(),
        )?),
        None => None,
    };
    // The owner's `[auto_delete]`, reread each pass: a pass deletes nothing while it is off.
    vendetta_agents::agents::auto_delete::start(config.tmux_socket())?;
    // `[harnesses] resume_after_limit`, reread each check.
    vendetta_agents::agents::limit_resume::start(
        config.tmux_socket(),
        control.as_ref().map(Server::scans),
    )?;
    // A refused login renewed since, and `[harnesses] restart_stale_when_idle`.
    vendetta_agents::agents::restarts::start(
        config.tmux_socket(),
        control.as_ref().map(Server::scans),
    )?;
    // First messages and briefs the last worker held and never sent.
    vendetta_agents::agents::held::recover();
    // Private folders `vendetta secret exec` left when killed.
    vendetta_secrets::sweep::start()?;
    // Project files' declared agents and schedules, kept running and in step.
    if let Some(server) = &control {
        vendetta_projects::projects::reconcile::start(
            config.tmux_socket(),
            server.agent_watcher(),
            server.owner_alert(),
        )?;
        vendetta_people::secrets::start(server.owner_alert(), config.tmux_socket())?;
        vendetta_agents::agents::annotations::publish_with(server.publisher());
        vendetta_agents::agents::pictures::publish_with(server.publisher());
        // The Secrets settings page; a sandbox's agents use their host's.
        if vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV).is_none() {
            let supervision = supervision.clone();
            let publish = server.publisher();
            vendetta_people::secrets::start_page(
                move || supervision.chat_approvers(),
                move || crate::worker::own_ui::republished(&publish),
            );
        }
    }
    let directory = history::directory();
    // The loop wakes with every change in the state folder, many a second
    // while agents work; the history folder's ~1,400 journals are listed
    // again only once it changed (a hook journal unchanged is skipped anyway).
    let mut history_changes = vendetta_base::file_wake::Changes::default();
    vendetta_agents::agents::harness_link::forbid_calls_on_this_thread();
    // `vendetta notify stop` is answered at once, not at the loop's next tick.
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
                crate::worker::config_reload::Trigger::Rescan => {
                    if let Some(supervisor) = supervisor.as_mut() {
                        rescan(&current, supervisor);
                    }
                    continue;
                }
            };
            let result = reload(&watched, &mut current, supervisor.as_mut());
            match &result {
                Ok(outcome) => {
                    if asked.is_some() || !outcome.sections.is_empty() {
                        eprintln!("{}", outcome.summary());
                    }
                    // Plugins it now turns on and this worker lacks are read now,
                    // not at the install pass's next tick.
                    if outcome.sections.contains("plugins") {
                        crate::plugins::install::auto::reconcile_soon();
                    }
                    reported = None;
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
                        .map(|outcome| outcome.answer())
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
        if history_changes.maybe(&directory) {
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
                    // Named by its project's record, which a worktree shares.
                    let shown = vendetta_projects::projects::registry::shown_name(&entry.cwd)
                        .unwrap_or_else(|| entry.project.clone());
                    let process = vendetta_protocol::process_key(
                        &entry.boot,
                        &entry.provider,
                        entry.pid,
                        &entry.process_start,
                    );
                    let title = shown_title(&entry.title, &key, transitions.listed.get(&process));
                    let happened = Happened {
                        process,
                        key: key.clone(),
                        provider: &entry.provider,
                        activity,
                        title: &title,
                        project: &shown,
                        master: vendetta_agents::agents::master_start::is_master(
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
                        background: entry
                            .background
                            .iter()
                            .filter(|work| work["serving"] != true)
                            .count(),
                        // A host agent: the host's mutes say.
                        muted: false,
                    };
                    // A turn told its managers while background work runs holds back
                    // nothing: the owner hears of it once that work ends.
                    let early = happened.background > 0;
                    let at_ms = happened.updated_ms;
                    if router.route(happened, &mut awaiting) && !early {
                        transitions.alerted(Some(chat_link(&key)), Instant::now(), at_ms);
                    }
                },
            )?;
        }
        // Sandboxes' agents, as their own workers saw them: routed here, as
        // hook records are, so a turn shorter than a listing is not missed.
        for entry in vendetta_people::people::sandboxes::link::take_activity() {
            // As the host lists it: whether it is a person's Master, its pane.
            let listed = transitions.listed.get(&entry.process_key);
            let (master, pane) = listed.map_or((false, String::new()), |listed| {
                (listed.master, listed.pane.clone())
            });
            // Muted as its own worker routed it, or as the host lists it.
            let muted = entry.route.muted || listed.is_some_and(|listed| listed.muted);
            let happened = Happened {
                process: entry.process_key.clone(),
                key: entry.conversation_key.clone(),
                provider: &entry.provider,
                activity: sandbox_activity(entry.kind),
                title: &entry.title,
                project: &entry.project,
                master,
                pane: &pane,
                session: "",
                session_file: None,
                detail: &entry.text,
                updated_ms: entry.at_ms,
                expiry: EXPIRY,
                background: 0,
                muted,
            };
            if router.route(happened, &mut awaiting) {
                transitions.alerted(
                    Some(chat_link(&entry.conversation_key)),
                    Instant::now(),
                    entry.at_ms,
                );
            }
        }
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
                    background: alert.background,
                    muted: alert.muted,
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
            vendetta_protocol::scaled(POLL)
        } else {
            SHOWN_POLL
        };
        stopping.watch(&state_dir);
        stopping.sleep(Instant::now(), Instant::now() + poll);
    }
    // A call as the plugins stop (a client's listing reading titles) must not
    // wait for an on-demand harness that will not start again.
    vendetta_agents::agents::harness_plugins::stopping();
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
/// Starts the plugins `current` runs that can run now and did not, as a
/// shipped one whose binary was just installed; the rest are left be.
fn rescan(
    current: &crate::worker::config_reload::Loaded,
    supervisor: &mut Supervisor,
) -> vendetta_plugins::Changes {
    let (changes, errors) = supervisor.apply(&current.config.plugins, &current.raw, false);
    if !changes.started.is_empty() {
        eprintln!("Plugins installed: started {}", changes.started.join(", "));
    }
    for error in errors {
        eprintln!("Plugins installed: {error}");
    }
    changes
}

fn reload(
    watched: &Path,
    current: &mut crate::worker::config_reload::Loaded,
    supervisor: Option<&mut Supervisor>,
) -> Result<crate::worker::config_reload::Outcome> {
    let new = crate::worker::config_reload::Loaded::read(watched)?;
    vendetta_base::settings::placement::warn_ignored(
        &vendetta_base::settings::placement::own_rules(watched),
        new.config.coordinator.is_some(),
    );
    vendetta_base::placement::configure(&new.config);
    crate::control::delegated::forget_removed(&new.config.owner.agents_may);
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
    if plan.master {
        vendetta_agents::agents::master_start::configure(
            &new.config.master,
            new.config.terminal_tmux().socket.as_deref(),
            vendetta_base::config::running().map(Path::to_path_buf),
        )?;
    }
    if plan.harnesses {
        vendetta_agents::agents::harnesses::configure(&new.config.harnesses);
    }
    // Cheap, and read as each reminder is set or due.
    vendetta_agents::agents::relay::configure(&new.config.teams);
    if plan.sections.contains("workflows") {
        vendetta_projects::workflows::configure(&new.config.workflows);
    }
    vendetta_agents::agents::terminal::configure_plugins(&new.config.plugins);
    vendetta_agents::agents::pictures::configure(&new.config.plugins);
    vendetta_people::claude_proxy::configure(&new.config.claude);
    if plan.launch {
        vendetta_agents::agents::terminal::configure(&new.config.launch);
    }
    if plan.shared || plan.sections.contains("plugins") {
        match supervisor {
            Some(supervisor) => {
                crate::plugins::configure_harnesses(&new.config);
                (outcome.plugins, outcome.errors) =
                    supervisor.apply(&new.config.plugins, &new.raw, plan.shared);
            }
            None if vendetta_plugins::enabled_plugins(&new.config.plugins)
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
        if !vendetta_agents::agents::harness::capabilities(&entry.provider).launchable {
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

/// The state transitions give an agent running only for the background work its
/// ended turn left.
const BACKGROUND: &str = "background";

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
    /// The latest alert by app link hash: when it was processed, and when
    /// its event happened (0 when unknown).
    recent: HashMap<String, (Instant, i64)>,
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
    /// A finished turn's background work still running.
    background: usize,
    /// A sandbox's agent its sandbox mutes, as the listing says (#262).
    muted: bool,
}

/// Due alerts held until a plugin that shows agents' replies, the app, shows
/// their chat as listed when they fired, or [`SHOWN_WAIT`] passes.
#[derive(Default)]
struct Awaiting {
    held: Vec<Held>,
    /// What sandboxes' agents may still alert the owner of.
    budget: SandboxBudget,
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
            if !vendetta_agents::agents::harness::capabilities(provider).launchable {
                continue;
            }
            // Another worker's agent, listed with a coordinator: its own worker
            // alerts the owner and tells its managers. Told here too, a manager
            // heard each of its turns twice, the second under a key no `ack` settled.
            if vendetta_protocol::worker_identity(process).is_some()
                || vendetta_protocol::worker_identity(key).is_some()
            {
                continue;
            }
            let sandboxed = vendetta_protocol::sandbox_identity(process).is_some();
            // Running only for background work its ended turn left: its own state,
            // whose start is the turn's end.
            let jobs = agent["background"]["jobs"].as_u64();
            let state = match agent["state"].as_str().unwrap_or("") {
                "running" if jobs.is_some() => BACKGROUND.to_owned(),
                state => state.to_owned(),
            };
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
                    "limited" if was != "limited" => Some(Activity::Limited),
                    "input" if question && !(was == "input" && *asked) => Some(Activity::Input),
                    BACKGROUND if was == "running" => Some(Activity::Completed),
                    "idle" | "input"
                        if (was == "running" || was == BACKGROUND) && detail != "Interrupted" =>
                    {
                        Some(if detail.starts_with("Agent error") {
                            Activity::Error
                        } else {
                            Activity::Completed
                        })
                    }
                    _ => None,
                };
                // A sandbox's agent: the sandbox's activity feed tells it
                // (`take_activity`). Told here too, a manager heard its turn twice,
                // once under each project name, whenever the feed came after the hold.
                if let Some(activity) = activity.filter(|_| !sandboxed) {
                    self.pending.push((
                        now + vendetta_protocol::timer("ALERT_HOLD", HOLD),
                        Observed {
                            process: process.to_owned(),
                            provider: provider.to_owned(),
                            session: agent["session_id"].as_str().unwrap_or("").to_owned(),
                            project: shown_project(agent),
                            master: agent["master"] == true,
                            activity,
                            title: agent["title"].as_str().unwrap_or("").to_owned(),
                            key: key.to_owned(),
                            detail: agent["detail"].as_str().unwrap_or("").to_owned(),
                            pane: agent["pane"].as_str().unwrap_or("").to_owned(),
                            updated_ms: agent["updated_ms"].as_i64().unwrap_or(0),
                            quiet: agent["quiet"] == true,
                            background: if state == BACKGROUND {
                                jobs.unwrap_or(1).max(1) as usize
                            } else {
                                0
                            },
                            // A host agent: the host's mutes say.
                            muted: false,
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
                    project: shown_project(agent),
                    master: agent["master"] == true,
                    activity: Activity::Stopped,
                    title: agent["title"].as_str().unwrap_or("").to_owned(),
                    key: key.to_owned(),
                    detail: String::new(),
                    pane: agent["pane"].as_str().unwrap_or("").to_owned(),
                    updated_ms: 0,
                    quiet: false,
                    background: 0,
                    muted: muted_there(agent),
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

    fn alerted(&mut self, chat: Option<String>, now: Instant, at_ms: i64) {
        if let Some(chat) = chat {
            self.recent.insert(chat, (now, at_ms));
        }
    }

    fn due(&mut self, now: Instant) -> Vec<Observed> {
        let repeat = vendetta_protocol::timer("ALERT_REPEAT", REPEAT);
        self.recent
            .retain(|_, (at, _)| now.saturating_duration_since(*at) < repeat);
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
            // One alert per conversation within the window, by when each
            // happened where both say: a notifier behind under load takes
            // two questions seconds apart at once, and both are news.
            let repeated = self.recent.get(&chat).is_some_and(|(_, at_ms)| {
                *at_ms == 0
                    || observed.updated_ms == 0
                    || observed.updated_ms.abs_diff(*at_ms) < repeat.as_millis() as u64
            });
            if repeated || current.is_none_or(|(state, _)| state == "running") {
                continue;
            }
            // Its managers' early word holds back nobody's alert once the work ends.
            if observed.background == 0 {
                self.recent.insert(chat, (now, observed.updated_ms));
            }
            alerts.push(observed);
        }
        alerts
    }
}

struct Message {
    title: String,
    body: String,
    /// The conversation's app link hash; the key itself never leaves the sandbox.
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
            vendetta_agents::agents::master_start::is_master(master, &entry.project, &entry.cwd),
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
            .filter(|_| matches!(activity, Activity::Completed | Activity::Limited))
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
    fn push(&self, deadline: Instant) -> vendetta_protocol::rpc::plugins::Push {
        let expires_ms = chrono::Utc::now().timestamp_millis()
            + i64::try_from(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis(),
            )
            .unwrap_or(i64::MAX / 2);
        vendetta_protocol::rpc::plugins::Push {
            title: self.title.clone(),
            body: self.body.clone(),
            chat: self.chat.clone(),
            expires_ms,
            test: false,
        }
    }
}

fn provider_label(provider: &str) -> Option<&'static str> {
    let harness = vendetta_base::harnesses::get(provider)?;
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
        Activity::Limited => "hit its usage limit",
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

/// Characters of a final reply an alert shows; phones and lock screens show less.
const REPLY_CHARS: usize = 400;
/// How long an alert waits for its reply's text; past it, it goes without.
const REPLY_WAIT: Duration = Duration::from_secs(2);
/// How long a sandbox agent's reply is read through its link, at most.
const SANDBOX_REPLY_WAIT: Duration = Duration::from_secs(4);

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
    let entries = vendetta_agents::agents::harness_link::within(REPLY_WAIT, move || {
        vendetta_agents::agents::transcripts::history(
            &provider,
            &session_id,
            hint.as_deref(),
            1,
            false,
        )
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

/// The project a listed agent is shown in: its record's name, else its
/// session or folder.
fn shown_project(agent: &serde_json::Value) -> String {
    [&agent["project_name"], &agent["project"]]
        .into_iter()
        .filter_map(serde_json::Value::as_str)
        .find(|name| !name.is_empty())
        .unwrap_or_default()
        .to_owned()
}

/// What the HUD shows of an alert: which agent, in which project and pane,
/// what happened, and all it said or asks, in its Markdown. The worker keeps it
/// in memory only.
fn hud_notice(
    provider: &str,
    activity: Activity,
    (title, project, pane): (&str, &str, &str),
    master: bool,
    text: &str,
) -> Option<vendetta_protocol::rpc::plugins::Notification> {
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
    Some(vendetta_protocol::rpc::plugins::Notification {
        agent,
        project: project.to_owned(),
        pane: pane.to_owned(),
        provider: provider.to_owned(),
        event: event.to_owned(),
        text: shown,
        ..Default::default()
    })
}

/// How many alerts one sandbox's agents may send the owner a minute: a
/// sandbox's agents and states are its own to say, so they are bounded.
const SANDBOX_ALERTS_PER_MINUTE: usize = 6;

#[derive(Default)]
struct SandboxBudget(HashMap<String, std::collections::VecDeque<Instant>>);

impl SandboxBudget {
    fn allow(&mut self, process: &str, now: Instant) -> bool {
        let Some((sandbox, _)) = vendetta_protocol::sandbox_identity(process) else {
            return true;
        };
        let sent = self.0.entry(sandbox.to_owned()).or_default();
        while sent
            .front()
            .is_some_and(|at| now.duration_since(*at) > Duration::from_secs(60))
        {
            sent.pop_front();
        }
        if sent.len() >= SANDBOX_ALERTS_PER_MINUTE {
            return false;
        }
        sent.push_back(now);
        true
    }
}

/// Whether the process a process key names has ended.
/// What a sandbox's activity entry says happened.
fn sandbox_activity(kind: vendetta_protocol::rpc::activity::ActivityKind) -> Activity {
    use vendetta_protocol::rpc::activity::ActivityKind;
    match kind {
        ActivityKind::Finished => Activity::Completed,
        ActivityKind::Question => Activity::Input,
        ActivityKind::Approval => Activity::Approval,
        ActivityKind::Error => Activity::Error,
        ActivityKind::Limited => Activity::Limited,
        ActivityKind::Exited => Activity::Stopped,
    }
}

/// Whether `process` ended: a zombie has, though its parent has not reaped it.
fn process_gone(process: &str) -> bool {
    vendetta_protocol::process_identity(process).is_some_and(|(boot, _, pid, start)| {
        boot != vendetta_ui_common::process::boot_id()
            || vendetta_agents::agents::history::process_exited(pid, start)
    })
}

/// A sandbox's agent its sandbox mutes, as the host's listing shows it. A
/// host agent's mute is the host's mutes' to say, current at each event.
fn muted_there(agent: &serde_json::Value) -> bool {
    agent["muted"] == true
        && agent["process_key"]
            .as_str()
            .is_some_and(|process| vendetta_protocol::sandbox_identity(process).is_some())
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
    /// A finished turn's background work still running, servers aside: only
    /// its managers hear of it now; the owner when that work ends.
    background: usize,
    /// Muted where it runs: a sandbox's agent its sandbox mutes, which the
    /// host's mutes do not hold (an owner's mute of one in no host team is
    /// the sandbox's, #262).
    muted: bool,
}

/// The members an exited manager leaves in its team.
fn members_left(happened: &Happened) -> usize {
    let teams = vendetta_agents::agents::teams::current();
    [&happened.key, &happened.process]
        .iter()
        .map(|key| teams.members(key).len())
        .max()
        .unwrap_or(0)
}

/// The owner's alert that a manager exited with members still in its team.
fn manager_left(happened: &Happened, left: usize, settings: &Settings) -> Alert {
    let name = Some(display_title(happened.title))
        .filter(|name| settings.include_title && !name.is_empty())
        .unwrap_or_else(|| "A manager".into());
    let members = if left == 1 { "1 member" } else { "members" };
    let mut body = format!(
        "{} still in its team. Resume it, or release or delete them.",
        if left == 1 {
            "1 member is".to_owned()
        } else {
            format!("{left} members are")
        }
    );
    if !settings.label.is_empty() {
        body.push('\n');
        body.push_str(settings.label.trim());
    }
    Alert {
        key: happened.key.clone(),
        updated_ms: happened.updated_ms,
        message: Arc::new(Message {
            title: format!("{name} · exited with {members} left"),
            body,
            chat: Some(chat_link(&happened.key)),
        }),
        hud: None,
        expiry: happened.expiry,
    }
}

/// An alert for the owner: what the HUD shows and what is held for the
/// plugins that push it.
struct Alert {
    key: String,
    updated_ms: i64,
    message: Arc<Message>,
    hud: Option<vendetta_protocol::rpc::plugins::Notification>,
    expiry: Duration,
}

/// What a hook record's agent is called: its name, else as the worker last
/// listed it, else the record's title. agy's records carry no title.
fn shown_title(recorded: &str, key: &str, listed: Option<&Observed>) -> String {
    vendetta_agents::agents::names::current()
        .get(key)
        .cloned()
        .or_else(|| listed.map(|listed| listed.title.clone()))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| recorded.to_owned())
}

/// Where an agent's alert goes: to the owner, nowhere when the owner muted
/// it, or to its manager when it is a muted team member.
struct Router<'a> {
    settings: &'a Settings,
    /// The project that holds the Master, when there is one.
    master: Option<&'static str>,
    control: Option<&'a Server>,
    relay: Option<&'a Relay<Alert>>,
    feed: Option<&'a vendetta_agents::agents::command_feed::Feed>,
}

impl Router<'_> {
    /// Whether the event is one that alerts.
    fn route(&self, happened: Happened, awaiting: &mut Awaiting) -> bool {
        let kind = match happened.activity {
            Activity::Completed => relay::Kind::Finished,
            Activity::Input => relay::Kind::Question,
            Activity::Approval => relay::Kind::Approval,
            Activity::Error => relay::Kind::Error,
            Activity::Limited => relay::Kind::Limited,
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
        let mutes = vendetta_agents::agents::mutes::current();
        let muted = happened.muted
            || vendetta_agents::agents::mutes::muted(&mutes, &happened.key, &happened.process);
        let managers: Vec<String> = if muted {
            let teams = vendetta_agents::agents::teams::current();
            let mut managers = teams.managers_of(&happened.key);
            if managers.is_empty() {
                managers = teams.managers_of(&happened.process);
            }
            managers.into_iter().map(str::to_owned).collect()
        } else {
            Vec::new()
        };
        let manager = (!managers.is_empty()).then_some(());
        // A turn that ended with background work still running: its managers hear
        // it finished now; everyone else once that work ends.
        let early = kind == relay::Kind::Finished && happened.background > 0;
        if early && (manager.is_none() || self.relay.is_none()) {
            return false;
        }
        let master = happened.master;
        let activity = self.control.filter(|control| control.activity_wanted());
        let devices = vendetta_agents::agents::command_feed::devices() > 0;
        let scope = (activity.is_some() || devices).then(|| {
            let teams = vendetta_agents::agents::teams::current();
            let keys = [happened.key.as_str(), happened.process.as_str()];
            vendetta_agents::agents::command_feed::Scope {
                master,
                member: keys.iter().any(|key| !teams.managers_of(key).is_empty()),
                manager: keys.iter().any(|key| teams.is_manager(key)),
                muted,
            }
        });
        // While a device is in command mode, the Master hears of it too.
        let feed = self.feed.filter(|_| devices && !early).filter(|_| {
            scope.is_some_and(|scope| vendetta_agents::agents::command_feed::covered(kind, scope))
        });
        // A manager's reply to a team update alerts nobody unless it flagged it.
        let quiet = happened.activity == Activity::Completed
            && vendetta_agents::agents::relay::quiet(
                &happened.key,
                chrono::Utc::now().timestamp_millis(),
            );
        // A manager that exits with members left, in no team itself, tells
        // the owner: nobody else hears of them now.
        if exited && manager.is_none() && !muted && !master {
            let left = members_left(&happened);
            if left > 0 {
                self.alert_owner(manager_left(&happened, left, self.settings), awaiting);
            }
        }
        // The owner hears of no other exit, and of nothing a muted agent with
        // no manager does.
        let silent = quiet || muted && manager.is_none() || exited && manager.is_none();
        let wanted = self.control.is_some_and(Server::notifications_wanted);
        let read = if silent {
            activity.is_some()
        } else {
            self.settings.include_reply
                || wanted
                || manager.is_some()
                || feed.is_some()
                || activity.is_some()
        };
        let reply = (happened.activity == Activity::Completed && read)
            .then(
                || match vendetta_protocol::sandbox_identity(&happened.process) {
                    // A sandbox's transcript is read through its link.
                    Some(_) => vendetta_people::people::sandboxes::route::last_reply(
                        &happened.process,
                        SANDBOX_REPLY_WAIT,
                    ),
                    None => last_final(happened.provider, happened.session, happened.session_file),
                },
            )
            .flatten();
        let (reply, anchor) =
            reply.map_or((None, String::new()), |(text, anchor)| (Some(text), anchor));
        let text = match happened.activity {
            Activity::Completed => reply.clone().unwrap_or_default(),
            _ => asked(happened.detail).to_owned(),
        };
        // Where it went is filled in once the owner and managers are told.
        let recorded = activity.zip(scope).map(|(control, scope)| {
            (
                control,
                activity_entry(&happened, kind, &text, &anchor, scope),
            )
        });
        if silent {
            if let Some(feed) = feed.filter(|_| !quiet) {
                feed.tell(self.feed_event(&happened, kind, String::new(), String::new()));
            }
            if let Some((control, entry)) = recorded {
                control.record_activity(entry);
            }
            return true;
        }
        let alert = (!exited)
            .then(|| {
                // A limit's reset time is no private text: it always goes.
                let excerpt = if happened.activity == Activity::Limited {
                    Some(text.clone())
                } else {
                    reply
                        .as_deref()
                        .filter(|_| self.settings.include_reply)
                        .map(excerpt)
                }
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
        let mut owner_alerted = false;
        let mut relayed = Vec::new();
        match (manager, self.relay) {
            (Some(()), Some(relay)) => {
                // Only the owner answers an approval: it alerts them as well as the managers.
                let (alert, owner) = if kind == relay::Kind::Approval {
                    (None, alert)
                } else if early {
                    // No manager took it: the owner hears once the work ends.
                    (None, None)
                } else {
                    (alert, None)
                };
                if let Some(owner) = owner {
                    owner_alerted = self.alert_owner(owner, awaiting);
                }
                // A turn that ended with background work running waits for the
                // member's next event, or `hold_background`; a turn its managers
                // heard of while its background work ran is not told again when
                // that work ends.
                let hold = early && relay::hold_ms() > 0;
                let told = kind != relay::Kind::Finished
                    || hold
                    || relay::first_telling(&happened.key, &anchor, &text);
                if told {
                    relayed.clone_from(&managers);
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
                        change: None,
                        background: happened.background,
                        hold,
                        superseded: 0,
                        members_left: if exited { members_left(&happened) } else { 0 },
                        fallback: alert,
                    };
                    if let Some(alert) = relay.relay(event) {
                        owner_alerted = self.alert_owner(alert, awaiting);
                    }
                }
            }
            _ => {
                if let Some(alert) = alert {
                    owner_alerted = self.alert_owner(alert, awaiting);
                }
            }
        }
        if let Some((control, mut entry)) = recorded {
            entry.route.owner = owner_alerted;
            entry.route.managers = relayed;
            control.record_activity(entry);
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
            change: None,
            background: happened.background,
            hold: false,
            superseded: 0,
            members_left: 0,
            fallback: None,
        }
    }

    /// Alerts the owner, unless a sandbox's agents spent their budget: it
    /// bounds only what reaches the owner, never a member's report to its
    /// managers (#413). Whether the owner is alerted.
    fn alert_owner(&self, alert: Alert, awaiting: &mut Awaiting) -> bool {
        let now = Instant::now();
        if !awaiting.budget.allow(&alert.key, now) {
            eprintln!("A sandbox's alerts exceed their budget; one was dropped");
            return false;
        }
        let notice = alert
            .hud
            .zip(self.control)
            .and_then(|(notice, control)| control.notify(notice));
        awaiting.hold(
            (alert.key, alert.updated_ms),
            alert.message,
            now + alert.expiry,
            notice,
            now,
        );
        true
    }
}

/// The activity feed's entry for what happened and where it went.
fn activity_entry(
    happened: &Happened,
    kind: relay::Kind,
    text: &str,
    anchor: &str,
    scope: vendetta_agents::agents::command_feed::Scope,
) -> vendetta_protocol::rpc::activity::ActivityEntry {
    use vendetta_protocol::rpc::activity::{ActivityEntry, ActivityKind, ActivityRoute};
    ActivityEntry {
        seq: 0,
        at_ms: happened.updated_ms,
        kind: match kind {
            relay::Kind::Finished => ActivityKind::Finished,
            relay::Kind::Question => ActivityKind::Question,
            relay::Kind::Approval => ActivityKind::Approval,
            relay::Kind::Error => ActivityKind::Error,
            relay::Kind::Limited => ActivityKind::Limited,
            relay::Kind::Exited => ActivityKind::Exited,
        },
        conversation_key: happened.key.clone(),
        process_key: happened.process.clone(),
        provider: happened.provider.to_owned(),
        project: happened.project.to_owned(),
        title: display_title(happened.title),
        text: excerpt(text),
        anchor: anchor.to_owned(),
        route: ActivityRoute {
            owner: false,
            managers: Vec::new(),
            muted: scope.muted,
            member: scope.member,
            manager: scope.manager,
            master: scope.master,
        },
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

#[cfg(test)]
mod tests;
