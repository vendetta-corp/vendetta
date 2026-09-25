//! Native, per-tmux-socket UTC scheduling. Claims are synced before dispatch and
//! are never retried. Failed/uncertain dispatches require reconciliation and
//! `enable --acknowledge-uncertain`; neither restart nor enable replays a claim.
//! History retains the latest 1000 occurrences across configuration removal.
use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SCHEDULES: usize = 1024;
const NOFOLLOW: i32 = 0x20000;
const NONBLOCK: i32 = 0x800;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Add a schedule. UTC numeric five-field cron supports *, lists, ranges,
    /// and /steps; names, macros, seconds, L, W, # and ? are unsupported.
    /// Restricted day-of-month/day-of-week fields use standard OR semantics.
    Add {
        #[arg(long)]
        id: String,
        #[arg(long)]
        cron: String,
        #[arg(long, value_parser = ["codex", "omp", "claude", "opencode", "gemini", "aider"])]
        provider: String,
        #[arg(long, required_unless_present = "new", conflicts_with = "new")]
        session_id: Option<String>,
        #[arg(
            long,
            required_unless_present = "session_id",
            conflicts_with = "session_id"
        )]
        new: bool,
        #[arg(long, requires = "session_id")]
        session_file: Option<String>,
        #[arg(long)]
        cwd: PathBuf,
        #[arg(long)]
        tmux_session: String,
        #[arg(long)]
        prompt: String,
    },
    /// Replace configuration without changing enabled/recovery state or history.
    /// While recovery is needed, only cron/prompt may change until acknowledged.
    Update {
        #[arg(long)]
        id: String,
        #[arg(long)]
        cron: String,
        #[arg(long, value_parser = ["codex", "omp", "claude", "opencode", "gemini", "aider"])]
        provider: String,
        #[arg(long, required_unless_present = "new", conflicts_with = "new")]
        session_id: Option<String>,
        #[arg(
            long,
            required_unless_present = "session_id",
            conflicts_with = "session_id"
        )]
        new: bool,
        #[arg(long, requires = "session_id")]
        session_file: Option<String>,
        #[arg(long)]
        cwd: PathBuf,
        #[arg(long)]
        tmux_session: String,
        #[arg(long)]
        prompt: String,
    },
    /// List configurations and their last occurrence outcomes as JSON.
    List,
    /// Latest 1000 occurrences, oldest first; retained after schedule removal.
    History {
        #[arg(long)]
        id: Option<String>,
    },
    Remove {
        #[arg(long)]
        id: String,
    },
    /// Enable; recovery acknowledgement never retries the old occurrence.
    Enable {
        #[arg(long)]
        id: String,
        #[arg(long)]
        acknowledge_uncertain: bool,
    },
    Disable {
        #[arg(long)]
        id: String,
    },
    /// Run the singleton worker in the foreground; no downtime catchup.
    Run {
        #[arg(long, hide = true)]
        startup_id: Option<String>,
    },
    /// Start a detached native worker for this socket.
    Start,
    /// Request the owned worker to stop without signalling another process.
    Stop,
    Status,
    /// Evaluate only the current UTC minute (never replay an earlier minute).
    Tick,
    /// Explicitly dispatch one occurrence now, including disabled schedules.
    RunNow {
        #[arg(long)]
        id: String,
    },
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Schedule {
    pub id: String,
    pub cron: String,
    pub enabled: bool,
    pub provider: String,
    pub session_id: Option<String>,
    pub session_file: Option<String>,
    pub cwd: String,
    pub tmux_session: String,
    pub prompt: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Outcome {
    pub at_ms: i64,
    pub occurrence: String,
    pub status: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Record {
    pub schedule: Schedule,
    pub created_minute: i64,
    pub last_claimed_minute: Option<i64>,
    pub last_outcome: Option<Outcome>,
    #[serde(default)]
    pub recovery_needed: bool,
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub records: Vec<Record>,
    pub running: bool,
}

/// Read an atomically published state without waiting for a dispatch/state lock.
pub(crate) fn snapshot(socket: &Path) -> Result<Snapshot> {
    let paths = Paths::new(&absolute(socket)?)?;
    snapshot_at(&paths)
}

fn snapshot_at(paths: &Paths) -> Result<Snapshot> {
    Ok(Snapshot {
        records: paths.state()?.records,
        running: worker_running(paths, paths.load::<Worker>("worker.json")?.as_ref())?,
    })
}
#[derive(Serialize, Deserialize, Default)]
struct State {
    records: Vec<Record>,
    #[serde(default)]
    history: Vec<History>,
}

#[derive(Serialize, Deserialize)]
struct History {
    id: String,
    occurrence: String,
    scheduled_minute: Option<i64>,
    started_ms: i64,
    finished_ms: Option<i64>,
    provider: String,
    session_id: Option<String>,
    status: String,
    receipt: Option<serde_json::Value>,
    error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Worker {
    pid: u32,
    start: String,
    id: String,
}

struct Paths {
    dir: PathBuf,
}

impl Paths {
    fn new(socket: &Path) -> Result<Self> {
        let root = crate::hooks::directory().join("schedules");
        private_directory(&root)?;
        let key = format!("{:x}", Sha256::digest(socket.as_os_str().as_bytes()));
        Self::at(root.join(key))
    }

    fn at(dir: PathBuf) -> Result<Self> {
        private_directory(&dir)?;
        Ok(Self { dir })
    }

    fn open(&self, name: &str, create: bool) -> Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(create)
            .create(create)
            .truncate(false)
            .mode(0o600)
            // Reject FIFOs/devices below without blocking a read-only snapshot.
            .custom_flags(NOFOLLOW | NONBLOCK)
            .open(self.dir.join(name))?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == fs::metadata(&self.dir)?.uid()
                && meta.mode() & 0o077 == 0,
            "Schedule state must be a private owned regular file"
        );
        Ok(file)
    }

    fn try_lock(&self, name: &str) -> Result<Option<File>> {
        let file = self.open(name, true)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn lock(&self, name: &str) -> Result<File> {
        let file = self.open(name, true)?;
        file.lock()?;
        Ok(file)
    }

    fn load<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let file = match self.open(name, false) {
            Ok(file) => file,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        ensure!(
            file.metadata()?.len() <= MAX_BYTES,
            "Schedule state exceeds size limit"
        );
        let mut raw = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut raw)?;
        ensure!(
            raw.len() as u64 <= MAX_BYTES,
            "Schedule state exceeds size limit"
        );
        Ok(Some(
            serde_json::from_slice(&raw).context("Read schedule state")?,
        ))
    }

    fn save(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let raw = serde_json::to_vec(value)?;
        ensure!(
            raw.len() as u64 <= MAX_BYTES,
            "Schedule state exceeds size limit"
        );
        let temp = self.dir.join(format!(".{}.tmp", nonce()?));
        let result = (|| -> Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)?;
            file.write_all(&raw)?;
            file.sync_all()?;
            fs::rename(&temp, self.dir.join(name))?;
            File::open(&self.dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    fn state(&self) -> Result<State> {
        let state: State = self.load("state.json")?.unwrap_or_default();
        ensure!(state.records.len() <= MAX_SCHEDULES, "Too many schedules");
        ensure!(state.history.len() <= 1000, "Too much schedule history");
        let mut ids = std::collections::HashSet::with_capacity(state.records.len());
        for record in &state.records {
            validate(&record.schedule)?;
            ensure!(
                ids.insert(&record.schedule.id),
                "Duplicate schedule ID in state"
            );
        }
        Ok(state)
    }
}

fn private_directory(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir()
            && meta.uid() == fs::metadata("/proc/self")?.uid()
            && meta.mode() & 0o077 == 0,
        "Schedule directory must be private, owned, and not a symlink"
    );
    Ok(())
}

fn nonce() -> Result<String> {
    Ok(fs::read_to_string("/proc/sys/kernel/random/uuid")?
        .trim()
        .to_owned())
}

// Canonicalize existing ancestors as well as sockets; a not-yet-created server
// must address the same durable store after it appears.
fn absolute(path: &Path) -> Result<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => {
                normalized.push(other.as_os_str());
                if normalized.try_exists()? {
                    normalized = fs::canonicalize(&normalized)?;
                }
            }
        }
    }
    Ok(normalized)
}

fn ephemeral_handle(value: &str) -> bool {
    ["agent-", "history-", "tmux-session-"]
        .iter()
        .any(|prefix| {
            value.strip_prefix(prefix).is_some_and(|suffix| {
                let mut parts = suffix.split('-');
                (0..3).all(|_| {
                    parts.next().is_some_and(|part| {
                        !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
                    })
                }) && parts.next().is_none()
            })
        })
}

fn validate_id(id: &str) -> Result<()> {
    ensure!(
        !id.trim().is_empty() && id.len() <= 256,
        "Schedule ID must contain 1–256 bytes"
    );
    Ok(())
}

fn validate(schedule: &Schedule) -> Result<()> {
    validate_id(&schedule.id)?;
    Cron::parse(&schedule.cron)?;
    ensure!(
        matches!(
            schedule.provider.as_str(),
            "omp" | "codex" | "claude" | "opencode" | "gemini" | "aider"
        ),
        "Unsupported provider"
    );
    ensure!(
        schedule
            .session_id
            .as_deref()
            .is_none_or(crate::tmux::safe_session_id),
        "Session ID must be an exact nonempty provider conversation ID"
    );
    ensure!(
        schedule
            .session_id
            .as_deref()
            .is_none_or(|id| !ephemeral_handle(id))
            && !ephemeral_handle(&schedule.tmux_session),
        "Use exact provider session_id and tmux session name, never MCP selection handles"
    );
    ensure!(
        schedule.session_id.is_some()
            || matches!(
                schedule.provider.as_str(),
                "omp" | "codex" | "claude" | "opencode"
            ),
        "This provider supports scheduling only against an exact live conversation"
    );
    ensure!(
        schedule.session_file.is_none() || schedule.session_id.is_some(),
        "Session file requires existing-session mode"
    );
    ensure!(
        !schedule.prompt.trim().is_empty()
            && schedule.prompt.len() <= 65536
            && !schedule
                .prompt
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t'),
        "Prompt must contain 1–65536 bytes with no terminal control characters"
    );
    ensure!(
        !schedule.tmux_session.is_empty()
            && !schedule.tmux_session.starts_with('-')
            && !schedule.tmux_session.contains([':', '.'])
            && !schedule.tmux_session.chars().any(char::is_control),
        "Invalid tmux session name"
    );
    ensure!(
        Path::new(&schedule.cwd).is_absolute(),
        "Working directory must be absolute"
    );
    Ok(())
}

fn print_json(value: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

pub fn command(socket: Option<PathBuf>, command: Command) -> Result<()> {
    let socket = absolute(&crate::tmux::Tmux::new(socket)?.socket)?;
    if let Command::Run { startup_id } = command {
        return run(&Paths::new(&socket)?, &socket, startup_id);
    }
    print_json(&request(&socket, command)?)
}

/// Shared native command API; never writes to stdout. Foreground Run is CLI-only.
pub(crate) fn request(socket: &Path, command: Command) -> Result<serde_json::Value> {
    let socket = absolute(socket)?;
    let paths = Paths::new(&socket)?;
    request_at(&paths, &socket, command, None)
}

/// Execute only if the owner-confirmed configuration is still current under lock.
pub(crate) fn request_confirmed(
    socket: &Path,
    command: Command,
    expected: &Schedule,
) -> Result<serde_json::Value> {
    let socket = absolute(socket)?;
    let paths = Paths::new(&socket)?;
    request_at(&paths, &socket, command, Some(expected))
}

fn request_at(
    paths: &Paths,
    socket: &Path,
    command: Command,
    expected: Option<&Schedule>,
) -> Result<serde_json::Value> {
    if let Some(expected) = expected {
        let id = match &command {
            Command::Update { id, .. }
            | Command::Remove { id }
            | Command::Enable { id, .. }
            | Command::Disable { id }
            | Command::RunNow { id } => id,
            _ => bail!("This command does not accept a schedule confirmation"),
        };
        ensure!(
            *id == expected.id,
            "Confirmation names a different schedule"
        );
    }
    match command {
        Command::Start => start(paths, socket),
        Command::Stop => stop(paths),
        Command::Run { .. } => bail!("Foreground Run is CLI-only"),
        Command::Tick => Ok(serde_json::to_value(execute(
            paths,
            socket,
            None,
            Utc::now().timestamp().div_euclid(60),
            None,
        )?)?),
        Command::RunNow { id } => Ok(serde_json::to_value(execute(
            paths,
            socket,
            Some(&id),
            Utc::now().timestamp().div_euclid(60),
            expected,
        )?)?),
        Command::Status => {
            let worker: Option<Worker> = paths.load("worker.json")?;
            let running = worker_running(paths, worker.as_ref())?;
            Ok(
                serde_json::json!({"running": running, "worker": worker, "schedules": paths.state()?.records}),
            )
        }
        command => {
            let _lock = paths.lock("state.lock")?;
            let mut state = paths.state()?;
            check_expected(&state, expected)?;
            let update = matches!(&command, Command::Update { .. });
            match command {
                Command::Add {
                    id,
                    cron,
                    provider,
                    session_id,
                    new,
                    session_file,
                    cwd,
                    tmux_session,
                    prompt,
                }
                | Command::Update {
                    id,
                    cron,
                    provider,
                    session_id,
                    new,
                    session_file,
                    cwd,
                    tmux_session,
                    prompt,
                } => {
                    ensure!(
                        new != session_id.is_some(),
                        "Choose exactly one of --new and --session-id"
                    );
                    let existing = state.records.iter().position(|r| r.schedule.id == id);
                    if update {
                        ensure!(existing.is_some(), "Schedule ID not found");
                    } else {
                        ensure!(existing.is_none(), "Schedule ID already exists");
                        ensure!(
                            state.records.len() < MAX_SCHEDULES,
                            "Schedule limit reached"
                        );
                    }
                    let cwd = fs::canonicalize(cwd).context("Resolve working directory")?;
                    ensure!(cwd.is_dir(), "Working directory is not a directory");
                    let session_file = session_file
                        .map(|file| {
                            absolute(Path::new(&file))
                                .map(|path| path.to_string_lossy().into_owned())
                        })
                        .transpose()?;
                    let schedule = Schedule {
                        id,
                        cron,
                        enabled: existing.is_none_or(|index| state.records[index].schedule.enabled),
                        provider,
                        session_id,
                        session_file,
                        cwd: cwd
                            .to_str()
                            .context("Working directory must be UTF-8")?
                            .to_owned(),
                        tmux_session,
                        prompt,
                    };
                    validate(&schedule)?;
                    if let Some(index) = existing {
                        let previous = &state.records[index];
                        ensure!(
                            !previous.recovery_needed
                                || (previous.schedule.provider == schedule.provider
                                    && previous.schedule.session_id == schedule.session_id
                                    && previous.schedule.session_file == schedule.session_file
                                    && previous.schedule.cwd == schedule.cwd
                                    && previous.schedule.tmux_session == schedule.tmux_session),
                            "Reconcile and enable --acknowledge-uncertain before changing an uncertain schedule target; only cron and prompt may be edited"
                        );
                        // Replace configuration only: never clear claims, history,
                        // disabled state or uncertainty as a side effect of editing.
                        state.records[index].schedule = schedule.clone();
                    } else {
                        state.records.push(Record {
                            schedule: schedule.clone(),
                            created_minute: Utc::now().timestamp().div_euclid(60),
                            last_claimed_minute: None,
                            last_outcome: None,
                            recovery_needed: false,
                        });
                    }
                    paths.save("state.json", &state)?;
                    Ok(serde_json::to_value(schedule)?)
                }
                Command::List => Ok(serde_json::to_value(&state.records)?),
                Command::History { id } => {
                    if let Some(id) = &id {
                        validate_id(id)?;
                    }
                    Ok(serde_json::to_value(
                        state
                            .history
                            .iter()
                            .filter(|event| id.as_ref().is_none_or(|id| event.id == *id))
                            .collect::<Vec<_>>(),
                    )?)
                }
                Command::Remove { id } => {
                    let index = find(&state, &id)?;
                    state.records.remove(index);
                    paths.save("state.json", &state)?;
                    Ok(serde_json::json!({"removed": id}))
                }
                Command::Enable {
                    id,
                    acknowledge_uncertain,
                } => {
                    let index = find(&state, &id)?;
                    ensure!(
                        !state.records[index].recovery_needed || acknowledge_uncertain,
                        "Delivery may be uncertain; reconcile the agent, then enable --acknowledge-uncertain"
                    );
                    state.records[index].schedule.enabled = true;
                    state.records[index].recovery_needed = false;
                    // Acknowledgement never replays the occurrence, including
                    // one that was due in this same minute.
                    state.records[index].last_claimed_minute =
                        Some(Utc::now().timestamp().div_euclid(60));
                    paths.save("state.json", &state)?;
                    Ok(serde_json::to_value(&state.records[index])?)
                }
                Command::Disable { id } => {
                    let index = find(&state, &id)?;
                    state.records[index].schedule.enabled = false;
                    paths.save("state.json", &state)?;
                    Ok(serde_json::to_value(&state.records[index])?)
                }
                _ => unreachable!(),
            }
        }
    }
}

fn check_expected(state: &State, expected: Option<&Schedule>) -> Result<()> {
    if let Some(expected) = expected {
        let current = &state.records[find(state, &expected.id)?].schedule;
        ensure!(
            current == expected,
            "Schedule changed since confirmation; inspect its current configuration and confirm again"
        );
    }
    Ok(())
}

fn find(state: &State, id: &str) -> Result<usize> {
    validate_id(id)?;
    state
        .records
        .iter()
        .position(|r| r.schedule.id == id)
        .context("Schedule ID not found")
}

fn execute(
    paths: &Paths,
    socket: &Path,
    explicit: Option<&str>,
    minute: i64,
    expected: Option<&Schedule>,
) -> Result<Vec<serde_json::Value>> {
    execute_with(paths, explicit, minute, expected, |schedule| {
        crate::schedule_dispatch::dispatch(
            &crate::tmux::Tmux {
                socket: socket.to_owned(),
            },
            schedule,
        )
    })
}

fn execute_with(
    paths: &Paths,
    explicit: Option<&str>,
    minute: i64,
    expected: Option<&Schedule>,
    mut dispatch: impl FnMut(&Schedule) -> Result<serde_json::Value>,
) -> Result<Vec<serde_json::Value>> {
    // Keep the flock through dispatch and completion. Thus management, manual
    // runs, worker ticks and other CLI ticks share one serialization boundary.
    let _lock = paths.lock("state.lock")?;
    let mut state = paths.state()?;
    check_expected(&state, expected)?;
    if let Some(id) = explicit {
        find(&state, id)?;
    }
    let mut outcomes = Vec::new();
    for index in 0..state.records.len() {
        let record = &state.records[index];
        let eligible = match explicit {
            Some(id) => record.schedule.id == id,
            None => {
                record.schedule.enabled
                    && minute > record.created_minute
                    && record.last_claimed_minute.is_none_or(|last| minute > last)
                    && Cron::parse(&record.schedule.cron)?.matches(minute)
            }
        };
        if !eligible {
            continue;
        }
        let schedule = record.schedule.clone();
        let blocked = record.recovery_needed
            || (schedule.session_id.is_some()
                && state.records.iter().any(|other| {
                    other.schedule.provider == schedule.provider
                        && other.schedule.session_id == schedule.session_id
                        && other.recovery_needed
                }));
        if blocked {
            outcomes.push(serde_json::json!({"id": schedule.id, "status": "blocked_uncertain"}));
            continue;
        }
        let occurrence = if explicit.is_some() {
            format!("manual:{}", nonce()?)
        } else {
            format!("minute:{minute}")
        };
        let record = &mut state.records[index];
        // Manual runs are separate explicit occurrences and do not consume cron.
        if explicit.is_none() {
            record.last_claimed_minute = Some(minute);
        }
        let started_ms = Utc::now().timestamp_millis();
        record.recovery_needed = true;
        record.last_outcome = Some(Outcome {
            at_ms: started_ms,
            occurrence: occurrence.clone(),
            status: "uncertain".into(),
        });
        state.history.push(History {
            id: schedule.id.clone(),
            occurrence,
            scheduled_minute: explicit.is_none().then_some(minute),
            started_ms,
            finished_ms: None,
            provider: schedule.provider.clone(),
            session_id: schedule.session_id.clone(),
            status: "uncertain".into(),
            receipt: None,
            error: None,
        });
        if state.history.len() > 1000 {
            state.history.remove(0);
        }
        paths.save("state.json", &state)?;
        let (status, receipt, error) = match dispatch(&schedule) {
            Ok(receipt) => ("succeeded", Some(receipt), None),
            Err(error) => {
                let uncertain = error.downcast_ref::<crate::schedule_dispatch::DispatchUncertain>();
                (
                    if uncertain.is_some() {
                        "uncertain"
                    } else {
                        "failed"
                    },
                    uncertain.map(|context| context.receipt.clone()),
                    Some(redact(&format!("{error:#}"), &schedule.prompt)),
                )
            }
        };
        let finished_ms = Utc::now().timestamp_millis();
        let record = &mut state.records[index];
        record.recovery_needed = status != "succeeded";
        if record.recovery_needed {
            record.schedule.enabled = false;
        }
        let outcome = record.last_outcome.as_mut().unwrap();
        outcome.status = status.into();
        outcome.at_ms = finished_ms;
        let event = state.history.last_mut().unwrap();
        event.status = status.into();
        event.finished_ms = Some(finished_ms);
        event.receipt = receipt;
        event.error = error;
        paths.save("state.json", &state)?;
        outcomes.push(serde_json::json!({"id": schedule.id, "status": status}));
    }
    Ok(outcomes)
}

fn redact(error: &str, prompt: &str) -> String {
    error
        .replace(prompt, "[prompt redacted]")
        .chars()
        .take(2048)
        .collect()
}

fn process_start(pid: u32) -> Result<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let fields = stat.rsplit_once(')').context("Invalid process stat")?.1;
    ensure!(
        !matches!(fields.split_whitespace().next(), Some("Z" | "X" | "x")),
        "Schedule worker has exited"
    );
    let start = fields
        .split_whitespace()
        .nth(19)
        .context("Missing process start")?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    Ok(format!("{}:{start}", boot.trim()))
}

fn worker_alive(worker: &Worker) -> bool {
    process_start(worker.pid).is_ok_and(|start| start == worker.start)
}

fn worker_running(paths: &Paths, worker: Option<&Worker>) -> Result<bool> {
    Ok(worker.is_some_and(worker_alive) && paths.try_lock("worker.lock")?.is_none())
}

/// Status readers can briefly own worker.lock. Only a live pinned worker
/// identity makes contention proof of an existing worker; otherwise wait for
/// the observer (or a starting worker publishing its identity), with a bound.
fn acquire_worker(paths: &Paths) -> Result<Option<File>> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(lock) = paths.try_lock("worker.lock")? {
            return Ok(Some(lock));
        }
        if paths
            .load::<Worker>("worker.json")?
            .as_ref()
            .is_some_and(worker_alive)
        {
            return Ok(None);
        }
        ensure!(
            Instant::now() < deadline,
            "Worker lock remained busy without a live owned worker identity; inspect scheduler status"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn run(paths: &Paths, socket: &Path, startup_id: Option<String>) -> Result<()> {
    let _worker_lock = acquire_worker(paths)?.context("Schedule worker is already running")?;
    let worker = Worker {
        pid: std::process::id(),
        start: process_start(std::process::id())?,
        id: startup_id.unwrap_or(nonce()?),
    };
    paths.save("worker.json", &worker)?;
    let mut last_minute = None;
    loop {
        if paths
            .load::<String>("stop.json")?
            .is_some_and(|id| id == worker.id)
        {
            break;
        }
        let minute = Utc::now().timestamp().div_euclid(60);
        if last_minute != Some(minute) {
            // No iteration over intervening minutes, including after restart.
            execute(paths, socket, None, minute, None)?;
            last_minute = Some(minute);
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn start(paths: &Paths, socket: &Path) -> Result<serde_json::Value> {
    let _launch = paths.lock("launch.lock")?;
    if acquire_worker(paths)?.is_none() {
        return Ok(serde_json::json!({"running": true}));
    }
    let id = nonce()?;
    // No worker logs: dispatch diagnostics could contain private prompts.
    let mut child = Process::new(std::env::current_exe()?)
        .arg("--socket")
        .arg(socket)
        .args(["schedule", "run", "--startup-id", &id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("Start schedule worker")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        ensure!(
            child.try_wait()?.is_none(),
            "Schedule worker exited before becoming ready"
        );
        if paths.load::<Worker>("worker.json")?.is_some_and(|worker| {
            worker.id == id && worker.pid == child.id() && worker_alive(&worker)
        }) && paths.try_lock("worker.lock")?.is_none()
        {
            return Ok(serde_json::json!({"running": true, "pid": child.id()}));
        }
        if Instant::now() >= deadline {
            paths.save("stop.json", &id)?;
            bail!("Schedule worker did not become ready; an owned stop request was persisted");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn stop(paths: &Paths) -> Result<serde_json::Value> {
    let _launch = paths.lock("launch.lock")?;
    if acquire_worker(paths)?.is_some() {
        return Ok(serde_json::json!({"running": false}));
    }
    let worker: Worker = paths
        .load("worker.json")?
        .context("Worker identity unavailable; no process was signalled")?;
    ensure!(
        process_start(worker.pid)? == worker.start,
        "Worker identity mismatch; no process was signalled"
    );
    paths.save("stop.json", &worker.id)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if paths.try_lock("worker.lock")?.is_some() {
            return Ok(serde_json::json!({"running": false}));
        }
        ensure!(
            Instant::now() < deadline,
            "Owned stop requested; worker is still finishing dispatch"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

struct Field {
    values: u64,
    wildcard: bool,
}

impl Field {
    fn parse(text: &str, min: u32, max: u32, sunday: bool) -> Result<Self> {
        ensure!(!text.is_empty(), "Empty cron field");
        let mut values = 0u64;
        for item in text.split(',') {
            let (range, step) = match item.split_once('/') {
                Some((range, step)) => (range, number(step)?),
                None => (item, 1),
            };
            ensure!(step > 0 && step <= max - min + 1, "Cron step out of range");
            let (first, last) = if range == "*" {
                (min, max)
            } else if let Some((first, last)) = range.split_once('-') {
                (number(first)?, number(last)?)
            } else {
                let first = number(range)?;
                (first, if item.contains('/') { max } else { first })
            };
            ensure!(
                first >= min && last <= max && first <= last,
                "Cron range out of bounds"
            );
            for value in (first..=last).step_by(step as usize) {
                values |= 1u64 << if sunday && value == 7 { 0 } else { value };
            }
        }
        // Vixie-style semantics: a leading '*' makes this field wildcard even
        // with steps; enumerating the full range is still a restricted field.
        Ok(Self {
            values,
            wildcard: text.starts_with('*'),
        })
    }

    fn contains(&self, value: u32) -> bool {
        self.values & (1u64 << value) != 0
    }
}

fn number(value: &str) -> Result<u32> {
    ensure!(
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
        "Cron supports numeric fields only"
    );
    value.parse().context("Cron integer out of range")
}

struct Cron {
    minute: Field,
    hour: Field,
    day: Field,
    month: Field,
    weekday: Field,
}

impl Cron {
    fn parse(text: &str) -> Result<Self> {
        let fields: Vec<_> = text.split_whitespace().collect();
        ensure!(
            fields.len() == 5,
            "Cron requires five UTC fields: minute hour day month weekday"
        );
        Ok(Self {
            minute: Field::parse(fields[0], 0, 59, false)?,
            hour: Field::parse(fields[1], 0, 23, false)?,
            day: Field::parse(fields[2], 1, 31, false)?,
            month: Field::parse(fields[3], 1, 12, false)?,
            weekday: Field::parse(fields[4], 0, 7, true)?,
        })
    }

    fn matches(&self, minute: i64) -> bool {
        let Some(seconds) = minute.checked_mul(60) else {
            return false;
        };
        let Some(now) = Utc.timestamp_opt(seconds, 0).single() else {
            return false;
        };
        let dom = self.day.contains(now.day());
        let dow = self.weekday.contains(now.weekday().num_days_from_sunday());
        let day = if self.day.wildcard || self.weekday.wildcard {
            dom && dow
        } else {
            dom || dow
        };
        self.minute.contains(now.minute())
            && self.hour.contains(now.hour())
            && self.month.contains(now.month())
            && day
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    fn minute(date: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(date)
            .unwrap()
            .timestamp()
            .div_euclid(60)
    }

    fn setup() -> (tempfile::TempDir, Paths) {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::at(root.path().join("schedules")).unwrap();
        let schedule = Schedule {
            id: "test".into(),
            cron: "* * * * *".into(),
            enabled: true,
            provider: "omp".into(),
            session_id: Some("exact-id".into()),
            session_file: None,
            cwd: "/tmp".into(),
            tmux_session: "placement".into(),
            prompt: "private prompt".into(),
        };
        paths
            .save(
                "state.json",
                &State {
                    records: vec![Record {
                        schedule,
                        created_minute: 100,
                        last_claimed_minute: None,
                        last_outcome: None,
                        recovery_needed: false,
                    }],
                    history: vec![],
                },
            )
            .unwrap();
        (root, paths)
    }

    #[test]
    fn numeric_cron_boundaries_and_unsupported_syntax() {
        for expression in [
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * * 13 *",
            "* * * * 8",
            "*/0 * * * *",
            "2-1 * * * *",
            "1,,2 * * * *",
            "@daily",
            "* * * * MON",
            "* * L * *",
            "* * * * ?",
            "* * * * * *",
            "-1 * * * *",
            "1/2/3 * * * *",
            "99999999999999999 * * * *",
        ] {
            assert!(Cron::parse(expression).is_err(), "{expression}");
        }
        let cron = Cron::parse("0,15-45/15 0-23/2 * 1,12 *").unwrap();
        assert!(cron.matches(minute("2026-12-01T22:45:00Z")));
        assert!(!cron.matches(minute("2026-12-01T23:45:00Z")));
        assert!(!cron.matches(minute("2026-11-01T22:45:00Z")));
        assert!(!cron.matches(minute("2026-12-01T22:46:00Z")));
    }

    #[test]
    fn calendar_or_semantics_sunday_and_leap_day() {
        let cron = Cron::parse("0 0 1 * 1").unwrap();
        assert!(cron.matches(minute("2026-09-01T00:00:00Z"))); // DOM, Tuesday
        assert!(cron.matches(minute("2026-09-07T00:00:00Z"))); // DOW, Monday
        assert!(!cron.matches(minute("2026-09-08T00:00:00Z")));
        assert!(
            !Cron::parse("0 0 * * 1")
                .unwrap()
                .matches(minute("2026-09-01T00:00:00Z"))
        );
        assert!(
            !Cron::parse("0 0 */2 * 1")
                .unwrap()
                .matches(minute("2026-09-14T00:00:00Z"))
        );
        for dow in ["0", "7", "6-7"] {
            assert!(
                Cron::parse(&format!("0 0 * * {dow}"))
                    .unwrap()
                    .matches(minute("2026-09-06T00:00:00Z"))
            );
        }
        let leap = Cron::parse("0 0 29 2 *").unwrap();
        assert!(leap.matches(minute("2028-02-29T00:00:00Z")));
        assert!(!leap.matches(minute("2027-02-28T00:00:00Z")));
        assert!(!leap.matches(i64::MAX));
    }

    #[test]
    fn creation_minute_skipped_and_no_missed_minute_catchup_or_restart_replay() {
        let (_root, paths) = setup();
        let count = AtomicUsize::new(0);
        let dispatch = |_: &Schedule| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(serde_json::json!({}))
        };
        assert!(
            execute_with(&paths, None, 100, None, dispatch)
                .unwrap()
                .is_empty()
        );
        execute_with(&paths, None, 110, None, dispatch).unwrap();
        let reopened = Paths::at(paths.dir.clone()).unwrap();
        assert!(
            execute_with(&reopened, None, 110, None, dispatch)
                .unwrap()
                .is_empty()
        );
        assert!(
            execute_with(&reopened, None, 109, None, dispatch)
                .unwrap()
                .is_empty()
        );
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(
            reopened.state().unwrap().history[0].scheduled_minute,
            Some(110)
        );
        execute_with(&reopened, Some("test"), 110, None, dispatch).unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn concurrent_ticks_claim_only_once() {
        let (_root, paths) = setup();
        let barrier = Arc::new(Barrier::new(8));
        let count = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let dir = paths.dir.clone();
                let barrier = barrier.clone();
                let count = count.clone();
                thread::spawn(move || {
                    let paths = Paths::at(dir).unwrap();
                    barrier.wait();
                    execute_with(&paths, None, 101, None, |_| {
                        count.fetch_add(1, Ordering::SeqCst);
                        thread::sleep(Duration::from_millis(10));
                        Ok(serde_json::json!({"session_id": "exact-id"}))
                    })
                    .unwrap();
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(paths.state().unwrap().history.len(), 1);
    }

    #[test]
    fn durable_claim_survives_interruption_and_blocks_new_and_same_identity() {
        let (_root, paths) = setup();
        let mut state = paths.state().unwrap();
        state.records[0].schedule.session_id = None; // fresh mode must also fail closed
        paths.save("state.json", &state).unwrap();
        let result = std::panic::catch_unwind(|| {
            execute_with(&paths, None, 101, None, |_| {
                let durable = paths.state().unwrap();
                assert_eq!(durable.history[0].status, "uncertain");
                assert!(durable.history[0].finished_ms.is_none());
                panic!("simulate interruption after claim");
            })
            .unwrap();
        });
        assert!(result.is_err());
        let reopened = Paths::at(paths.dir.clone()).unwrap();
        let output = execute_with(&reopened, Some("test"), 102, None, |_| {
            panic!("must not replay")
        })
        .unwrap();
        assert_eq!(output[0]["status"], "blocked_uncertain");
        execute_with(&reopened, None, 103, None, |_| {
            panic!("must not create again")
        })
        .unwrap();
        assert_eq!(reopened.state().unwrap().history.len(), 1);
    }

    #[test]
    fn failed_dispatch_is_observable_private_and_blocks_shared_identity() {
        let (_root, paths) = setup();
        let mut state = paths.state().unwrap();
        let mut second = state.records[0].clone();
        second.schedule.id = "second".into();
        state.records.push(second);
        paths.save("state.json", &state).unwrap();
        execute_with(&paths, Some("test"), 101, None, |_| {
            bail!("reject private prompt")
        })
        .unwrap();
        let state = paths.state().unwrap();
        assert!(!state.records[0].schedule.enabled);
        assert!(state.records[0].recovery_needed);
        assert_eq!(state.history[0].status, "failed");
        assert_eq!(
            state.history[0].error.as_deref(),
            Some("reject [prompt redacted]")
        );
        assert!(state.history[0].finished_ms.is_some());
        let output = execute_with(&paths, Some("second"), 102, None, |_| {
            panic!("duplicate identity")
        })
        .unwrap();
        assert_eq!(output[0]["status"], "blocked_uncertain");
    }

    #[test]
    fn history_is_ordered_bounded_and_retained_after_removal() {
        let (_root, paths) = setup();
        let mut seed = paths.state().unwrap();
        seed.history = (0..1000)
            .map(|i| History {
                id: "test".into(),
                occurrence: format!("manual:seed-{i}"),
                scheduled_minute: None,
                started_ms: i,
                finished_ms: Some(i),
                provider: "omp".into(),
                session_id: None,
                status: "succeeded".into(),
                receipt: Some(serde_json::json!({"session_id": format!("new-{i}")})),
                error: None,
            })
            .collect();
        paths.save("state.json", &seed).unwrap();
        for i in 1000..1002 {
            execute_with(&paths, Some("test"), 101, None, |_| {
                Ok(serde_json::json!({"session_id": format!("new-{i}")}))
            })
            .unwrap();
        }
        let mut state = paths.state().unwrap();
        assert_eq!(state.history.len(), 1000);
        assert_eq!(
            state.history[0].receipt.as_ref().unwrap()["session_id"],
            "new-2"
        );
        assert_eq!(
            state.history[999].receipt.as_ref().unwrap()["session_id"],
            "new-1001"
        );
        assert!(
            state
                .history
                .iter()
                .all(|h| h.scheduled_minute.is_none() && h.status == "succeeded")
        );
        state.records.clear();
        paths.save("state.json", &state).unwrap();
        let reopened = Paths::at(paths.dir.clone()).unwrap().state().unwrap();
        assert!(reopened.records.is_empty());
        assert_eq!(reopened.history.len(), 1000);
    }

    #[test]
    fn rejected_state_never_dispatches_and_preserves_configuration() {
        let (_root, paths) = setup();
        let original = fs::read(paths.dir.join("state.json")).unwrap();
        // Exceed the total serialized size without touching the live store.
        let oversized = "x".repeat(MAX_BYTES as usize);
        assert!(paths.save("state.json", &oversized).is_err());
        assert_eq!(fs::read(paths.dir.join("state.json")).unwrap(), original);
        fs::rename(paths.dir.join("state.json"), paths.dir.join("saved.json")).unwrap();
        fs::create_dir(paths.dir.join("state.json")).unwrap();
        assert!(
            execute_with(&paths, Some("test"), 101, None, |_| panic!(
                "must not dispatch"
            ))
            .is_err()
        );
    }

    #[test]
    fn socket_normalization_handles_missing_socket_and_symlink_parent() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("real")).unwrap();
        std::os::unix::fs::symlink(root.path().join("real"), root.path().join("alias")).unwrap();
        assert_eq!(
            absolute(&root.path().join("alias/missing")).unwrap(),
            root.path().join("real/missing")
        );
        assert_eq!(
            absolute(&root.path().join("alias/../missing")).unwrap(),
            root.path().join("missing")
        );
    }

    fn update_command(schedule: &Schedule) -> Command {
        Command::Update {
            id: schedule.id.clone(),
            cron: schedule.cron.clone(),
            provider: schedule.provider.clone(),
            session_id: schedule.session_id.clone(),
            new: schedule.session_id.is_none(),
            session_file: schedule.session_file.clone(),
            cwd: schedule.cwd.clone().into(),
            tmux_session: schedule.tmux_session.clone(),
            prompt: schedule.prompt.clone(),
        }
    }

    #[test]
    fn shared_update_preserves_recovery_and_rejects_retargeting_atomically() {
        let (_root, paths) = setup();
        execute_with(&paths, None, 101, None, |_| bail!("owned failure")).unwrap();
        let before = paths.state().unwrap();
        let mut edited = before.records[0].schedule.clone();
        edited.prompt = "edited prompt".into();
        let socket = paths.dir.join("absent.sock");
        request_at(&paths, &socket, update_command(&edited), None).unwrap();
        let after = paths.state().unwrap();
        assert_eq!(after.records[0].last_claimed_minute, Some(101));
        assert!(after.records[0].recovery_needed);
        assert!(!after.records[0].schedule.enabled);
        assert_eq!(
            after.records[0].created_minute,
            before.records[0].created_minute
        );
        assert_eq!(
            serde_json::to_value(&after.history).unwrap(),
            serde_json::to_value(&before.history).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&after.records[0].last_outcome).unwrap(),
            serde_json::to_value(&before.records[0].last_outcome).unwrap()
        );
        let saved = fs::read(paths.dir.join("state.json")).unwrap();
        edited.session_id = Some("different-conversation".into());
        assert!(request_at(&paths, &socket, update_command(&edited), None).is_err());
        assert_eq!(fs::read(paths.dir.join("state.json")).unwrap(), saved);
        assert!(
            request_at(
                &paths,
                &socket,
                Command::Enable {
                    id: "test".into(),
                    acknowledge_uncertain: false,
                },
                None
            )
            .is_err()
        );
        assert_eq!(fs::read(paths.dir.join("state.json")).unwrap(), saved);
    }

    #[test]
    fn stale_confirmation_rejects_mutation_and_dispatch_before_claiming() {
        let (_root, paths) = setup();
        let mut expected = paths.state().unwrap().records[0].schedule.clone();
        expected.prompt = "previous prompt".into();
        let saved = fs::read(paths.dir.join("state.json")).unwrap();
        let socket = paths.dir.join("absent.sock");
        for command in [
            Command::Remove { id: "test".into() },
            Command::Enable {
                id: "test".into(),
                acknowledge_uncertain: true,
            },
            Command::Disable { id: "test".into() },
            Command::RunNow { id: "test".into() },
            update_command(&expected),
        ] {
            assert!(request_at(&paths, &socket, command, Some(&expected)).is_err());
            assert_eq!(fs::read(paths.dir.join("state.json")).unwrap(), saved);
        }
        assert!(
            execute_with(&paths, Some("test"), 101, Some(&expected), |_| panic!(
                "stale confirmation must not dispatch"
            ))
            .is_err()
        );
        assert_eq!(fs::read(paths.dir.join("state.json")).unwrap(), saved);
        let current = paths.state().unwrap().records[0].schedule.clone();
        let result = request_at(
            &paths,
            &socket,
            Command::Disable { id: "test".into() },
            Some(&current),
        )
        .unwrap();
        assert_eq!(result["schedule"]["enabled"], false);
    }

    #[test]
    fn snapshot_reads_claim_while_dispatch_holds_state_lock() {
        let (_root, paths) = setup();
        execute_with(&paths, Some("test"), 101, None, |_| {
            let dir = paths.dir.clone();
            let (send, receive) = std::sync::mpsc::channel();
            thread::spawn(move || {
                let result = Paths::at(dir).and_then(|paths| snapshot_at(&paths));
                let _ = send.send(result);
            });
            let snapshot = receive
                .recv_timeout(Duration::from_secs(2))
                .expect("snapshot blocked on dispatch")
                .unwrap();
            assert!(!snapshot.running);
            assert!(snapshot.records[0].recovery_needed);
            assert_eq!(
                snapshot.records[0].last_outcome.as_ref().unwrap().status,
                "uncertain"
            );
            Ok(serde_json::json!({"submitted": true, "completed": false}))
        })
        .unwrap();
    }

    #[test]
    fn worker_acquisition_distinguishes_transient_probe_from_live_worker() {
        let (_root, paths) = setup();
        let probe = paths.lock("worker.lock").unwrap();
        assert!(!snapshot_at(&paths).unwrap().running);
        let dir = paths.dir.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let contender = thread::spawn(move || {
            let paths = Paths::at(dir).unwrap();
            let _ = send.send(acquire_worker(&paths).unwrap());
        });
        let premature = receive.recv_timeout(Duration::from_millis(50));
        drop(probe);
        contender.join().unwrap();
        assert!(matches!(
            premature,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        let acquired = receive.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            acquired.is_some(),
            "probe contention must not report an existing worker"
        );
        paths
            .save(
                "worker.json",
                &Worker {
                    pid: std::process::id(),
                    start: process_start(std::process::id()).unwrap(),
                    id: "owned-test-worker".into(),
                },
            )
            .unwrap();
        assert!(snapshot_at(&paths).unwrap().running);
        assert!(acquire_worker(&paths).unwrap().is_none());
        drop(acquired);
        assert!(!snapshot_at(&paths).unwrap().running);
    }
}
