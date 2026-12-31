//! Schedule state persistence (`Paths`, `State`), path/prompt validation, and snapshot reads.

use crate::dispatch::not_yet;
use crate::worker::worker_running;
use crate::{
    Agents, Conversation, Cron, History, Record, Run, Schedule, Snapshot, Worker, parse_at,
    parse_plain_at, zone,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{Local, SecondsFormat};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) const MAX_BYTES: u64 = 8 * 1024 * 1024;
pub(crate) const MAX_SCHEDULES: usize = 1024;
pub(crate) const NOFOLLOW: i32 = libc::O_NOFOLLOW;
pub(crate) const NONBLOCK: i32 = libc::O_NONBLOCK;

/// A scheduled prompt: nonempty, at most 64 KiB, no terminal control characters.
pub fn validate_prompt(prompt: &str) -> Result<()> {
    ensure!(
        vendetta_protocol::text_ok(prompt, 64 * 1024),
        "Scheduled prompt must be nonempty, at most 65536 bytes, and contain no terminal control characters"
    );
    Ok(())
}

/// The schedules a project file declares: `file-`, its folder's hash, its id.
pub fn schedule_id(folder: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(folder.as_bytes()));
    format!("{}{}-{id}", SCHEDULE_PREFIX, &digest[..12])
}

pub const SCHEDULE_PREFIX: &str = "file-";

/// The conversation a run's receipt says it started, if any.
pub(crate) fn conversation_started(
    receipt: &serde_json::Value,
    provider: &str,
    since_ms: i64,
) -> Option<Conversation> {
    let session = receipt["session_id"].as_str()?;
    (receipt["action"] == "new"
        && receipt["provider"] == provider
        && vendetta_harness::safe_session_id(session))
    .then(|| Conversation {
        session_file: receipt["session_file"]
            .as_str()
            .filter(|file| Path::new(file).is_absolute())
            .map(str::to_owned),
        ..conversation(provider, session, since_ms)
    })
}

/// A reusing schedule's conversation with `provider`'s `session`, started at `since_ms`.
pub(crate) fn conversation(provider: &str, session: &str, since_ms: i64) -> Conversation {
    Conversation {
        provider: provider.into(),
        session_id: session.into(),
        conversation_key: vendetta_protocol::conversation_key("", provider, 0, "", session),
        session_file: None,
        since_ms,
    }
}

/// [`conversation`], whose transcript was found at `file`.
pub(crate) fn found_conversation(
    provider: &str,
    session: &str,
    file: PathBuf,
    since_ms: i64,
) -> Conversation {
    Conversation {
        session_file: file.to_str().map(str::to_owned),
        ..conversation(provider, session, since_ms)
    }
}

/// Read an atomically published state without waiting for a dispatch/state lock.
pub fn snapshot() -> Result<Snapshot> {
    let paths = Paths::new()?;
    snapshot_at(&paths)
}

/// The schedules that prompt the Master, which carry the owner's own matters:
/// only the owner sees or touches them.
pub fn private() -> Result<std::collections::HashSet<String>> {
    let records = snapshot()?.records.into_iter();
    Ok(records
        .filter(|record| record.schedule.master)
        .map(|record| record.schedule.id)
        .collect())
}

/// Every schedule's record, without the scheduler's status.
pub fn records() -> Result<Vec<Record>> {
    Ok(Paths::new()?.state()?.records)
}

/// Whether a run of schedule `id` is under way: claimed, not over, and its runner holds the state.
pub fn is_under_way(id: &str) -> bool {
    let check = || -> Result<bool> {
        let paths = Paths::new()?;
        let open = paths.state()?.records.iter().any(|record| {
            record.schedule.id == id
                && record
                    .last_outcome
                    .as_ref()
                    .is_some_and(|last| !last.finished)
        });
        Ok(open && paths.try_lock("state.lock")?.is_none())
    };
    check().unwrap_or(false)
}

pub(crate) fn snapshot_at(paths: &Paths) -> Result<Snapshot> {
    let state = paths.state()?;
    Ok(Snapshot {
        runs: state
            .history
            .iter()
            .rev()
            .take(256)
            .map(|run| Run {
                id: run.id.clone(),
                started_ms: run.started_ms,
                status: run.status.clone(),
                error: run.error.clone(),
            })
            .collect(),
        records: state.records,
        running: worker_running(paths, paths.load::<Worker>("worker.json")?.as_ref())?,
    })
}

#[derive(Serialize, Deserialize, Default)]
pub(crate) struct State {
    pub(crate) records: Vec<Record>,
    #[serde(default)]
    pub(crate) history: Vec<History>,
    /// Pruned project file schedule IDs the file still has; they must not be recreated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) retired: Vec<String>,
    /// With a coordinator: schedules whose claim it has not heard yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) unsynced: Vec<String>,
    /// The worker id whose coordinator's schedules these are, once cached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) coordinator: Option<String>,
    /// The coordinator's version of them this cache holds.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(crate) version: u64,
    /// With a coordinator: schedules whose claim it heard at a version past
    /// this cache's, with others' changes between; an older word keeps it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) heard: std::collections::BTreeMap<String, u64>,
}

/// The coordinator heard schedule `id`'s claim at `version`. The cache
/// moves to it only when nothing else changed there between: else its word
/// at `version` brings those changes, and until then an older word keeps
/// this claim.
pub(crate) fn heard(state: &mut State, id: &str, version: u64) {
    if version == state.version + 1 {
        state.version = version;
    } else if version > state.version {
        state.heard.insert(id.to_owned(), version);
    }
}

pub(crate) fn is_zero(value: &u64) -> bool {
    *value == 0
}

pub(crate) struct Paths {
    pub(crate) dir: PathBuf,
}

impl Paths {
    pub(crate) fn new() -> Result<Self> {
        Self::at(vendetta_protocol_rt::state_directory().join("schedules"))
    }

    pub(crate) fn at(dir: PathBuf) -> Result<Self> {
        vendetta_protocol_rt::private_directory(
            &dir,
            "Schedule directory must be private, owned, and not a symlink",
        )?;
        Ok(Self { dir })
    }

    pub(crate) fn open(&self, name: &str, create: bool) -> Result<File> {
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

    pub(crate) fn try_lock(&self, name: &str) -> Result<Option<File>> {
        let file = self.open(name, true)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn lock(&self, name: &str) -> Result<File> {
        let file = self.open(name, true)?;
        file.lock()?;
        Ok(file)
    }

    /// [`Paths::lock`] waited for until `until`, and tried once in any case: a
    /// [`NotYet`](crate::NotYet) while another, such as a run, still holds it.
    pub(crate) fn lock_until(&self, name: &str, until: Instant) -> Result<File> {
        loop {
            if let Some(lock) = self.try_lock(name)? {
                return Ok(lock);
            }
            if Instant::now() >= until {
                return Err(not_yet(anyhow!("a run holds the schedules")));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(crate) fn load<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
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

    pub(crate) fn save(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let raw = serde_json::to_vec(value)?;
        ensure!(
            raw.len() as u64 <= MAX_BYTES,
            "Schedule state exceeds size limit"
        );
        let temp = format!(".{}.tmp", nonce()?);
        vendetta_protocol_rt::write_state(&self.dir, name, &temp, &raw)
    }

    pub(crate) fn state(&self) -> Result<State> {
        let state: State = self.load("state.json")?.unwrap_or_default();
        ensure!(
            state
                .records
                .iter()
                .filter(|r| r.schedule.plugin.is_none())
                .count()
                <= MAX_SCHEDULES,
            "Too many schedules"
        );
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

pub(crate) fn nonce() -> Result<String> {
    vendetta_protocol_rt::process::uuid()
}

// Canonicalize existing ancestors as well as sockets; a not-yet-created server
// must address the same durable store after it appears.
pub(crate) fn absolute(path: &Path) -> Result<PathBuf> {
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

pub(crate) fn ephemeral_handle(value: &str) -> bool {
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

/// The provider and session a conversation key names; a process key names none.
pub fn conversation_of(key: &str) -> Option<(&str, &str)> {
    let mut rest = key.strip_prefix("vendetta:conversation:v1")?;
    let mut parts = [""; 2];
    for part in &mut parts {
        let (length, value) = rest.strip_prefix('/')?.split_once(':')?;
        let (value, remaining) = value.split_at_checked(length.parse().ok()?)?;
        *part = value;
        rest = remaining;
    }
    (rest.is_empty()
        && vendetta_protocol::ProviderId::new(parts[0]).is_ok()
        && vendetta_harness::safe_session_id(parts[1]))
    .then_some((parts[0], parts[1]))
}

/// How many of a schedule's own conversations seeding looks at, newest first.
pub(crate) const SEED_CANDIDATES: usize = 16;

/// The newest conversation a schedule's own earlier runs started that it can
/// still reuse, for a schedule switched to reuse.
pub(crate) fn seed(
    agents: &dyn Agents,
    history: &[History],
    schedule: &Schedule,
) -> Option<Conversation> {
    let mut seen = std::collections::HashSet::new();
    history
        .iter()
        .rev()
        .filter(|event| event.id == schedule.id)
        .filter_map(|event| {
            let receipt = event.receipt.as_ref()?;
            let started = conversation_started(receipt, &schedule.provider, event.started_ms)?;
            seen.insert(started.session_id.clone()).then_some(started)
        })
        .take(SEED_CANDIDATES)
        .find_map(|started| {
            let hint = started.session_file.as_deref().map(Path::new);
            let found = agents
                .reusable(schedule, &started.session_id, hint)
                .ok()??;
            Some(found_conversation(
                &schedule.provider,
                &started.session_id,
                found,
                started.since_ms,
            ))
        })
}

pub(crate) fn validate_id(id: &str) -> Result<()> {
    ensure!(
        !id.trim().is_empty() && id.len() <= 256,
        "Schedule ID must contain 1–256 bytes"
    );
    Ok(())
}

pub fn normalize_at(value: &str) -> Result<String> {
    Ok(parse_at(value)?.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// A `schedule add` or `update`'s `--at`: RFC 3339, or a plain time read in
/// this process's local zone (`TZ`, else `/etc/localtime`), such as
/// `tomorrow 09:00` or `in 20 minutes`.
pub fn normalize_given_at(value: &str) -> Result<String> {
    let trimmed = value.trim();
    let rfc = chrono::DateTime::parse_from_rfc3339(trimmed).is_ok()
        || trimmed.contains(['T', 't', '+', 'Z', 'z'])
            && !trimmed.to_lowercase().starts_with(char::is_alphabetic);
    if rfc {
        return normalize_at(trimmed);
    }
    Ok(parse_plain_at(trimmed, &Local::now())?.to_rfc3339_opts(SecondsFormat::Secs, true))
}

pub(crate) fn validate_changed_at(
    schedule: &Schedule,
    previous: Option<&Schedule>,
    now: i64,
) -> Result<()> {
    if let Some(at) = &schedule.at
        && previous.and_then(|previous| previous.at.as_deref()) != Some(at.as_str())
    {
        ensure!(
            parse_at(at)?.timestamp() > now,
            "One-time timestamp must be in the future"
        );
    }
    Ok(())
}

/// In the worker, which knows every harness a plugin declares or is enabled
/// to declare, a schedule names one it knows; elsewhere any harness id
/// stands, and a run of one that is off says so.
pub(crate) fn known_harness(agents: &dyn Agents, schedule: &Schedule) -> Result<()> {
    ensure!(
        agents.knows_harness(&schedule.provider),
        "Unsupported provider: no harness {} is known",
        schedule.provider
    );
    Ok(())
}

/// `schedule` checked as one being added or changed: as any kept schedule,
/// and against what its harness declared: a new agent's starts agents, and
/// one reused is resumed exactly. A kept schedule is not checked against
/// harnesses, which come and go with their plugins: its run fails.
pub(crate) fn validate_new(agents: &dyn Agents, schedule: &Schedule) -> Result<()> {
    validate(schedule)?;
    let mut launchable = || {
        let capabilities = agents.capabilities(&schedule.provider);
        ensure!(
            schedule.session_id.is_some() || capabilities.launchable,
            "No {0} agent can be started here: `vendetta plugin enable harness-{0}` turns {0} on, \
             and --session-id resumes a conversation it has",
            schedule.provider
        );
        Ok(capabilities)
    };
    // A harness plugin that is starting has not declared yet.
    let capabilities = agents.while_starting(&schedule.provider, &mut launchable)?;
    ensure!(
        !schedule.reuse || capabilities.transcripts,
        "Reusing a conversation needs a provider Vendetta resumes exactly and no session ID"
    );
    ensure!(
        schedule.headless != Some(true) || capabilities.headless,
        "{} agents can't run without a terminal",
        schedule.provider
    );
    Ok(())
}

pub fn validate(schedule: &Schedule) -> Result<()> {
    validate_id(&schedule.id)?;
    if let Some(plugin) = &schedule.plugin {
        ensure!(
            schedule.source.is_none()
                && !plugin.is_empty()
                && schedule
                    .id
                    .strip_prefix(plugin.as_str())
                    .and_then(|rest| rest.strip_prefix('-'))
                    .is_some_and(|rest| !rest.is_empty()),
            "Invalid plugin schedule"
        );
        ensure!(
            !schedule.master || (schedule.session_id.is_some() && !schedule.reuse),
            "A Master schedule names the Master's exact conversation"
        );
        if let Some(guard) = &schedule.guard {
            ensure!(
                vendetta_protocol::valid_service_name(&guard.service)
                    && vendetta_protocol::valid_service_name(&guard.method)
                    && (guard.args.is_null() || guard.args.is_object())
                    && guard.args.to_string().len() <= 4096,
                "A schedule's guard names a service method, with args an object of at most 4 KiB"
            );
        }
    } else {
        ensure!(
            !schedule.master && schedule.guard.is_none(),
            "Only a plugin's schedule targets the Master or has a guard"
        );
    }
    match &schedule.source {
        Some(source) => ensure!(
            source.kind == "file"
                && !schedule.master
                && schedule.guard.is_none()
                && schedule.session_id.is_none()
                && schedule.id.starts_with(SCHEDULE_PREFIX)
                && (source.agent.is_none() || !schedule.reuse),
            "Invalid project file schedule"
        ),
        None => ensure!(
            !schedule.id.starts_with(SCHEDULE_PREFIX),
            "Schedule IDs starting with {} belong to project files",
            SCHEDULE_PREFIX
        ),
    }
    match (&schedule.cron, &schedule.at) {
        (Some(cron), None) => {
            Cron::parse(cron)?;
            zone(schedule)?;
        }
        (None, Some(at)) => {
            parse_at(at)?;
            ensure!(
                schedule.timezone.is_none(),
                "A time zone applies only to cron schedules"
            );
        }
        // On demand: run now, or a plugin's trigger.
        (None, None) => ensure!(
            schedule.timezone.is_none(),
            "A time zone applies only to cron schedules"
        ),
        _ => bail!("Choose one timing: cron, at, or on demand"),
    }
    // Any harness's id: one whose plugin is off schedules against a live
    // session, and the run says so if it is still off.
    ensure!(
        vendetta_protocol::ProviderId::new(&schedule.provider).is_ok(),
        "Unsupported provider"
    );
    ensure!(
        schedule
            .session_id
            .as_deref()
            .is_none_or(vendetta_harness::safe_session_id),
        "Session ID must be an exact nonempty provider conversation ID"
    );
    ensure!(
        schedule
            .session_id
            .as_deref()
            .is_none_or(|id| !ephemeral_handle(id))
            && !ephemeral_handle(&schedule.tmux_session),
        "Use exact provider session_id and tmux session name, never agent selection handles"
    );
    ensure!(
        schedule.session_file.is_none() || schedule.session_id.is_some(),
        "Session file requires existing-session mode"
    );
    ensure!(
        !schedule.reuse || schedule.session_id.is_none(),
        "Reusing a conversation needs a provider Vendetta resumes exactly and no session ID"
    );
    ensure!(
        schedule.headless.is_none() || schedule.session_id.is_none(),
        "headless applies only to a schedule that starts a new agent"
    );
    ensure!(
        vendetta_protocol::text_ok(&schedule.prompt, 65536),
        "Prompt must contain 1–65536 bytes with no terminal control characters"
    );
    if let Some(placement) = &schedule.placement {
        ensure!(
            word(&placement.project_id, 512)
                && placement
                    .place
                    .as_deref()
                    .is_none_or(|place| word(place, 128))
                && placement
                    .on_host
                    .as_deref()
                    .is_none_or(|on_host| word(on_host, 128))
                && placement.subdir.as_deref().is_none_or(|subdir| {
                    word(subdir, 512)
                        && Path::new(subdir)
                            .components()
                            .all(|part| matches!(part, Component::Normal(_)))
                }),
            "A project schedule names a project id, a place, and a folder inside its checkout"
        );
        return Ok(());
    }
    ensure!(
        !schedule.tmux_session.is_empty()
            && !schedule.tmux_session.starts_with('-')
            && !schedule.tmux_session.contains(':')
            && !schedule.tmux_session.chars().any(char::is_control),
        "Invalid tmux session name"
    );
    ensure!(
        Path::new(&schedule.cwd).is_absolute(),
        "Working directory must be absolute"
    );
    Ok(())
}

/// One line of at most `limit` bytes, with no control characters.
pub(crate) fn word(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit && !text.chars().any(char::is_control)
}

pub(crate) fn check_expected(state: &State, expected: Option<&Schedule>) -> Result<()> {
    if let Some(expected) = expected {
        let current = &state.records[find(state, &expected.id)?].schedule;
        ensure!(
            current == expected,
            "Schedule changed since confirmation; inspect its current configuration and confirm again"
        );
    }
    Ok(())
}

pub(crate) fn find(state: &State, id: &str) -> Result<usize> {
    validate_id(id)?;
    state
        .records
        .iter()
        .position(|r| r.schedule.id == id)
        .context("Schedule ID not found")
}
