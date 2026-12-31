//! Transcripts of conversations in this worker's sandboxes, copied out so that the log is written
//! here, where no agent of theirs reaches it. The link's side asks for the parts
//! (`vendetta_people`'s `sandboxes::chats`); the log's keeper reads a copy as any transcript.
//!
//! All that comes from a sandbox is its word alone. No path of it is used: a copy's folder is
//! named by a hash of the conversation's key, its file by a session id of plain letters. A
//! transcript that got shorter, or whose beginning or last copied bytes changed, was written anew:
//! its copy ends there, and another begins beside it. How much one chat and one sandbox may take
//! is bounded.

use super::{Key, directory, room};
use crate::agents::{harness_link, history};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::{self, File},
    io,
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock},
    time::UNIX_EPOCH,
};
use vendetta_harness::wire::{LogRead, SessionFile, SessionFiles, SessionRef};
use vendetta_message_log::{PIECE, hash};
use vendetta_protocol::{
    conversation_identity, logged_identity,
    rpc::ui::{TranscriptBytes, TranscriptPart},
    sandbox_identity, sandbox_key,
};

/// How much of its beginning, and of what is before the part asked for, shows whether a transcript
/// was written anew.
const EDGE: usize = 1024;
/// The most all copies of one chat hold, how many there are of it, the most of one sandbox, and
/// how many chats of it are known.
const CHAT_BYTES: u64 = 4 << 30;
const COPIES: usize = 100;
const SANDBOX_BYTES: u64 = 10 << 30;
const CHATS: usize = 10_000;
const TITLE: usize = 200;
const NOTE: &str = "chat.json";
const NOTE_BYTES: u64 = 64 * 1024;

/// A conversation as its sandbox lists it now.
#[derive(Clone, Debug)]
pub struct Found {
    /// Its key here, which names its sandbox.
    conversation: String,
    /// Which sandbox of that name: another once one was removed with all it had.
    made: String,
    project: String,
    title: String,
    updated_ms: i64,
    live: bool,
}

impl Found {
    /// The conversation `inner`, the sandbox's own key of it; none of one no log is kept of.
    /// `made` tells `sandbox` from an earlier one of its name.
    pub fn new(
        (sandbox, made): (&str, &str),
        inner: &str,
        project: String,
        title: &str,
        updated_ms: i64,
        live: bool,
    ) -> Option<Self> {
        let (harness, session) = conversation_identity(inner)?;
        if !is_file_name(session) || !keeps_log(harness) {
            return None;
        }
        let title = title.chars().filter(|c| !c.is_control());
        Some(Self {
            conversation: sandbox_key(sandbox, inner)?,
            made: made.to_owned(),
            project,
            title: title.take(TITLE).collect(),
            updated_ms: updated_ms.clamp(0, chrono::Utc::now().timestamp_millis()),
            live,
        })
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    /// The greatest goes first: running ones, then the newest.
    pub fn recency(&self) -> (bool, i64) {
        (self.live, self.updated_ms)
    }

    /// Its harness, and what it is called in the log.
    pub fn key(&self) -> (&str, &str) {
        logged_identity(&self.conversation).unwrap_or_default()
    }
}

/// Whether a session id can name a file: a path never can.
fn is_file_name(session: &str) -> bool {
    session.len() <= 128
        && session.starts_with(|c: char| c.is_ascii_alphanumeric())
        && (session.bytes()).all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

vendetta_instance::instance_local! {
    pub(super) static KEEPS_LOG: Mutex<HashMap<String, bool>> = Mutex::new(HashMap::new());
}

/// Whether `harness` can read a log's rows out of a transcript; not yet, while its plugin starts.
fn keeps_log(harness: &str) -> bool {
    let known = || {
        KEEPS_LOG
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    };
    if let Some(known) = known().get(harness) {
        return *known;
    }
    let Ok(link) = harness_link::link(harness) else {
        return false;
    };
    // It says that it keeps none before it looks at the session, which is none.
    let none = LogRead {
        session: SessionRef {
            session_id: String::new(),
            hint: None,
        },
        offset: 0,
        mark: 0,
    };
    let keeps = match link.get().log_part(&none) {
        Err(error) if vendetta_harness::rpc::unavailable(&error) => return false,
        Err(error) => !error.to_string().starts_with("unsupported"),
        Ok(_) => true,
    };
    known().insert(harness.to_owned(), keeps);
    keeps
}

/// What is kept of a chat beside its copies.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Note {
    conversation: String,
    /// [`Found::made`] of the sandbox its copies are from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    made: String,
    #[serde(default)]
    project: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    updated_ms: i64,
    #[serde(default)]
    created_ms: Option<i64>,
    /// Its transcript was copied to its end after it ended.
    #[serde(default)]
    ended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<Limit>,
    /// When it was deleted: it is copied again only once it runs after that.
    #[serde(default)]
    deleted_ms: Option<i64>,
}

/// How a copy that came to a bound stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Limit {
    /// The rest of its transcript is not here.
    Reached,
    /// There was room again, and it went on.
    Past,
}

struct Copy {
    folder: PathBuf,
    note: Note,
    /// Its files' lengths, the first copy first.
    files: Vec<u64>,
    live: bool,
    /// As it was listed when it was last copied to its end.
    done: Option<(i64, bool)>,
    /// All that was said by then is here, however it went on since.
    until_ms: i64,
    /// It takes no more.
    full: bool,
    /// Another than of the one before its chat was deleted.
    number: u64,
}

pub(super) struct Store {
    root: PathBuf,
    copies: BTreeMap<String, Copy>,
    /// The sandboxes told to be over a bound.
    told: BTreeSet<String>,
    /// How many copies were begun, or deleted, since the start.
    numbers: u64,
}

vendetta_instance::instance_local! {
    pub(super) static STORE: Mutex<Option<Store>> = const { Mutex::new(None) };
}

/// The copies, read from the disk the first time.
fn with<T>(act: impl FnOnce(&mut Store) -> io::Result<T>) -> io::Result<T> {
    let mut store: MutexGuard<'_, Option<Store>> =
        STORE.lock().unwrap_or_else(|poison| poison.into_inner());
    let store = match &mut *store {
        Some(store) => store,
        none => none.insert(Store::open()?),
    };
    act(store)
}

fn make_folder(path: &Path) -> io::Result<()> {
    let mut folder = fs::DirBuilder::new();
    folder.recursive(true).mode(0o700).create(path)
}

impl Copy {
    fn session(&self) -> &str {
        let inner = sandbox_identity(&self.note.conversation).map(|(_, inner)| inner);
        let session = inner.and_then(conversation_identity);
        session.map(|(_, session)| session).unwrap_or_default()
    }

    /// The file of its copy `at`, from 0 on.
    fn file(&self, at: usize) -> PathBuf {
        let name = format!("{}.jsonl", self.session());
        self.folder.join((at + 1).to_string()).join(name)
    }

    fn sandbox(&self) -> &str {
        sandbox_identity(&self.note.conversation).map_or("", |(name, _)| name)
    }

    /// Whether its chat was deleted, and did not run since.
    fn is_deleted(&self, found: &Found) -> bool {
        let ran_since = |deleted_ms| found.live && found.updated_ms > deleted_ms;
        self.note.deleted_ms.is_some_and(|at| !ran_since(at))
    }

    /// Whether its copies are of an earlier sandbox of that name: they take nothing of this one.
    fn is_of_another(&self, found: &Found) -> bool {
        !self.files.is_empty() && self.note.made != found.made
    }

    fn save(&self) -> io::Result<()> {
        let note = serde_json::to_vec(&self.note)?;
        vendetta_safe_fs::write_private(&self.folder.join(NOTE), &note)
    }

    /// Ends the last copy: the start of a line that will never have its end goes, so that a reader
    /// comes to the end of what is there.
    fn close(&mut self) -> io::Result<()> {
        let Some(last) = self.files.len().checked_sub(1) else {
            return Ok(());
        };
        let file = File::options()
            .read(true)
            .write(true)
            .open(self.file(last))?;
        let mut end = file.metadata()?.len();
        let mut piece = vec![0; 64 * 1024];
        while end > 0 {
            let from = end.saturating_sub(piece.len() as u64);
            let read = &mut piece[..(end - from) as usize];
            file.read_exact_at(read, from)?;
            if let Some(at) = read.iter().rposition(|byte| *byte == b'\n') {
                end = from + at as u64 + 1;
                break;
            }
            end = from;
        }
        file.set_len(end)?;
        self.files[last] = end;
        Ok(())
    }
}

impl Store {
    fn open() -> io::Result<Self> {
        let root = directory().join("sandboxes");
        make_folder(&root)?;
        // As a harness names the transcript it read.
        let root = fs::canonicalize(root)?;
        let mut copies = BTreeMap::new();
        for entry in fs::read_dir(&root)? {
            let folder = entry?.path();
            let raw = match vendetta_safe_fs::read_regular_bytes(&folder.join(NOTE), NOTE_BYTES) {
                Ok(raw) => raw,
                // Cut short as it was made: made again at the next look.
                Err(_) => continue,
            };
            let Ok(note) = serde_json::from_slice::<Note>(&raw) else {
                continue;
            };
            let mut copy = Copy {
                done: note.ended.then_some((note.updated_ms, false)),
                until_ms: if note.ended { note.updated_ms } else { 0 },
                folder,
                note,
                files: Vec::new(),
                live: false,
                full: false,
                number: 0,
            };
            while let Ok(file) = fs::metadata(copy.file(copy.files.len())) {
                copy.files.push(file.len());
            }
            copies.insert(copy.note.conversation.clone(), copy);
        }
        Ok(Self {
            root,
            copies,
            told: BTreeSet::new(),
            numbers: 0,
        })
    }

    /// The copy of `found`, begun when there is none; none once its sandbox has too many.
    fn begin(&mut self, found: &Found) -> io::Result<Option<&mut Copy>> {
        if !self.copies.contains_key(&found.conversation) {
            let sandbox = sandbox_identity(&found.conversation).map_or("", |(name, _)| name);
            let of = self
                .copies
                .values()
                .filter(|copy| copy.sandbox() == sandbox);
            if of.count() >= CHATS {
                self.tell(sandbox.to_owned());
                return Ok(None);
            }
            let copy = Copy {
                folder: self.folder(&found.conversation),
                note: Note {
                    conversation: found.conversation.clone(),
                    ..Note::default()
                },
                files: Vec::new(),
                live: found.live,
                done: None,
                until_ms: 0,
                full: false,
                number: self.number(),
            };
            make_folder(&copy.folder)?;
            self.copies.insert(found.conversation.clone(), copy);
        }
        Ok(self.copies.get_mut(&found.conversation))
    }

    fn number(&mut self) -> u64 {
        self.numbers += 1;
        self.numbers
    }

    fn folder(&self, conversation: &str) -> PathBuf {
        self.root.join(hash(conversation.as_bytes()))
    }

    fn tell(&mut self, sandbox: String) {
        if self.told.insert(sandbox.clone()) {
            eprintln!(
                "Message log: sandbox {sandbox} has more chats than are kept: the rest is not"
            );
        }
    }
}

/// Whether the process with this pid and start, of the conversation with this whole key, surely ended
/// in its sandbox: its host's links know.
pub type Ended = fn(&str, u32, &str) -> bool;
static ENDED: OnceLock<Ended> = OnceLock::new();

pub fn ends_by(ended: Ended) {
    let _ = ENDED.set(ended);
}

pub(super) fn has_ended(conversation: &str, pid: u32, start: &str) -> bool {
    ENDED
        .get()
        .is_some_and(|ended| ended(conversation, pid, start))
}

/// A message goes to an agent of `conversation`: what is here of it is not all there will be.
pub(super) fn given(conversation: &str) {
    let _ = with(|store| {
        let Some(copy) = store.copies.get_mut(conversation) else {
            return Ok(());
        };
        copy.done = None;
        if std::mem::take(&mut copy.note.ended) {
            copy.save()?;
        }
        Ok(())
    });
}

/// Whether all that was said in `conversation` until its agent ended is here.
pub(super) fn is_whole(conversation: &str) -> bool {
    let whole = with(|store| {
        let copy = store.copies.get(conversation);
        Ok(copy.is_some_and(|copy| copy.done.is_some_and(|(_, live)| !live && !copy.live)))
    });
    whole.unwrap_or(false)
}

/// Whether all that was said in `conversation` by `at_ms` is here.
pub(super) fn has_until(conversation: &str, at_ms: i64) -> bool {
    let has = with(|store| {
        let copy = store.copies.get(conversation);
        Ok(copy.is_some_and(|copy| copy.until_ms >= at_ms))
    });
    has.unwrap_or(false)
}

/// Which sandbox of its name the copy of `conversation` is of, or was until its chat was deleted, as
/// [`Found::new`] was told; none without a copy.
pub fn made(conversation: &str) -> io::Result<Option<String>> {
    with(|store| {
        let copy = store.copies.get(conversation);
        let copy = copy.filter(|copy| !copy.files.is_empty() || copy.note.deleted_ms.is_some());
        Ok(copy.map(|copy| copy.note.made.clone()))
    })
}

/// Whether anything of `found` may be new.
pub fn is_due(found: &Found) -> bool {
    let due = with(|store| {
        let Some(copy) = store.copies.get_mut(&found.conversation) else {
            return Ok(true);
        };
        if copy.is_of_another(found) {
            copy.live = false;
            return Ok(false);
        }
        if copy.is_deleted(found) {
            return Ok(false);
        }
        copy.live = found.live;
        Ok(!copy.full && copy.done != Some((found.updated_ms, found.live)))
    });
    due.unwrap_or(true)
}

/// Whether something of the conversation with this whole key may be only in its sandbox.
pub fn is_wanted(conversation: &str) -> bool {
    let wanted = with(|store| {
        let copy = store.copies.get(conversation);
        Ok(copy.is_none_or(|copy| copy.done.is_none() && copy.note.deleted_ms.is_none()))
    });
    wanted.unwrap_or(false)
}

/// Its transcript grew, or may have while nobody heard.
pub fn changed(found: &Found) {
    let _ = with(|store| {
        if let Some(copy) = store.copies.get_mut(&found.conversation) {
            copy.done = None;
        }
        Ok(())
    });
}

/// It could not be read: not again until it changes.
pub fn left(found: &Found) {
    let _ = with(|store| {
        if let Some(copy) = store.begin(found)? {
            copy.done = Some((found.updated_ms, found.live));
        }
        Ok(())
    });
}

/// Only these sandboxes are linked: nothing runs in the others.
pub fn linked(sandboxes: &BTreeSet<String>) {
    let _ = with(|store| {
        for copy in store.copies.values_mut() {
            copy.live &= sandboxes.contains(copy.sandbox());
        }
        Ok(())
    });
}

/// A part asked for, of the copy with this number.
pub struct Asked {
    pub part: TranscriptPart,
    copy: u64,
}

/// What to ask the sandbox for next of `found`; none once it is all here, or takes no more.
pub fn ask(found: &Found) -> io::Result<Option<Asked>> {
    with(|store| {
        let takes =
            |copy: &&mut Copy| !copy.full && !copy.is_deleted(found) && !copy.is_of_another(found);
        let Some(copy) = store.begin(found)?.filter(takes) else {
            return Ok(None);
        };
        let inner = sandbox_identity(&copy.note.conversation).map(|(_, inner)| inner);
        Ok(Some(Asked {
            part: TranscriptPart {
                conversation_key: inner.unwrap_or_default().to_owned(),
                from: copy.files.last().copied().unwrap_or(0),
            },
            copy: copy.number,
        }))
    })
}

/// What became of a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Took {
    /// There is more to ask for.
    More,
    /// All there is, or may be, is here.
    All,
    /// The disk has no room for it.
    DiskFull,
}

/// A part of `found`, as its sandbox answered [`ask`].
pub fn take(found: &Found, asked: &Asked, part: &TranscriptBytes) -> Result<Took> {
    let (head, before) = (bytes(&part.head, EDGE)?, bytes(&part.before, EDGE)?);
    let data = bytes(&part.data, PIECE)?;
    let (folder, from) = (directory(), asked.part.from);
    let took = with(|store| {
        let copy = store.copies.get(&found.conversation);
        // None: its chat was deleted since it was asked for.
        let Some(copy) = copy.filter(|copy| copy.number == asked.copy) else {
            return Ok(Took::All);
        };
        // Begun anew since.
        if copy.files.last().copied().unwrap_or(0) != from {
            return Ok(Took::More);
        }
        let whole = |copy: &Copy| copy.files.iter().sum::<u64>();
        let (taken, copies) = (whole(copy), copy.files.len());
        let of = |known: &&Copy| known.sandbox() == copy.sandbox();
        let sandbox: u64 = store.copies.values().filter(of).map(whole).sum();
        let name = copy.sandbox().to_owned();
        // One that is gone, or empty for now, is not another.
        let anew = part.size > 0 && from > 0 && !is_same(copy, from, part.size, &head, &before)?;
        let new = data.len() as u64;
        let over = taken + new > CHAT_BYTES || sandbox + new > SANDBOX_BYTES;
        if over || anew && copies >= COPIES {
            let copy = store.copies.get_mut(&found.conversation);
            let copy = copy.expect("it was there");
            copy.full = true;
            if !copy.files.is_empty() && copy.note.limit != Some(Limit::Reached) {
                copy.note.limit = Some(Limit::Reached);
                copy.save()?;
            }
            store.tell(name);
            return Ok(Took::All);
        }
        if !room().takes_files(&folder)? {
            return Ok(Took::DiskFull);
        }
        let copy = store.copies.get_mut(&found.conversation);
        let copy = copy.expect("it was there");
        if anew {
            copy.close()?;
            write(copy, copies, &[])?;
            return Ok(Took::More);
        }
        let all = data.is_empty() || from + new >= part.size;
        if !data.is_empty() {
            write(copy, copies.saturating_sub(1), &data)?;
        }
        let now = chrono::Utc::now().timestamp_millis();
        let note = Note {
            conversation: copy.note.conversation.clone(),
            made: found.made.clone(),
            project: found.project.clone(),
            title: found.title.clone(),
            updated_ms: match all && !found.live {
                true => found.updated_ms,
                false => copy.note.updated_ms,
            },
            created_ms: (copy.note.created_ms).or(part
                .created_ms
                .filter(|created| (0..=now).contains(created))),
            ended: all && !found.live,
            limit: match data.is_empty() {
                true => copy.note.limit,
                false => copy.note.limit.map(|_| Limit::Past),
            },
            // It runs again.
            deleted_ms: None,
        };
        // One with no transcript yet is no chat.
        if note != copy.note && !copy.files.is_empty() {
            copy.note = note;
            copy.save()?;
        }
        if !all {
            return Ok(Took::More);
        }
        copy.done = Some((found.updated_ms, found.live));
        copy.until_ms = copy.until_ms.max(found.updated_ms);
        Ok(Took::All)
    })?;
    Ok(took)
}

fn bytes(text: &str, most: usize) -> Result<Vec<u8>> {
    let bytes = (text.len() <= most.div_ceil(3) * 4).then(|| STANDARD.decode(text).ok());
    let bytes = bytes.flatten().filter(|bytes| bytes.len() <= most);
    bytes.context("The sandbox's answer is no part of a transcript")
}

/// Whether the transcript, `size` long, goes on from the last copy, which is `len` long.
fn is_same(copy: &Copy, len: u64, size: u64, head: &[u8], before: &[u8]) -> io::Result<bool> {
    let file = File::open(copy.file(copy.files.len() - 1))?;
    let edge = len.min(EDGE as u64) as usize;
    let mut known = vec![0; edge];
    file.read_exact_at(&mut known, 0)?;
    if size < len || !head.starts_with(&known) {
        return Ok(false);
    }
    file.read_exact_at(&mut known, len - edge as u64)?;
    Ok(before == known)
}

/// Adds `data` to the end of copy `at`, which it begins when that is not there. Not waited for on
/// the disk: one a crash left damaged no longer goes on as its transcript does, and is begun anew.
fn write(copy: &mut Copy, at: usize, data: &[u8]) -> io::Result<()> {
    let path = copy.file(at);
    if at == copy.files.len() {
        make_folder(path.parent().unwrap_or(&copy.folder))?;
        copy.files.push(0);
    }
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    // What a write that failed left behind goes.
    file.set_len(copy.files[at])?;
    file.write_all_at(data, copy.files[at])?;
    copy.files[at] += data.len() as u64;
    Ok(())
}

/// A chat the log's keeper reads.
pub(super) struct Kept {
    pub key: Key,
    /// Its copies' files, with their lengths; the last may still grow.
    pub files: Vec<(PathBuf, u64)>,
    pub project: String,
    pub title: String,
    pub updated_ms: i64,
    pub created_ms: Option<i64>,
    pub live: bool,
    /// All its transcript had was here when it was last asked for.
    pub whole: bool,
    pub limit: Option<Limit>,
}

/// Every chat a copy is here of, or the one of `only`.
pub(super) fn kept(only: Option<&Key>) -> io::Result<Vec<Kept>> {
    with(|store| {
        let kept = |copy: &Copy| {
            let (harness, conversation) = logged_identity(&copy.note.conversation)?;
            (!copy.files.is_empty()).then(|| Kept {
                files: (copy.files.iter().enumerate())
                    .map(|(at, len)| (copy.file(at), *len))
                    .collect(),
                project: copy.note.project.clone(),
                title: copy.note.title.clone(),
                updated_ms: (copy.done).map_or(copy.note.updated_ms, |(updated, _)| updated),
                created_ms: copy.note.created_ms,
                live: copy.live,
                whole: copy.done.is_some(),
                limit: copy.note.limit,
                key: (harness.to_owned(), conversation.to_owned()),
            })
        };
        Ok(match only {
            Some(key) => (store.copies.get(&key.1).and_then(kept).into_iter()).collect(),
            None => store.copies.values().filter_map(kept).collect(),
        })
    })
}

/// The copies as a chat's own files, for the coordinator's copy.
pub(super) fn session_files(key: &Key) -> io::Result<SessionFiles> {
    let mut found = SessionFiles::default();
    for kept in kept(Some(key))? {
        let sandbox = sandbox_identity(&key.1).map_or("", |(name, _)| name);
        for (at, (path, _)) in (1..).zip(kept.files) {
            let metadata = fs::metadata(&path)?;
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            found.files.push(SessionFile {
                name: format!("sandboxes/{sandbox}/{at}/{file}"),
                size: metadata.len(),
                modified: metadata.mtime() * 1_000_000_000 + metadata.mtime_nsec(),
                path,
            });
        }
    }
    Ok(found)
}

/// Removes the copies of a deleted conversation of a sandbox; that it was deleted stays, so that
/// what its sandbox still has of it is not copied again.
pub(super) fn delete(conversation: &str) -> io::Result<()> {
    if sandbox_identity(conversation).is_none() {
        return Ok(());
    }
    with(|store| {
        let folder = store.folder(conversation);
        make_folder(&folder)?;
        let known = store.copies.get(conversation);
        let mut copy = Copy {
            folder,
            note: Note {
                conversation: conversation.to_owned(),
                made: known.map_or_else(String::new, |copy| copy.note.made.clone()),
                deleted_ms: Some(chrono::Utc::now().timestamp_millis()),
                ..Note::default()
            },
            files: Vec::new(),
            live: false,
            done: None,
            until_ms: 0,
            full: false,
            number: store.number(),
        };
        copy.save()?;
        for entry in fs::read_dir(&copy.folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            }
        }
        copy.files.clear();
        store.copies.insert(conversation.to_owned(), copy);
        Ok(())
    })
}

/// In a sandbox: where each transcript its host asked for was last.
type Paths = HashMap<String, PathBuf>;
vendetta_instance::instance_local! {
    static PATHS: Mutex<Paths> = Mutex::new(Paths::new());
}
const PATHS_MAX: usize = 4096;

/// In a sandbox: `transcript_part`, for its host.
pub fn part(asked: &TranscriptPart) -> Result<TranscriptBytes> {
    let key = &asked.conversation_key;
    let (harness, session) = conversation_identity(key).context("It names no conversation")?;
    let paths = || PATHS.lock().unwrap_or_else(|poison| poison.into_inner());
    let known = paths().get(key).cloned();
    let hint = match known {
        Some(known) => Some(known),
        None => {
            let named = history::session_files_of(harness, session)?;
            named.into_iter().next().map(PathBuf::from)
        }
    };
    let link = harness_link::link(harness)?;
    let found = link.get().locate(&SessionRef {
        session_id: session.to_owned(),
        hint,
    })?;
    let Some(found) = found else {
        return Ok(TranscriptBytes::default());
    };
    {
        let mut paths = paths();
        if paths.len() >= PATHS_MAX {
            paths.clear();
        }
        paths.insert(key.clone(), found.path.clone());
    }
    read(&File::open(&found.path)?, asked.from)
}

pub(super) fn read(file: &File, from: u64) -> Result<TranscriptBytes> {
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Its transcript is no file");
    let size = metadata.len();
    let part = |from: u64, most: usize| -> io::Result<String> {
        let mut bytes = vec![0; most.min(size.saturating_sub(from) as usize)];
        file.read_exact_at(&mut bytes, from)?;
        Ok(STANDARD.encode(bytes))
    };
    let edge = from.min(EDGE as u64);
    let born = metadata.created().ok();
    let born = born.and_then(|born| born.duration_since(UNIX_EPOCH).ok());
    Ok(TranscriptBytes {
        size,
        created_ms: born.and_then(|born| i64::try_from(born.as_millis()).ok()),
        head: part(0, EDGE)?,
        before: match from <= size {
            true => part(from - edge, edge as usize)?,
            false => String::new(),
        },
        data: part(from, PIECE)?,
    })
}
