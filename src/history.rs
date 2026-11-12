//! Bounded lifecycle journals, deduplication, server identity, and observed fallback.

use crate::{
    codex::{Discovered, State, ranked_agents},
    hooks::HookState,
    host::Pane,
};
use anyhow::{Result, ensure};
use muxscope_protocol::Provider;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const JOURNAL_LIMIT: usize = 256;
const MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

struct Lock(fs::File);
impl Drop for Lock {
    fn drop(&mut self) {
        // Closing our descriptor alone can leave the lock held by a forked child.
        let _ = self.0.unlock();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Started,
    Working,
    Input,
    Approval,
    Completed,
    Interrupted,
    Stopped,
    Error,
    Detected,
}

impl Activity {
    pub fn of(state: State, detail: &str) -> Self {
        match state {
            State::Running => Self::Working,
            State::Approval => Self::Approval,
            State::Input if detail.starts_with("Turn complete") => Self::Completed,
            State::Input if detail.starts_with("Agent error") => Self::Error,
            State::Input => Self::Input,
            State::Idle if detail == "Session ended" => Self::Stopped,
            State::Idle if detail == "Interrupted" => Self::Interrupted,
            State::Idle => Self::Started,
            State::Unknown => Self::Detected,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Working => "started working",
            Self::Input => "asked for input",
            Self::Approval => "asked for permission",
            Self::Completed => "completed · ready for you",
            Self::Interrupted => "interrupted",
            Self::Stopped => "stopped",
            Self::Error => "reported an error",
            Self::Detected => "detected",
        }
    }
    pub fn attention(self) -> bool {
        matches!(
            self,
            Self::Input | Self::Approval | Self::Completed | Self::Error
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    /// The machine boot the process ran in.
    pub boot: String,
    /// The tmux server that showed it, empty outside tmux.
    pub server: String,
    /// Proven ownership of this observed process's native agent pane.
    #[serde(default)]
    pub managed: bool,
    pub pane: String,
    pub tmux_session: String,
    pub provider: String,
    pub pid: u32,
    pub process_start: String,
    pub session_id: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub session_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_profile_id: Option<String>,
    #[serde(skip)]
    pub exited: bool,
    pub state: State,
    #[serde(default)]
    pub activity: Option<Activity>,
    /// Absent from a stopped machine's entries, which the host keeps as metadata only.
    #[serde(default)]
    pub detail: String,
    pub updated_ms: i64,
    pub title: String,
    pub project: String,
    pub tab: String,
}

impl Entry {
    /// The recorded title as shown: older Claude records kept the status
    /// glyph Claude leads its terminal title with.
    pub fn shown_title(&self) -> String {
        if self.provider == "claude" {
            crate::titles::claude(&self.title)
        } else {
            self.title.clone()
        }
    }

    /// Process identity stays stable across linked sessions and conversation renames.
    pub fn agent_key(&self) -> (String, String, u32, String) {
        (
            self.boot.clone(),
            self.provider.clone(),
            self.pid,
            self.process_start.clone(),
        )
    }

    pub fn matches_pane(&self, pane: &Pane) -> bool {
        !self.exited
            && !pane.dead
            && pane.server == self.server
            && pane.id == self.pane
            && pane.session == self.tmux_session
            && pane.agents.iter().any(|agent| {
                agent.pid == self.pid
                    && agent.provider == self.provider
                    && (self.session_id.is_empty() || agent.session_id == self.session_id)
            })
    }
    pub fn activity(&self) -> Activity {
        self.activity
            .unwrap_or_else(|| Activity::of(self.state, &self.detail))
    }
    fn same_process(&self, other: &Self) -> bool {
        self.boot == other.boot
            && self.provider == other.provider
            && self.pid == other.pid
            && self.process_start == other.process_start
    }
    fn same_agent(&self, other: &Self) -> bool {
        self.same_process(other) && self.session_id == other.session_id
    }
    fn same_conversation(&self, other: &Self) -> bool {
        self.provider == other.provider
            && if !self.session_id.is_empty() && !other.session_id.is_empty() {
                self.session_id == other.session_id
            } else {
                !self.session_file.is_empty() && self.session_file == other.session_file
            }
    }
    fn fill_metadata(&mut self, saved: &Self) {
        if !self.session_id.is_empty()
            && !saved.session_id.is_empty()
            && self.session_id != saved.session_id
        {
            return;
        }
        if self.same_process(saved)
            && !self.process_start.is_empty()
            && self.server == saved.server
            && self.pane == saved.pane
            && self.tmux_session == saved.tmux_session
        {
            self.managed |= saved.managed;
        }
        if self.session_profile_id.is_none() {
            self.session_profile_id
                .clone_from(&saved.session_profile_id);
        }
        for (field, value) in [
            (&mut self.session_id, &saved.session_id),
            (&mut self.title, &saved.title),
            (&mut self.project, &saved.project),
            (&mut self.tab, &saved.tab),
            (&mut self.cwd, &saved.cwd),
            (&mut self.session_file, &saved.session_file),
        ] {
            if field.is_empty() {
                field.clone_from(value);
            }
        }
    }
    /// Fill the title, cwd, and transcript from the exact transcript. `false`
    /// for a Claude session with no transcript: Claude names a session before
    /// its first message but writes nothing until then, so a Claude opened
    /// and closed without one leaves nothing to restore.
    fn recover_title(
        &mut self,
        indexes: &mut std::collections::HashMap<PathBuf, Option<crate::titles::Titles>>,
    ) -> bool {
        let Some(provider) =
            Provider::parse(&self.provider).filter(|p| crate::providers::supports_transcripts(*p))
        else {
            return true;
        };
        if !crate::providers::safe_session_id(&self.session_id) {
            return true;
        }
        let hint = (!self.session_file.is_empty()).then(|| Path::new(&self.session_file));
        // A Codex title comes from its session index, which changes apart
        // from the transcript; the others' only from the transcript itself.
        let cached = (provider != Provider::Codex)
            .then(|| hint.and_then(|hint| Recovered::key(provider, &self.session_id, hint)))
            .flatten();
        if let Some((key, stamp)) = &cached
            && let Some(recovered) = Recovered::get(key, stamp)
        {
            if let Some(cwd) = recovered.cwd {
                self.cwd = cwd;
            }
            if let Some(title) = recovered.title {
                self.title = title;
            }
            self.session_file = key.2.to_string_lossy().into_owned();
            return true;
        }
        let path = match crate::providers::resolve_session_file(provider, &self.session_id, hint) {
            Ok(Some(path)) => path,
            Ok(None) => return provider != Provider::Claude,
            Err(_) => return true,
        };
        let mut cwd = None;
        if provider == Provider::Claude {
            let Some((_, found)) = fs::File::open(&path).ok().and_then(|mut file| {
                crate::providers::session_metadata_file(&mut file, provider, &self.session_id)
            }) else {
                return true;
            };
            self.cwd.clone_from(&found);
            cwd = Some(found);
        }
        let title = crate::titles::conversation(&path, provider, &self.session_id, indexes);
        if let Some(title) = &title {
            self.title.clone_from(title);
        }
        if let Some((key, stamp)) = cached
            && key.2 == path
        {
            Recovered::put(key, Recovered { stamp, cwd, title });
        }
        self.session_file = path.to_string_lossy().into_owned();
        true
    }
    // A filtered or temporarily unreadable process is not an exited session.
    /// A machine's process is never looked for here: its machine said it
    /// exited, and checks again as it deletes.
    pub fn process_exited(&self) -> bool {
        crate::machines::route::entry_machine(self).is_some()
            || self.boot != boot_id()
            || process_exited(self.pid, &self.process_start)
    }
}

/// Journals as last parsed, by path, while their files are unchanged: every
/// listing of the history loads the newest 256.
struct Journals;

type Journal = std::sync::Arc<Vec<Entry>>;

/// A file's device, inode, length, and modification time.
type Stamp = (u64, u64, u64, i64, i64);

static JOURNALS: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, (Stamp, Journal)>>> =
    std::sync::Mutex::new(None);

impl Journals {
    /// Each journal's entries, parsed again only when its file changed. A
    /// journal that cannot be read or parsed is left out, as before.
    fn read(files: impl Iterator<Item = (PathBuf, Stamp)>) -> Vec<Journal> {
        let mut cache = JOURNALS.lock().unwrap_or_else(|poison| poison.into_inner());
        let previous = cache.take().unwrap_or_default();
        let mut current = std::collections::HashMap::new();
        let mut journals = Vec::new();
        for (path, stamp) in files {
            let journal = match previous.get(&path) {
                Some((cached, journal)) if *cached == stamp => journal.clone(),
                _ => {
                    let Some(entries) = fs::read(&path)
                        .ok()
                        .and_then(|raw| serde_json::from_slice::<Vec<Entry>>(&raw).ok())
                    else {
                        continue;
                    };
                    std::sync::Arc::new(entries)
                }
            };
            journals.push(journal.clone());
            current.insert(path, (stamp, journal));
        }
        // Only the journals this load read stay: the cache stays as small
        // as one history.
        *cache = Some(current);
        journals
    }
}

fn stamp(metadata: &fs::Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    (
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
    )
}

/// What [`Entry::recover_title`] read from a transcript, kept while the
/// file is unchanged: every listing of the history recovers each entry.
struct Recovered {
    stamp: Stamp,
    cwd: Option<String>,
    title: Option<String>,
}

/// The provider, conversation, and transcript a hint resolves to.
type RecoveredKey = (Provider, String, PathBuf);

static RECOVERED: std::sync::Mutex<Option<std::collections::HashMap<RecoveredKey, Recovered>>> =
    std::sync::Mutex::new(None);

impl Recovered {
    /// The key and the file's stamp for a hint that names a file now.
    fn key(provider: Provider, session_id: &str, hint: &Path) -> Option<(RecoveredKey, Stamp)> {
        // As resolve_session_file refuses them.
        if !hint.is_absolute() || hint.to_string_lossy().chars().any(char::is_control) {
            return None;
        }
        let path = fs::canonicalize(hint).ok()?;
        let metadata = fs::metadata(&path).ok().filter(fs::Metadata::is_file)?;
        Some(((provider, session_id.to_owned(), path), stamp(&metadata)))
    }

    fn get(key: &RecoveredKey, stamp: &Stamp) -> Option<Self> {
        let cache = RECOVERED
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let recovered = cache.as_ref()?.get(key)?;
        (recovered.stamp == *stamp).then(|| Self {
            stamp: recovered.stamp,
            cwd: recovered.cwd.clone(),
            title: recovered.title.clone(),
        })
    }

    fn put(key: RecoveredKey, recovered: Self) {
        let mut cache = RECOVERED
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let cache = cache.get_or_insert_with(std::collections::HashMap::new);
        // Bounded: history holds a week of conversations.
        if cache.len() >= 8192 {
            cache.clear();
        }
        cache.insert(key, recovered);
    }
}

pub(crate) fn process_exited(pid: u32, start: &str) -> bool {
    let current = crate::codex::process_start(pid);
    if current.is_empty() {
        !muxscope_protocol::process::alive(pid)
    } else {
        !start.is_empty() && current != start
    }
}

use muxscope_ui_common::process::boot_id;

/// Archives share a socket namespace, not the lifetime-specific tmux IDs in it.
pub fn same_server(left: &str, right: &str) -> bool {
    !left.is_empty() && server_namespace(left) == server_namespace(right)
}

pub fn directory() -> PathBuf {
    crate::hooks::directory().join("history")
}

pub(crate) use muxscope_host::{server_namespace, server_parts};

/// Whether this hook's environment names a terminal host at all.
fn in_a_host() -> bool {
    ["TMUX", "KITTY_WINDOW_ID"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
}

pub fn record_hook(signal: &HookState) -> Result<()> {
    if boot_id().is_empty() {
        return Ok(());
    }
    // Inside a host, the hook also records where the agent is shown. Ask only
    // when its environment says it runs in one: hooks run on every agent event.
    let shown = in_a_host()
        .then(|| {
            crate::host::open(None)
                .ok()?
                .placement(signal.pid, &signal.process_start)
        })
        .flatten()
        .unwrap_or_default();
    let (server, tmux_session, pane) = (
        shown.server.clone(),
        shown.session.clone(),
        shown.pane.clone(),
    );
    let cwd = std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut entry = Entry {
        boot: boot_id().to_owned(),
        project: if server.is_empty() {
            crate::codex::project(&cwd)
        } else {
            String::new()
        },
        server,
        managed: false,
        pane,
        tmux_session,
        provider: signal.provider.clone(),
        pid: signal.pid,
        process_start: signal.process_start.clone(),
        session_id: signal.session_id.clone(),
        session_profile_id: Provider::parse(&signal.provider)
            .is_some_and(crate::providers::supports_session_profiles)
            .then(|| crate::session_profiles::process_marker(signal.pid, &signal.process_start))
            .flatten(),
        cwd,
        session_file: String::new(),
        exited: false,
        state: signal.state,
        activity: signal.activity,
        detail: signal.detail.clone(),
        updated_ms: signal.updated_ms,
        title: String::new(),
        tab: String::new(),
    };
    // A delayed hook may belong to a previous process or conversation in its
    // pane. Take the pane's project, tab, and ownership, never its OSC title.
    if !shown.project.is_empty() {
        entry.project = shown.project;
        entry.tab = shown.tab;
        if let Some(managed) = shown.managed {
            entry.managed = managed;
        }
    }
    append(&directory(), "hook", &entry)?;
    if let Some(token) = &entry.session_profile_id
        && !entry.session_id.is_empty()
    {
        crate::session_profiles::bind(&entry.provider, &entry.session_id, token, None)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Deleted {
    agent: (String, String, u32, String),
    /// The provider conversation it ran, when it named one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    session_id: String,
    deleted_ms: i64,
}

/// Whether the owner deleted this conversation from the history in the last
/// week, as a reusing schedule must know before resuming it.
pub(crate) fn conversation_deleted(provider: &str, session_id: &str) -> Result<bool> {
    conversation_deleted_in(&directory(), provider, session_id)
}

/// The transcript the history last recorded for this conversation, if any.
pub(crate) fn session_file_of(provider: &str, session_id: &str) -> Option<String> {
    session_file_in(&directory(), provider, session_id)
}

fn session_file_in(dir: &Path, provider: &str, session_id: &str) -> Option<String> {
    load(dir, chrono::Utc::now().timestamp_millis())
        .into_iter()
        .filter(|entry| {
            entry.provider == provider
                && entry.session_id == session_id
                && !session_id.is_empty()
                && !entry.session_file.is_empty()
        })
        .max_by_key(|entry| entry.updated_ms)
        .map(|entry| entry.session_file)
}

fn conversation_deleted_in(dir: &Path, provider: &str, session_id: &str) -> Result<bool> {
    let cutoff = chrono::Utc::now().timestamp_millis() - MAX_AGE_MS;
    Ok(!session_id.is_empty()
        && deleted(dir)?.iter().any(|removed| {
            removed.deleted_ms >= cutoff
                && removed.agent.1 == provider
                && removed.session_id == session_id
        }))
}

fn deleted(dir: &Path) -> Result<Vec<Deleted>> {
    let raw = match fs::read(dir.join("deleted.json")) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.into()),
    };
    Ok(serde_json::from_slice(&raw)?)
}

fn save(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let temporary = dir.join(format!(".{name}-{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(&serde_json::to_vec(value)?)?;
    file.sync_all()?;
    fs::rename(&temporary, dir.join(format!("{name}.json")))?;
    Ok(())
}

pub fn delete(entry: &Entry) -> Result<()> {
    delete_from(&directory(), entry)
}

pub(crate) fn delete_from(dir: &Path, entry: &Entry) -> Result<()> {
    ensure!(
        entry.exited && entry.process_exited(),
        "Only exited history can be deleted"
    );
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // Writers hold the same directory inode shared; persist the tombstone before
    // removing any records so stale scans and delayed hooks cannot resurrect them.
    let lock = fs::File::open(dir)?;
    lock.lock()?;
    let lock = Lock(lock);
    ensure!(entry.process_exited(), "This agent is still running");
    let now = chrono::Utc::now().timestamp_millis();
    let mut removed = deleted(dir)?;
    removed.retain(|item| item.deleted_ms >= now - MAX_AGE_MS);
    let mut identities: std::collections::HashSet<_> =
        removed.iter().map(|item| item.agent.clone()).collect();
    if identities.insert(entry.agent_key()) {
        removed.push(Deleted {
            agent: entry.agent_key(),
            session_id: entry.session_id.clone(),
            deleted_ms: now,
        });
    }
    let mut journals = Vec::new();
    for file in fs::read_dir(dir)?.flatten() {
        let path = file.path();
        if path.extension().is_none_or(|extension| extension != "json")
            || file.file_name() == "deleted.json"
        {
            continue;
        }
        let Some(mut entries) = fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<Vec<Entry>>(&raw).ok())
        else {
            continue;
        };
        let before = entries.len();
        entries.retain(|saved| {
            if saved.same_process(entry)
                || (saved.same_conversation(entry) && saved.process_exited())
            {
                if identities.insert(saved.agent_key()) {
                    removed.push(Deleted {
                        agent: saved.agent_key(),
                        session_id: saved.session_id.clone(),
                        deleted_ms: now,
                    });
                }
                false
            } else {
                true
            }
        });
        if entries.len() != before {
            journals.push((path, entries));
        }
    }
    save(dir, "deleted", &removed)?;
    lock.0.sync_all()?;
    for (path, entries) in journals {
        let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        // Keep journal lock files: a delayed writer may already hold that inode.
        save(dir, name, &entries)?;
    }
    lock.0.sync_all()?;
    Ok(())
}

// Each writer has a bounded journal. Atomic replacement keeps readers away from
// partial JSON; a nonblocking lock coalesces concurrent hooks/chooser instances.
fn append(dir: &Path, source: &str, entry: &Entry) -> Result<bool> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // Coordinate expiry with writers, including writers waiting on a journal
    // lock. Lock the directory inode so cleanup cannot split a lock namespace.
    let directory_lock = fs::File::open(dir)?;
    if directory_lock.try_lock_shared().is_err() {
        return Ok(false);
    }
    let _directory_lock = Lock(directory_lock);
    let key = entry.agent_key();
    let cutoff = chrono::Utc::now().timestamp_millis() - MAX_AGE_MS;
    if deleted(dir)?
        .iter()
        .any(|removed| removed.deleted_ms >= cutoff && removed.agent == key)
    {
        return Ok(false);
    }
    let name = format!(
        "{source}-{}-{}-{}",
        entry.provider, entry.pid, entry.process_start
    );
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join(format!("{name}.lock")))?;
    // A concurrent hook may still be finishing. Bound observer latency.
    for attempt in 0..5 {
        if lock.try_lock().is_ok() {
            break;
        }
        if attempt == 4 {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let _lock = Lock(lock);
    let destination = dir.join(format!("{name}.json"));
    let mut entries = fs::read(&destination)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Vec<Entry>>(&raw).ok())
        .unwrap_or_default();
    let mut entry = entry.clone();
    if let Some(last) = entries.last_mut() {
        if last.same_process(&entry) {
            entry.fill_metadata(last);
        }
        if last.same_agent(&entry) && last.activity() == entry.activity() {
            if last.title == entry.title
                && last.project == entry.project
                && last.tab == entry.tab
                && last.cwd == entry.cwd
                && last.session_file == entry.session_file
                && last.managed == entry.managed
            {
                return Ok(false);
            }
            // Metadata changes should not manufacture a new activity timestamp.
            entry.updated_ms = last.updated_ms;
            entry.state = last.state;
            entry.detail.clone_from(&last.detail);
            *last = entry;
            save(dir, &name, &entries)?;
            return Ok(true);
        }
    }
    entries.push(entry);
    if entries.len() > JOURNAL_LIMIT {
        entries.drain(..entries.len() - JOURNAL_LIMIT);
    }
    save(dir, &name, &entries)?;
    Ok(true)
}
fn expired(modified: std::time::SystemTime) -> bool {
    modified
        .elapsed()
        .is_ok_and(|age| age.as_millis() >= MAX_AGE_MS as u128)
}

fn reclaim(path: &Path) {
    let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
        return;
    };
    if !stem.starts_with("hook-") && !stem.starts_with("observed-") {
        return;
    }
    let mut identity = stem.rsplitn(3, '-');
    let Some(start) = identity.next().filter(|start| start.parse::<u64>().is_ok()) else {
        return;
    };
    let Some(pid) = identity.next().and_then(|pid| pid.parse::<u32>().ok()) else {
        return;
    };
    let current = crate::codex::process_start(pid);
    let dead = if current.is_empty() {
        !muxscope_protocol::process::alive(pid)
    } else {
        current != start
    };
    if !dead {
        return;
    }
    if path.extension().is_some_and(|ext| ext == "lock") {
        match fs::metadata(path.with_extension("json")) {
            Ok(metadata) if metadata.modified().is_ok_and(expired) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return,
        }
        // Never unlink a journal lock while a writer holds it.
        let Ok(lock) = fs::OpenOptions::new().write(true).open(path) else {
            return;
        };
        if lock.try_lock().is_ok() {
            let _lock = Lock(lock);
            let _ = fs::remove_file(path);
        }
    } else {
        let lock_path = path.with_extension("lock");
        if lock_path.exists() {
            let Ok(lock) = fs::OpenOptions::new().write(true).open(lock_path) else {
                return;
            };
            if lock.try_lock().is_err() {
                return;
            }
            let _lock = Lock(lock);
            let _ = fs::remove_file(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

/// The journal files a listing of the history reads, the newest first.
const LISTED_JOURNALS: usize = 256;

fn load(dir: &Path, now: i64) -> Vec<Entry> {
    load_newest(dir, now, LISTED_JOURNALS)
}

/// The recorded entries of a conversation, from every journal of the last
/// seven days, not only those a listing reads: one listed a moment ago
/// stays known when newer journals move it out of that window.
pub(crate) fn recorded(key: &str) -> Vec<Entry> {
    recorded_in(&directory(), key, chrono::Utc::now().timestamp_millis())
}

fn recorded_in(dir: &Path, key: &str, now: i64) -> Vec<Entry> {
    load_newest(dir, now, usize::MAX)
        .into_iter()
        .filter(|entry| crate::lifecycle::conversation(entry) == key)
        .collect()
}

fn load_newest(dir: &Path, now: i64, journals: usize) -> Vec<Entry> {
    let Ok(files) = fs::read_dir(dir) else {
        return vec![];
    };
    let cleanup_lock = fs::File::open(dir)
        .ok()
        .filter(|lock| lock.try_lock().is_ok())
        .map(Lock);
    // Read tombstones independently of the bounded journal list, and compact
    // them under the cleanup lock so seven-day retention also bounds metadata.
    let Ok(mut removed) = deleted(dir) else {
        return vec![];
    };
    let before = removed.len();
    removed.retain(|entry| entry.deleted_ms >= now - MAX_AGE_MS);
    if cleanup_lock.is_some() && removed.len() != before {
        let _ = save(dir, "deleted", &removed);
    }
    let removed: std::collections::HashSet<_> =
        removed.into_iter().map(|entry| entry.agent).collect();
    let mut files: Vec<_> = files
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            if file.file_name() == "deleted.json" {
                return None;
            }
            let extension = path.extension()?;
            if extension != "json" && extension != "lock" {
                return None;
            }
            let metadata = file.metadata().ok()?;
            let modified = metadata.modified().ok()?;
            if expired(modified) {
                if cleanup_lock.is_some() {
                    reclaim(&path);
                }
                return None;
            }
            (extension == "json").then(|| (modified, path, stamp(&metadata)))
        })
        .collect();
    drop(cleanup_lock);
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    let journals = Journals::read(
        files
            .into_iter()
            .take(journals)
            .map(|(_, path, stamp)| (path, stamp)),
    );
    let mut entries: Vec<_> = journals
        .iter()
        .flat_map(|entries| entries.iter().rev().cloned())
        .filter(|entry| entry.updated_ms >= now - MAX_AGE_MS)
        // Without its start time an observation names no process; its
        // process's own records hold the conversation.
        .filter(|entry| !entry.process_start.is_empty())
        .filter(|entry| !removed.contains(&entry.agent_key()))
        .collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_ms));
    entries
}

pub(crate) fn session_profile_marker(provider: &str, session_id: &str) -> Option<String> {
    if session_id.is_empty() {
        return None;
    }
    load(&directory(), chrono::Utc::now().timestamp_millis())
        .into_iter()
        .find_map(|entry| {
            (entry.provider == provider && entry.session_id == session_id)
                .then_some(entry.session_profile_id)
                .flatten()
        })
}

pub(crate) fn session_file(
    boot: &str,
    provider: &str,
    pid: u32,
    process_start: &str,
    session_id: &str,
) -> Option<PathBuf> {
    session_file_from(
        &directory(),
        boot,
        provider,
        pid,
        process_start,
        session_id,
        chrono::Utc::now().timestamp_millis(),
    )
}

fn session_file_from(
    directory: &Path,
    boot: &str,
    provider: &str,
    pid: u32,
    process_start: &str,
    session_id: &str,
    now: i64,
) -> Option<PathBuf> {
    if process_start.is_empty() || session_id.is_empty() {
        return None;
    }
    // Read the exact journal observation before refresh merges resumed
    // conversations or replaces an older session in the same process. Every
    // journal Muxscope writes is named for the one process it records, so
    // those are read first; any other journal only when they have none.
    let exact = |entry: &Entry| {
        entry.boot == boot
            && entry.provider == provider
            && entry.pid == pid
            && entry.process_start == process_start
            && entry.session_id == session_id
            && !entry.session_file.is_empty()
    };
    own_session_file(directory, provider, pid, process_start, now, &exact).or_else(|| {
        load(directory, now)
            .into_iter()
            .find(|entry| exact(entry))
            .map(|entry| PathBuf::from(entry.session_file))
    })
}

/// The newest exact observation in the journals named for this process.
fn own_session_file(
    directory: &Path,
    provider: &str,
    pid: u32,
    process_start: &str,
    now: i64,
    exact: &dyn Fn(&Entry) -> bool,
) -> Option<PathBuf> {
    let suffix = format!("-{provider}-{pid}-{process_start}.json");
    let removed: std::collections::HashSet<_> = deleted(directory)
        .ok()?
        .into_iter()
        .filter(|removed| removed.deleted_ms >= now - MAX_AGE_MS)
        .map(|removed| removed.agent)
        .collect();
    fs::read_dir(directory)
        .ok()?
        .flatten()
        .filter(|file| {
            file.file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(&suffix))
                && file
                    .metadata()
                    .ok()
                    .and_then(|metadata| metadata.modified().ok())
                    .is_some_and(|modified| !expired(modified))
        })
        .filter_map(|file| fs::read(file.path()).ok())
        .filter_map(|raw| serde_json::from_slice::<Vec<Entry>>(&raw).ok())
        .flatten()
        .filter(|entry| {
            entry.updated_ms >= now - MAX_AGE_MS
                && !removed.contains(&entry.agent_key())
                && exact(entry)
        })
        .max_by_key(|entry| entry.updated_ms)
        .map(|entry| PathBuf::from(entry.session_file))
}

pub fn refresh(panes: &[Pane], unplaced: &[Discovered], limit: usize) -> Vec<Entry> {
    let dir = directory();
    let now = chrono::Utc::now().timestamp_millis();
    named(refresh_from(&dir, panes, unplaced, limit, now))
}

/// One conversation's entries as `refresh` lists them, from every journal of
/// the last seven days rather than the newest a listing reads: a quiet
/// conversation stays resumable after newer agents push it out of a listing.
pub fn refresh_conversation(panes: &[Pane], unplaced: &[Discovered], key: &str) -> Vec<Entry> {
    let dir = directory();
    let now = chrono::Utc::now().timestamp_millis();
    named(conversation_from(&dir, panes, unplaced, key, now))
}

fn conversation_from(
    dir: &Path,
    panes: &[Pane],
    unplaced: &[Discovered],
    key: &str,
    now: i64,
) -> Vec<Entry> {
    let mut entries = refresh_journals(dir, panes, unplaced, usize::MAX, usize::MAX, now);
    entries.retain(|entry| crate::lifecycle::conversation(entry) == key);
    entries
}

fn named(mut entries: Vec<Entry>) -> Vec<Entry> {
    let names = crate::names::current();
    if !names.is_empty() {
        for entry in &mut entries {
            if let Some(name) = names.get(&crate::lifecycle::conversation(entry)) {
                entry.title.clone_from(name);
            }
        }
    }
    entries
}

/// Unlike refresh's best-effort journal, an idle shutdown requires a durable,
/// readable exact conversation record before any signal is sent.
pub(crate) fn save_before_idle_stop(entry: &Entry) -> Result<()> {
    save_before_idle_stop_at(&directory(), entry)
}

fn save_before_idle_stop_at(dir: &Path, entry: &Entry) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let lock = fs::File::open(dir)?;
    lock.try_lock_shared()?;
    let lock = Lock(lock);
    ensure!(
        !deleted(dir)?
            .iter()
            .any(|item| item.agent == entry.agent_key()),
        "History was deleted; refusing idle shutdown"
    );
    let name = format!(
        "idle-{}-{}-{}",
        entry.provider, entry.pid, entry.process_start
    );
    let mut entry = entry.clone();
    // A long-idle conversation may have no recent provider event. The durable
    // stop checkpoint must remain visible independently of that event's age.
    entry.updated_ms = chrono::Utc::now().timestamp_millis();
    save(dir, &name, &vec![entry])?;
    lock.0.sync_all()?;
    Ok(())
}

fn refresh_from(
    dir: &Path,
    panes: &[Pane],
    unplaced: &[Discovered],
    limit: usize,
    now: i64,
) -> Vec<Entry> {
    refresh_journals(dir, panes, unplaced, LISTED_JOURNALS, limit, now)
}

fn refresh_journals(
    dir: &Path,
    panes: &[Pane],
    unplaced: &[Discovered],
    journals: usize,
    limit: usize,
    now: i64,
) -> Vec<Entry> {
    let mut title_indexes = std::collections::HashMap::new();
    let mut saved: Vec<Entry> = Vec::new();
    let mut positions = std::collections::HashMap::new();
    for entry in load_newest(dir, now, journals) {
        let position = *positions.entry(entry.agent_key()).or_insert(saved.len());
        if let Some(latest) = saved.get_mut(position) {
            latest.fill_metadata(&entry);
        } else {
            saved.push(entry);
        }
    }
    let mut conversation_positions = std::collections::HashMap::new();
    let mut file_positions: std::collections::HashMap<_, Vec<usize>> =
        std::collections::HashMap::new();
    for position in 0..saved.len() {
        let entry = &saved[position];
        let conversation = (entry.provider.clone(), entry.session_id.clone());
        let file = (entry.provider.clone(), entry.session_file.clone());
        let previous: Option<usize> = conversation_positions
            .get(&conversation)
            .or_else(|| {
                file_positions
                    .get(&file)?
                    .iter()
                    .find(|&&previous| entry.same_conversation(&saved[previous]))
            })
            .copied();
        if let Some(previous) = previous {
            let (earlier, later) = saved.split_at_mut(position);
            earlier[previous].fill_metadata(&later[0]);
        }
        let latest = previous.unwrap_or(position);
        if !conversation.1.is_empty() {
            conversation_positions.insert(conversation, latest);
        }
        if !file.1.is_empty() {
            file_positions.entry(file).or_default().push(latest);
        }
    }
    let mut live = live_entries(panes, unplaced);
    let mut processes = std::collections::HashSet::new();
    let mut conversations = std::collections::HashSet::new();
    let mut session_files: std::collections::HashMap<_, std::collections::HashSet<String>> =
        std::collections::HashMap::new();
    // Current monitor state/ranking wins; journal metadata fills missing resume
    // context without reviving an older activity or reordering live agents.
    for entry in &mut live {
        let key = entry.agent_key();
        if let Some(&position) = positions.get(&key) {
            entry.fill_metadata(&saved[position]);
        }
        if let Some(&position) = conversation_positions
            .get(&(entry.provider.clone(), entry.session_id.clone()))
            .or_else(|| {
                file_positions
                    .get(&(entry.provider.clone(), entry.session_file.clone()))?
                    .iter()
                    .find(|&&position| entry.same_conversation(&saved[position]))
            })
        {
            entry.fill_metadata(&saved[position]);
        }
        entry.recover_title(&mut title_indexes);
        processes.insert(key);
        if !entry.session_id.is_empty() {
            conversations.insert((entry.provider.clone(), entry.session_id.clone()));
        }
        if !entry.session_file.is_empty() {
            session_files
                .entry((entry.provider.clone(), entry.session_file.clone()))
                .or_default()
                .insert(entry.session_id.clone());
        }
        let mut observation = entry.clone();
        if observation.updated_ms == 0 {
            observation.updated_ms = now;
        }
        let _ = append(dir, "observed", &observation);
    }
    let exited: Vec<_> = saved.iter().map(Entry::process_exited).collect();
    // A monitored-out live process also suppresses its older conversation.
    for (entry, &exited) in saved.iter().zip(&exited) {
        if !exited {
            if !entry.session_id.is_empty() {
                conversations.insert((entry.provider.clone(), entry.session_id.clone()));
            }
            if !entry.session_file.is_empty() {
                session_files
                    .entry((entry.provider.clone(), entry.session_file.clone()))
                    .or_default()
                    .insert(entry.session_id.clone());
            }
        }
    }
    for (mut entry, exited) in saved.into_iter().zip(exited) {
        if processes.contains(&entry.agent_key()) || !exited {
            continue;
        }
        if (!entry.session_id.is_empty()
            && conversations.contains(&(entry.provider.clone(), entry.session_id.clone())))
            || (!entry.session_file.is_empty()
                && session_files
                    .get(&(entry.provider.clone(), entry.session_file.clone()))
                    .is_some_and(|ids| {
                        entry.session_id.is_empty()
                            || ids.contains(&entry.session_id)
                            || (ids.len() == 1 && ids.contains(""))
                    }))
        {
            continue;
        }
        if !entry.session_id.is_empty() {
            conversations.insert((entry.provider.clone(), entry.session_id.clone()));
        }
        if !entry.session_file.is_empty() {
            session_files
                .entry((entry.provider.clone(), entry.session_file.clone()))
                .or_default()
                .insert(entry.session_id.clone());
        }
        entry.exited = true;
        live.push(entry);
    }
    // Permanent explicit-deletion receipts outlive bounded observation journals.
    // Do not hide a newly running replacement from local process discovery.
    if let Some(parent) = dir.parent()
        && let Ok(requests) = crate::lifecycle::list(&parent.join("notifications"))
    {
        live.retain(|entry| {
            !entry.exited
                || !requests.iter().any(|request| {
                    matches!(
                        request.state,
                        crate::lifecycle::State::Ready
                            | crate::lifecycle::State::Uncertain
                            | crate::lifecycle::State::Deleted
                    ) && request.conversation_key == crate::lifecycle::conversation(entry)
                })
        });
    }
    live.truncate(limit);
    // An exited Claude session that never wrote a transcript is no conversation.
    live.retain_mut(|entry| !entry.exited || entry.recover_title(&mut title_indexes));
    live
}

pub(crate) fn live_entries(panes: &[Pane], unplaced: &[Discovered]) -> Vec<Entry> {
    // A process whose start time cannot be read has exited since the scan:
    // it is no live agent, and an identity without its start names nothing.
    let entry = |pane: Option<&Pane>, agent: &crate::codex::Agent| {
        let process_start = crate::codex::process_start(agent.pid);
        if process_start.is_empty() {
            return None;
        }
        let session_profile_id = crate::providers::supports_session_profiles(agent.provider)
            .then(|| crate::session_profiles::process_marker(agent.pid, &process_start))
            .flatten();
        Some(Entry {
            boot: boot_id().to_owned(),
            server: pane.map(|pane| pane.server.clone()).unwrap_or_default(),
            managed: pane.is_some_and(|pane| pane.managed_project.is_some()),
            pane: pane.map(|pane| pane.id.clone()).unwrap_or_default(),
            tmux_session: pane.map(|pane| pane.session.clone()).unwrap_or_default(),
            provider: agent.provider.to_string(),
            pid: agent.pid,
            process_start,
            session_id: agent.session_id.clone(),
            session_profile_id,
            cwd: muxscope_protocol::process::cwd(agent.pid)
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| agent.cwd.clone()),
            session_file: String::new(),
            exited: false,
            state: agent.state,
            activity: None,
            detail: agent.detail.clone(),
            updated_ms: agent.updated_ms,
            // For supported transcripts, only exact conversation metadata
            // or previously saved metadata may supply a history title.
            title: if matches!(agent.provider, Provider::Omp | Provider::Codex) {
                String::new()
            } else if let (Provider::Claude, Some(pane)) = (agent.provider, pane) {
                pane.title.clone()
            } else {
                agent.title.clone()
            },
            project: pane.map_or_else(
                || crate::codex::project(&agent.cwd),
                |pane| pane.project().to_owned(),
            ),
            tab: pane
                .map(|pane| format!("{}: {}", pane.window_index, pane.window_name))
                .unwrap_or_default(),
        })
    };
    let mut entries: Vec<_> = ranked_agents(panes, usize::MAX)
        .into_iter()
        .filter_map(|item| entry(Some(item.pane), item.agent))
        .chain(
            unplaced
                .iter()
                .filter_map(|found| entry(None, &found.agent)),
        )
        .collect();
    fn key(entry: &Entry) -> muxscope_ui_common::rank::Key<'_> {
        muxscope_ui_common::rank::Key {
            state: entry.state,
            updated_ms: entry.updated_ms,
            pid: entry.pid,
            session: &entry.tmux_session,
        }
    }
    entries.sort_by(|a, b| muxscope_ui_common::rank::compare(&key(a), &key(b)));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxscope_protocol::Provider;

    #[test]
    fn an_agent_gone_since_the_scan_is_neither_live_nor_observed() {
        let dir = crate::test_support::tempdir().unwrap();
        let found = Discovered::outside_tmux(crate::codex::Agent {
            provider: Provider::Claude,
            title: String::new(),
            pid: u32::MAX,
            session_id: "gone".into(),
            state: State::Unknown,
            question_pending: false,
            detail: "Native Claude integration is unavailable".into(),
            updated_ms: 1,
            source: "hook".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
        });
        let now = chrono::Utc::now().timestamp_millis();
        assert!(refresh_from(dir.path(), &[], &[found], 10, now).is_empty());
        assert!(load(dir.path(), now).is_empty());
    }

    #[test]
    fn an_observation_without_a_start_time_never_stands_for_its_conversation() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut exact = entry();
        exact.state = State::Unknown;
        append(dir.path(), "observed", &exact).unwrap();
        // The same moment observed again once the process had gone, its
        // journal newer.
        let mut startless = exact.clone();
        startless.process_start.clear();
        std::thread::sleep(std::time::Duration::from_millis(20));
        append(dir.path(), "observed", &startless).unwrap();
        let listed = refresh_from(dir.path(), &[], &[], 10, exact.updated_ms);
        assert_eq!(listed.len(), 1);
        assert!(listed[0].exited);
        assert_eq!(listed[0].process_start, "99");
        let notifications = dir.path().join("notifications");
        fs::create_dir(&notifications).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&notifications, fs::Permissions::from_mode(0o700)).unwrap();
        let entries = [(listed[0].clone(), Vec::new())];
        let requests = crate::lifecycle::prepare(&notifications, &entries).unwrap();
        assert_eq!(requests.len(), 1);
    }

    #[test]
    fn agents_outside_tmux_are_live_history_entries() {
        let dir = crate::test_support::tempdir().unwrap();
        let pid = std::process::id();
        let found = Discovered::outside_tmux(crate::codex::Agent {
            provider: Provider::Codex,
            title: String::new(),
            pid,
            session_id: "outside".into(),
            state: State::Idle,
            question_pending: false,
            detail: "Ready".into(),
            updated_ms: 1,
            source: "hook".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
        });
        let entries = refresh_from(dir.path(), &[], &[found], 10, 2);
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].exited);
        assert!(entries[0].server.is_empty() && entries[0].pane.is_empty());
        assert_eq!(entries[0].boot, boot_id());
    }

    #[test]
    fn history_lock_release_does_not_wait_for_inherited_descriptors() {
        let dir = crate::test_support::tempdir().unwrap();
        let file = fs::File::open(dir.path()).unwrap();
        file.lock().unwrap();
        let inherited = file.try_clone().unwrap();
        let guard = Lock(file);
        let contender = fs::File::open(dir.path()).unwrap();
        assert!(contender.try_lock().is_err());
        drop(guard);
        contender.try_lock().unwrap();
        contender.unlock().unwrap();
        drop(inherited);
    }

    #[test]
    fn managed_ownership_survives_sparse_final_metadata_only_for_exact_process_location() {
        let mut owned = entry();
        owned.managed = true;
        let mut final_hook = owned.clone();
        final_hook.managed = false;
        final_hook.fill_metadata(&owned);
        assert!(final_hook.managed);
        for field in [
            "server",
            "provider",
            "pid",
            "start",
            "pane",
            "session",
            "conversation",
        ] {
            let mut other = owned.clone();
            other.managed = false;
            match field {
                "server" => other.server.push_str("-other"),
                "provider" => other.provider = "omp".into(),
                "pid" => other.pid -= 1,
                "start" => other.process_start.push('1'),
                "pane" => other.pane = "%999".into(),
                "session" => other.tmux_session = "$999".into(),
                "conversation" => other.session_id = "unrelated-thread".into(),
                _ => unreachable!(),
            }
            other.fill_metadata(&owned);
            assert!(!other.managed, "ownership crossed {field}");
        }
        let dir = crate::test_support::tempdir().unwrap();
        let mut initial = owned.clone();
        initial.managed = false;
        append(dir.path(), "observed", &initial).unwrap();
        append(dir.path(), "observed", &owned).unwrap();
        let mut ended = owned.clone();
        ended.managed = false;
        ended.updated_ms += 1;
        ended.activity = Some(Activity::Stopped);
        append(dir.path(), "observed", &ended).unwrap();
        let restored = load(dir.path(), ended.updated_ms);
        assert!(!restored.is_empty());
        assert!(restored.iter().all(|entry| entry.managed));
        let mut serialized = serde_json::to_value(&owned).unwrap();
        serialized.as_object_mut().unwrap().remove("managed");
        assert!(!serde_json::from_value::<Entry>(serialized).unwrap().managed);
    }

    #[test]
    fn idle_stop_checkpoint_survives_stale_activity_and_refuses_deleted_history() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut saved = entry();
        saved.updated_ms = 1;
        saved.session_file = "/tmp/exact-transcript.jsonl".into();
        saved.session_profile_id = Some("original-profile".into());
        save_before_idle_stop_at(dir.path(), &saved).unwrap();
        let rows = load(dir.path(), chrono::Utc::now().timestamp_millis());
        let checkpoint = rows
            .iter()
            .find(|row| row.agent_key() == saved.agent_key())
            .unwrap();
        assert_eq!(checkpoint.session_id, saved.session_id);
        assert_eq!(checkpoint.session_file, saved.session_file);
        assert_eq!(checkpoint.session_profile_id, saved.session_profile_id);
        let mut exited = saved.clone();
        exited.exited = true;
        delete_from(dir.path(), &exited).unwrap();
        assert!(save_before_idle_stop_at(dir.path(), &saved).is_err());
        assert!(load(dir.path(), chrono::Utc::now().timestamp_millis()).is_empty());
    }

    #[test]
    fn claude_history_recovers_root_cwd_without_adopting_foreign_metadata() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut saved = entry();
        saved.provider = "claude".into();
        saved.session_id = "977e0895-9d0d-429f-976b-2241cf573f0a".into();
        let path = dir.path().join(format!("{}.jsonl", saved.session_id));
        saved.session_file = path.to_string_lossy().into_owned();
        saved.cwd = "/stale-pane-cwd".into();
        let record = serde_json::json!({
            "type":"user","sessionId":saved.session_id,"isSidechain":false,"cwd":dir.path()
        });
        fs::write(
            &path,
            format!("{{\"type\":\"queue-operation\"}}\n{record}\n"),
        )
        .unwrap();
        saved.recover_title(&mut Default::default());
        assert_eq!(saved.cwd, dir.path().to_string_lossy());
        assert_eq!(saved.session_file, path.to_string_lossy());
        let mut foreign = record;
        foreign["isSidechain"] = serde_json::json!(true);
        fs::write(&path, format!("{foreign}\n")).unwrap();
        saved.cwd = "/unchanged".into();
        saved.recover_title(&mut Default::default());
        assert_eq!(saved.cwd, "/unchanged");
    }

    fn transcript(dir: &Path, id: &str, title: &str) -> String {
        let path = dir.join(format!("{id}.jsonl"));
        fs::write(&path, format!(
            "{}\n{}\n",
            serde_json::json!({"type":"title","title":title}),
            serde_json::json!({"type":"session","id":id,"cwd":dir,"title":"Stale header title"}),
        )).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn archive_titles_recover_exact_conversations_without_mutating_transcripts_or_journals() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut first = entry();
        first.provider = "omp".into();
        first.session_id = "first".into();
        first.server = "/tmp/socket,1,1,old-boot".into();
        first.title = "π > Use the Xdealer Browser Session".into();
        first.session_file = transcript(
            dir.path(),
            "first",
            "Deploy Unattended Named Browser Profiles",
        );
        let mut second = first.clone();
        second.pid -= 1;
        second.session_id = "second".into();
        second.session_file = transcript(dir.path(), "second", "Use the Xdealer Browser Session");
        second.updated_ms += 1;
        append(dir.path(), "observed", &first).unwrap();
        append(dir.path(), "observed", &second).unwrap();
        let contents = fs::read(&first.session_file).unwrap();
        let records = load(dir.path(), second.updated_ms);
        let entries = refresh_from(dir.path(), &[], &[], 10, second.updated_ms);
        assert_eq!(
            entries
                .iter()
                .map(|entry| (entry.session_id.as_str(), entry.title.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("second", "Use the Xdealer Browser Session"),
                ("first", "Deploy Unattended Named Browser Profiles")
            ]
        );
        assert!(entries.iter().all(|entry| entry.exited));
        assert_eq!(fs::read(&first.session_file).unwrap(), contents);
        assert_eq!(
            serde_json::to_value(load(dir.path(), second.updated_ms)).unwrap(),
            serde_json::to_value(records).unwrap()
        );
    }

    #[test]
    fn shared_file_never_merges_distinct_ids_but_reboot_incarnations_deduplicate() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut first = entry();
        first.provider = "omp".into();
        first.session_id = "first".into();
        first.server = "/tmp/socket,1,1,old-boot".into();
        first.session_file = transcript(dir.path(), "first", "First title");
        let mut second = first.clone();
        second.pid -= 1;
        second.session_id = "second".into();
        second.updated_ms += 1;
        assert!(!first.same_conversation(&second));
        append(dir.path(), "hook", &first).unwrap();
        append(dir.path(), "hook", &second).unwrap();
        let mut resumed = first.clone();
        resumed.pid -= 2;
        resumed.server = "/tmp/socket,2,2,new-boot".into();
        resumed.updated_ms += 2;
        assert!(first.same_conversation(&resumed));
        append(dir.path(), "hook", &resumed).unwrap();
        let entries = refresh_from(dir.path(), &[], &[], 10, resumed.updated_ms);
        assert_eq!(
            entries.iter().map(|entry| entry.pid).collect::<Vec<_>>(),
            vec![resumed.pid, second.pid]
        );
        assert_eq!(entries[0].title, "First title");
        assert_eq!(entries[1].title, second.title);
        delete_from(dir.path(), &entries[0]).unwrap();
        let remaining = refresh_from(dir.path(), &[], &[], 10, resumed.updated_ms);
        assert_eq!(
            remaining
                .iter()
                .map(|entry| entry.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["second"]
        );
    }

    #[test]
    fn reused_live_pane_does_not_supply_a_conversation_title() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut old = entry();
        old.provider = "omp".into();
        old.session_file = transcript(dir.path(), &old.session_id, "Old conversation");
        old.title.clear();
        append(dir.path(), "hook", &old).unwrap();
        let pane = Pane {
            server: old.server.clone(),
            session: old.tmux_session.clone(),
            session_name: old.project.clone(),
            managed_project: None,
            attached: true,
            activity: 0,
            window: "@1".into(),
            window_index: 1,
            window_name: "agent".into(),
            window_active: true,
            id: old.pane.clone(),
            index: 0,
            active: true,
            pid: std::process::id(),
            command: "omp".into(),
            title: "π > New conversation".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
            dead: false,
            agents: vec![crate::codex::Agent {
                provider: Provider::Omp,
                title: "New conversation".into(),
                pid: std::process::id(),
                session_id: old.session_id.clone(),
                state: State::Input,
                question_pending: false,
                detail: "Ready".into(),
                updated_ms: old.updated_ms + 1,
                source: "extension".into(),
                cwd: String::new(),
            }],
        };
        assert!(
            live_entries(std::slice::from_ref(&pane), &[])[0]
                .title
                .is_empty()
        );
        let mut claude = pane.clone();
        claude.agents[0].provider = Provider::Claude;
        claude.agents[0].title = "Generic agent label".into();
        claude.title = "Observed native Claude title".into();
        assert_eq!(
            live_entries(&[claude], &[])[0].title,
            "Observed native Claude title"
        );
        let entries = refresh_from(dir.path(), &[pane], &[], 10, old.updated_ms + 1);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Old conversation");
        assert!(!entries[0].exited);
        let observed = load(dir.path(), old.updated_ms + 1);
        assert!(
            observed
                .iter()
                .all(|entry| entry.title != "New conversation")
        );
        let mut wrong = old.clone();
        wrong.session_id = "different".into();
        wrong.title = "Previously saved".into();
        wrong.recover_title(&mut std::collections::HashMap::new());
        assert_eq!(wrong.title, "Previously saved");
        wrong.session_file = dir
            .path()
            .join("missing.jsonl")
            .to_string_lossy()
            .into_owned();
        wrong.recover_title(&mut std::collections::HashMap::new());
        assert_eq!(wrong.title, "Previously saved");
    }
    #[test]
    fn expiry_preserves_live_recent_and_locked_journals() {
        let dir = crate::test_support::tempdir().unwrap();
        let old = std::time::SystemTime::now()
            - std::time::Duration::from_millis(MAX_AGE_MS as u64 + 60_000);
        let write = |name: &str, aged: bool| {
            let path = dir.path().join(name);
            fs::write(&path, b"[]").unwrap();
            if aged {
                fs::File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(old)
                    .unwrap();
            }
            path
        };
        let expired = write("hook-codex-4294967295-1.json", true);
        let expired_lock = write("hook-codex-4294967295-1.lock", true);
        let recent = write("hook-codex-4294967295-2.json", false);
        let recent_lock = write("hook-codex-4294967295-2.lock", true);
        let held = write("hook-codex-4294967295-3.json", true);
        let held_lock = write("hook-codex-4294967295-3.lock", true);
        let lock = fs::OpenOptions::new().write(true).open(&held_lock).unwrap();
        lock.try_lock().unwrap();
        let lock = Lock(lock);
        let pid = std::process::id();
        let live = write(
            &format!("hook-codex-{pid}-{}.json", crate::codex::process_start(pid)),
            true,
        );
        let unknown = write("unrelated.json", true);
        load(dir.path(), chrono::Utc::now().timestamp_millis());
        assert!(!expired.exists());
        assert!(!expired_lock.exists());
        for path in [&recent, &recent_lock, &held, &held_lock, &live, &unknown] {
            assert!(path.exists(), "removed {}", path.display());
        }
        drop(lock);
        load(dir.path(), chrono::Utc::now().timestamp_millis());
        assert!(!held.exists());
        assert!(!held_lock.exists());
    }

    fn entry() -> Entry {
        Entry {
            server: muxscope_tmux::server_identity(&format!("/tmp/socket,{}", std::process::id())),
            boot: boot_id().into(),
            managed: false,
            pane: "%4".into(),
            tmux_session: "$1".into(),
            provider: "codex".into(),
            pid: u32::MAX,
            process_start: "99".into(),
            session_id: "thread".into(),
            session_profile_id: None,
            cwd: String::new(),
            session_file: String::new(),
            exited: false,
            state: State::Running,
            activity: None,
            detail: "Working".into(),
            updated_ms: chrono::Utc::now().timestamp_millis(),
            title: "Task".into(),
            project: "project".into(),
            tab: "1: agent".into(),
        }
    }

    #[test]
    fn a_recovered_title_is_read_again_once_its_transcript_changes() {
        let dir = crate::test_support::tempdir().unwrap();
        let transcript = dir.path().join("2026-11-04_recovered-1.jsonl");
        let write = |title: &str| {
            fs::write(
                &transcript,
                format!(
                    "{}\n",
                    serde_json::json!({"type":"session","id":"recovered-1",
                        "cwd":dir.path(),"title":title})
                ),
            )
            .unwrap();
        };
        let mut entry = entry();
        entry.provider = "omp".into();
        entry.session_id = "recovered-1".into();
        entry.session_file = transcript.to_string_lossy().into_owned();
        let recovered = |entry: &Entry| {
            let mut entry = entry.clone();
            assert!(entry.recover_title(&mut std::collections::HashMap::new()));
            entry.title
        };
        write("First");
        assert_eq!(recovered(&entry), "First");
        assert_eq!(recovered(&entry), "First");
        write("Second name");
        assert_eq!(recovered(&entry), "Second name");
    }

    #[test]
    fn a_transcript_hint_comes_from_the_journal_named_for_its_process() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut observed = entry();
        observed.provider = "omp".into();
        observed.session_file = "/transcripts/observed.jsonl".into();
        append(dir.path(), "observed", &observed).unwrap();
        assert_eq!(
            session_file_from(
                dir.path(),
                &observed.boot,
                "omp",
                observed.pid,
                &observed.process_start,
                &observed.session_id,
                observed.updated_ms
            ),
            Some(PathBuf::from("/transcripts/observed.jsonl"))
        );
    }

    #[test]
    fn transcript_hint_requires_exact_observed_process_and_session() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut exact = entry();
        exact.provider = "omp".into();
        exact.session_file = dir
            .path()
            .join("custom literal transcript.jsonl")
            .to_string_lossy()
            .into_owned();
        let mut events = vec![exact.clone()];
        for index in 0..5 {
            let mut wrong = exact.clone();
            wrong.updated_ms += index + 1;
            wrong.session_file = dir
                .path()
                .join(format!("wrong-{index}.jsonl"))
                .to_string_lossy()
                .into_owned();
            match index {
                0 => wrong.boot = "other-boot".into(),
                1 => wrong.provider = "codex".into(),
                2 => wrong.pid -= 1,
                3 => wrong.process_start = "100".into(),
                _ => wrong.session_id = "other-thread".into(),
            }
            events.push(wrong);
        }
        fs::write(
            dir.path().join("custom.json"),
            serde_json::to_vec(&events).unwrap(),
        )
        .unwrap();
        assert_eq!(
            session_file_from(
                dir.path(),
                &exact.boot,
                "omp",
                exact.pid,
                &exact.process_start,
                &exact.session_id,
                exact.updated_ms
            ),
            Some(PathBuf::from(&exact.session_file))
        );
        assert_eq!(
            session_file_from(
                dir.path(),
                &exact.boot,
                "omp",
                exact.pid,
                "",
                &exact.session_id,
                exact.updated_ms
            ),
            None
        );
        assert_eq!(
            session_file_from(
                dir.path(),
                &exact.boot,
                "omp",
                exact.pid,
                &exact.process_start,
                "",
                exact.updated_ms
            ),
            None
        );
    }
    #[test]
    fn explicit_activity_overrides_legacy_text_and_preserves_repeated_attention() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut event = entry();
        event.state = State::Input;
        event.detail = "Turn complete · ready for you".into();
        let mut legacy = serde_json::to_value(&event).unwrap();
        legacy.as_object_mut().unwrap().remove("activity");
        let legacy: Entry = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.activity, None);
        assert_eq!(legacy.activity(), Activity::Completed);

        for activity in [
            Activity::Input,
            Activity::Approval,
            Activity::Completed,
            Activity::Error,
            Activity::Working,
            Activity::Error,
        ] {
            event.activity = Some(activity);
            event.updated_ms += 1;
            assert_eq!(event.activity(), activity);
            assert!(append(dir.path(), "hook", &event).unwrap());
            assert!(!append(dir.path(), "hook", &event).unwrap());
        }
        let loaded = load(dir.path(), event.updated_ms);
        assert_eq!(
            loaded
                .iter()
                .map(|entry| entry.activity)
                .collect::<Vec<_>>(),
            vec![
                Some(Activity::Error),
                Some(Activity::Working),
                Some(Activity::Error),
                Some(Activity::Completed),
                Some(Activity::Approval),
                Some(Activity::Input),
            ]
        );
    }
    #[test]
    fn journals_persist_transitions_without_tool_spam_and_separate_servers() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut e = entry();
        assert!(append(dir.path(), "hook", &e).unwrap());
        e.detail = "Tool: exec_command".into();
        assert!(!append(dir.path(), "hook", &e).unwrap());
        e.state = State::Input;
        e.detail = "Question needs an answer".into();
        e.updated_ms += 1;
        assert!(append(dir.path(), "hook", &e).unwrap());
        e.detail = "Turn complete · ready for you".into();
        e.updated_ms += 1;
        assert!(append(dir.path(), "hook", &e).unwrap());
        let loaded = load(dir.path(), e.updated_ms);
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].activity(), Activity::Completed);
        assert_eq!(loaded[1].activity(), Activity::Input);
        assert!(load(dir.path(), e.updated_ms + MAX_AGE_MS + 1).is_empty());
    }
    #[test]
    fn a_conversation_beyond_the_listed_journals_is_still_recorded() {
        let dir = crate::test_support::tempdir().unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let mut keys = Vec::new();
        for i in 0..=LISTED_JOURNALS {
            let mut e = entry();
            e.pid = 4_000_000 + i as u32;
            e.session_id = format!("thread-{i}");
            e.updated_ms = now - 1000;
            let path = dir.path().join(format!("observed-codex-{i}.json"));
            fs::write(&path, serde_json::to_vec(&vec![&e]).unwrap()).unwrap();
            // The first journal is the oldest file, as newer ones moved past it.
            let modified = old + std::time::Duration::from_secs(i as u64);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
            keys.push(crate::lifecycle::conversation(&e));
        }
        let listed = load(dir.path(), now);
        assert!(
            !listed
                .iter()
                .any(|entry| crate::lifecycle::conversation(entry) == keys[0])
        );
        assert_eq!(recorded_in(dir.path(), &keys[0], now).len(), 1);
        assert_eq!(
            recorded_in(dir.path(), &keys[LISTED_JOURNALS], now).len(),
            1
        );
        assert!(recorded_in(dir.path(), "unknown", now).is_empty());
        // A listing leaves it out; a resume, asking by its key, finds it exited.
        assert!(
            !refresh_from(dir.path(), &[], &[], usize::MAX, now)
                .iter()
                .any(|entry| crate::lifecycle::conversation(entry) == keys[0])
        );
        let resumable = conversation_from(dir.path(), &[], &[], &keys[0], now);
        assert_eq!(resumable.len(), 1);
        assert!(resumable[0].exited);
        assert_eq!(resumable[0].session_id, "thread-0");
        assert!(conversation_from(dir.path(), &[], &[], "unknown", now).is_empty());
    }

    #[test]
    fn journals_bound_retention_and_ignore_damaged_files() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut e = entry();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        for i in 0..300 {
            e.state = if i % 2 == 0 {
                State::Running
            } else {
                State::Input
            };
            e.updated_ms += 1;
            // append is best-effort under contention, including another test's
            // fork briefly inheriting its lock. This fixture tests retention,
            // not that every nonblocking write acquires its lock immediately.
            while !append(dir.path(), "hook", &e).unwrap() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "Fixture journal stayed blocked"
                );
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        fs::write(dir.path().join("broken.json"), b"{partial").unwrap();
        let loaded = load(dir.path(), e.updated_ms);
        assert_eq!(loaded.len(), JOURNAL_LIMIT);
        assert_eq!(loaded[0].updated_ms, e.updated_ms);
    }

    #[test]
    fn restart_and_reboot_archives_keep_identity_despite_reused_process_ticks() {
        let dir = crate::test_support::tempdir().unwrap();
        let current = entry();
        let mut archived = current.clone();
        archived.pid = std::process::id();
        archived.process_start = crate::codex::process_start(archived.pid);
        let (prefix, _) = archived.server.rsplit_once(',').unwrap();
        archived.server = format!("{prefix},previous-boot");
        archived.boot = "previous-boot".into();
        append(dir.path(), "hook", &archived).unwrap();
        let entries = refresh_from(dir.path(), &[], &[], 10, archived.updated_ms);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].exited);
        assert!(entries[0].process_exited());
        assert_eq!(entries[0].server, archived.server);
        assert_eq!(entries[0].project, archived.project);
        assert_eq!(entries[0].tab, archived.tab);
        delete_from(dir.path(), &entries[0]).unwrap();
        assert!(refresh_from(dir.path(), &[], &[], 10, archived.updated_ms).is_empty());

        let mut legacy = current.clone();
        legacy.pid = std::process::id();
        legacy.process_start = crate::codex::process_start(legacy.pid);
        legacy.server = legacy.server.rsplit_once(',').unwrap().0.to_owned();
        legacy.boot = "legacy-boot".into();
        assert!(append(dir.path(), "observed", &legacy).unwrap());
        let entries = refresh_from(dir.path(), &[], &[], 10, legacy.updated_ms);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].exited && entries[0].process_exited());
        assert_eq!(entries[0].server, legacy.server);
    }

    #[test]
    fn namespace_comparison_preserves_commas_and_ignores_only_lifetime_fields() {
        assert!(same_server("/tmp/sock,123,4", "/tmp/sock,456,9,new-boot"));
        assert!(same_server("/tmp/sock", "/tmp/sock,456,9,new-boot"));
        assert!(same_server("/tmp/sock,123,4", "/tmp/sock"));
        assert!(same_server(
            "/tmp/sock,with",
            "/tmp/sock,with,456,9,new-boot"
        ));
        assert!(!same_server("/tmp/sock", "/tmp/sock-other,456,9,new-boot"));
        assert!(!same_server("", "/tmp/sock,456,9,new-boot"));
        assert!(same_server(
            "/tmp/sock,with,123,4",
            "/tmp/sock,with,456,9,new-boot"
        ));
        assert!(!same_server("/tmp/sock,123,4", "/tmp/sock-other,123,4"));
        assert!(!same_server("/tmp/sock,123,4", "/tmp/sock,with,123,4"));
        assert!(!same_server("", ""));
    }

    #[test]
    fn restored_live_conversation_replaces_legacy_archive_and_keeps_resume_file() {
        let dir = crate::test_support::tempdir().unwrap();
        let current = entry();
        let mut archived = current.clone();
        archived.boot = "retired-boot".into();
        archived.server = "/tmp/retired-server,123,99".into();
        archived.provider = "omp".into();
        archived.pid = std::process::id();
        archived.process_start = crate::codex::process_start(archived.pid);
        archived.session_file = dir
            .path()
            .join("exact.jsonl")
            .to_string_lossy()
            .into_owned();
        append(dir.path(), "hook", &archived).unwrap();
        let pane = Pane {
            server: current.server.clone(),
            session: "$7".into(),
            session_name: "restored project".into(),
            managed_project: Some("restored project".into()),
            attached: true,
            activity: 0,
            window: "@8".into(),
            window_index: 1,
            window_name: "restored tab".into(),
            window_active: true,
            id: "%9".into(),
            index: 0,
            active: true,
            pid: archived.pid,
            command: "omp".into(),
            title: "Restored conversation".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
            dead: false,
            agents: vec![crate::codex::Agent {
                provider: Provider::parse(&archived.provider).unwrap(),
                title: "Restored conversation".into(),
                pid: archived.pid,
                session_id: archived.session_id.clone(),
                state: State::Input,
                question_pending: false,
                detail: "Ready for a prompt".into(),
                updated_ms: archived.updated_ms + 1,
                source: "extension".into(),
                cwd: String::new(),
            }],
        };
        let observed = live_entries(std::slice::from_ref(&pane), &[]);
        assert!(observed[0].matches_pane(&pane));
        let mut colliding = pane.clone();
        colliding.server = archived.server.clone();
        assert!(!observed[0].matches_pane(&colliding));
        let entries = refresh_from(dir.path(), &[pane], &[], 10, archived.updated_ms + 1);
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].exited);
        assert_eq!(entries[0].server, current.server);
        assert_eq!(entries[0].pane, "%9");
        assert_eq!(entries[0].tmux_session, "$7");
        assert_eq!(entries[0].project, "restored project");
        assert_eq!(entries[0].session_file, archived.session_file);
    }

    #[test]
    fn sparse_hook_metadata_survives_process_and_conversation_deduplication() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut original = entry();
        original.server = "/tmp/socket,123,99".into();
        original.cwd = dir.path().to_string_lossy().into_owned();
        original.session_file = dir
            .path()
            .join("conversation.jsonl")
            .to_string_lossy()
            .into_owned();
        append(dir.path(), "observed", &original).unwrap();
        let mut resumed = original.clone();
        resumed.server = entry().server;
        resumed.pid -= 1;
        resumed.process_start = "100".into();
        resumed.updated_ms += 1;
        resumed.cwd.clear();
        resumed.session_file.clear();
        resumed.title.clear();
        resumed.project.clear();
        resumed.tab.clear();
        resumed.state = State::Input;
        resumed.detail = "Turn complete · ready for you".into();
        append(dir.path(), "hook", &resumed).unwrap();
        // A linked pane observation must not create a second archived row.
        let mut linked = original.clone();
        linked.pane = "%8".into();
        linked.tmux_session = "$2".into();
        append(dir.path(), "hook", &linked).unwrap();
        for _ in 0..2 {
            let entries = refresh_from(dir.path(), &[], &[], 10, resumed.updated_ms);
            assert_eq!(entries.len(), 1);
            let archived = &entries[0];
            assert!(archived.exited);
            assert_eq!(archived.pid, resumed.pid);
            assert_eq!(archived.server, resumed.server);
            assert_eq!(archived.activity(), Activity::Completed);
            assert_eq!(archived.title, original.title);
            assert_eq!(archived.cwd, original.cwd);
            assert_eq!(archived.session_file, original.session_file);
            assert_eq!(archived.project, original.project);
            assert_eq!(archived.tab, original.tab);
        }
    }

    #[test]
    fn live_filtered_processes_are_not_archived_but_reused_pids_are() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut current = entry();
        current.pid = std::process::id();
        current.process_start = crate::codex::process_start(current.pid);
        append(dir.path(), "hook", &current).unwrap();
        assert!(refresh_from(dir.path(), &[], &[], 10, current.updated_ms).is_empty());
        let mut previous = current.clone();
        previous.process_start = "0".into();
        previous.session_id = "previous-conversation".into();
        append(dir.path(), "observed", &previous).unwrap();
        let entries = refresh_from(dir.path(), &[], &[], 10, current.updated_ms);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].exited);
        assert_eq!(entries[0].session_id, previous.session_id);
        current.exited = true;
        assert!(delete_from(dir.path(), &current).is_err());
        assert!(!current.process_exited());
    }

    #[test]
    fn an_exited_claude_session_without_a_transcript_is_not_archived() {
        use crate::providers::sessions::tests::{CLAUDE_ID, claude_record};
        let dir = crate::test_support::tempdir().unwrap();
        let transcript = dir.path().join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(&transcript, format!("{}\n", claude_record(dir.path()))).unwrap();
        let mut written = entry();
        written.provider = "claude".into();
        written.session_id = CLAUDE_ID.into();
        written.session_file = transcript.to_string_lossy().into_owned();
        append(dir.path(), "hook", &written).unwrap();
        // Opened and closed before a first message: named, never written.
        let mut empty = written.clone();
        empty.pid = u32::MAX - 1;
        empty.session_id = "2f0c7a4e-8b1d-4c3e-9a5f-6d7e8f9a0b1c".into();
        empty.session_file = String::new();
        append(dir.path(), "hook", &empty).unwrap();
        let entries = refresh_from(dir.path(), &[], &[], 10, written.updated_ms);
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert!(entries[0].exited);
        assert_eq!(entries[0].session_id, CLAUDE_ID);
    }

    #[test]
    fn deletion_tombstones_prevent_late_writers_and_older_process_resurrection() {
        let dir = crate::test_support::tempdir().unwrap();
        let transcript = dir.path().join("conversation.jsonl");
        fs::write(&transcript, b"private conversation").unwrap();
        let mut previous = entry();
        previous.server = "/tmp/socket,123,99".into();
        previous.session_file = transcript.to_string_lossy().into_owned();
        append(dir.path(), "observed", &previous).unwrap();
        let mut latest = previous.clone();
        latest.server = entry().server;
        latest.pid -= 1;
        latest.process_start = "100".into();
        latest.updated_ms += 1;
        append(dir.path(), "hook", &latest).unwrap();
        let archived = refresh_from(dir.path(), &[], &[], 10, latest.updated_ms);
        delete_from(dir.path(), &archived[0]).unwrap();
        assert!(!append(dir.path(), "observed", &latest).unwrap());
        assert!(!append(dir.path(), "hook", &previous).unwrap());
        // The omp extension can finish its atomic rename after Rust deletion.
        fs::write(
            dir.path().join("delayed.json"),
            serde_json::to_vec(&[latest.clone(), previous]).unwrap(),
        )
        .unwrap();
        assert!(refresh_from(dir.path(), &[], &[], 10, latest.updated_ms).is_empty());
        assert_eq!(fs::read(&transcript).unwrap(), b"private conversation");
        // A genuinely new process is not permanently banned from this conversation.
        latest.pid -= 1;
        latest.process_start = "101".into();
        latest.updated_ms += 1;
        assert!(append(dir.path(), "hook", &latest).unwrap());
        let entries = refresh_from(dir.path(), &[], &[], 10, latest.updated_ms);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].pid, latest.pid);
        // Past both the fixture's bumped times and the tombstone's own clock.
        let next_week =
            chrono::Utc::now().timestamp_millis().max(latest.updated_ms) + MAX_AGE_MS + 1;
        assert!(load(dir.path(), next_week).is_empty());
        assert!(deleted(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn deleted_conversations_are_known_by_provider_and_session() {
        let dir = crate::test_support::tempdir().unwrap();
        let exited = entry();
        assert!(!exited.session_id.is_empty());
        append(dir.path(), "hook", &exited).unwrap();
        let deleted = |provider: &str, session: &str| {
            conversation_deleted_in(dir.path(), provider, session).unwrap()
        };
        assert!(!deleted(&exited.provider, &exited.session_id));
        let archived = refresh_from(dir.path(), &[], &[], 10, exited.updated_ms);
        delete_from(dir.path(), &archived[0]).unwrap();
        assert!(deleted(&exited.provider, &exited.session_id));
        assert!(!deleted("other-provider", &exited.session_id));
        assert!(!deleted(&exited.provider, "another-session"));
        assert!(!deleted(&exited.provider, ""));
    }

    #[test]
    fn a_conversations_transcript_comes_from_its_newest_entry() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut older = entry();
        older.session_file = "/old/thread.jsonl".into();
        append(dir.path(), "hook", &older).unwrap();
        let mut newer = older.clone();
        newer.pid -= 1;
        newer.updated_ms += 1;
        newer.session_file = "/new/thread.jsonl".into();
        append(dir.path(), "hook", &newer).unwrap();
        assert_eq!(
            session_file_in(dir.path(), &older.provider, &older.session_id).as_deref(),
            Some("/new/thread.jsonl")
        );
        assert_eq!(session_file_in(dir.path(), "omp", &older.session_id), None);
        assert_eq!(session_file_in(dir.path(), &older.provider, ""), None);
    }
}
