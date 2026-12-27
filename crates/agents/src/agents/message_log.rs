//! Keeps the message log (`vendetta-message-log`) of this computer's conversations: reads each
//! transcript on from where it got to, through its harness, and deletes a conversation's rows when
//! it is deleted. Nothing shows the log yet; [`check`] compares it with what the apps get.
//!
//! One thread does all of it, a part of one transcript at a time, resting nine times as long as it
//! worked. How far a transcript was read is saved with its rows, so a restart goes on from there.
//! Transcripts are only ever read. What it prints names chats by the log's own ids, never words.

mod check;
mod given;
pub mod inbox;
mod part;
#[cfg(test)]
mod tests;

use crate::agents::{
    discovery::Agent, harness_link, history, history::Recorded as _, interactive, interactive::Told,
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime},
};
use vendetta_harness::{
    Harness,
    wire::{LogRead, SessionRef},
};
use vendetta_message_log::{Chat, Content, Entry, Error, Kind, Log, ReadTo, Room, Source};
use vendetta_protocol::conversation_identity;

/// After the worker started, whose own start comes first.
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
/// The rest after work, in times as long as it took: at most a tenth of one core.
const REST: u32 = 9;
const LONGEST_REST: Duration = Duration::from_secs(5);
/// What a chat says whose transcript was gone before the log was kept.
const HISTORY_GONE: &str = "history_gone";

pub use given::{Sending, Went};

/// A conversation by its harness and the harness's own id.
type Key = (String, String);

pub(crate) fn directory() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("log")
}

/// Conversations deleted and still in the log, a file each: a deletion outlives a crash, and waits
/// for no open log.
fn notes() -> PathBuf {
    directory().join("deleting")
}

vendetta_instance::instance_local! {
    static NOTED: (Mutex<bool>, Condvar) = (Mutex::new(true), Condvar::new());
}

/// Deletes the rows of deleted conversations, soon.
pub(super) fn forget(gone: &[String]) {
    // No log was ever kept here.
    if !directory().is_dir() {
        return;
    }
    for conversation in gone {
        let name = vendetta_harness::hash_bytes(conversation.as_bytes());
        let note = notes().join(format!("{name:016x}"));
        if let Err(error) = vendetta_safe_fs::write_private(&note, conversation.as_bytes()) {
            eprintln!("Message log: a deletion could not be noted: {error}");
        }
    }
    wake();
}

/// Ends the thread's rest.
fn wake() {
    *NOTED.0.lock().unwrap_or_else(|poison| poison.into_inner()) = true;
    NOTED.1.notify_all();
}

/// Rests, or until a deletion is noted or a message given.
fn rest(time: Duration) {
    let noted = NOTED.0.lock().unwrap_or_else(|poison| poison.into_inner());
    drop(NOTED.1.wait_timeout_while(noted, time, |noted| !*noted));
}

/// Keeps the log on a thread of its own, which has no heartbeat: deleting a big chat takes as long
/// as it takes, and nothing waits for it. Not in a sandbox, whose agents could rewrite it.
pub fn start() -> std::io::Result<()> {
    if vendetta_instance::var_os(vendetta_protocol::SANDBOX_ENV).is_some() {
        return Ok(());
    }
    vendetta_instance::Builder::new()
        .name("message-log".into())
        .spawn(|| {
            // Below the worker's other threads; Linux alone gives a thread its own.
            #[cfg(target_os = "linux")]
            unsafe {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            }
            // Messages are taken at once; only the transcripts wait.
            let first = Instant::now() + vendetta_protocol::timer("MESSAGE_LOG_FIRST", FIRST);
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
                let error = loop {
                    if vendetta_instance::ended() {
                        return;
                    }
                    let wait = first.saturating_duration_since(Instant::now());
                    let done = if wait.is_zero() {
                        keeper.step()
                    } else {
                        keeper.take_given().map(|()| wait)
                    };
                    match done {
                        Ok(time) => rest(time),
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
        _ => AGAIN,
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
}

/// A transcript's length and time.
type Stamp = (u64, Option<SystemTime>);

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    Some((metadata.len(), metadata.modified().ok()))
}

struct Keeper {
    /// The [`inbox`] writes to it too.
    log: Arc<Mutex<Log>>,
    chats: HashMap<Key, Chat>,
    targets: BTreeMap<Key, Target>,
    /// Transcripts as they were when last read to their end.
    read: HashMap<Key, Stamp>,
    queue: VecDeque<Key>,
    /// When those read on are to be compared, and when each last was.
    checks: BTreeMap<Key, Instant>,
    checked: HashMap<Key, Instant>,
    /// Those told to differ, until they agree again.
    differing: HashSet<Key>,
    /// Harnesses with no log yet.
    without: HashSet<String>,
    /// Messages given and not read yet, and how a harness's bridge is asked for them.
    given: BTreeMap<Key, given::Messages>,
    asks: fn(&Agent, &str) -> Option<Told>,
    /// Until every transcript was read to its end once; whether one could not be, and how much was.
    reading: bool,
    failed: bool,
    bytes: u64,
    started: Instant,
    next_look: Instant,
    next_list: Instant,
    next_list_all: Instant,
    next_whole: Instant,
}

impl Keeper {
    fn new(log: Log) -> Result<Self, Error> {
        let now = Instant::now();
        let chats = log.chats()?;
        let named = chats.into_iter().filter_map(|chat| {
            let conversation = chat.conversation.clone()?;
            Some(((chat.harness.clone(), conversation), chat))
        });
        let mut keeper = Self {
            chats: named.collect(),
            log: Arc::new(Mutex::new(log)),
            targets: BTreeMap::new(),
            read: HashMap::new(),
            queue: VecDeque::new(),
            checks: BTreeMap::new(),
            checked: HashMap::new(),
            differing: HashSet::new(),
            without: HashSet::new(),
            given: BTreeMap::new(),
            asks: |agent, start| interactive::told(agent, start).ok(),
            reading: true,
            failed: false,
            bytes: 0,
            started: now,
            next_look: now,
            next_list: now,
            next_list_all: now,
            next_whole: now + CHECK_WHOLE,
        };
        keeper.find_given()?;
        Ok(keeper)
    }

    fn log(&self) -> MutexGuard<'_, Log> {
        inbox::lock(&self.log)
    }

    /// Does the next piece of work, and says how long to rest after it. An error is the log's own.
    fn step(&mut self) -> Result<Duration, Error> {
        let now = Instant::now();
        self.delete_noted()?;
        self.take_given()?;
        if now >= self.next_list {
            self.list(now)?;
        } else if now >= self.next_look {
            self.next_look = now + LOOK;
            self.look(|target| target.live);
            self.follow_given()?;
        }
        // Too little room: the transcripts wait, and deletions keep theirs.
        let next = self.queue.front().cloned();
        if let Some(key) = next
            && self.log().has_room()?
        {
            let harness = harness_link::link(&key.0);
            let more = match &harness {
                Ok(harness) => self.read_on(harness.get(), &key)?,
                // Its plugin is not running: the next look asks again.
                Err(_) => {
                    self.failed = true;
                    false
                }
            };
            if !more {
                self.queue.pop_front();
            }
        } else if let Some(key) = self.due_check(now) {
            match harness_link::link(&key.0) {
                Ok(harness) => self.check(harness.get(), &key)?,
                // Its plugin is not running.
                Err(_) => {
                    self.checks.insert(key, now + CHECK);
                }
            }
        } else if self.reading && self.queue.is_empty() {
            self.read_in()?;
        } else if now >= self.next_whole {
            self.next_whole = now + CHECK_WHOLE;
            self.log().check()?;
        } else {
            return Ok(self.next_look.min(self.next_list).duration_since(now));
        }
        Ok((now.elapsed() * REST).min(LONGEST_REST))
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
        self.next_list = now + LIST;
        self.next_look = now + LOOK;
        let all = now >= self.next_list_all;
        let mut before = BTreeMap::new();
        let unread = history::unread();
        let entries = history::conversations(all);
        let whole = all && history::unread() == unread;
        if whole {
            self.next_list_all = now + LIST_ALL;
            before = std::mem::take(&mut self.targets);
        } else if all {
            self.failed = true;
        }
        for entry in entries {
            if entry.elsewhere() || self.without.contains(&entry.provider) {
                continue;
            }
            let key = (entry.provider.clone(), entry.session_id.clone());
            let known = before.get(&key).or_else(|| self.targets.get(&key));
            let known = known.and_then(|target: &Target| target.path.clone());
            // Where it was found, once the one named is gone.
            let named = Some(PathBuf::from(&entry.session_file))
                .filter(|path| path.is_file() || known.is_none())
                .filter(|path| !path.as_os_str().is_empty());
            let path = named.or(known);
            let target = Target {
                path,
                live: !entry.process_exited(),
                process: Some((entry.pid, entry.process_start)),
                updated_ms: entry.updated_ms,
                project: entry.project,
                title: entry.title,
            };
            self.targets.insert(key, target);
        }
        // One missing from a listing that left some out may have been resumed.
        if whole {
            self.delete_missed()?;
        }
        self.look(|_| true);
        Ok(())
    }

    /// Queues those of the conversations `which` takes whose transcript changed, running ones
    /// first, then the newest.
    fn look(&mut self, which: impl Fn(&Target) -> bool) {
        for (key, target) in &self.targets {
            if !which(target) || self.queue.contains(key) {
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

    /// Reads the next part of a transcript into the log; whether there is more.
    fn read_on(&mut self, harness: &dyn Harness, key: &Key) -> Result<bool, Error> {
        let Some(target) = self.targets.get(key).cloned() else {
            return Ok(false);
        };
        let named = target.path.as_deref();
        let there = named.and_then(|path| Some((path, stamp(path)?)));
        let before = there.map(|(_, stamp)| stamp);
        let known = self.chats.get(key);
        if known.is_none() && !target.live && self.log().was_deleted(&key.0, &key.1)? {
            // Its transcript is still there. Only one its owner resumed is kept again.
            self.read_to_end(key, before);
            return Ok(false);
        }
        let last = match (known, there) {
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
        let part = match harness.log_part(&read) {
            Ok(Some(part)) => part,
            Ok(None) => {
                self.read_to_end(key, before);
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
                    // Not again until it changes.
                    self.read_to_end(key, before);
                }
                return Ok(false);
            }
        };
        let Some(tied) = self.tied(key, &part)? else {
            // The next look reads it again.
            return Ok(false);
        };
        let chat = self.chat(key, &target, Some(&part.path))?;
        let (more, to) = (part.more, part.to);
        let new = to > part.from;
        self.bytes += to - part.from;
        // Under the name it is asked by, whatever links its harness resolved.
        let path = there.map_or_else(|| part.path.clone(), |(path, _)| path.to_owned());
        part::keep(&mut self.log(), &chat, &path, part, &tied)?;
        self.given_read(key, &tied);
        if there.is_none()
            && let Some(target) = self.targets.get_mut(key)
        {
            target.path = Some(path);
        }
        if !more {
            // What was written since it was looked at is a change still to be read; the start of
            // a line is not.
            match before.filter(|(len, _)| *len == to || to == offset) {
                Some(before) => self.read_to_end(key, Some(before)),
                None => {
                    self.read.remove(key);
                }
            }
        }
        if new {
            let last = self.checked.get(key);
            let due = last.map_or_else(Instant::now, |last| *last + CHECK);
            self.checks.entry(key.clone()).or_insert(due);
        }
        Ok(more)
    }

    fn read_to_end(&mut self, key: &Key, stamp: Option<Stamp>) {
        self.read.insert(key.clone(), stamp.unwrap_or_default());
    }

    /// The conversation's chat in the log, made when it has none.
    fn chat(&mut self, key: &Key, target: &Target, path: Option<&Path>) -> Result<String, Error> {
        // One made for a message to it while this thread did something else.
        if !self.chats.contains_key(key) {
            let made = self.log().chat_of(&key.0, &key.1)?;
            self.chats.extend(made.map(|chat| (key.clone(), chat)));
        }
        let known = self.chats.get(key);
        let mut chat = match known {
            Some(chat) => chat.clone(),
            None => {
                let created = path
                    .and_then(|path| super::created::transcript_created(&path.to_string_lossy()));
                inbox::chat_for(key, created.unwrap_or(target.updated_ms))?
            }
        };
        for (field, now) in [
            (&mut chat.project, &target.project),
            (&mut chat.title, &target.title),
        ] {
            if !now.is_empty() {
                *field = Some(now.clone());
            }
        }
        if known != Some(&chat) {
            inbox::lock(&self.log).put_chat(&chat)?;
            self.chats.insert(key.clone(), chat.clone());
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
        let mut noted = NOTED.0.lock().unwrap_or_else(|poison| poison.into_inner());
        if !std::mem::take(&mut *noted) {
            return Ok(());
        }
        drop(noted);
        let done = self.delete_notes();
        if done.is_err() {
            *NOTED.0.lock().unwrap_or_else(|poison| poison.into_inner()) = true;
        }
        done
    }

    fn delete_notes(&mut self) -> Result<(), Error> {
        let notes = match fs::read_dir(notes()) {
            Ok(notes) => notes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        for note in notes {
            let note = note?;
            // Not one still being written.
            if note.file_name().to_string_lossy().contains('.') {
                continue;
            }
            let path = note.path();
            let conversation = fs::read_to_string(&path)?;
            if let Some((harness, session)) = conversation_identity(&conversation) {
                self.delete(&(harness.to_owned(), session.to_owned()))?;
            }
            fs::remove_file(&path)?;
        }
        Ok(())
    }

    /// Deletes those the history says were deleted, whose note a crash prevented.
    fn delete_missed(&mut self) -> Result<(), Error> {
        let missed: Vec<Key> = self
            .chats
            .keys()
            .filter(|key| !self.targets.contains_key(key))
            .filter(|(harness, session)| {
                history::conversation_deleted(harness, session).unwrap_or(false)
            })
            .cloned()
            .collect();
        missed.iter().try_for_each(|key| self.delete(key))
    }

    fn delete(&mut self, key: &Key) -> Result<(), Error> {
        self.targets.remove(key);
        self.queue.retain(|queued| queued != key);
        self.checks.remove(key);
        self.checked.remove(key);
        self.read.remove(key);
        self.differing.remove(key);
        self.given.remove(key);
        if let Some(chat) = self.chats.get(key) {
            self.log().delete_chat(&chat.id)?;
            self.chats.remove(key);
        }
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
        // Only while both have read the same: it is compared after the next change otherwise.
        let same = |keeper: &Self| {
            let now = stamp(path);
            now.is_some() && now.as_ref() == keeper.read.get(key)
        };
        if !same(self) {
            return Ok(());
        }
        let Ok(Some(apps)) = harness.history(&check::whole(session(key, Some(path)))) else {
            return Ok(());
        };
        if !same(self) {
            return Ok(());
        }
        self.checked.insert(key.clone(), Instant::now());
        let difference = check::compare(&self.log(), &chat.id, &apps)?;
        match difference {
            None => {
                self.differing.remove(key);
            }
            Some(difference) => {
                if self.differing.insert(key.clone()) {
                    eprintln!("Message log: chat {} differs: {difference}", chat.id);
                }
            }
        }
        Ok(())
    }
}

fn session_key(agent: &Agent) -> Key {
    (agent.provider.as_str().to_owned(), agent.session_id.clone())
}

fn session(key: &Key, hint: Option<&Path>) -> SessionRef {
    SessionRef {
        session_id: key.1.clone(),
        hint: hint.map(Path::to_owned),
    }
}
