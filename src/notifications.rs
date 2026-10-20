use crate::{
    config::Config,
    history::{self, Activity, Entry},
};
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::Provider;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions, TryLockError},
    io::{Read, Write},
    net::{Ipv4Addr, Ipv6Addr},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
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
const QUEUE_LIMIT: usize = 32;
const MAX_FILES: usize = 4096;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ENTRY_BYTES: usize = 16 * 1024;
const MAX_SEEN: usize = 16_384;
const MAX_STATE_BYTES: u64 = 4096;
// Linux O_NOFOLLOW: state files must never follow a symlink supplied by another process.
const NOFOLLOW: i32 = 0x20000;

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub desktop: bool,
    pub label: String,
    pub include_title: bool,
    pub ntfy: Option<Ntfy>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ntfy {
    pub url: String,
    #[serde(default)]
    pub token_env: Option<String>,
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
    /// Inspect or retire exact messaging fences offline, without replay.
    Recovery {
        #[command(subcommand)]
        command: RecoveryCommand,
    },
}

#[derive(clap::Subcommand)]
pub enum RecoveryCommand {
    /// List checkpoint revisions and exact operation handles as JSON.
    List,
    /// Retire one supported fence, accepting lost input or an untracked topic.
    Retire {
        #[arg(long)]
        checkpoint: String,
        #[arg(long)]
        revision: String,
        #[arg(long)]
        operation: String,
        #[arg(long, required = true)]
        without_replay: bool,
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

pub fn command(socket: Option<PathBuf>, config: Option<PathBuf>, command: Command) -> Result<()> {
    let paths = Paths::new()?;
    match command {
        Command::Stop => stop(&paths),
        Command::Status => status(&paths),
        Command::Recovery { command } => recovery(&paths, command),
        Command::Start => {
            let settings = Config::load(config.clone())?;
            ensure_worker_enabled(&settings)?;
            start(&paths, socket, config)
        }
        Command::Run { startup_id } => {
            let settings = Config::load(config)?;
            ensure_worker_enabled(&settings)?;
            run(
                &paths,
                socket,
                settings.notifications,
                settings.messaging,
                startup_id,
            )
        }
        Command::Test => {
            let settings = Config::load(config)?.notifications;
            ensure_enabled(&settings)?;
            let dispatcher = Dispatcher::new(&settings)?;
            dispatcher.test(Message {
                title: "Muxscope · Test notification".into(),
                body: "Notification delivery is working.".into(),
            })?;
            println!("Notification test delivered through all configured backends");
            Ok(())
        }
    }
}

fn recovery(paths: &Paths, command: RecoveryCommand) -> Result<()> {
    use crate::messaging::router::recovery;

    match command {
        RecoveryCommand::List => {
            println!(
                "{}",
                serde_json::to_string(&recovery::inspect(&paths.dir)?)?
            );
        }
        RecoveryCommand::Retire {
            checkpoint,
            revision,
            operation,
            without_replay,
        } => {
            ensure!(without_replay, "Retirement requires --without-replay");
            let _launch = paths.launch_lock()?;
            let _worker = paths.lock("worker.lock")?.context(
                "Notification worker is active; stop it before retiring a messaging operation",
            )?;
            let inspection = recovery::retire(&paths.dir, &checkpoint, &revision, &operation)?;
            println!("{}", serde_json::to_string(&inspection)?);
        }
    }
    Ok(())
}

fn ensure_enabled(settings: &Settings) -> Result<()> {
    validate(settings)?;
    ensure!(
        settings.desktop || settings.ntfy.is_some(),
        "No notification backend enabled; configure notifications.desktop or notifications.ntfy"
    );
    Ok(())
}

fn ensure_worker_enabled(config: &Config) -> Result<()> {
    if !config.messaging.enabled() {
        ensure_enabled(&config.notifications)?;
    }
    Ok(())
}

struct Paths {
    dir: PathBuf,
}

impl Paths {
    fn new() -> Result<Self> {
        Self::at(crate::hooks::directory().join("notifications"))
    }

    fn at(dir: PathBuf) -> Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .context("Create notification state directory")?;
        let meta = fs::symlink_metadata(&dir)?;
        ensure!(
            meta.is_dir()
                && meta.uid() == fs::metadata("/proc/self")?.uid()
                && meta.mode() & 0o077 == 0,
            "Notification state directory must be owned by you, not a symlink, and private (mode 0700)"
        );
        Ok(Self { dir })
    }

    fn open(&self, name: &str, create: bool) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(create)
            .create(create)
            .truncate(false)
            .mode(0o600)
            .custom_flags(NOFOLLOW)
            .open(self.dir.join(name))?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == fs::metadata(&self.dir)?.uid()
                && meta.mode() & 0o077 == 0,
            "Notification state files must be private regular files owned by you"
        );
        Ok(file)
    }

    fn lock(&self, name: &str) -> Result<Option<File>> {
        let file = self.open(name, true)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn launch_lock(&self) -> Result<File> {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            if let Some(lock) = self.lock("launch.lock")? {
                return Ok(lock);
            }
            ensure!(
                Instant::now() < deadline,
                "Another notification start/stop command is still in progress"
            );
            thread::sleep(Duration::from_millis(50));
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
    messaging: Option<String>,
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

fn start(paths: &Paths, socket: Option<PathBuf>, config: Option<PathBuf>) -> Result<()> {
    let _launch = paths.launch_lock()?;
    if paths.lock("worker.lock")?.is_none() {
        println!(
            "Notification worker is already running; stop it before changing its configuration or socket filter"
        );
        return Ok(());
    }
    let id = nonce()?;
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
    let deadline = if state.messaging.is_some() {
        Instant::now() + Duration::from_secs(25)
    } else {
        deadline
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
            "Notification worker {} (PID {}; desktop: {}; ntfy: {}; messaging: {})",
            if state.ready { "running" } else { "starting" },
            state.pid,
            state.desktop,
            state.ntfy,
            state.messaging.as_deref().unwrap_or("off")
        );
    } else {
        println!("Notification worker starting (process lock held)");
    }
    Ok(())
}

fn run(
    paths: &Paths,
    socket: Option<PathBuf>,
    settings: Settings,
    messaging: crate::messaging::Settings,
    startup_id: Option<String>,
) -> Result<()> {
    // Detached startup already holds this gate in its parent. Foreground startup
    // takes it itself, so start/stop cannot observe stale state during initialization.
    let mut launch = if startup_id.is_none() {
        Some(paths.launch_lock()?)
    } else {
        None
    };
    let lock = paths
        .lock("worker.lock")?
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
        messaging: messaging.enabled().then(|| "starting".into()),
    };
    paths.save("status.json", &state)?;
    let dispatcher = Dispatcher::new(&settings)?;
    let control = messaging
        .socket
        .clone()
        .or_else(|| socket.clone())
        .and_then(|socket| {
            match crate::control_server::Server::start(socket, Default::default()) {
                Ok(server) => Some(server),
                Err(error) => {
                    eprintln!("Control socket unavailable: {error:#}");
                    None
                }
            }
        });
    let messaging = crate::messaging::Runtime::start(messaging, paths.dir.clone())?;
    let mut scanner = Scanner::new(state.started_ms, socket);
    let directory = history::directory();
    loop {
        if paths
            .load::<String>("stop.json")?
            .is_some_and(|id| id == guard.id)
        {
            break;
        }
        scanner.scan(
            &directory,
            chrono::Utc::now().timestamp_millis(),
            |entry, remaining| {
                if let Some(message) = Message::from_entry(&entry, &settings) {
                    dispatcher.enqueue(Arc::new(message), Instant::now() + remaining, None);
                }
            },
        )?;
        let messaging_status = messaging.as_ref().map(|runtime| runtime.status());
        if !state.ready || state.messaging.as_deref() != messaging_status {
            state.messaging = messaging_status.map(str::to_owned);
            state.ready = true;
            paths.save("status.json", &state)?;
            drop(launch.take());
        }
        thread::sleep(POLL);
    }
    drop(dispatcher);
    drop(messaging);
    drop(control);
    drop(guard);
    Ok(())
}

#[derive(Hash, PartialEq, Eq)]
struct Identity {
    server: String,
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
    socket: Option<PathBuf>,
    files: HashMap<PathBuf, (Fingerprint, u64)>,
    generation: u64,
    seen: HashMap<Identity, i64>,
}

impl Scanner {
    fn new(baseline: i64, socket: Option<PathBuf>) -> Self {
        Self {
            baseline,
            socket,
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
        if let Some(socket) = &self.socket
            && Path::new(entry.namespace()) != socket
        {
            return None;
        }
        if !Provider::parse(&entry.provider)
            .is_some_and(|provider| crate::providers::LAUNCHABLE.contains(&provider))
        {
            return None;
        }
        let bytes = [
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
            server: entry.server.clone(),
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

struct Message {
    title: String,
    body: String,
}

impl Message {
    fn from_entry(entry: &Entry, settings: &Settings) -> Option<Self> {
        let provider = match Provider::parse(&entry.provider)? {
            Provider::Codex => "Codex",
            Provider::Claude => "Claude Code",
            Provider::Omp => "omp",
            Provider::OpenCode => "OpenCode",
            _ => return None,
        };
        let event = match entry.activity? {
            Activity::Input => "needs input",
            Activity::Approval => "needs approval",
            Activity::Completed => "finished",
            Activity::Error => "reported an error",
            _ => return None,
        };
        let mut body = String::new();
        if settings.include_title {
            body.extend(
                entry
                    .title
                    .trim()
                    .chars()
                    .filter(|character| visible(*character))
                    .take(120),
            );
        }
        if body.trim().is_empty() {
            body.clear();
            body.push_str("Open Muxscope to view the session.");
        }
        if !settings.label.is_empty() {
            body.push('\n');
            body.push_str(settings.label.trim());
        }
        Some(Self {
            title: format!("Muxscope · {provider} {event}"),
            body,
        })
    }
}

enum Backend {
    Desktop {
        executable: PathBuf,
    },
    Ntfy {
        executable: PathBuf,
        url: String,
        token: Option<String>,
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
                executable: executable("notify-send")?,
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
                (process, None, Duration::from_secs(3))
            }
            Self::Ntfy {
                executable,
                url,
                token,
            } => {
                let mut process = Process::new(executable);
                // -q MUST be first: never read ~/.curlrc. No -L, actions, or click targets.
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
    // Kill only this delivery child if its worker disappears, including SIGTERM from a
    // service manager. The parent check closes the fork/prctl race. Linux-only by design.
    let parent = std::process::id() as i32;
    unsafe {
        process.pre_exec(move || {
            unsafe extern "C" {
                fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
                fn getppid() -> i32;
            }
            if prctl(1, 9, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if getppid() != parent {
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
            server: "/tmp/test,socket,12,34,boot".into(),
            scope: None,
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
    fn baseline_legacy_and_linked_panes_do_not_generate_notifications() {
        let mut scanner = Scanner::new(1000, Some("/tmp/test,socket".into()));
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
    fn private_journal_admission_uses_public_scope_and_retains_physical_identity() {
        let mut scanner = Scanner::new(1000, Some("/tmp/public".into()));
        let mut private = entry(Some(Activity::Completed), 1001);
        private.server = "/tmp/backing,12,34,boot".into();
        assert!(scanner.accept(&private, 1100).is_none());
        private.scope = Some("/tmp/other".into());
        assert!(scanner.accept(&private, 1100).is_none());
        private.scope = Some("/tmp/public".into());
        assert!(scanner.accept(&private, 1100).is_some());
        assert!(scanner.accept(&private, 1100).is_none());
        private.server = "/tmp/replacement-backing,13,35,boot".into();
        assert!(scanner.accept(&private, 1100).is_some());
    }

    #[test]
    fn changed_journals_preserve_every_new_attention_transition() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("hook-codex-42-100.json");
        let mut entries = vec![entry(Some(Activity::Completed), 999)];
        fs::write(&journal, serde_json::to_vec(&entries).unwrap()).unwrap();
        let mut scanner = Scanner::new(1000, None);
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
        let mut restarted = Scanner::new(1004, None);
        assert!(restarted.accept(&entries[1], 1005).is_none());
    }

    #[test]
    fn payload_is_private_by_default_and_title_is_explicitly_sanitized() {
        let mut event = entry(Some(Activity::Approval), 1001);
        let message = Message::from_entry(&event, &Settings::default()).unwrap();
        assert!(!message.title.contains("PRIVATE"));
        assert!(!message.body.contains("PRIVATE"));
        let settings = Settings {
            label: "Chosen machine label".into(),
            include_title: true,
            ..Settings::default()
        };
        event.title = format!("A\r\n\t\u{202e}{}", "z".repeat(200));
        let message = Message::from_entry(&event, &settings).unwrap();
        assert!(!message.title.contains(&settings.label));
        let (title, label) = message.body.split_once('\n').unwrap();
        assert_eq!(label, settings.label);
        assert_eq!(title.chars().count(), 120);
        assert!(title.chars().all(visible));
        assert!(title.starts_with('A'));
        assert!(!message.body.contains("PRIVATE"));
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
        enter.recv_timeout(Duration::from_secs(2)).unwrap();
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
        delivery.recv_timeout(Duration::from_secs(2)).unwrap();
        stop.store(true, Ordering::Relaxed);
        release.send(()).unwrap();
        drop(slow.sender);
        drop(fast.sender);
        slow.thread.join().unwrap();
        fast.thread.join().unwrap();
    }
}
