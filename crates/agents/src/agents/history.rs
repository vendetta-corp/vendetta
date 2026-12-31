//! Bounded lifecycle journals, deduplication, server identity, and observed fallback.

use crate::{
    agents::{
        discovery::{Discovered, ranked_agents},
        lifecycle,
    },
    terminals::terminal::Pane,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use vendetta_harness::status::HookRecord;

const JOURNAL_LIMIT: usize = 256;
/// How long the history lists a conversation after its last activity.
const MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Which records a load reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Window {
    /// The last seven days: what the history lists.
    Week,
    /// Every age: one conversation, looked up to resume it, stays resumable
    /// while its transcript is kept.
    Any,
}

struct Lock(fs::File);
impl Drop for Lock {
    fn drop(&mut self) {
        // Closing our descriptor alone can leave the lock held by a forked child.
        let _ = self.0.unlock();
    }
}

pub use vendetta_protocol::history::{Activity, Entry};

/// What only the worker does with a recorded conversation: read its
/// transcript, and whether its process is gone.
pub trait Recorded {
    fn recover(&mut self, with_title: bool) -> bool;
    fn recover_title(&mut self) -> bool {
        self.recover(true)
    }
    fn process_exited(&self) -> bool;
    fn transcript_gone(&self) -> bool;
}

impl Recorded for Entry {
    /// Fill the cwd and transcript from the exact transcript, and its title
    /// where that is wanted: no harness is asked for one that would not be
    /// used. `false` for a session with no transcript of a harness whose
    /// transcript holds its directory (`transcript_cwd`): one opened and
    /// closed before its first message leaves nothing to restore.
    fn recover(&mut self, with_title: bool) -> bool {
        let Some(provider) = vendetta_base::harnesses::id_of(&self.provider)
            .filter(|p| crate::agents::harness::capabilities(p).transcripts)
        else {
            return true;
        };
        let capabilities = crate::agents::harness::capabilities(provider);
        if !crate::agents::harness::safe_session_id(&self.session_id) {
            // A harness that names its conversation only once it records
            // one (agy) had none in a process that exited unnamed.
            return !(self.session_id.is_empty() && capabilities.idle_until_recorded);
        }
        let hint = (!self.session_file.is_empty()).then(|| Path::new(&self.session_file));
        // A title from a title index changes apart from the transcript;
        // the others' only from the transcript itself.
        let cached = (!capabilities.index_titles)
            .then(|| hint.and_then(|hint| Recovered::key(provider, &self.session_id, hint)))
            .flatten();
        if let Some((key, stamp)) = &cached
            && let Some(recovered) = Recovered::get(key, stamp)
            && (recovered.title.is_some() || !with_title)
        {
            if let Some(cwd) = recovered.cwd {
                // It may have been given another since, with its transcript as it was.
                match crate::agents::folders::saved(provider, &self.session_id) {
                    Ok(saved) => self.cwd = saved.unwrap_or(cwd),
                    Err(_) => return true,
                }
            }
            if with_title && let Some(Some(title)) = recovered.title {
                self.title = title;
            }
            self.session_file = key.2.to_string_lossy().into_owned();
            return true;
        }
        let located =
            match crate::agents::harness::sessions::locate(provider, &self.session_id, hint) {
                Ok(Some(located)) => located,
                Ok(None) => return !capabilities.transcript_cwd,
                Err(_) => return true,
            };
        let path = located.path;
        let mut cwd = None;
        if capabilities.transcript_cwd {
            self.cwd.clone_from(&located.cwd);
            cwd = Some(located.cwd);
        } else if capabilities.moves
            && let Ok(Some(saved)) = crate::agents::folders::saved(provider, &self.session_id)
        {
            self.cwd = saved;
        }
        let title = with_title.then(|| {
            crate::agents::harness_link::link(provider)
                .and_then(|link| {
                    link.get().titles(&[vendetta_harness::wire::TitleQuery {
                        session_id: self.session_id.clone(),
                        path: Some(path.clone()),
                    }])
                })
                .ok()
                .and_then(|mut titles| titles.titles.remove(&self.session_id))
        });
        if let Some(Some(title)) = &title {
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
    /// Whether its harness resumes from transcripts and says this one's is gone. A
    /// sandbox's is its sandbox's to find; an unreachable harness says nothing.
    fn transcript_gone(&self) -> bool {
        let Some(provider) = vendetta_base::harnesses::id_of(&self.provider).filter(|p| {
            let capabilities = crate::agents::harness::capabilities(p);
            capabilities.transcripts && !capabilities.plugin_transcripts
        }) else {
            return false;
        };
        if self.elsewhere() || !crate::agents::harness::safe_session_id(&self.session_id) {
            return false;
        }
        let hint = (!self.session_file.is_empty()).then(|| Path::new(&self.session_file));
        matches!(
            crate::agents::harness::sessions::locate(provider, &self.session_id, hint),
            Ok(None)
        )
    }
    // A filtered or temporarily unreadable process is not an exited session.
    /// A sandbox's process is never looked for here: its sandbox said it
    /// exited, and checks again as it deletes.
    fn process_exited(&self) -> bool {
        self.elsewhere() || self.boot != boot_id() || process_exited(self.pid, &self.process_start)
    }
}

/// Journals as last parsed, by path, while their files are unchanged: every
/// listing of the history loads the newest 256.
struct Journals;

type Journal = std::sync::Arc<Vec<Entry>>;

/// A file's device, inode, length, and modification time.
type Stamp = (u64, u64, u64, i64, i64);

vendetta_instance::instance_local! {
    static JOURNALS: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, (Stamp, Journal)>>> =
        std::sync::Mutex::new(None);
}

vendetta_instance::instance_local! {
    static UNREAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
}

/// How many times a journal, or all of them, could not be read: a caller that
/// must know a conversation is gone compares it before and after its read.
pub fn unread() -> u64 {
    UNREAD.load(std::sync::atomic::Ordering::Acquire)
}

fn count_unread() {
    UNREAD.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

impl Journals {
    /// Each journal's entries, parsed again only when its file changed. A
    /// journal that cannot be read or parsed is left out, and [`unread`] counts it.
    fn read(files: impl Iterator<Item = (PathBuf, Stamp)>) -> Vec<Journal> {
        let wanted: Vec<(PathBuf, Stamp)> = files.collect();
        let mut hits: Vec<Option<Journal>> = Vec::with_capacity(wanted.len());
        let mut misses: Vec<(usize, PathBuf, Stamp)> = Vec::new();
        {
            let cache = JOURNALS.lock().unwrap_or_else(|poison| poison.into_inner());
            for (idx, (path, stamp)) in wanted.iter().enumerate() {
                if let Some((cached, journal)) = cache.as_ref().and_then(|map| map.get(path))
                    && cached == stamp
                {
                    hits.push(Some(journal.clone()));
                } else {
                    hits.push(None);
                    misses.push((idx, path.clone(), *stamp));
                }
            }
        }
        let mut loaded = Vec::with_capacity(misses.len());
        for (idx, path, stamp) in misses {
            if let Some(entries) = read_journal(&path) {
                loaded.push((idx, path, stamp, std::sync::Arc::new(entries)));
            } else {
                count_unread();
            }
        }
        let mut cache = JOURNALS.lock().unwrap_or_else(|poison| poison.into_inner());
        let map = cache.get_or_insert_with(std::collections::HashMap::new);
        for (idx, path, stamp, journal) in loaded {
            hits[idx] = Some(journal.clone());
            map.insert(path, (stamp, journal));
        }
        if map.len() > LISTED_JOURNALS * 4 {
            let keep: std::collections::HashSet<&PathBuf> =
                wanted.iter().map(|(path, _)| path).collect();
            map.retain(|path, _| keep.contains(path));
        }
        hits.into_iter().flatten().collect()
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

/// What [`Recorded::recover`] read from a transcript, kept while the
/// file is unchanged: every listing of the history recovers each entry.
struct Recovered {
    stamp: Stamp,
    cwd: Option<String>,
    /// The title it holds, if any; `None` until one was asked for.
    title: Option<Option<String>>,
}

/// The provider, conversation, and transcript a hint resolves to.
type RecoveredKey = (&'static str, String, PathBuf);

vendetta_instance::instance_local! {
    static RECOVERED: std::sync::Mutex<Option<std::collections::HashMap<RecoveredKey, Recovered>>> =
        std::sync::Mutex::new(None);
}

impl Recovered {
    /// The key and the file's stamp for a hint that names a file now.
    fn key(provider: &str, session_id: &str, hint: &Path) -> Option<(RecoveredKey, Stamp)> {
        // As resolve_session_file refuses them.
        if !hint.is_absolute() || hint.to_string_lossy().chars().any(char::is_control) {
            return None;
        }
        let metadata = fs::metadata(hint).ok().filter(fs::Metadata::is_file)?;
        let provider = vendetta_base::harnesses::id_of(provider)?;
        Some((
            (provider, session_id.to_owned(), hint.to_path_buf()),
            stamp(&metadata),
        ))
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

pub fn process_exited(pid: u32, start: &str) -> bool {
    // A process proven gone stays gone: a later one with its pid starts at
    // another time. Remembered, the journals and deletion requests of every
    // exited process, read on each listing, cost no /proc reads.
    vendetta_instance::instance_local! {
        static EXITED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<(u32, String)>>> =
            std::sync::LazyLock::new(Default::default);
    }
    const REMEMBERED: usize = 1 << 16;
    let exited = || {
        EXITED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    };
    if !start.is_empty() && exited().contains(&(pid, start.to_owned())) {
        return true;
    }
    // A zombie has exited too: discovery no longer lists it, so until its
    // parent reaps it, its conversation would be in neither listing.
    let gone = match vendetta_protocol_rt::process::running_start(pid) {
        None => !vendetta_protocol_rt::process::alive(pid) || another_users(pid),
        Some(current) => current.is_empty() || (!start.is_empty() && current != start),
    };
    if gone && !start.is_empty() {
        let mut exited = exited();
        if exited.len() >= REMEMBERED {
            exited.clear();
        }
        exited.insert((pid, start.to_owned()));
    }
    gone
}

/// Whether `pid`, whose start can't be read, is another user's by now, as a daemon's: its agent
/// ended. macOS alone hides the start of those; elsewhere it could not be read for another reason.
fn another_users(pid: u32) -> bool {
    use vendetta_protocol_rt::process::{owner, uid};
    cfg!(target_os = "macos") && owner(pid).is_some_and(|owner| owner != uid())
}

use vendetta_ui_common::process::boot_id;

pub fn directory() -> PathBuf {
    crate::agents::hooks::directory().join("history")
}

pub use vendetta_terminal::{server_namespace, server_parts};

/// Whether an agent runs inside a host, and the tmux server it runs in, by
/// its terminal variables: as its hook recorded them, or its own environment
/// while it runs. The worker that journals its record runs elsewhere.
fn terminal_of(terminal: &[String]) -> (bool, Option<PathBuf>) {
    use vendetta_protocol_rt::process::variable;
    let tmux = variable(terminal, "TMUX");
    let inside = tmux.is_some() || variable(terminal, "KITTY_WINDOW_ID").is_some();
    let socket = tmux
        .and_then(|tmux| tmux.rsplitn(3, ',').nth(2))
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    (inside, socket)
}

/// Journals what an observer hook record says of its agent, with where the
/// agent runs and is shown.
pub(crate) fn record_hook(signal: &HookRecord) -> Result<()> {
    record_hook_in(&directory(), signal)
}

/// Whether the history already holds what `signal` says: its conversation's
/// last hook entry this boot is at the same activity, so journaling it again,
/// as after a worker restart, would only repeat it.
pub(crate) fn hook_journaled(signal: &HookRecord) -> bool {
    hook_journaled_in(&directory(), signal)
}

fn hook_journaled_in(dir: &Path, signal: &HookRecord) -> bool {
    let name = format!(
        "hook-{}-{}-{}.json",
        signal.provider, signal.pid, signal.process_start
    );
    let activity = signal
        .activity
        .unwrap_or_else(|| Activity::of(signal.state, &signal.detail));
    fs::read(dir.join(name))
        .ok()
        .and_then(|raw| serde_json::from_slice::<Vec<Entry>>(&raw).ok())
        .and_then(|entries| {
            entries
                .into_iter()
                .rev()
                .find(|entry| entry.boot == boot_id() && entry.session_id == signal.session_id)
        })
        .is_some_and(|last| last.activity() == activity)
}

/// How long a process's placement is taken as known: a running agent's
/// hooks fire several times a second, and each ask costs its host a tmux
/// call.
const PLACEMENT_KEPT: std::time::Duration = std::time::Duration::from_secs(5);

/// Where `signal`'s agent is shown, asked of its host at most once per
/// [`PLACEMENT_KEPT`] for each process.
fn shown_at(signal: &HookRecord, socket: Option<PathBuf>) -> Option<vendetta_terminal::Placement> {
    type Kept = std::collections::HashMap<
        (u32, String),
        (std::time::Instant, Option<vendetta_terminal::Placement>),
    >;
    vendetta_instance::instance_local! {
        static KEPT: std::sync::Mutex<Option<Kept>> = std::sync::Mutex::new(None);
    }
    let key = (signal.pid, signal.process_start.clone());
    let now = std::time::Instant::now();
    if let Some((asked, shown)) = KEPT
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|kept| kept.get(&key))
        && now.duration_since(*asked) < PLACEMENT_KEPT
    {
        return shown.clone();
    }
    let shown = crate::terminals::terminal::open(socket).ok()?.placement(
        signal.pid,
        &signal.process_start,
        &signal.terminal,
    );
    let mut kept = KEPT.lock().unwrap();
    let kept = kept.get_or_insert_with(std::collections::HashMap::new);
    kept.retain(|_, (asked, _)| now.duration_since(*asked) < PLACEMENT_KEPT);
    kept.insert(key, (now, shown.clone()));
    shown
}

fn record_hook_in(dir: &Path, signal: &HookRecord) -> Result<()> {
    if boot_id().is_empty() {
        return Ok(());
    }
    // Inside a host, the record also says where the agent is shown. Ask only
    // when its environment says it runs in one: hooks run on every agent event.
    let terminal = if signal.terminal.is_empty() {
        vendetta_protocol_rt::process::terminal_variables(signal.pid)
    } else {
        signal.terminal.clone()
    };
    let (inside, socket) = terminal_of(&terminal);
    let shown = inside
        .then(|| shown_at(signal, socket))
        .flatten()
        .unwrap_or_default();
    let (server, tmux_session, pane) = (
        shown.server.clone(),
        shown.session.clone(),
        shown.pane.clone(),
    );
    // An agent that has exited is where its hook ran.
    let cwd = vendetta_protocol_rt::process::cwd(signal.pid)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| signal.cwd.clone());
    let mut entry = Entry {
        boot: boot_id().to_owned(),
        project: if server.is_empty() {
            crate::agents::discovery::project(&cwd)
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
        session_profile_id: vendetta_base::harnesses::id_of(&signal.provider)
            .is_some_and(|provider| crate::agents::harness::capabilities(provider).session_profiles)
            .then(|| {
                crate::agents::session_profiles::process_marker(signal.pid, &signal.process_start)
            })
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
        background: Vec::new(),
        turn: signal.turn.clone(),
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
    append(dir, "hook", &entry)?;
    if let Some(token) = &entry.session_profile_id
        && !entry.session_id.is_empty()
    {
        crate::agents::session_profiles::bind(&entry.provider, &entry.session_id, token, None)?;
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
/// week, as a reusing schedule must know before resuming it. One with a later
/// record ran again since.
pub fn conversation_deleted(provider: &str, session_id: &str) -> Result<bool> {
    conversation_deleted_in(&directory(), provider, session_id)
}

/// Those of `keys`, this computer's own, that were deleted for good: a
/// deletion's receipt names exactly this conversation, and no process ran it
/// again, by the receipt's mark or by a later record. One of a sandbox or
/// another worker is never among them, as nothing here marks its receipt. A
/// journal that can't be read is an error.
pub fn deleted_for_good(keys: &[&str]) -> Result<Vec<String>> {
    let requests = lifecycle::list(&lifecycle::directory())?;
    let mut deleted = std::collections::BTreeMap::new();
    for key in keys.iter().copied().filter(|key| {
        vendetta_protocol::conversation_identity(key).is_some()
            || vendetta_protocol::process_identity(key).is_some()
    }) {
        let receipts = lifecycle::carried_out(&requests, key);
        let standing: Vec<_> = receipts.filter(|request| !request.ran_again).collect();
        if !standing.is_empty() {
            deleted.insert(key, standing);
        }
    }
    if deleted.is_empty() {
        return Ok(Vec::new());
    }
    let (before, now) = (unread(), chrono::Utc::now().timestamp_millis());
    load_newest_where(&directory(), now, usize::MAX, Window::Any, |entry| {
        // One receipt of it that this run did not follow is enough.
        deleted.retain(|key, standing| {
            !entry.is_conversation(key) || !standing.iter().all(|request| request.is_before(entry))
        });
        false
    });
    ensure!(unread() == before, "The history can't be read whole");
    Ok(deleted.into_keys().map(str::to_owned).collect())
}

/// Voids the receipts of the conversations that ran again without that being
/// marked, as before there was a mark: their records say so.
pub(super) fn void_earlier_receipts() -> Result<()> {
    let requests = lifecycle::list(&lifecycle::directory())?;
    let standing = requests.iter().filter(|request| !request.ran_again);
    let standing: std::collections::HashSet<_> = standing
        .map(|request| request.conversation_key.as_str())
        .collect();
    let (dir, now) = (directory(), chrono::Utc::now().timestamp_millis());
    let ran = load_newest_where(&dir, now, usize::MAX, Window::Any, |entry| {
        standing.contains(entry.conversation().as_str())
    });
    ran.iter().for_each(|entry| void_receipts(&dir, entry));
    Ok(())
}

/// Voids the receipts of a deletion of the conversation `entry` that another
/// process ran again since ([`lifecycle::ran_again`]).
fn void_receipts(dir: &Path, entry: &Entry) {
    let Some(state) = dir.parent().filter(|_| !entry.session_id.is_empty()) else {
        return;
    };
    if let Err(error) = lifecycle::ran_again(&state.join("notifications"), entry) {
        eprintln!("A deleted conversation runs again, and its receipt can't say so: {error:#}");
    }
}

/// The transcript the history last recorded for this conversation, if any.
pub fn session_file_of(provider: &str, session_id: &str) -> Option<String> {
    session_file_in(&directory(), provider, session_id)
}

/// [`session_file_of`] each of `conversations`, a harness and a session, in one look.
pub fn session_files_now<'a>(
    conversations: impl Iterator<Item = (&'a str, &'a str)>,
) -> std::collections::HashMap<(String, String), String> {
    let wanted: std::collections::HashSet<_> = conversations.collect();
    let now = chrono::Utc::now().timestamp_millis();
    let mut entries =
        load_newest_where(&directory(), now, LISTED_JOURNALS, Window::Week, |entry| {
            !entry.session_file.is_empty()
                && !entry.session_id.is_empty()
                && wanted.contains(&(&*entry.provider, &*entry.session_id))
        });
    entries.sort_by_key(|entry| entry.updated_ms);
    let file = |entry: Entry| ((entry.provider, entry.session_id), entry.session_file);
    entries.into_iter().map(file).collect()
}

/// Every transcript a journal names of a conversation; an error when a journal can't be read.
pub fn session_files_of(provider: &str, session_id: &str) -> Result<Vec<String>> {
    let before = unread();
    let now = chrono::Utc::now().timestamp_millis();
    let entries = load_newest_where(&directory(), now, usize::MAX, Window::Any, |entry| {
        entry.provider == provider && entry.session_id == session_id
    });
    ensure!(unread() == before, "The history can't be read whole");
    let files = entries.into_iter().map(|entry| entry.session_file);
    Ok(files.filter(|file| !file.is_empty()).collect())
}

/// When a process of `boot` started: none on Linux for another boot, whose clock is gone.
pub fn started_ms(boot: &str, start: &str) -> Option<i64> {
    let known = cfg!(target_os = "macos") || boot == boot_id();
    known
        .then(|| vendetta_protocol_rt::process::started_ms(start))
        .flatten()
}

/// Whether a process began this conversation, or took it up again, at `at_ms` or later, whether it
/// runs or ended: it started then, or its first record of it is that late. An error when a journal
/// can't be read.
pub fn started_since(conversation: &str, at_ms: i64) -> Result<bool> {
    started_since_in(&directory(), conversation, at_ms)
}

fn started_since_in(dir: &Path, conversation: &str, at_ms: i64) -> Result<bool> {
    let before = unread();
    let mut runs = std::collections::HashMap::new();
    for entry in recorded_in(dir, conversation, chrono::Utc::now().timestamp_millis()) {
        if started_ms(&entry.boot, &entry.process_start).is_some_and(|start| start >= at_ms) {
            return Ok(true);
        }
        let first = runs
            .entry((entry.boot, entry.pid, entry.process_start))
            .or_insert(entry.updated_ms);
        *first = entry.updated_ms.min(*first);
    }
    ensure!(unread() == before, "The history can't be read whole");
    Ok(runs.into_values().any(|first| first >= at_ms))
}

/// Whether nothing was ever saved of this conversation, so nothing resumes it:
/// no record of it names a transcript, and its harness, whose transcript holds
/// the folder a conversation resumes in (`transcript_cwd`), has no file named
/// for it in its session folders or those of `pid`, the live process that ran
/// it. Any doubt is `false`.
pub fn never_saved(provider: &str, session_id: &str, pid: u32) -> bool {
    never_saved_in(&directory(), provider, session_id, pid)
}

fn never_saved_in(dir: &Path, provider: &str, session_id: &str, pid: u32) -> bool {
    let Some(provider) = vendetta_base::harnesses::id_of(provider)
        .filter(|provider| crate::agents::harness::capabilities(provider).transcript_cwd)
    else {
        return false;
    };
    if !crate::agents::harness::safe_session_id(session_id) {
        return false;
    }
    let before = unread();
    session_file_in(dir, provider, session_id).is_none()
        && unread() == before
        && matches!(
            crate::agents::harness::sessions::unsaved(provider, session_id, pid),
            Ok(true)
        )
}

fn session_file_in(dir: &Path, provider: &str, session_id: &str) -> Option<String> {
    newest_of(dir, provider, session_id, |entry| {
        !entry.session_file.is_empty()
    })
    .map(|entry| entry.session_file)
}

/// The folder the history last recorded for this conversation, if any.
pub fn cwd_of(provider: &str, session_id: &str) -> Option<String> {
    newest_of(&directory(), provider, session_id, |entry| {
        !entry.cwd.is_empty()
    })
    .map(|entry| entry.cwd)
}

fn newest_of(
    dir: &Path,
    provider: &str,
    session_id: &str,
    has: impl Fn(&Entry) -> bool,
) -> Option<Entry> {
    let now = chrono::Utc::now().timestamp_millis();
    load_newest_where(dir, now, LISTED_JOURNALS, Window::Week, |entry| {
        entry.provider == provider
            && entry.session_id == session_id
            && !session_id.is_empty()
            && has(entry)
    })
    .into_iter()
    .max_by_key(|entry| entry.updated_ms)
}

fn conversation_deleted_in(dir: &Path, provider: &str, session_id: &str) -> Result<bool> {
    let now = chrono::Utc::now().timestamp_millis();
    let deleted = deleted(dir)?.into_iter().filter(|removed| {
        removed.agent.1 == provider
            && removed.session_id == session_id
            && removed.deleted_ms >= now - MAX_AGE_MS
    });
    let last = deleted.map(|removed| removed.deleted_ms).max();
    let Some(last) = last.filter(|_| !session_id.is_empty()) else {
        return Ok(false);
    };
    if let Some(state) = dir.parent() {
        let requests = lifecycle::list(&state.join("notifications"))?;
        let key = vendetta_protocol::conversation_key("", provider, 0, "", session_id);
        let mut receipts = lifecycle::carried_out(&requests, &key).peekable();
        if receipts.peek().is_some() && receipts.all(|request| request.ran_again) {
            return Ok(false);
        }
    }
    let later = load_newest_where(dir, now, usize::MAX, Window::Any, |entry| {
        entry.provider == provider && entry.session_id == session_id && entry.updated_ms > last
    });
    Ok(later.is_empty())
}

fn deleted(dir: &Path) -> Result<Vec<Deleted>> {
    let raw = match fs::read(dir.join("deleted.json")) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.into()),
    };
    Ok(serde_json::from_slice(&raw)?)
}

/// The history folder, made private when missing.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// A journal's entries; `None` when it cannot be read or parsed.
fn read_journal(path: &Path) -> Option<Vec<Entry>> {
    fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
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

/// Its process goes from the history whole. One that `/clear` or `/resume` left there before is not
/// deleted by that: it stays in the message log, a chat of its own. One its process went on from
/// goes alone.
pub(crate) fn delete_from(dir: &Path, entry: &Entry) -> Result<()> {
    ensure!(
        entry.exited && entry.process_exited(),
        "Only exited history can be deleted"
    );
    private_dir(dir)?;
    // Writers hold the same directory inode shared; persist the tombstone before
    // removing any records so stale scans and delayed hooks cannot resurrect them.
    let lock = fs::File::open(dir)?;
    lock.lock()?;
    let lock = Lock(lock);
    ensure!(entry.process_exited(), "This agent is still running");
    let mut journals = Vec::new();
    // The last conversation each process named, by all its journals: one of them may lack it.
    let mut last = std::collections::HashMap::<_, Entry>::new();
    for file in fs::read_dir(dir)?.flatten() {
        let path = file.path();
        if path.extension().is_none_or(|extension| extension != "json")
            || file.file_name() == "deleted.json"
        {
            continue;
        }
        let Some(entries) = read_journal(&path) else {
            continue;
        };
        for saved in entries.iter().filter(|saved| !saved.session_id.is_empty()) {
            let newest = last
                .entry(saved.agent_key())
                .or_insert_with(|| saved.clone());
            if newest.updated_ms <= saved.updated_ms {
                newest.clone_from(saved);
            }
        }
        journals.push((path, entries));
    }
    let left = |saved: &Entry| {
        last.get(&saved.agent_key())
            .is_some_and(|last| !last.same_conversation(entry))
    };
    let alone = !entry.session_id.is_empty()
        && left(entry)
        && last[&entry.agent_key()].updated_ms >= entry.updated_ms;
    let deleting = if alone {
        apart(entry.clone())
    } else {
        entry.clone()
    };
    let now = chrono::Utc::now().timestamp_millis();
    let mut removed = deleted(dir)?;
    removed.retain(|item| item.deleted_ms >= now - MAX_AGE_MS);
    let mut identities: std::collections::HashSet<_> =
        removed.iter().map(|item| item.agent.clone()).collect();
    if identities.insert(deleting.agent_key()) {
        removed.push(Deleted {
            agent: deleting.agent_key(),
            session_id: deleting.session_id.clone(),
            deleted_ms: now,
        });
    }
    let mut left_by = Vec::new();
    journals.retain_mut(|(_, entries)| {
        let before = entries.len();
        entries.retain(|saved| {
            // A process left it by `/clear` or `/resume`: that record goes too, or it
            // would pass for a later run. The process stays recorded.
            if left(saved) && saved.same_conversation(entry) && !saved.same_process(&deleting) {
                left_by.push(saved.clone());
                return false;
            }
            if saved.same_process(&deleting)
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
        entries.len() != before
    });
    save(dir, "deleted", &removed)?;
    lock.0.sync_all()?;
    for (path, entries) in journals {
        let Some(name) = path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };
        // Keep journal lock files: a delayed writer may already hold that inode.
        save(dir, name, &entries)?;
    }
    // Its last status there would be journaled anew once the worker starts again.
    if let Some(state) = dir.parent() {
        for left in &left_by {
            crate::agents::hooks::forget(state, left);
        }
    }
    lock.0.sync_all()?;
    Ok(())
}

// Each writer has a bounded journal. Atomic replacement keeps readers away from
// partial JSON; a nonblocking lock coalesces concurrent hooks/chooser instances.
/// What [`append`] did with an observation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Appended {
    /// Its journal holds it now.
    Written,
    /// Its journal already said the same.
    Unchanged,
    /// Not recorded: its agent was deleted, or another writer held the journal.
    Skipped,
}

/// Records `entry` in its journal; whether it wrote.
fn append(dir: &Path, source: &str, entry: &Entry) -> Result<bool> {
    Ok(append_entry(dir, source, entry)? == Appended::Written)
}

/// Whether `lock` was taken within a few tries, which bound an observer's latency.
fn locked_soon(lock: impl Fn() -> bool) -> bool {
    (0..5).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        lock()
    })
}

fn append_entry(dir: &Path, source: &str, entry: &Entry) -> Result<Appended> {
    private_dir(dir)?;
    // Coordinate expiry with writers, including writers waiting on a journal
    // lock. Lock the directory inode so cleanup cannot split a lock namespace.
    let directory_lock = fs::File::open(dir)?;
    // A listing holds it for a moment, as it looks for what expired.
    if !locked_soon(|| directory_lock.try_lock_shared().is_ok()) {
        return Ok(Appended::Skipped);
    }
    let _directory_lock = Lock(directory_lock);
    let key = entry.agent_key();
    let cutoff = chrono::Utc::now().timestamp_millis() - MAX_AGE_MS;
    if deleted(dir)?
        .iter()
        .any(|removed| removed.deleted_ms >= cutoff && removed.agent == key)
    {
        return Ok(Appended::Skipped);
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
    // A concurrent hook may still be finishing.
    if !locked_soon(|| lock.try_lock().is_ok()) {
        return Ok(Appended::Skipped);
    }
    let _lock = Lock(lock);
    let destination = dir.join(format!("{name}.json"));
    let mut entries = read_journal(&destination).unwrap_or_default();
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
                return Ok(Appended::Unchanged);
            }
            // Metadata changes should not manufacture a new activity timestamp.
            entry.updated_ms = last.updated_ms;
            entry.state = last.state;
            entry.detail.clone_from(&last.detail);
            *last = entry;
            save(dir, &name, &entries)?;
            return Ok(Appended::Written);
        }
    }
    void_receipts(dir, &entry);
    entries.push(entry);
    if entries.len() > JOURNAL_LIMIT {
        entries.drain(..entries.len() - JOURNAL_LIMIT);
    }
    save(dir, &name, &entries)?;
    Ok(Appended::Written)
}

/// Whether the worker ever had `entry`'s process among its running agents: only those are observed,
/// and what an agent runs in a turn of its own is known by its hooks alone.
pub fn observed(entry: &Entry) -> bool {
    observed_in(&directory(), entry)
}

fn observed_in(dir: &Path, entry: &Entry) -> bool {
    !entry.exited || was_observed(dir, &observation(entry))
}

/// Whether the journal `name` of an observation was ever there. One found is remembered, as what
/// was observed stays so: a listing asks of every row, and a file is looked for once.
fn was_observed(dir: &Path, name: &str) -> bool {
    vendetta_instance::instance_local! {
        static FOUND: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
            std::sync::Mutex::new(std::collections::BTreeSet::new());
    }
    let journal = dir.join(format!("{name}.json"));
    let found = || {
        FOUND
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    };
    if found().contains(&journal) {
        return true;
    }
    if !journal.exists() {
        return false;
    }
    let mut found = found();
    // Bounded: the listed ones are found again.
    if found.len() >= 4096 {
        found.clear();
    }
    found.insert(journal);
    true
}

/// The name of the journal of what was observed of `entry`'s process.
fn observation(entry: &Entry) -> String {
    observation_of(&entry.provider, entry.pid, &entry.process_start)
}

fn observation_of(provider: &str, pid: u32, process_start: &str) -> String {
    format!("observed-{provider}-{pid}-{process_start}")
}

/// Records those of a listing's agents, each by its process key and session, that no journal was
/// observed of yet in that conversation: one that ends before anybody asks for the history ran
/// among them all the same, and is resumed by the conversation a listing named.
pub fn sight<'a>(
    agents: impl Iterator<Item = (&'a str, &'a str)>,
    panes: &[Pane],
    unplaced: &[Discovered],
) {
    sight_in(&directory(), agents, panes, unplaced);
}

fn sight_in<'a>(
    dir: &Path,
    agents: impl Iterator<Item = (&'a str, &'a str)>,
    panes: &[Pane],
    unplaced: &[Discovered],
) {
    let new: std::collections::HashSet<(u32, &str)> = agents
        .filter_map(|(key, session)| Some((vendetta_protocol::process_identity(key)?, session)))
        .filter(|((_, provider, pid, start), session)| {
            !was_observed_in(dir, &observation_of(provider, *pid, start), session)
        })
        .map(|((_, _, pid, start), _)| (pid, start))
        .collect();
    if new.is_empty() {
        return;
    }
    for mut entry in live_entries(panes, unplaced) {
        if new.contains(&(entry.pid, entry.process_start.as_str())) {
            if entry.updated_ms == 0 {
                entry.updated_ms = chrono::Utc::now().timestamp_millis();
            }
            observe(dir, &entry);
        }
    }
}

/// Whether the journal `name` of an observation has its process last in conversation `session`;
/// with none named yet, whether it is there. One found is remembered: a listing asks of every
/// agent, and a journal is read again only once its agent is in another conversation.
fn was_observed_in(dir: &Path, name: &str, session: &str) -> bool {
    if session.is_empty() {
        return was_observed(dir, name);
    }
    vendetta_instance::instance_local! {
        static LAST: std::sync::Mutex<std::collections::BTreeMap<PathBuf, String>> =
            std::sync::Mutex::new(std::collections::BTreeMap::new());
    }
    let journal = dir.join(format!("{name}.json"));
    let last = || LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if last().get(&journal).is_some_and(|known| known == session) {
        return true;
    }
    let found = read_journal(&journal)
        .and_then(|entries| Some(entries.last()?.session_id == session))
        .unwrap_or_default();
    let mut last = last();
    // Bounded: the listed ones are found again.
    if last.len() >= 4096 {
        last.clear();
    }
    match found {
        true => last.insert(journal, session.to_owned()),
        // It is recorded in this one now: back in the one before, it is again.
        false => last.remove(&journal),
    };
    found
}

/// Records a live agent's observation, as [`append`] does, unless its
/// journal already holds this same observation: a listing reads, and only
/// writes, locks, and parses journals when something changed.
fn observe(dir: &Path, observation: &Entry) {
    vendetta_instance::instance_local! {
        static RECORDED: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> =
            std::sync::Mutex::new(None);
    }
    let name = self::observation(observation);
    let fingerprint = serde_json::to_string(observation).unwrap_or_default();
    let key = dir.join(&name).to_string_lossy().into_owned();
    {
        let recorded = RECORDED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The journal is there: a live process's is never reclaimed.
        if recorded
            .as_ref()
            .and_then(|recorded| recorded.get(&key))
            .is_some_and(|last| *last == fingerprint)
        {
            return;
        }
    }
    if let Ok(Appended::Written | Appended::Unchanged) = append_entry(dir, "observed", observation)
    {
        let mut recorded = RECORDED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let recorded = recorded.get_or_insert_with(std::collections::HashMap::new);
        // Bounded: processes that ended are forgotten all at once.
        if recorded.len() >= 4096 {
            recorded.clear();
        }
        recorded.insert(key, fingerprint);
    }
}
fn expired(modified: std::time::SystemTime) -> bool {
    expired_at(modified, std::time::SystemTime::now())
}

/// [`expired`] as of `now`: a listing reads the clock once, not per file.
fn expired_at(modified: std::time::SystemTime, now: std::time::SystemTime) -> bool {
    now.duration_since(modified)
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
    let current = crate::agents::discovery::process_start(pid);
    let dead = if current.is_empty() {
        !vendetta_protocol_rt::process::alive(pid)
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
        let _lock = if lock_path.exists() {
            let Ok(lock) = fs::OpenOptions::new().write(true).open(lock_path) else {
                return;
            };
            if lock.try_lock().is_err() {
                return;
            }
            Some(Lock(lock))
        } else {
            None
        };
        if keep_conversations(path, stem).is_ok() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Before an expired journal of an ended process goes, the newest record of
/// each of its conversations moves to `kept-PROVIDER-PID-START.json`, dated as
/// the journal was: a conversation stays resumable at any age, as long as its
/// transcript is kept ([`prune_kept`]).
fn keep_conversations(path: &Path, stem: &str) -> Result<()> {
    let Some(entries) = read_journal(path) else {
        // Unreadable: nothing in it could be resumed.
        return Ok(());
    };
    let Some((_, identity)) = stem.split_once('-') else {
        return Ok(());
    };
    let name = format!("kept-{identity}");
    let destination = path.with_file_name(format!("{name}.json"));
    let mut kept = read_journal(&destination).unwrap_or_default();
    for entry in entries {
        match kept.iter_mut().find(|saved| saved.same_agent(&entry)) {
            Some(saved) if saved.updated_ms > entry.updated_ms => saved.fill_metadata(&entry),
            Some(saved) => {
                let older = std::mem::replace(saved, entry);
                saved.fill_metadata(&older);
            }
            None => kept.push(entry),
        }
    }
    if kept.is_empty() {
        return Ok(());
    }
    let dir = path.parent().context("A journal has no folder")?;
    save(dir, &name, &kept)?;
    // Dated as its journal, so it never crowds the newest a listing reads.
    if let Ok(modified) = fs::metadata(path).and_then(|metadata| metadata.modified()) {
        fs::OpenOptions::new()
            .write(true)
            .open(&destination)?
            .set_modified(modified)?;
    }
    Ok(())
}

/// Removes expired kept and idle records whose every transcript is gone:
/// nothing in them can be resumed. Kept records otherwise stay as long as
/// their transcripts do.
fn prune_kept(path: &Path) {
    let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
        return;
    };
    if !stem.starts_with("kept-") && !stem.starts_with("idle-") {
        return;
    }
    let Some(entries) = read_journal(path) else {
        return;
    };
    if entries.iter().all(|entry| {
        !entry.session_file.is_empty()
            && fs::symlink_metadata(&entry.session_file)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }) {
        // The last that shows its conversations ran.
        if let Some(dir) = path.parent() {
            entries.iter().for_each(|entry| void_receipts(dir, entry));
        }
        let _ = fs::remove_file(path);
    }
}

/// The journal files a listing of the history reads, the newest first.
const LISTED_JOURNALS: usize = 256;

#[cfg(test)]
fn load(dir: &Path, now: i64) -> Vec<Entry> {
    load_newest(dir, now, LISTED_JOURNALS, Window::Week)
}

/// The recorded entries of a conversation, from every journal of any age,
/// not only those a listing reads: one listed a moment ago stays known when
/// newer journals move it out of that window, or it out of the week.
pub fn recorded(key: &str) -> Vec<Entry> {
    recorded_in(&directory(), key, chrono::Utc::now().timestamp_millis())
}

/// The processes that run and were last recorded with `conversation`, each by a record of it,
/// whether a listing has them or not. One that left it by `/clear` or `/resume` runs another.
pub fn running(conversation: &str) -> Vec<Entry> {
    let mut seen = std::collections::HashSet::new();
    let mut runs = recorded(conversation);
    runs.retain(|entry| {
        seen.insert(entry.agent_key())
            && !entry.process_exited()
            && last_conversation(&entry.process()).is_none_or(|last| last == conversation)
    });
    runs
}

/// The newest record of each conversation a journal holds: those the history
/// lists, or with `all` those of any age. A deleted one has none.
pub fn conversations(all: bool) -> Vec<Entry> {
    let (journals, window) = if all {
        (usize::MAX, Window::Any)
    } else {
        (LISTED_JOURNALS, Window::Week)
    };
    let now = chrono::Utc::now().timestamp_millis();
    let mut seen = std::collections::HashSet::new();
    // Journals come newest first, and each one's entries.
    load_newest_where(&directory(), now, journals, window, |entry| {
        !entry.session_id.is_empty()
            && seen.insert((entry.provider.clone(), entry.session_id.clone()))
    })
}

/// Those of `keys` that a journal records, at any age, though a listing may
/// give another conversation of its process, as after `/clear`.
pub fn recorded_of(keys: &[&str]) -> Vec<String> {
    let keys: std::collections::HashSet<&str> = keys.iter().copied().collect();
    let now = chrono::Utc::now().timestamp_millis();
    let mut found: Vec<String> =
        load_newest_where(&directory(), now, usize::MAX, Window::Any, |entry| {
            keys.contains(entry.conversation().as_str())
        })
        .iter()
        .map(Entry::conversation)
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Whether `key` names a conversation a journal records, at any age. A process has
/// one of its own key only while it names none: what recorded it before that is no
/// conversation once it named one.
pub fn is_recorded(key: &str) -> bool {
    let now = chrono::Utc::now().timestamp_millis();
    let process = vendetta_protocol::process_identity(key).is_some();
    let of = load_newest_where(&directory(), now, usize::MAX, Window::Any, |entry| {
        entry.is_conversation(key) || process && entry.process() == key
    });
    !of.is_empty() && of.iter().all(|entry| entry.is_conversation(key))
}

/// Whether a process ran the conversation of `request` after that was made.
pub(super) fn ran_since(dir: &Path, request: &lifecycle::Request) -> bool {
    let now = chrono::Utc::now().timestamp_millis();
    let mut records = recorded_in(dir, &request.conversation_key, now).into_iter();
    records.any(|entry| request.is_before(&entry))
}

fn recorded_in(dir: &Path, key: &str, now: i64) -> Vec<Entry> {
    load_newest_where(dir, now, usize::MAX, Window::Any, |entry| {
        entry.is_conversation(key)
    })
}

/// The history folder's journals, with their metadata. One listing serves
/// every reader: a listing is reused by its site alone, so a reader that wants
/// only some journals filters this one rather than listing with its own filter,
/// which another reader's reused listing would answer.
fn journal_files(dir: &Path) -> Option<Vec<(PathBuf, fs::Metadata)>> {
    // A journal renamed over during the listing is still read by its path.
    let journal = |path: &Path| {
        path.file_name().is_some_and(|name| name != "deleted.json")
            && path
                .extension()
                .is_some_and(|extension| extension == "json" || extension == "lock")
    };
    vendetta_base::listing::list_reusing(dir, "history journals", journal)
}

fn load_newest(dir: &Path, now: i64, journals: usize, window: Window) -> Vec<Entry> {
    load_newest_where(dir, now, journals, window, |_| true)
}

/// [`load_newest`]'s entries that `keep` keeps, the others never copied.
fn load_newest_where(
    dir: &Path,
    now: i64,
    journals: usize,
    window: Window,
    mut keep: impl FnMut(&Entry) -> bool,
) -> Vec<Entry> {
    let Some(files) = journal_files(dir) else {
        // No folder yet: nothing was ever recorded.
        if !matches!(dir.try_exists(), Ok(false)) {
            count_unread();
        }
        return vec![];
    };
    let cleanup_lock = fs::File::open(dir)
        .ok()
        .filter(|lock| lock.try_lock().is_ok())
        .map(Lock);
    // Read tombstones independently of the bounded journal list, and compact
    // them under the cleanup lock so seven-day retention also bounds metadata.
    let Ok(mut removed) = deleted(dir) else {
        count_unread();
        return vec![];
    };
    let before = removed.len();
    removed.retain(|entry| entry.deleted_ms >= now - MAX_AGE_MS);
    if cleanup_lock.is_some() && removed.len() != before {
        let _ = save(dir, "deleted", &removed);
    }
    let removed: std::collections::HashSet<_> =
        removed.into_iter().map(|entry| entry.agent).collect();
    let clock = std::time::SystemTime::now();
    let mut files: Vec<_> = files
        .into_iter()
        .filter_map(|(path, metadata)| {
            let extension = path.extension()?;
            let modified = metadata.modified().ok()?;
            if expired_at(modified, clock) {
                match window {
                    Window::Week => {
                        if cleanup_lock.is_some() {
                            reclaim(&path);
                        }
                        return None;
                    }
                    Window::Any if cleanup_lock.is_some() && extension == "json" => {
                        prune_kept(&path);
                        if !path.exists() {
                            return None;
                        }
                    }
                    Window::Any => {}
                }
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
        .flat_map(|entries| entries.iter().rev())
        .filter(|entry| window == Window::Any || entry.updated_ms >= now - MAX_AGE_MS)
        // Without its start time an observation names no process; its
        // process's own records hold the conversation.
        .filter(|entry| !entry.process_start.is_empty())
        .filter(|entry| removed.is_empty() || !removed.contains(&entry.agent_key()))
        .filter(|entry| keep(entry))
        .cloned()
        .collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_ms));
    entries
}

pub(crate) fn session_profile_marker(provider: &str, session_id: &str) -> Option<String> {
    if session_id.is_empty() {
        return None;
    }
    load_newest_where(
        &directory(),
        chrono::Utc::now().timestamp_millis(),
        LISTED_JOURNALS,
        Window::Week,
        |entry| entry.provider == provider && entry.session_id == session_id,
    )
    .into_iter()
    .find_map(|entry| entry.session_profile_id)
}

pub fn session_file(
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
    // journal Vendetta writes is named for the one process it records, so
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
        load_newest_where(directory, now, LISTED_JOURNALS, Window::Week, exact)
            .into_iter()
            .next()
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
    let named = |path: &Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(&suffix))
    };
    let clock = std::time::SystemTime::now();
    journal_files(directory)?
        .into_iter()
        .filter(|(path, _)| named(path))
        .filter(|(_, metadata)| {
            metadata
                .modified()
                .is_ok_and(|modified| !expired_at(modified, clock))
        })
        .filter_map(|(path, _)| fs::read(path).ok())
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

/// The journals named for this process.
fn journals_of(
    provider: &str,
    pid: u32,
    process_start: &str,
) -> impl Iterator<Item = Vec<Entry>> + use<> {
    let suffix = format!("-{provider}-{pid}-{process_start}.json");
    let named = move |path: &Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(&suffix))
    };
    journal_files(&directory())
        .unwrap_or_default()
        .into_iter()
        .filter(move |(path, _)| named(path))
        .filter_map(|(path, _)| read_journal(&path))
}

/// What the journals named for this process record of it.
fn entries_of(boot: &str, provider: &str, pid: u32, process_start: &str) -> Vec<Entry> {
    journals_of(provider, pid, process_start)
        .flatten()
        .filter(|entry| entry.boot == boot && !entry.session_id.is_empty())
        .collect()
}

/// The sessions the journals named for this process record it in.
pub(crate) fn sessions_of(
    boot: &str,
    provider: &str,
    pid: u32,
    process_start: &str,
) -> std::collections::BTreeSet<String> {
    let entries = entries_of(boot, provider, pid, process_start).into_iter();
    entries.map(|entry| entry.session_id).collect()
}

/// Whether a journal of this worker's process `key` holds all it can, and may
/// have dropped the oldest of it.
pub(crate) fn journal_full(key: &str) -> bool {
    vendetta_protocol::process_identity(key).is_some_and(|(_, provider, pid, start)| {
        journals_of(provider, pid, start).any(|entries| entries.len() >= JOURNAL_LIMIT)
    })
}

/// The conversation this worker's process `key` ran last, by its journals.
pub fn last_conversation(key: &str) -> Option<String> {
    let (boot, provider, pid, start) = vendetta_protocol::process_identity(key)?;
    let entries = entries_of(boot, provider, pid, start).into_iter();
    let last = entries.max_by_key(|entry| entry.updated_ms)?;
    let session = &last.session_id;
    Some(vendetta_protocol::conversation_key(
        boot, provider, pid, start, session,
    ))
}

/// Whether the process of `entry` went on to another conversation, as after
/// `/clear` or `/resume`: neither its running nor its end says anything of this one.
pub fn went_on(entry: &Entry) -> bool {
    !entry.session_id.is_empty()
        && last_conversation(&entry.process()).is_some_and(|last| last != entry.conversation())
}

/// `entry`, whose process [`went_on`], as a run of no process here: deleting it leaves
/// the process, and what it ran since, as they are.
pub fn apart(mut entry: Entry) -> Entry {
    entry.boot = "left".into();
    entry
}

pub fn refresh(panes: &[Pane], unplaced: &[Discovered], limit: usize) -> Vec<Entry> {
    let dir = directory();
    let now = chrono::Utc::now().timestamp_millis();
    named(refresh_from(&dir, panes, unplaced, limit, now))
}

/// These conversations' entries as `refresh` lists them, from every journal of
/// any age rather than the newest week a listing reads: a quiet conversation
/// stays resumable after newer agents push it out of a listing, or after the
/// week, while its transcript is kept. An exited one past the week whose
/// transcript is gone is left out: nothing can resume it. One that runs where
/// no listing has it is there, not exited. One its process [`went_on`] from is
/// there, exited, by its newest record, unless it was deleted.
pub fn refresh_conversations(panes: &[Pane], unplaced: &[Discovered], keys: &[&str]) -> Vec<Entry> {
    let dir = directory();
    let now = chrono::Utc::now().timestamp_millis();
    named(conversation_from(&dir, panes, unplaced, keys, now))
}

fn conversation_from(
    dir: &Path,
    panes: &[Pane],
    unplaced: &[Discovered],
    keys: &[&str],
    now: i64,
) -> Vec<Entry> {
    let mut entries = refresh_journals(dir, panes, unplaced, now, Refresh::Conversations(keys));
    // Inside the week a record resumes as the history lists it; past it, only
    // while its transcript is kept.
    entries.retain(|entry| {
        !(entry.exited && entry.updated_ms < now - MAX_AGE_MS && entry.transcript_gone())
    });
    entries
}

fn named(mut entries: Vec<Entry>) -> Vec<Entry> {
    let names = crate::agents::names::current();
    if !names.is_empty() {
        for entry in &mut entries {
            if let Some(name) = names.get(&crate::agents::lifecycle::conversation(entry)) {
                entry.title.clone_from(name);
            }
        }
    }
    entries
}

/// Unlike refresh's best-effort journal, an idle shutdown requires a durable,
/// readable exact conversation record before any signal is sent.
pub fn save_before_idle_stop(entry: &Entry) -> Result<()> {
    save_before_idle_stop_at(&directory(), entry)
}

fn save_before_idle_stop_at(dir: &Path, entry: &Entry) -> Result<()> {
    private_dir(dir)?;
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

/// Notes a conversation that came from another computer as one that ended here, so that it is listed
/// and can be gone on with. Noted again, nothing changes.
pub fn note_moved(
    conversation: &str,
    title: &str,
    (project, cwd): (&str, &str),
    transcript: &Path,
) -> Result<()> {
    let (provider, session) = vendetta_protocol::conversation_identity(conversation)
        .context("It names no conversation")?;
    if !recorded(conversation).is_empty() {
        return Ok(());
    }
    let dir = directory();
    private_dir(&dir)?;
    let lock = fs::File::open(&dir)?;
    lock.lock_shared()?;
    let _lock = Lock(lock);
    let now = chrono::Utc::now();
    let entry: Entry = serde_json::from_value(serde_json::json!({
        "boot": "moved", "server": "", "pane": "", "tmux_session": project, "provider": provider,
        // No process of this computer: when it was noted tells it from any other's.
        "pid": 1, "process_start": now.timestamp_micros().to_string(), "session_id": session,
        "cwd": cwd, "state": "idle", "updated_ms": now.timestamp_millis(), "title": title,
        "project": project, "tab": "", "session_file": transcript,
    }))?;
    let name = format!("moved-{provider}-{session}");
    save(&dir, &name, &vec![entry])
}

/// Forgets a conversation of [`note_moved`] that never ran here, or was not listed yet; whether it is
/// one of those.
pub fn forget_moved(conversation: &str) -> Result<bool> {
    let (provider, session) = vendetta_protocol::conversation_identity(conversation)
        .context("It names no conversation")?;
    let dir = directory();
    private_dir(&dir)?;
    let lock = fs::File::open(&dir)?;
    lock.lock_shared()?;
    let _lock = Lock(lock);
    if recorded(conversation).iter().any(|run| run.boot != "moved") {
        return Ok(false);
    }
    match fs::remove_file(dir.join(format!("moved-{provider}-{session}.json"))) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(true),
    }
}

enum Refresh<'a> {
    Week { limit: usize },
    Conversations(&'a [&'a str]),
}

fn refresh_from(
    dir: &Path,
    panes: &[Pane],
    unplaced: &[Discovered],
    limit: usize,
    now: i64,
) -> Vec<Entry> {
    refresh_journals(dir, panes, unplaced, now, Refresh::Week { limit })
}

fn refresh_journals(
    dir: &Path,
    panes: &[Pane],
    unplaced: &[Discovered],
    now: i64,
    scope: Refresh<'_>,
) -> Vec<Entry> {
    let (journals, limit, window, only_conversations) = match scope {
        Refresh::Week { limit } => (LISTED_JOURNALS, limit, Window::Week, None),
        Refresh::Conversations(keys) => (usize::MAX, usize::MAX, Window::Any, Some(keys)),
    };
    let mut saved: Vec<Entry> = Vec::new();
    // The asked conversations that their process went on from.
    let mut left: Vec<Entry> = Vec::new();
    let mut positions = std::collections::HashMap::new();
    for entry in load_newest(dir, now, journals, window) {
        let position = *positions.entry(entry.agent_key()).or_insert(saved.len());
        if let Some(latest) = saved.get_mut(position) {
            latest.fill_metadata(&entry);
            if !entry.session_id.is_empty()
                && !latest.session_id.is_empty()
                && entry.session_id != latest.session_id
                && only_conversations
                    .is_some_and(|keys| keys.iter().any(|key| entry.is_conversation(key)))
            {
                match left.iter_mut().find(|left| left.same_conversation(&entry)) {
                    Some(newer) => newer.fill_metadata(&entry),
                    None => left.push(entry),
                }
            }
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
        // A title it has already is its pane's, which comes first; its
        // harness's own conversation titles start blank (`live_entry`).
        let titled = !entry.title.trim().is_empty();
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
        entry.recover(!titled);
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
        observe(dir, &observation);
    }
    let exited: Vec<_> = saved
        .iter()
        .map(|entry| !processes.contains(&entry.agent_key()) && entry.process_exited())
        .collect();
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
    if !left.is_empty() {
        let keys: Vec<String> = left.iter().map(Entry::conversation).collect();
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        // One that can't be told is not offered.
        match deleted_for_good(&keys) {
            Ok(deleted) => left.retain(|entry| !deleted.contains(&entry.conversation())),
            Err(_) => left.clear(),
        }
    }
    let saved = saved.into_iter().zip(exited);
    let saved = saved.map(|(entry, exited)| (entry, exited, false));
    // Last: a process that ran one to its end, or runs it, comes first.
    let left = left.into_iter().map(|entry| (entry, true, true));
    for (mut entry, exited, left) in saved.chain(left) {
        if !left && processes.contains(&entry.agent_key()) {
            continue;
        }
        if !exited {
            // Asked for by its key, it runs, where no listing has it.
            if only_conversations.is_some() {
                entry.exited = false;
                live.push(entry);
            }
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
    // Filter to requested conversations before deletion checks and expensive
    // per-entry transcript title recovery (`recover_title`).
    if let Some(keys) = only_conversations {
        live.retain(|entry| keys.iter().any(|key| entry.is_conversation(key)));
    }
    live.truncate(limit);
    // An exited session that never wrote the transcript it resumes from is no conversation.
    live.retain_mut(|entry| !entry.exited || entry.recover_title());
    live
}

/// Builds a history [`Entry`] for one live agent whose `process_start` is already known.
pub fn live_entry(
    pane: Option<&Pane>,
    agent: &crate::agents::discovery::Agent,
    process_start: &str,
) -> Option<Entry> {
    if process_start.is_empty() {
        return None;
    }
    let capabilities = crate::agents::harness::of(agent);
    let session_profile_id = capabilities
        .session_profiles
        .then(|| crate::agents::session_profiles::process_marker(agent.pid, process_start))
        .flatten();
    Some(Entry {
        boot: boot_id().to_owned(),
        server: match agent.headless {
            true => crate::terminals::headless::server(),
            false => pane.map(|pane| pane.server.clone()).unwrap_or_default(),
        },
        managed: pane.is_some_and(|pane| pane.managed_project.is_some()),
        pane: pane.map(|pane| pane.id.clone()).unwrap_or_default(),
        tmux_session: pane.map(|pane| pane.session.clone()).unwrap_or_default(),
        provider: agent.provider.to_string(),
        pid: agent.pid,
        process_start: process_start.to_owned(),
        session_id: agent.session_id.clone(),
        session_profile_id,
        cwd: vendetta_protocol_rt::process::cwd(agent.pid)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| agent.cwd.clone()),
        session_file: String::new(),
        exited: false,
        state: agent.state,
        activity: None,
        detail: agent.detail.clone(),
        updated_ms: agent.updated_ms,
        title: if let (true, Some(pane)) = (capabilities.titles_pane, pane) {
            // Until the agent titles its pane, tmux's is the host's name: no
            // title, so the conversation keeps the one it had.
            crate::agents::titles::terminal(&pane.title).to_owned()
        } else if capabilities.conversation_titles
            && capabilities.transcripts
            && !capabilities.plugin_transcripts
        {
            // Only exact conversation metadata or previously saved metadata
            // may supply it: `recover_title` reads the transcript's.
            String::new()
        } else {
            agent.title.clone()
        },
        project: pane.map_or_else(
            || crate::agents::discovery::project(&agent.cwd),
            |pane| pane.project().to_owned(),
        ),
        tab: pane
            .map(|pane| format!("{}: {}", pane.window_index, pane.window_name))
            .unwrap_or_default(),
        background: Vec::new(),
        turn: None,
    })
}

pub fn live_entries(panes: &[Pane], unplaced: &[Discovered]) -> Vec<Entry> {
    // A process whose start time cannot be read has exited since the scan:
    // it is no live agent, and an identity without its start names nothing.
    let entry = |pane: Option<&Pane>, agent: &crate::agents::discovery::Agent| {
        let process_start = crate::agents::discovery::process_start(agent.pid);
        live_entry(pane, agent, &process_start)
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
    fn key(entry: &Entry) -> vendetta_ui_common::rank::Key<'_> {
        vendetta_ui_common::rank::Key {
            state: entry.state,
            updated_ms: entry.updated_ms,
            pid: entry.pid,
            session: &entry.tmux_session,
        }
    }
    entries.sort_by(|a, b| vendetta_ui_common::rank::compare(&key(a), &key(b)));
    entries
}

#[cfg(test)]
mod tests;
