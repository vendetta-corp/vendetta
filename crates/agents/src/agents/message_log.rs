//! Keeps the message log (`vendetta-message-log`) of this computer's conversations: reads each
//! transcript on from where it got to, through its harness, and deletes a conversation's rows when
//! it is deleted. The app reads it ([`reading`]), beside the current way; [`check`] compares it with what the apps get, and
//! [`copier`] copies it to the coordinator.
//!
//! One thread does all of it, a part of one transcript at a time, resting nine times as long as it
//! worked. How far a transcript was read is saved with its rows, so a restart goes on from there.
//! Transcripts are only ever read. What it prints names chats by the log's own ids, never words.

pub mod attached;
mod check;
mod constant;
pub use constant::app_chats;
mod copier;
pub mod fetch;
pub mod files;
mod findings;
mod given;
pub mod inbox;
mod listed;
mod own;
mod part;
pub mod reading;
pub mod sandboxes;
pub mod shared;
#[cfg(test)]
mod tests;
pub mod turns;
mod used;

use crate::agents::{
    discovery::Agent, harness_link, history, history::Recorded as _, interactive, interactive::Told,
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime},
};
use vendetta_harness::{
    Harness,
    wire::{HistoryRead, LogRead, LogRecord, LogSaid, SessionRef},
};
use vendetta_message_log::{
    Chat, Content, Entry, Error, Fill, Kind, Log, Position, ReadTo, Room, Source, State, Watch,
};
use vendetta_protocol::{
    conversation_identity, logged_identity, logged_key, rpc::group_chats::HARNESS as GROUP,
    sandbox_identity,
};

/// After the worker started, whose own start comes first: until then only what a client just read
/// from is read.
const FIRST: Duration = Duration::from_secs(30);
/// How often running conversations' transcripts are looked at, one `stat` each.
const LOOK: Duration = Duration::from_secs(5);
/// How often the week's conversations are listed, and those of any age.
const LIST: Duration = Duration::from_secs(60);
const LIST_ALL: Duration = Duration::from_secs(15 * 60);
/// How often one conversation is compared with what the apps get.
const CHECK: Duration = Duration::from_secs(60);
const CHECK_WHOLE: Duration = Duration::from_secs(24 * 60 * 60);
/// After a failure of the log itself, such as a full disk.
const AGAIN: Duration = Duration::from_secs(60);
/// After a transcript could not be read, doubled up to the longest.
const READ_AGAIN: Duration = Duration::from_secs(30);
const READ_LONGEST: Duration = Duration::from_secs(10 * 60);
/// The rest after work, in times as long as it took: at most a tenth of one core.
const REST: u32 = 9;
const LONGEST_REST: Duration = Duration::from_secs(5);
/// How many of a sandbox's records are written at once, and how long others may have the log then.
const AT_ONCE: usize = 1000;
const BETWEEN: Duration = Duration::from_millis(1);
/// How often a conversation that no list has is listed for early.
const UNLISTED: u32 = 3;
/// What a chat says whose transcript was gone before the log was kept.
const HISTORY_GONE: &str = "history_gone";

pub use given::{Sending, Went, give_up, told, waits_again, were_stored};

/// A conversation by its harness and the harness's own id; one in a sandbox by its whole key, so
/// that no id made there is another's.
type Key = (String, String);

fn is_sandboxes(key: &Key) -> bool {
    sandbox_identity(&key.1).is_some()
}

pub(super) use copier::opened_log;
pub use copier::{changed, linked};
pub use listed::{listed, mark};
pub use used::told_since;

pub(crate) fn directory() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("log")
}

/// Conversations deleted and still in the log, a file each: a deletion outlives a crash, and waits
/// for no open log.
fn notes() -> PathBuf {
    directory().join("deleting")
}

vendetta_instance::instance_local! {
    static NOTED: (Mutex<Noted>, Condvar) = (Mutex::new(Noted { given: true, said: BTreeSet::new() }), Condvar::new());
}

struct Noted {
    /// A deletion, or a message given.
    given: bool,
    /// Conversations a client has just read something new of.
    said: BTreeSet<Key>,
}

/// Deletes the rows of deleted conversations, soon. One that cannot be noted is said so here; the
/// history knows it as deleted for a week still.
pub fn forget(gone: &[String]) -> std::io::Result<()> {
    if let Some(groups) = super::group_keeper::kept() {
        groups.gone(super::group_keeper::LINE, gone.iter().cloned());
    }
    let mut done = Ok(());
    // Also where no log is kept: their plugin writes them all the same.
    for (harness, session) in gone.iter().filter_map(|one| logged_identity(one)) {
        if let Err(error) = own::delete(&(harness.into(), session.into())) {
            eprintln!("Message log: a deleted chat's transcript could not be deleted: {error}");
            done = Err(error);
        }
    }
    // No log was ever kept here.
    if !directory().is_dir() {
        return done;
    }
    for conversation in gone {
        let name = vendetta_harness::hash_bytes(conversation.as_bytes());
        let note = notes().join(format!("{name:016x}"));
        // The copies first: rows whose transcript stays would come back.
        let noted = sandboxes::delete(conversation)
            .and_then(|()| vendetta_safe_fs::write_private(&note, conversation.as_bytes()));
        if let Err(error) = noted {
            eprintln!("Message log: a deletion could not be noted: {error}");
            done = Err(error);
        }
    }
    wake();
    done
}

fn noted() -> MutexGuard<'static, Noted> {
    NOTED.0.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Ends the thread's rest.
pub(super) fn wake() {
    noted().given = true;
    NOTED.1.notify_all();
}

/// A client has just read something new of a conversation's transcript: its rows come at once, not
/// at the next look.
pub fn said(harness: &str, session: &str) {
    if noted().said.insert((harness.into(), session.into())) {
        NOTED.1.notify_all();
    }
}

type Publisher = Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>;

vendetta_instance::instance_local! {
    static PUBLISH: std::sync::OnceLock<Publisher> = std::sync::OnceLock::new();
}

fn publish(event: &vendetta_protocol::Event) {
    if let Some(publish) = PUBLISH.get() {
        publish(event);
    }
}

/// Tells the worker's clients through its events when the log has something new.
pub fn publish_with(publisher: Publisher) {
    let _ = PUBLISH.set(publisher);
}

/// Whether the log has a chat of `conversation`.
pub fn keeps(conversation: &str) -> anyhow::Result<bool> {
    let Some((harness, session)) = logged_identity(conversation) else {
        return Ok(false);
    };
    let Some(log) = copier::await_log()? else {
        return Ok(false);
    };
    let kept = copier::lock(&log).has_conversation(harness, session)?;
    Ok(kept)
}

/// Rests, or until a deletion is noted, a message given or an agent listed with another name; with nothing left to do, also until
/// something is said. The rest after work is not cut by that: it is what bounds the work.
fn rest(time: Duration, idle: bool) {
    let rests = |noted: &mut Noted| !noted.given && !(idle && !noted.said.is_empty());
    drop(NOTED.1.wait_timeout_while(noted(), time, rests));
}

/// Wakes the message-log reader for `conversation` (even in the first 30 s after a start) and
/// the coordinator copier for both log rows and session files right away.
pub fn sync_now(conversation: &str) {
    if let Some((provider, id)) = vendetta_protocol::conversation_identity(conversation) {
        said(provider, id);
    }
    copier::changed(true);
    copier::files_changed();
}

/// Says that [`start`] follows, before anyone can ask for what the log holds.
pub fn begin() {
    if vendetta_instance::var_os(vendetta_protocol::SANDBOX_ENV).is_none() {
        inbox::expected();
    }
}

/// Keeps the log on a thread of its own, which has no heartbeat: deleting a big chat takes as long
/// as it takes, and nothing waits for it. Not in a sandbox, whose agents could rewrite it.
pub fn start() -> std::io::Result<()> {
    if vendetta_instance::var_os(vendetta_protocol::SANDBOX_ENV).is_some() {
        return Ok(());
    }
    copier::start()?;
    vendetta_instance::Builder::new()
        .name("message-log".into())
        .spawn(|| {
            // Below the worker's other threads; Linux alone gives a thread its own.
            #[cfg(target_os = "linux")]
            unsafe {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            }
            let first = Instant::now() + vendetta_protocol::timer("MESSAGE_LOG_FIRST", FIRST);
            let mut earlier = true;
            let mut told = String::new();
            while !vendetta_instance::ended() {
                let keeper = Log::open(&directory(), room()).and_then(Keeper::new);
                let mut keeper = match keeper {
                    Ok(keeper) => keeper,
                    Err(error) => {
                        tell_once(&mut told, &error);
                        inbox::closed(&error);
                        std::thread::sleep(again(&error));
                        continue;
                    }
                };
                given::open(true);
                inbox::opened(&keeper.log);
                if let Some(groups) = super::group_keeper::kept() {
                    groups.log_opened();
                }
                let error = loop {
                    if vendetta_instance::ended() {
                        return;
                    }
                    keeper.early = Some(first).filter(|first| *first > Instant::now());
                    // Before the first deletion is carried out.
                    if keeper.early.is_none()
                        && std::mem::take(&mut earlier)
                        && let Err(error) = history::void_earlier_receipts()
                    {
                        eprintln!("Which deleted conversations ran again can't be told: {error:#}");
                    }
                    match keeper.step() {
                        Ok(time) => rest(time, keeper.idle),
                        Err(error) => break error,
                    }
                };
                given::open(false);
                tell_once(&mut told, &error);
                // Opened again, it is as its last whole write left it.
                drop(keeper);
                inbox::closed(&error);
                std::thread::sleep(again(&error));
            }
        })
        .map(drop)
}

/// How long after `error` the log is opened again: soon where another worker is ending.
fn again(error: &Error) -> Duration {
    match error {
        Error::InUse => Duration::from_millis(250),
        _ => vendetta_protocol::timer("MESSAGE_LOG_AGAIN", AGAIN),
    }
}

/// The room the log leaves; a test's worker sets none aside.
fn room() -> Room {
    match vendetta_instance::var_os("VENDETTA_TEST_LOG_ROOM") {
        Some(_) => Room {
            accept: 0,
            delete: 0,
        },
        None => Room::default(),
    }
}

/// Tells the owner once when this computer's disk gets low, and once when it is full.
fn watch_disk() {
    let room = room();
    if room.accept == 0 {
        return;
    }
    let watch = Watch::new(&directory(), room.accept);
    let told = watch.look().map_err(anyhow::Error::from).and_then(|news| {
        let Some((fill, free)) = news else {
            return Ok(());
        };
        let name = vendetta_protocol_rt::programs::host_name();
        let what = match fill {
            Fill::Full => "New messages are not kept until there is room.",
            _ => "Chats are kept there until you delete them.",
        };
        let free = free as f64 / 1e9;
        alert(&format!("{name} has {free:.1} GB of disk left. {what}"))?;
        Ok(watch.told(fill)?)
    });
    if let Err(error) = told {
        eprintln!("Message log: a low disk could not be told: {error:#}");
    }
}

fn alert(text: &str) -> Result<()> {
    let socket = vendetta_protocol_rt::socket_path()?;
    let client = vendetta_protocol_rt::Client::connect(&socket, "message-log")?;
    client.call_timeout(
        "alert",
        serde_json::json!({
            "text": text,
            "target": { "kind": "resources" },
        }),
        Duration::from_secs(10),
    )?;
    client.close();
    Ok(())
}

/// A failure that lasts is told once.
fn tell_once(told: &mut String, error: &Error) {
    // Another worker may still be ending.
    if matches!(error, Error::InUse) {
        return;
    }
    let said = error.to_string();
    if *told != said {
        eprintln!("Message log: {said}");
        *told = said;
    }
}

/// A conversation to keep the log of.
#[derive(Clone)]
struct Target {
    /// Its transcript, where that is known.
    path: Option<PathBuf>,
    project: String,
    title: String,
    updated_ms: i64,
    live: bool,
    /// Its agent's process, by pid and start.
    process: Option<(u32, String)>,
    /// Of a sandbox's, whose copy is no older than the last part of it.
    created_ms: Option<i64>,
    /// A sandbox wrote its transcript anew, and `path` is no longer the first copy of it.
    later: bool,
}

impl Target {
    /// Of a conversation the history does not have yet.
    fn unlisted(updated_ms: i64, live: bool) -> Self {
        Self {
            path: None,
            project: String::new(),
            title: String::new(),
            updated_ms,
            live,
            process: None,
            created_ms: None,
            later: false,
        }
    }

    fn of(entry: history::Entry, path: Option<PathBuf>, live: bool) -> Self {
        Self {
            path,
            live,
            process: Some((entry.pid, entry.process_start)),
            updated_ms: entry.updated_ms,
            project: entry.project,
            title: entry.title,
            created_ms: None,
            later: false,
        }
    }
}

/// A transcript's length and time.
type Stamp = (u64, Option<SystemTime>);

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    Some((metadata.len(), metadata.modified().ok()))
}

/// Transcripts as they were when last read to their end, where others see which are ([`is_read`]).
#[derive(Default)]
struct Ends(HashMap<Key, Stamp>);

vendetta_instance::instance_local! {
    static ENDS: Mutex<HashMap<Key, (PathBuf, Stamp)>> = Mutex::default();
}

impl Ends {
    fn get(&self, key: &Key) -> Option<&Stamp> {
        self.0.get(key)
    }

    fn insert(&mut self, key: Key, path: Option<PathBuf>, stamp: Stamp) {
        let mut ends = ENDS.lock().unwrap();
        match path {
            Some(path) => ends.insert(key.clone(), (path, stamp)),
            None => ends.remove(&key),
        };
        self.0.insert(key, stamp);
    }

    fn remove(&mut self, key: &Key) {
        ENDS.lock().unwrap().remove(key);
        self.0.remove(key);
    }

    #[cfg(test)]
    fn clear(&mut self) {
        ENDS.lock().unwrap().clear();
        self.0.clear();
    }
}

/// Whether the log has all that the conversation's transcript says now; nothing, where that is gone.
fn is_read(key: &Key) -> bool {
    let read = ENDS.lock().unwrap().get(key).cloned();
    read.is_some_and(|(path, read)| stamp(&path).unwrap_or_default() == read)
}

/// Which transcripts were read to an end since this log was opened, however they went on since.
#[derive(Default)]
struct Whole {
    read: HashSet<Key>,
    /// Those that came from another computer and are still to be found where they are now.
    arrived: HashSet<Key>,
}

vendetta_instance::instance_local! {
    static WHOLE: Mutex<Whole> = Mutex::default();
}

/// Whether the log has all that the conversation's transcript said when that came here, or when this
/// log was opened. One without a transcript has said nothing.
fn is_whole(key: &Key) -> bool {
    {
        let whole = WHOLE.lock().unwrap();
        if whole.arrived.contains(key) || whole.read.contains(key) {
            return !whole.arrived.contains(key);
        }
    }
    if is_sandboxes(key) {
        return sandboxes::kept(Some(key)).is_ok_and(|kept| kept.is_empty());
    }
    let recorded = history::recorded(&vendetta_protocol::logged_key(&key.0, &key.1));
    recorded.iter().all(|entry| entry.session_file.is_empty())
}

/// The conversation's transcript was just put here by another computer: what the log read of it
/// before is not all.
pub fn arrived(harness: &str, session: &str) {
    let key: Key = (harness.into(), session.into());
    WHOLE.lock().unwrap().arrived.insert(key);
    said(harness, session);
}

/// A transcript being read again, by a reader that knows more forms than the one before. Only its
/// end is saved, with the rows in their order: cut short, it starts over.
struct Again {
    path: PathBuf,
    to: ReadTo,
    /// Its records so far.
    order: Vec<Source>,
}

struct Keeper {
    /// The worker just started: until then nothing is listed, compared or deleted.
    early: Option<Instant>,
    /// Deletions may be noted that were not carried out yet.
    deletions: bool,
    /// Its copier reads it too, a batch at a time, and the [`inbox`] writes to it.
    log: Arc<Mutex<Log>>,
    /// The newest change that was told of.
    told: Option<Position>,
    chats: HashMap<Key, Chat>,
    targets: BTreeMap<Key, Target>,
    /// Transcripts as they were when last read to their end.
    read: Ends,
    queue: VecDeque<Key>,
    /// When those read on are to be compared, and when each last was.
    checks: BTreeMap<Key, Instant>,
    checked: HashMap<Key, Instant>,
    /// Where the history last had a record cut short, which the log has as it was.
    cut: HashMap<Key, check::Lost>,
    /// Those whose transcript could not be read: when it is tried again, and the pause before.
    unread: HashMap<Key, (Instant, Duration)>,
    /// How many records without their words were told of.
    wordless: HashMap<Key, i64>,
    /// Those being read again from their start.
    again: HashMap<Key, Again>,
    /// Earlier copies of sandboxes' transcripts, read as far as they can be.
    past: HashSet<PathBuf>,
    /// Harnesses with no log yet.
    without: HashSet<String>,
    /// Messages given and not read yet, and how a harness's bridge is asked for them.
    given: BTreeMap<Key, given::Messages>,
    asks: fn(&Agent, &str) -> Option<Told>,
    /// Those being read whose bridge did not answer: not asked again until they are read to the end.
    silent: HashSet<Key>,
    /// Until every transcript was read to its end once; whether one could not be, and how much was.
    reading: bool,
    failed: bool,
    bytes: u64,
    started: Instant,
    next_look: Instant,
    /// Nothing was left to do.
    idle: bool,
    /// Conversations something was said in that no list has yet, and how many lacked each.
    unlisted: HashMap<Key, u32>,
    next_list: Instant,
    next_list_all: Instant,
    next_whole: Instant,
    next_constant: Instant,
}

impl Keeper {
    fn new(log: Log) -> Result<Self, Error> {
        let now = Instant::now();
        let chats = log.chats()?;
        // A group has no transcript to read or compare.
        let agents = chats.into_iter().filter(|chat| chat.harness != GROUP);
        let named = agents.filter_map(|chat| {
            let conversation = chat.conversation.clone()?;
            Some(((chat.harness.clone(), conversation), chat))
        });
        let log = Arc::new(Mutex::new(log));
        WHOLE.lock().unwrap().read.clear();
        copier::opened(&log);
        let mut keeper = Self {
            early: None,
            deletions: true,
            chats: named.collect(),
            log,
            told: None,
            targets: BTreeMap::new(),
            read: Ends::default(),
            queue: VecDeque::new(),
            checks: BTreeMap::new(),
            checked: HashMap::new(),
            cut: HashMap::new(),
            unread: HashMap::new(),
            wordless: HashMap::new(),
            again: HashMap::new(),
            past: HashSet::new(),
            without: HashSet::new(),
            given: BTreeMap::new(),
            asks: |agent, start| interactive::told(agent, start).ok(),
            silent: HashSet::new(),
            reading: true,
            failed: false,
            bytes: 0,
            started: now,
            next_look: now,
            idle: false,
            unlisted: HashMap::new(),
            next_list: now,
            next_list_all: now,
            next_whole: now + CHECK_WHOLE,
            next_constant: constant::first(now),
        };
        let chats = keeper.chats.iter();
        listed::opened(chats.map(|(key, chat)| (key.clone(), chat.id.clone())));
        keeper.find_given()?;
        Ok(keeper)
    }

    fn log(&self) -> MutexGuard<'_, Log> {
        copier::lock(&self.log)
    }

    /// Does the next piece of work, and says how long to rest after it. An error is the log's own.
    fn step(&mut self) -> Result<Duration, Error> {
        let rest = self.work()?;
        let newest = self.log().position()?;
        let told = self.told.replace(newest);
        if self.told.as_ref().map(|at| at.rev) != told.as_ref().map(|at| at.rev) {
            self.tell_groups(told.as_ref())?;
            copier::changed(!self.reading || self.early.is_some());
            publish(&vendetta_protocol::Event::ChatLog {
                worker: vendetta_base::enrollment::worker_id().unwrap_or_default(),
            });
        }
        Ok(rest)
    }

    /// Says which conversations have new rows, while a group waits for any.
    fn tell_groups(&self, since: Option<&Position>) -> Result<(), Error> {
        let Some(groups) = super::group_keeper::kept().filter(|groups| groups.waits()) else {
            return Ok(());
        };
        let log = self.log();
        let mut grew = Vec::new();
        for chat in log.changed_after(since)? {
            let chat = log.chat(&chat)?;
            if let Some(session) = chat.conversation {
                grew.push(logged_key(&chat.harness, &session));
            }
        }
        drop(log);
        groups.grew(super::group_keeper::LINE, &grew);
        Ok(())
    }

    fn work(&mut self) -> Result<Duration, Error> {
        let now = Instant::now();
        self.idle = false;
        self.deletions |= std::mem::take(&mut noted().given);
        if self.early.is_none() {
            self.delete_noted()?;
        }
        self.take_given()?;
        if self.early.is_none() {
            self.take_listed(now)?;
        }
        self.look_at_said(now)?;
        if self.early.is_some() {
            // What was said alone.
        } else if now >= self.next_list {
            self.list(now)?;
        } else if now >= self.next_look {
            self.next_look = now + vendetta_protocol::timer("MESSAGE_LOG_LOOK", LOOK);
            self.look(|_, target| target.live);
            self.follow_given()?;
        }
        // Too little room: the transcripts wait, and deletions keep theirs.
        let next = self.queue.front().cloned();
        if let Some(key) = next
            && self.log().has_room()?
        {
            let harness = harness_link::link(&key.0);
            let more = match &harness {
                Ok(harness) => self.read_first(harness.get(), &key)?,
                // Its plugin is not running: the next look asks again.
                Err(_) => {
                    self.failed = true;
                    false
                }
            };
            if !more {
                self.leave_first();
            }
        } else if let Some(first) = self.early {
            self.idle = true;
            return Ok(first.saturating_duration_since(now));
        } else if let Some(key) = self.due_check(now) {
            match harness_link::link(&key.0) {
                Ok(harness) => self.check(harness.get(), &key)?,
                // Its plugin is not running.
                Err(_) => self.check_later(&key),
            }
        } else if self.reading && self.queue.is_empty() {
            self.read_in()?;
        } else if now >= self.next_constant {
            self.next_constant = constant::look(self, now);
        } else if now >= self.next_whole {
            self.next_whole = now + CHECK_WHOLE;
            self.log().check()?;
        } else {
            self.idle = true;
            return Ok(self.next_look.min(self.next_list).duration_since(now));
        }
        Ok(vendetta_protocol::scaled(
            (now.elapsed() * REST).min(LONGEST_REST),
        ))
    }

    /// The first of the queue is read as far as it goes for now.
    fn leave_first(&mut self) {
        if let Some(key) = self.queue.pop_front() {
            self.silent.remove(&key);
        }
    }

    /// Every transcript was read to its end once since the start.
    fn read_in(&mut self) -> Result<(), Error> {
        self.reading = false;
        if !self.failed {
            self.log().drop_found_files()?;
        }
        if self.bytes > 0 {
            eprintln!(
                "Message log: {} chats, {} MB read in {} s",
                self.chats.len(),
                self.bytes / 1_000_000,
                self.started.elapsed().as_secs()
            );
        }
        Ok(())
    }

    /// Lists the conversations the history holds: a deleted one is in none.
    fn list(&mut self, now: Instant) -> Result<(), Error> {
        self.next_list = now + vendetta_protocol::timer("MESSAGE_LOG_LIST", LIST);
        self.next_look = now + vendetta_protocol::timer("MESSAGE_LOG_LOOK", LOOK);
        watch_disk();
        let all = now >= self.next_list_all;
        let mut before = BTreeMap::new();
        let unread = history::unread();
        let entries = history::conversations(all);
        let whole = all && history::unread() == unread;
        if whole {
            self.next_list_all = now + LIST_ALL;
            self.unlisted.clear();
            before = std::mem::take(&mut self.targets);
        } else if all {
            self.failed = true;
        }
        // Newest first: one its process left by `/clear` or `/resume` comes after what it runs.
        let mut run = HashSet::new();
        let mut ended = HashSet::new();
        for entry in entries {
            let runs = run.insert(entry.agent_key());
            if entry.elsewhere() || self.without.contains(&entry.provider) {
                continue;
            }
            let key = (entry.provider.clone(), entry.session_id.clone());
            let known = before.get(&key).or_else(|| self.targets.get(&key));
            let live = runs && !entry.process_exited();
            if !live && known.is_some_and(|known| known.live) {
                ended.insert(key.clone());
            }
            let known = known.and_then(|target: &Target| target.path.clone());
            // Where it was found, once the one named is gone.
            let named = Some(PathBuf::from(&entry.session_file))
                .filter(|path| path.is_file() || known.is_none())
                .filter(|path| !path.as_os_str().is_empty());
            let path = named.or(known);
            self.targets.insert(key, Target::of(entry, path, live));
        }
        for kept in sandboxes::kept(None)? {
            let known = before
                .get(&kept.key)
                .or_else(|| self.targets.get(&kept.key));
            if !kept.live && known.is_some_and(|known| known.live) {
                ended.insert(kept.key.clone());
            }
            self.aim(kept)?;
        }
        // One missing from a listing that left some out may have been resumed.
        if whole {
            self.delete_missed()?;
        }
        // A title may come after the last line, and a transcript that stays the same is not read.
        let known: Vec<Key> = self.chats.keys().cloned().collect();
        known.iter().try_for_each(|key| self.describe(key))?;
        self.look(|_, _| true);
        // Beside a transcript other files grow, as its subagents' do; and what one wrote last
        // before it ended waited for this listing.
        let changed = (self.targets.iter())
            .filter(|(key, target)| whole || target.live || ended.contains(*key));
        files::look(changed.filter_map(|(key, target)| self.files_of(key, target)));
        Ok(())
    }

    /// Takes the names of agents the worker listed since; one not known here is listed at once.
    fn take_listed(&mut self, now: Instant) -> Result<(), Error> {
        for key in listed::take_changed() {
            if self.targets.contains_key(&key) {
                self.describe(&key)?;
            } else if !self.without.contains(&key.0) {
                self.next_list = now;
            }
        }
        Ok(())
    }

    /// Has the log's chat of a conversation, if any, say its project and title as they are now.
    fn describe(&mut self, key: &Key) -> Result<(), Error> {
        if self.chats.contains_key(key)
            && let Some(target) = self.targets.get(key).cloned()
        {
            self.chat(key, &target, None)?;
        }
        Ok(())
    }

    /// Looks at the conversations something was said in. One just begun is in no list yet: they are
    /// listed anew soon, a few times.
    fn look_at_said(&mut self, now: Instant) -> Result<(), Error> {
        let said = std::mem::take(&mut noted().said);
        if said.is_empty() {
            return Ok(());
        }
        for key in &said {
            if is_sandboxes(key) {
                for kept in sandboxes::kept(Some(key))? {
                    self.aim(kept)?;
                }
                continue;
            }
            self.find_arrived(key);
            // One the worker lists, the history will have soon.
            let listed = !self.targets.contains_key(key) && listed::named(key).is_some();
            if self.early.is_some() || listed {
                self.find(key);
            }
            if self.early.is_some() {
                continue;
            }
            let target = self.targets.get(key);
            // One just begun had no transcript when it was looked for.
            if target.is_some_and(|target| target.path.is_none()) {
                self.read.remove(key);
            }
            if target.is_some() || self.without.contains(&key.0) {
                self.unlisted.remove(key);
                continue;
            }
            let times = self.unlisted.entry(key.clone()).or_default();
            if *times < UNLISTED {
                *times += 1;
                let soon = now + vendetta_protocol::timer("MESSAGE_LOG_UNLISTED", LOOK);
                self.next_list = self.next_list.min(soon);
            }
        }
        self.look(|key, _| said.contains(key));
        Ok(())
    }

    /// Finds the transcript of one that came from another computer, which may not be where it was
    /// before it went there, and has it read.
    fn find_arrived(&mut self, key: &Key) {
        if !WHOLE.lock().unwrap().arrived.contains(key) {
            return;
        }
        self.targets.remove(key);
        self.again.remove(key);
        self.unread.remove(key);
        self.find(key);
        let mut whole = WHOLE.lock().unwrap();
        whole.read.remove(key);
        whole.arrived.remove(key);
    }

    /// Finds one conversation before any is listed. One the history does not have yet is looked for
    /// by its harness.
    fn find(&mut self, key: &Key) {
        let known = self.targets.get(key);
        if known.is_some_and(|known| known.path.is_some()) || self.without.contains(&key.0) {
            return;
        }
        // Its worker may list it still, and one that runs is copied though it was deleted.
        if history::conversation_deleted(&key.0, &key.1).unwrap_or(false) {
            return;
        }
        let conversation = vendetta_protocol::logged_key(&key.0, &key.1);
        let target = match history::recorded(&conversation).into_iter().next() {
            Some(entry) if entry.elsewhere() => return,
            Some(entry) => {
                let path = Some(PathBuf::from(&entry.session_file)).filter(|path| path.is_file());
                let live = !entry.process_exited();
                Target::of(entry, path, live)
            }
            None => known.cloned().unwrap_or_else(|| {
                let now = chrono::Utc::now().timestamp_millis();
                Target::unlisted(now, listed::named(key).is_some())
            }),
        };
        self.targets.insert(key.clone(), target);
        self.read.remove(key);
    }

    /// Has a sandbox's chat say below its last row that the rest is not saved, once all that was is
    /// read; and no more, should it have gone on.
    fn note_limit(&self, kept: &sandboxes::Kept) -> Result<(), Error> {
        let (Some(limit), Some(chat)) = (kept.limit, self.chats.get(&kept.key)) else {
            return Ok(());
        };
        let (path, _) = kept.files.last().expect("it has one");
        let source = Source {
            id: "vendetta:limit".into(),
            part: 0,
        };
        let mut log = self.log();
        let known = log.find(&chat.id, &source)?;
        // Two copies may have one stamp: it is the last one's only while that is the one read.
        let aimed = self.targets.get(&kept.key);
        let is_read = aimed.is_some_and(|target| target.path.as_ref() == Some(path))
            && self.read.get(&kept.key) == Some(&stamp(path).unwrap_or_default());
        let what = match limit {
            sandboxes::Limit::Reached if is_read => "saved_up_to",
            sandboxes::Limit::Past if known.is_some() => "saved_on",
            _ => return Ok(()),
        };
        let at_ms = match known {
            Some(known) => known.at_ms,
            None => (log.last_until(&chat.id, i64::MAX)?).map_or(kept.updated_ms, |row| row.at_ms),
        };
        let content = Content {
            sender: None,
            at_ms,
            about: None,
            text: String::new(),
            data: Some(serde_json::json!({"what": what}).to_string()),
            files: Vec::new(),
        };
        let entry = Entry {
            source,
            kind: Kind::Notice,
            request: None,
            content,
        };
        log.append(&chat.id, &[entry], None)?;
        Ok(())
    }

    /// Has a sandbox's chat read from its first copy that was not read to its end.
    fn aim(&mut self, kept: sandboxes::Kept) -> Result<(), Error> {
        if self.without.contains(&kept.key.0) {
            return Ok(());
        }
        self.note_limit(&kept)?;
        let mut path = None;
        let last = kept.files.len() - 1;
        for (at, (file, len)) in kept.files.into_iter().enumerate() {
            let read = || match self.chats.get(&kept.key) {
                Some(chat) => {
                    let read = self.log().read_to(&chat.id, &file.to_string_lossy())?;
                    Ok::<_, Error>(read.offset.cast_unsigned() >= len)
                }
                None => Ok(false),
            };
            if at == last || !self.past.contains(&file) && !read()? {
                path = Some((at, file));
                break;
            }
        }
        let (at, path) = path.expect("the last is one");
        let known = self.targets.get(&kept.key);
        if known.is_some_and(|known| known.path.as_ref() != Some(&path)) {
            self.read.remove(&kept.key);
        }
        let target = Target {
            path: Some(path),
            project: kept.project,
            title: kept.title,
            updated_ms: kept.updated_ms,
            live: kept.live,
            process: None,
            created_ms: Some(kept.created_ms.unwrap_or(kept.updated_ms)),
            later: at > 0,
        };
        self.targets.insert(kept.key, target);
        Ok(())
    }

    /// A copy of a sandbox's transcript was read as far as it goes, `len` bytes long: the one
    /// begun after it is next.
    fn read_copy(&mut self, key: &Key, path: &Path, len: u64) -> Result<(), Error> {
        let Some(kept) = sandboxes::kept(Some(key))?.pop() else {
            return Ok(());
        };
        let (_, earlier) = kept.files.split_last().expect("it has one");
        if earlier.contains(&(path.to_owned(), len)) {
            self.past.insert(path.to_owned());
        }
        self.note_limit(&kept)?;
        if !earlier.is_empty() {
            self.aim(kept)?;
            if self
                .targets
                .get(key)
                .and_then(|target| target.path.as_deref())
                != Some(path)
            {
                said(&key.0, &key.1);
            }
        }
        Ok(())
    }

    fn files_of(&self, key: &Key, target: &Target) -> Option<(Key, files::Look)> {
        let look = files::Look {
            chat: self.chats.get(key)?.id.clone(),
            transcript: target.path.clone(),
            live: target.live,
            updated_ms: target.updated_ms,
        };
        Some((key.clone(), look))
    }

    /// Queues those of the conversations `which` takes whose transcript changed, running ones
    /// first, then the newest.
    fn look(&mut self, which: impl Fn(&Key, &Target) -> bool) {
        for (key, target) in &self.targets {
            if !which(key, target) || self.queue.contains(key) {
                continue;
            }
            let again = self.unread.get(key).map(|(at, _)| *at);
            if again.is_some_and(|at| Instant::now() < at) {
                continue;
            }
            let now = target.path.as_deref().and_then(stamp);
            // Without a transcript it is looked for once.
            if self.read.get(key) != Some(&now.unwrap_or_default()) {
                self.queue.push_back(key.clone());
            }
        }
        let targets = &self.targets;
        self.queue.make_contiguous().sort_by_key(|key| {
            let target = targets.get(key);
            std::cmp::Reverse(target.map(|target| (target.live, target.updated_ms)))
        });
    }

    /// As [`read_on`](Self::read_on), but a chat whose part the log does not take is left alone for
    /// a while: the others go on.
    fn read_first(&mut self, harness: &dyn Harness, key: &Key) -> Result<bool, Error> {
        match self.read_on(harness, key) {
            Err(error) if error.is_of_a_chat() => {
                self.failed = true;
                self.again.remove(key);
                self.not_read(key, &format!("could not be written ({error})"));
                Ok(false)
            }
            read => read,
        }
    }

    /// Reads the next part of a transcript into the log; whether there is more.
    fn read_on(&mut self, harness: &dyn Harness, key: &Key) -> Result<bool, Error> {
        let Some(target) = self.targets.get(key).cloned() else {
            return Ok(false);
        };
        let named = target.path.as_deref();
        let there = named.and_then(|path| Some((path, stamp(path)?)));
        let before = there.map(|(_, stamp)| stamp);
        let sandboxes = is_sandboxes(key);
        // Its copy went, with the chat.
        if sandboxes && there.is_none() {
            return Ok(false);
        }
        let known = self.chats.get(key);
        // A sandbox's is copied again only once it ran again.
        if known.is_none()
            && !sandboxes
            && !target.live
            && self.log().was_deleted(&key.0, &key.1)?
        {
            // Its transcript is still there. Only one its owner resumed is kept again.
            match used::ran_again(key) {
                Ok(true) => {}
                Ok(false) => {
                    self.read_to_end(key, before);
                    return Ok(false);
                }
                Err(error) => {
                    eprintln!(
                        "Message log: whether a deleted chat ran again is not known: {error:#}"
                    );
                    self.failed = true;
                    return Ok(false);
                }
            }
        }
        let mut again = self.again.remove(key);
        again.take_if(|again| there.is_none_or(|(path, _)| path != again.path));
        let last = match (known, there) {
            _ if let Some(again) = &again => again.to,
            (Some(chat), Some((path, _))) => {
                self.log().read_to(&chat.id, &path.to_string_lossy())?
            }
            _ => ReadTo::default(),
        };
        let offset = last.offset.cast_unsigned();
        let read = LogRead {
            session: session(key, there.map(|(path, _)| path)),
            offset,
            mark: last.mark.cast_unsigned(),
        };
        let read = harness.log_part(&read).map(|part| {
            // A harness may look for one that is gone among its own transcripts, by its id.
            part.filter(|part| !sandboxes || there.is_some_and(|(path, _)| part.path == path))
        });
        let mut part = match read {
            Ok(Some(part)) => part,
            Ok(None) => {
                self.read_to_end(key, before);
                WHOLE.lock().unwrap().read.insert(key.clone());
                if sandboxes && let Some((path, (len, _))) = there {
                    self.read_copy(key, path, len)?;
                    return Ok(false);
                }
                // It named a transcript once, and that is gone.
                if target.path.is_some() && !target.live && !self.chats.contains_key(key) {
                    self.note_gone(key, &target)?;
                }
                return Ok(false);
            }
            Err(error) => {
                // Its words may quote the transcript, so they are not printed.
                if error.to_string().starts_with("unsupported") {
                    self.without.insert(key.0.clone());
                    self.targets.retain(|(harness, _), _| *harness != key.0);
                    return Ok(false);
                }
                self.failed = true;
                if !vendetta_harness::rpc::unavailable(&error) {
                    if sandboxes {
                        // Not again until it changes.
                        self.read_to_end(key, before);
                        if let Some((path, (len, _))) = there {
                            self.read_copy(key, path, len)?;
                        }
                    } else {
                        self.not_read(key, "could not be read");
                    }
                }
                return Ok(false);
            }
        };
        let Some(tied) = self.tied(key, &part)? else {
            // The next look reads it again.
            if let Some(again) = again {
                self.again.insert(key.clone(), again);
            }
            return Ok(false);
        };
        // From its start, whyever: what the log lacks has its place among what it has.
        // What a sandbox wrote anew comes after it.
        let restarted = part.from == 0 && !target.later && self.chats.contains_key(key);
        let chat = self.chat(key, &target, Some(&part.path))?;
        if !self.wordless.contains_key(key) {
            // What it lacked before this start was said then.
            let wordless = check::wordless(&self.log(), &chat)?;
            self.wordless.insert(key.clone(), wordless);
        }
        let (more, to) = (part.more, part.to);
        let new = to > part.from;
        self.bytes += to - part.from;
        // Under the name it is asked by, whatever links its harness resolved.
        let path = there.map_or_else(|| part.path.clone(), |(path, _)| path.to_owned());
        let read_to = ReadTo {
            offset: to.cast_signed(),
            mark: part.mark.cast_signed(),
        };
        let records = std::mem::take(&mut part.records);
        let answered = records
            .iter()
            .any(|record| matches!(record.said, LogSaid::Reply { interim: false, .. }));
        let conversation = vendetta_protocol::logged_key(&key.0, &key.1);
        let told = part::Told {
            tied: &tied,
            dialog_ends: match records.is_empty() {
                true => Vec::new(),
                false => self.dialog_ends(key),
            },
            senders: &|text, at_ms| crate::agents::prompts::senders_of(&conversation, text, at_ms),
            once: sandboxes || rewrites(key),
            many: sandboxes,
        };
        if restarted || again.is_some() {
            let mut order = again.map(|again| again.order).unwrap_or_default();
            if part.from == 0 {
                order.clear();
            }
            order.extend(records.iter().map(|record| Source {
                id: record.source.clone(),
                part: record.part.into(),
            }));
            self.keep(&chat, records, &told, None)?;
            if more {
                let again = Again {
                    path: path.clone(),
                    to: read_to,
                    order,
                };
                self.again.insert(key.clone(), again);
            } else {
                let read_to = (&*path.to_string_lossy(), read_to);
                self.log().put_in_order(&chat, &order, read_to)?;
            }
        } else {
            let read_to = (&*path.to_string_lossy(), read_to);
            self.keep(&chat, records, &told, Some(read_to))?;
        }
        self.unread.remove(key);
        self.given_read(key, &tied);
        if there.is_none()
            && let Some(target) = self.targets.get_mut(key)
        {
            target.path = Some(path);
        }
        if !more {
            WHOLE.lock().unwrap().read.insert(key.clone());
            // What was written since it was looked at is a change still to be read; the start of
            // a line is not.
            match before.filter(|(len, _)| *len == to || to == offset) {
                Some(before) => self.read_to_end(key, Some(before)),
                None => {
                    self.read.remove(key);
                }
            }
        }
        if !more
            && sandboxes
            && let Some((path, (len, _))) = there
        {
            self.read_copy(key, path, len)?;
        }
        if new && !sandboxes {
            let last = self.checked.get(key);
            let due = last.map_or_else(Instant::now, |last| *last + CHECK);
            self.checks.entry(key.clone()).or_insert(due);
        }
        // Its last answer goes to the copy at once: with it the conversation can go on elsewhere. What
        // a running one writes besides goes with the next listing, so that it is not sent line by line.
        if !more
            && let Some(target) = self.targets.get(key)
            && (answered || !target.live)
        {
            files::look(self.files_of(key, target));
        }
        Ok(more)
    }

    /// A transcript could not be read, or not written to the log: it is tried again, ever later, and
    /// compared meanwhile.
    fn not_read(&mut self, key: &Key, what: &str) {
        let last = self.unread.get(key).map(|(_, last)| *last);
        let pause = last.map_or(READ_AGAIN, |last| (last * 2).min(READ_LONGEST));
        let now = Instant::now();
        self.unread.insert(key.clone(), (now + pause, pause));
        self.read.remove(key);
        self.checks.entry(key.clone()).or_insert(now + CHECK);
        if last.is_none() {
            let chat = self.chats.get(key).map(|chat| chat.id.clone());
            let chat = chat.unwrap_or_else(|| constant::hash(key));
            eprintln!("Message log: chat {chat} {what}; it is tried again");
        }
    }

    /// Writes a part's records; a sandbox's, which may be any number, a few at a time, and the log
    /// is free for others between them.
    fn keep(
        &self,
        chat: &str,
        records: Vec<LogRecord>,
        told: &part::Told,
        read_to: Option<(&str, ReadTo)>,
    ) -> Result<(), Error> {
        let mut records = records.into_iter();
        while told.many && records.len() > AT_ONCE {
            let some = records.by_ref().take(AT_ONCE).collect();
            part::keep(&mut self.log(), chat, some, told, None)?;
            std::thread::sleep(BETWEEN);
        }
        part::keep(&mut self.log(), chat, records.collect(), told, read_to)
    }

    fn read_to_end(&mut self, key: &Key, stamp: Option<Stamp>) {
        self.unread.remove(key);
        let target = self.targets.get(key);
        let path = target.and_then(|target| target.path.clone());
        self.read
            .insert(key.clone(), path, stamp.unwrap_or_default());
    }

    /// The conversation's chat in the log, made when it has none.
    fn chat(&mut self, key: &Key, target: &Target, path: Option<&Path>) -> Result<String, Error> {
        // One made for a message to it while this thread did something else.
        if !self.chats.contains_key(key) {
            let made = self.log().chat_of(&key.0, &key.1)?;
            if let Some(chat) = made {
                listed::kept(key, Some(&chat.id));
                self.chats.insert(key.clone(), chat);
            }
        }
        let known = self.chats.get(key);
        let mut chat = match known {
            Some(chat) => chat.clone(),
            None => {
                let created = (target.created_ms)
                    .or_else(|| super::created::transcript_created(&path?.to_string_lossy()));
                inbox::chat_for(key, created.unwrap_or(target.updated_ms))?
            }
        };
        let listed = listed::named(key).unwrap_or_default();
        for (field, listed, recorded) in [
            (&mut chat.project, listed.project, &target.project),
            (&mut chat.title, listed.title, &target.title),
        ] {
            let now = Some(listed).filter(|name| !name.is_empty());
            let now = now.unwrap_or_else(|| recorded.clone());
            if !now.is_empty() {
                *field = Some(now);
            }
        }
        if known != Some(&chat) {
            copier::lock(&self.log).put_chat(&chat)?;
            self.chats.insert(key.clone(), chat.clone());
            listed::kept(key, Some(&chat.id));
        }
        Ok(chat.id)
    }

    /// A chat whose history is gone says so, rather than nothing.
    fn note_gone(&mut self, key: &Key, target: &Target) -> Result<(), Error> {
        let chat = self.chat(key, target, None)?;
        let notice = Entry {
            source: Source {
                id: format!("vendetta:{HISTORY_GONE}"),
                part: 0,
            },
            kind: Kind::Notice,
            request: None,
            content: Content {
                at_ms: target.updated_ms,
                data: Some(serde_json::json!({ "what": HISTORY_GONE }).to_string()),
                ..Content::default()
            },
        };
        self.log().append(&chat, &[notice], None)
    }

    /// Deletes the rows of the conversations deleted since.
    fn delete_noted(&mut self) -> Result<(), Error> {
        if self.deletions {
            self.delete_notes()?;
            self.deletions = false;
        }
        Ok(())
    }

    fn delete_notes(&mut self) -> Result<(), Error> {
        let notes = match fs::read_dir(notes()) {
            Ok(notes) => notes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let notes: Vec<_> = notes.collect::<Result<_, _>>()?;
        // What was given before its chat was deleted goes with it.
        self.take_given()?;
        for note in notes {
            // Not one still being written.
            if note.file_name().to_string_lossy().contains('.') {
                continue;
            }
            let path = note.path();
            let conversation = fs::read_to_string(&path)?;
            if let Some((harness, session)) = logged_identity(&conversation) {
                let key = (harness.to_owned(), session.to_owned());
                self.delete(&key)?;
                // The note stays until that is gone too.
                if own::delete(&key).is_err() {
                    continue;
                }
            }
            fs::remove_file(&path)?;
        }
        Ok(())
    }

    /// Deletes those the history says were deleted, whose note a crash prevented.
    fn delete_missed(&mut self) -> Result<(), Error> {
        // Of a transcript that was not read yet the log has no chat.
        let own = own::kept();
        let missed: BTreeSet<Key> = (self.chats.keys())
            .chain(&own)
            .filter(|key| !self.targets.contains_key(key) && !is_sandboxes(key))
            .filter(|key| {
                history::conversation_deleted(&key.0, &key.1).unwrap_or(false)
                    // Of a terminal opened and closed while no worker ran: no chat, and none recorded.
                    || (own.contains(key)
                        && !self.chats.contains_key(key)
                        && !self.without.contains(&key.0)
                        && own::is_old(key))
            })
            .cloned()
            .collect();
        for key in &missed {
            self.delete(key)?;
            // Tried again at the next listing.
            let _ = own::delete(key);
        }
        Ok(())
    }

    fn delete(&mut self, key: &Key) -> Result<(), Error> {
        self.targets.remove(key);
        self.queue.retain(|queued| queued != key);
        self.checks.remove(key);
        self.checked.remove(key);
        self.cut.remove(key);
        self.read.remove(key);
        self.unread.remove(key);
        files::forget(key);
        self.wordless.remove(key);
        self.again.remove(key);
        WHOLE.lock().unwrap().read.remove(key);
        self.given.remove(key);
        let chat = self.log().chat_of(&key.0, &key.1)?;
        let unsettled = self.log().unsettled()?;
        for waits in unsettled {
            if chat.as_ref().is_some_and(|chat| chat.id == waits.chat)
                && let Some(kept) = inbox::kept_in(waits.data.as_deref())
            {
                attached::follow(State::Cancelled, &kept.files);
            }
        }
        // Also one the log has no chat of: a copy of an earlier log may.
        self.log().delete_conversation(&key.0, &key.1)?;
        if let Some(chat) = self.chats.remove(key) {
            constant::found(|found| found.forget(&chat.id));
        }
        listed::kept(key, None);
        Ok(())
    }

    fn due_check(&self, now: Instant) -> Option<Key> {
        let due = self.checks.iter().find(|(_, due)| **due <= now)?;
        Some(due.0.clone())
    }

    /// Compares a conversation with what the apps get, and tells a difference.
    fn check(&mut self, harness: &dyn Harness, key: &Key) -> Result<(), Error> {
        self.checks.remove(key);
        let (Some(chat), Some(target)) = (self.chats.get(key), self.targets.get(key)) else {
            return Ok(());
        };
        let Some(path) = &target.path else {
            return Ok(());
        };
        let wordless = check::wordless(&self.log(), &chat.id)?;
        if self.wordless.insert(key.clone(), wordless) != Some(wordless) {
            eprintln!(
                "Message log: chat {} lacks the words of {wordless} records",
                chat.id
            );
        }
        let looked = |kind, wrong| {
            constant::found(|found| found.looked(kind, &chat.id, wrong, Instant::now()));
        };
        looked(findings::Kind::Words, wordless > 0);
        // Only while both have read the same: the log less than it, where it could not be read.
        let Some(now) = stamp(path) else {
            // Its harness removed it: the log alone has it now.
            constant::found(|found| found.let_go(findings::Kind::History, &chat.id));
            return Ok(());
        };
        let fails = self.unread.contains_key(key);
        if !fails && self.read.get(key) != Some(&now) {
            self.check_later(key);
            return Ok(());
        }
        let session = session(key, Some(path));
        let apps = harness.history(&check::whole(session.clone()));
        if stamp(path) != Some(now) {
            self.check_later(key);
            return Ok(());
        }
        let missed = || constant::found(|found| found.missed(findings::Kind::History, &chat.id));
        let Ok(Some(apps)) = apps else {
            missed();
            return Ok(());
        };
        self.checked.insert(key.clone(), Instant::now());
        let mut difference = check::compare(&self.log(), &chat.id, &apps)?;
        // Its history has old records as they were cut since. The log lacks none of them.
        if let Some(entry) = difference.as_ref().map(check::Difference::lost)
            && rewrites(key)
        {
            let lacks = match self.cut.get(key) == Some(&entry) {
                true => Some(false),
                false => self.lacks(harness, &session, &chat.id)?,
            };
            match lacks {
                None => {
                    missed();
                    return Ok(());
                }
                Some(true) => {}
                Some(false) => {
                    self.cut.insert(key.clone(), entry);
                    difference = None;
                }
            }
        }
        if let Some(before) = constant::found(|found| found.lost(&chat.id)) {
            let same = (difference.as_ref()).is_some_and(|difference| difference.lost() == before);
            let stays = match same {
                true => Some(true),
                false => {
                    let ask = |read: &HistoryRead| harness.history(read).ok().flatten();
                    before.stays(&self.log, &chat.id, &session, ask)?
                }
            };
            match stays {
                None => {
                    missed();
                    return Ok(());
                }
                Some(true) => {
                    looked(findings::Kind::History, true);
                    return Ok(());
                }
                // Another one is another finding.
                Some(false) => looked(findings::Kind::History, false),
            }
        }
        looked(findings::Kind::History, difference.is_some());
        if let Some(difference) = difference {
            eprintln!("Message log: chat {} differs: {difference}", chat.id);
            constant::found(|found| found.loses(&chat.id, difference.lost()));
        }
        Ok(())
    }

    /// Whether the log lacks a record that its transcript has; none when that can't be read.
    fn lacks(
        &self,
        harness: &dyn Harness,
        session: &SessionRef,
        chat: &str,
    ) -> Result<Option<bool>, Error> {
        let (mut offset, mut mark) = (0, 0);
        loop {
            let read = LogRead {
                session: session.clone(),
                offset,
                mark,
            };
            let Ok(Some(part)) = harness.log_part(&read) else {
                return Ok(None);
            };
            // Written anew meanwhile.
            if part.from != offset {
                return Ok(None);
            }
            let log = self.log();
            for record in part.records {
                let source = Source {
                    id: record.source,
                    part: record.part.into(),
                };
                if !matches!(record.said, LogSaid::Result { .. })
                    && log.find(chat, &source)?.is_none()
                {
                    return Ok(Some(true));
                }
            }
            if !part.more {
                return Ok(Some(false));
            }
            (offset, mark) = (part.to, part.mark);
        }
    }

    /// A comparison that could not be made now has its turn again.
    fn check_later(&mut self, key: &Key) {
        self.checks.insert(key.clone(), Instant::now() + CHECK);
        if let Some(chat) = self.chats.get(key) {
            constant::found(|found| found.missed(findings::Kind::History, &chat.id));
        }
    }
}

/// Whether the conversation's harness writes its transcripts anew, old records cut short.
fn rewrites(key: &Key) -> bool {
    crate::agents::harness::capabilities(&key.0).rewrites_transcripts
}

fn session_key(agent: &Agent) -> Key {
    (agent.provider.as_str().to_owned(), agent.session_id.clone())
}

/// The files with something in them that its harness has now of a conversation of this computer's
/// own, without those it shares with its project's others. What the copy lacks of them goes next.
pub fn files_now(conversation: &str) -> Result<vendetta_harness::wire::SessionFiles> {
    use anyhow::Context as _;
    let (provider, id) = vendetta_protocol::conversation_identity(conversation)
        .context("It names no conversation")?;
    let key = (provider.to_owned(), id.to_owned());
    let transcript = super::history::session_file_of(provider, id).map(PathBuf::from);
    let of = session(&key, transcript.as_deref());
    let found = super::harness_link::held(provider)?
        .get()
        .session_files(&of)?;
    let mut found = found.context("Its files can't be told")?;
    // Else what it wrote last before it ended waits for the next listing.
    let log = inbox::log()?;
    let chat = copier::lock(&log).chat_of(provider, id)?;
    files::look(chat.map(|chat| {
        let look = files::Look {
            chat: chat.id,
            transcript,
            live: false,
            updated_ms: vendetta_protocol::now_ms_i64(),
        };
        (key, look)
    }));
    found.files.retain(|file| file.size > 0);
    Ok(found)
}

fn session(key: &Key, hint: Option<&Path>) -> SessionRef {
    let inner = sandbox_identity(&key.1).and_then(|(_, inner)| conversation_identity(inner));
    SessionRef {
        session_id: inner.map_or(&*key.1, |(_, session)| session).to_owned(),
        hint: hint.map(Path::to_owned),
    }
}
