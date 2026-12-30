//! Copies the harness's own files of each chat to the coordinator, whole and as they are, once the
//! log itself is copied: a piece at a time, resting three times as long as each took, and the log
//! goes first again after every piece.
//!
//! What the copy has is asked once a link for each chat. A file that grew after what was sent is
//! read on from there; any other change has its pieces compared, and those from the first that
//! differs are sent. So has every change of the file its harness goes on from, as a database, which
//! is written in the middle while its old end stays. Each piece is read together with the end of what is before it, so that a change
//! there is seen, also while the file is being sent; of one shorter than a piece that is all of it.
//! At the end of a look the copy hears how many files there are, and how many it has not. A file its harness removed, or left empty,
//! stays in the copy.
//!
//! What a project's chats share, as its memory, is sent once for all of them, under its folder. There
//! what was removed goes from the copy too: a memory its owner took back is not to return.

use super::{Key, is_sandboxes, sandboxes, session};
use crate::agents::{harness::sessions, harness_link};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    fs::File,
    io,
    os::unix::fs::{FileExt, MetadataExt},
    path::{Path, PathBuf},
    sync::Mutex,
};
use vendetta_base::project_identity;
use vendetta_harness::wire::{ProjectFiles, ProjectRef, SessionFile, SessionFiles};
use vendetta_message_log::{Owner, PIECE, Piece, SessionCopy, hash, pack};
use vendetta_protocol::rpc::homes::ChatState;

/// How much before the end of what was sent tells whether the file only grew.
const TAIL: usize = 4096;

/// How much before `at` is compared: a short file is changed anywhere, as a memory is.
fn compared_before(at: u64) -> usize {
    match usize::try_from(at) {
        Ok(at) if at < PIECE => at,
        _ => TAIL,
    }
}

/// A chat whose files may have changed.
#[derive(Clone)]
pub(super) struct Look {
    pub chat: String,
    pub transcript: Option<PathBuf>,
    pub live: bool,
    pub updated_ms: i64,
}

vendetta_instance::instance_local! {
    static LOOKS: Mutex<HashMap<Key, Look>> = Mutex::new(HashMap::new());
}

fn looks() -> std::sync::MutexGuard<'static, HashMap<Key, Look>> {
    LOOKS.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Has the files of these chats looked at, soon.
pub(super) fn look(at: impl IntoIterator<Item = (Key, Look)>) {
    let mut looks = looks();
    let before = looks.len();
    looks.extend(at);
    let any = !looks.is_empty() || before > 0;
    drop(looks);
    if any {
        super::copier::files_changed();
    }
}

/// Takes those to be looked at.
#[cfg(test)]
pub(super) fn take_looks() -> Vec<Key> {
    looks().drain().map(|(key, _)| key).collect()
}

pub(super) fn forget(key: &Key) {
    looks().remove(key);
}

/// Of a file: as it was sent last.
struct Sent {
    size: u64,
    modified: Option<i64>,
    /// The hash of its last bytes, when this process sent it to its end and it did not change
    /// meanwhile.
    tail: Option<String>,
}

/// What the copy answers to a piece.
#[derive(Deserialize)]
struct Put {
    taken: bool,
    full: bool,
}

#[derive(Deserialize)]
struct Known {
    /// None when the copy has no such chat.
    files: Option<Vec<SessionCopy>>,
    /// The folder they are of, as it was asked for.
    folder: Option<String>,
    /// It takes how many there are; an older coordinator does not.
    #[serde(default)]
    looks: bool,
}

#[derive(Deserialize)]
struct Pieces {
    pieces: Vec<Piece>,
}

#[derive(Deserialize)]
struct Kept {
    taken: bool,
}

/// A call about files of `owner`.
fn about(owner: Owner, mut params: Value) -> Value {
    params["chat"] = owner.chat.into();
    if let Some(folder) = owner.folder {
        params["folder"] = folder.into();
    }
    params
}

/// What `sent` has the files of `owner` under: a folder is a path, and no chat's id is.
fn place<'a>(owner: Owner<'a>) -> &'a str {
    owner.folder.unwrap_or(owner.chat)
}

/// The folder a harness knows the project of `cwd` by: of a worktree its repository's main
/// checkout, and else the top of the checkout. None where `cwd` is no more.
pub fn project_of(cwd: &Path) -> Option<PathBuf> {
    let cwd = cwd.canonicalize().ok()?;
    let Some(root) = project_identity::root(&cwd) else {
        return Some(cwd);
    };
    // One without a common folder of its own is a checkout, or a submodule. A worktree is kept by
    // its repository, or any folder could say it is one.
    let kept = root.common.join("worktrees").canonicalize().ok();
    let worktree = (root.git.canonicalize())
        .is_ok_and(|git| kept.is_some() && git.parent() == kept.as_deref())
        && std::fs::read_to_string(root.git.join("gitdir")).is_ok_and(|known| {
            let known = root.git.join(known.trim()).canonicalize();
            known.is_ok_and(|known| known == root.top.join(".git"))
        });
    Some(match worktree {
        true => root.main_top(),
        false => root.top,
    })
}

/// What the conversation shares with its project's others; an error where its harness can't say.
fn shared(key: &Key, look: &Look) -> anyhow::Result<Option<ProjectFiles>> {
    let found = sessions::locate(&key.0, &key.1, look.transcript.as_deref());
    let Some(found) = found.ok().flatten() else {
        return Ok(None);
    };
    let Some(project) = project_of(Path::new(&found.cwd)) else {
        return Ok(None);
    };
    let project = ProjectRef {
        project,
        transcript: found.path,
    };
    harness_link::link(&key.0)?.get().project_files(&project)
}

fn full(files: &SessionFiles) -> impl Iterator<Item = &SessionFile> {
    files.files.iter().filter(|file| file.size > 0)
}

/// How a chat's files are sent: a call on the link, which rests after it, and what goes first.
pub(super) trait Way {
    type Stop: From<anyhow::Error>;
    fn ask(&mut self, method: &str, params: Value) -> Result<Value, Self::Stop>;
    /// The number of the last message or reply of `chat` that its harness has written.
    fn said(&mut self, chat: &str) -> Result<i64, Self::Stop>;
    /// Before the next piece: anything more pressing is done.
    fn first(&mut self) -> Result<(), Self::Stop>;
    fn full(&self) -> Self::Stop;
}

#[derive(Default)]
pub(super) struct Files {
    /// By [`place`], then name; of those the copy was asked of on this link.
    sent: HashMap<String, HashMap<String, Sent>>,
    /// The chats whose folder the copy was told on this link, with it.
    shares: HashSet<(String, String)>,
    /// The coordinator on this link knows no such folders, being older.
    unshared: bool,
    /// The one on this link takes how many files a chat has, and what it was told of each.
    looks: bool,
    looked: HashMap<String, Value>,
    /// The chats that failed on this link, and how often in a row: they go behind the others.
    failed: HashMap<Key, u32>,
    /// By chat: how many of its files could not be read, as was said.
    left_out: HashMap<String, u64>,
    /// Why the last of them could not be: the system's words, which name no file.
    why: Option<String>,
}

fn answer<T: serde::de::DeserializeOwned>(value: Value) -> anyhow::Result<T> {
    Ok(serde_json::from_value(value)?)
}

pub(super) fn hold_all() -> bool {
    vendetta_instance::var_os("VENDETTA_TEST_HOLD_FILES").is_some_and(|value| value != "looked")
}

fn hold_looked() -> bool {
    vendetta_instance::var_os("VENDETTA_TEST_HOLD_FILES").is_some_and(|value| value == "looked")
}

impl Files {
    /// The copy may be another, or behind: it is asked again.
    pub(super) fn ask_again(&mut self) {
        self.sent.clear();
        self.shares.clear();
        self.unshared = false;
        self.looks = false;
        self.looked.clear();
        self.failed.clear();
    }

    /// The chat to go next: running ones first, then the newest, and behind them those that failed.
    fn next(&self) -> Option<(Key, Look)> {
        let mut looks = looks();
        let (key, _) = looks.iter().max_by_key(|(key, look)| {
            let failed = self.failed.get(*key).copied().unwrap_or(0);
            (Reverse(failed), look.live, look.updated_ms)
        })?;
        let key = key.clone();
        let look = looks.remove(&key)?;
        Some((key, look))
    }

    /// Sends what is new of the chats to be looked at.
    pub(super) fn copy<W: Way>(&mut self, way: &mut W) -> Result<(), W::Stop> {
        loop {
            if hold_all() {
                return Ok(());
            }
            // New rows go before the next chat too, not only before its next piece.
            way.first()?;
            let Some((key, look)) = self.next() else {
                return Ok(());
            };
            if hold_all() {
                looks().entry(key).or_insert(look);
                return Ok(());
            }
            if let Err(stop) = self.chat(way, &key, &look) {
                *self.failed.entry(key.clone()).or_default() += 1;
                // Unless it is to be looked at anew already.
                looks().entry(key).or_insert(look);
                return Err(stop);
            }
            self.failed.remove(&key);
        }
    }

    fn chat<W: Way>(&mut self, way: &mut W, key: &Key, look: &Look) -> Result<(), W::Stop> {
        // Asked first: what is written from here on may be in the files, or not.
        let said = way.said(&look.chat)?;
        // One that fails is asked again at the next look; its words may quote the files.
        let files = if is_sandboxes(key) {
            sandboxes::session_files(key).ok()
        } else {
            let session = session(key, look.transcript.as_deref());
            let harness = harness_link::link(&key.0);
            harness
                .and_then(|harness| harness.get().session_files(&session))
                .ok()
                .flatten()
        };
        let Some(files) = files else {
            return Ok(());
        };
        self.why = None;
        let own = Owner::from(&look.chat);
        // What it goes on from may only be written still: that is no failure to tell.
        let waits = (files.state.as_ref())
            .is_some_and(|state| files.files.iter().all(|file| file.name != state.name));
        let mut left_out =
            files.left_out.saturating_sub(u64::from(waits)) + self.send(way, own, &files)?;
        let (mut all, mut not_there) = self.count(own, &files);
        let shared = match is_sandboxes(key) {
            true => Ok(None),
            false => shared(key, look),
        };
        match shared {
            Ok(Some(ProjectFiles { folder, files })) => {
                if let Some(folder) = folder.to_str() {
                    let owner = Owner {
                        chat: &look.chat,
                        folder: Some(folder),
                    };
                    left_out += files.left_out + self.send(way, owner, &files)?;
                    let (some, missing) = self.count(owner, &files);
                    (all, not_there) = (all + some, not_there + missing);
                } else {
                    (all, not_there) = (all + 1, not_there + 1);
                }
            }
            Ok(None) => {}
            // It has some, for all that is known.
            Err(_) => (all, not_there) = (all + 1, not_there + 1),
        }
        let state = files.state.as_ref().map(|state| (state, said));
        self.tell(way, &look.chat, (all, not_there), state)?;
        if left_out == 0 {
            self.left_out.remove(&look.chat);
        } else if self.left_out.insert(look.chat.clone(), left_out) != Some(left_out) {
            let why = self.why.take().map(|why| format!(": {why}"));
            eprintln!(
                "Message log: {left_out} session files of a chat could not be read and are not copied{}",
                why.unwrap_or_default()
            );
        }
        Ok(())
    }

    /// How many files `owner` has, and how many of them the copy has not, or not whole.
    fn count(&self, owner: Owner, files: &SessionFiles) -> (u64, u64) {
        let sent = self.sent.get(place(owner));
        let there = |file: &&SessionFile| {
            sent.and_then(|sent| sent.get(&file.name))
                .is_some_and(|sent| sent.size == file.size && sent.modified == Some(file.modified))
        };
        let all = full(files).count() as u64;
        let there = full(files).filter(there).count() as u64;
        (all + files.left_out, all - there + files.left_out)
    }

    /// Says how many files `chat` has and how many the copy has not, unless it knows. Of one that
    /// goes on from a `state` also that, and, once the copy has all, the number of the last message
    /// that is in it: the file itself does not say it.
    fn tell<W: Way>(
        &mut self,
        way: &mut W,
        chat: &str,
        (all, not_there): (u64, u64),
        state: Option<(&ChatState, i64)>,
    ) -> Result<(), W::Stop> {
        let mut now = json!({"chat": chat, "files": all, "left_out": not_there});
        if let Some((state, said)) = state {
            now["state"] = json!(state);
            if not_there == 0 {
                now["said"] = said.into();
            }
        }
        if hold_looked() || !self.looks || self.looked.get(chat) == Some(&now) {
            return Ok(());
        }
        let told: Kept = answer(way.ask("log_session_looked", now.clone())?)?;
        if told.taken {
            self.looked.insert(chat.to_owned(), now);
        }
        Ok(())
    }

    /// Sends what is new of these files; how many could not be read.
    pub(super) fn send<W: Way>(
        &mut self,
        way: &mut W,
        owner: Owner,
        files: &SessionFiles,
    ) -> Result<u64, W::Stop> {
        if owner.folder.is_some() && self.unshared {
            return Ok(0);
        }
        let place = place(owner);
        let share = (owner.folder).map(|folder| (owner.chat.to_owned(), folder.to_owned()));
        let told = share
            .as_ref()
            .is_none_or(|share| self.shares.contains(share));
        if !told || !self.sent.contains_key(place) {
            let known: Known = answer(way.ask("log_session_at", about(owner, json!({})))?)?;
            let Known {
                files,
                folder,
                looks,
            } = known;
            self.looks = looks;
            let Some(known) = files else {
                return Ok(0);
            };
            // It took no notice of the folder: these are the chat's own files.
            if folder.as_deref() != owner.folder {
                self.unshared = true;
                return Ok(0);
            }
            let mut before = self.sent.remove(place).unwrap_or_default();
            let known = known.into_iter().map(|file| {
                let same = before
                    .remove(&file.name)
                    .filter(|sent| sent.size == file.size && sent.modified == file.modified);
                let sent = same.unwrap_or(Sent {
                    size: file.size,
                    modified: file.modified,
                    tail: None,
                });
                (file.name, sent)
            });
            self.sent.insert(place.to_owned(), known.collect());
            self.shares.extend(share);
        }
        let mut left_out = 0;
        for file in &files.files {
            // The chat is asked of again when a piece was not taken.
            let Some(sent) = self.sent.get(place) else {
                break;
            };
            let same = sent
                .get(&file.name)
                .is_some_and(|sent| sent.size == file.size && sent.modified == Some(file.modified));
            if same || file.size == 0 {
                continue;
            }
            let in_place = (files.state.as_ref()).is_some_and(|state| state.name == file.name);
            left_out += u64::from(!self.file(way, owner, file, in_place)?);
        }
        if owner.folder.is_some() && files.left_out + left_out == 0 {
            self.keep(way, owner, files)?;
        }
        Ok(left_out)
    }

    /// Has the copy drop what is in the folder no more, or empty. One with nothing in it at all says
    /// nothing: it may be a disk that was lost.
    fn keep<W: Way>(
        &mut self,
        way: &mut W,
        owner: Owner,
        files: &SessionFiles,
    ) -> Result<(), W::Stop> {
        let names: HashSet<&str> = full(files).map(|file| file.name.as_str()).collect();
        let Some(sent) = self.sent.get_mut(place(owner)) else {
            return Ok(());
        };
        if files.files.is_empty() || sent.keys().all(|name| names.contains(name.as_str())) {
            return Ok(());
        }
        let asked = about(owner, json!({ "names": names }));
        let kept: Kept = answer(way.ask("log_session_keep", asked)?)?;
        if kept.taken {
            sent.retain(|name, _| names.contains(name.as_str()));
        } else {
            self.sent.remove(place(owner));
        }
        Ok(())
    }

    /// Sends what is new of a file; whether it could be read. One that is cut or goes meanwhile is
    /// seen to be so at the next look. That the end of what was sent is still there says nothing of
    /// one that is written `in_place`.
    fn file<W: Way>(
        &mut self,
        way: &mut W,
        owner: Owner,
        file: &SessionFile,
        in_place: bool,
    ) -> Result<bool, W::Stop> {
        let place = place(owner);
        let why = &mut self.why;
        let mut read = |error: io::Error| {
            let gone = matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::UnexpectedEof
            );
            if !gone {
                *why = Some(error.to_string());
            }
            gone
        };
        let open = match open(&file.path) {
            Ok(open) => open,
            Err(error) => return Ok(read(error)),
        };
        let known = self.sent.get(place).and_then(|sent| sent.get(&file.name));
        let size = known.map_or(0, |sent| sent.size);
        let mut from = size.min(file.size);
        // Of what is before `from`, as it was sent; none when its pieces are to be compared.
        let mut end = known
            .filter(|_| size < file.size && !in_place)
            .and_then(|sent| sent.tail.clone());
        let mut compared = false;
        loop {
            way.first()?;
            let before = compared_before(from).min(from as usize);
            let mut bytes = vec![0; before + PIECE.min((file.size - from) as usize)];
            if let Err(error) = open.read_exact_at(&mut bytes, from - before as u64) {
                return Ok(read(error));
            }
            if from > 0 && end != Some(hash(&bytes[..before])) {
                // Written anew again since: the next look compares it.
                if std::mem::replace(&mut compared, true) {
                    return Ok(true);
                }
                let asked = about(owner, json!({ "name": file.name }));
                let known: Pieces = answer(way.ask("log_session_pieces", asked)?)?;
                match same_until(&open, file.size, &known.pieces) {
                    Ok((same, tail)) => (from, end) = (same, Some(tail)),
                    Err(error) => return Ok(read(error)),
                }
                continue;
            }
            let new = &bytes[before..];
            let to = from + new.len() as u64;
            let last = to == file.size;
            // Only then is all of it of one time. If not, the copy knows it as not all there, and
            // its pieces are compared at the next look.
            let modified = (last && as_listed(&open, file)).then_some(file.modified);
            let piece = json!({"name": file.name, "from": from, "modified": modified});
            let mut piece = about(owner, piece);
            if !new.is_empty() {
                let packed = pack(new).map_err(anyhow::Error::from)?;
                piece["hash"] = hash(new).into();
                piece["data"] = STANDARD.encode(packed).into();
            }
            let put: Put = answer(way.ask("log_session_put", piece)?)?;
            if put.full {
                return Err(way.full());
            }
            let Some(sent) = self.sent.get_mut(place).filter(|_| put.taken) else {
                // Deleted, or not what was thought to be there.
                self.sent.remove(place);
                return Ok(true);
            };
            // Of the bytes sent: the file may say something else by now.
            end = Some(tail(&bytes, to));
            let now = Sent {
                size: to,
                modified,
                tail: end.clone().filter(|_| modified.is_some()),
            };
            sent.insert(file.name.clone(), now);
            from = to;
            if last {
                return Ok(true);
            }
        }
    }
}

/// Opens a listed file, unless a link is anywhere on the way to it by now, or it is no regular file.
/// It does not wait, as for a pipe's other end.
fn open(path: &Path) -> io::Result<File> {
    #[cfg(target_os = "linux")]
    let file = {
        use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let open = openat2(CWD, path, flags, Mode::empty(), ResolveFlags::NO_SYMLINKS);
        File::from(open.map_err(|error| match error {
            // A container may refuse the call itself.
            rustix::io::Errno::NOSYS | rustix::io::Errno::PERM => io::Error::new(
                io::ErrorKind::Unsupported,
                format!("openat2, which Linux has since 5.6, is missing or refused here ({error})"),
            ),
            error => error.into(),
        })?)
    };
    #[cfg(target_os = "macos")]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
            .open(path)?
    };
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

/// Whether nothing was written to it since it was listed.
fn as_listed(open: &File, file: &SessionFile) -> bool {
    open.metadata().is_ok_and(|now| {
        now.len() == file.size && now.mtime() * 1_000_000_000 + now.mtime_nsec() == file.modified
    })
}

/// The hash of the last of these bytes, which end at `at`.
fn tail(bytes: &[u8], at: u64) -> String {
    hash(&bytes[bytes.len().saturating_sub(compared_before(at))..])
}

/// How far a file of `size` bytes is made of `pieces`, and the [`tail`] of that much.
pub(super) fn same_until(file: &File, size: u64, pieces: &[Piece]) -> io::Result<(u64, String)> {
    let mut same = 0;
    let mut last = Vec::new();
    let mut bytes = Vec::new();
    for piece in pieces {
        if piece.size > PIECE as u64 || same + piece.size > size {
            break;
        }
        bytes.resize(piece.size as usize, 0);
        file.read_exact_at(&mut bytes, same)?;
        if hash(&bytes) != piece.hash {
            break;
        }
        same += piece.size;
        last.extend_from_slice(&bytes);
        last.drain(..last.len().saturating_sub(compared_before(same)));
    }
    Ok((same, tail(&last, same)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};
    use vendetta_message_log::{Chat, Copied, Error, GoesOn, Log, NewPiece, Room};

    const ROOM: Room = Room {
        accept: 0,
        delete: 0,
    };

    /// A copy, asked without a link; the unpacked bytes it was sent, and what it was asked.
    struct Direct {
        copy: Copied,
        sent: usize,
        asked: Vec<String>,
        /// Run while the first piece is on its way, and before the second is read.
        during: Option<Box<dyn FnOnce()>>,
        between: Option<Box<dyn FnOnce()>>,
        /// It is one from before folders were shared.
        old: bool,
    }

    impl Direct {
        fn new(folder: &Path) -> Self {
            let mut home = Log::open(&folder.join("home"), ROOM).unwrap();
            for (id, conversation) in [("a", "one"), ("b", "two")] {
                home.put_chat(&Chat {
                    id: id.into(),
                    home: "computer".into(),
                    term: 1,
                    harness: "echo".into(),
                    conversation: Some(conversation.into()),
                    project: None,
                    title: None,
                    created_ms: 0,
                    read_n: 0,
                    muted: false,
                    moved_from: None,
                })
                .unwrap();
            }
            let mut copy = Copied::open(&folder.join("copy"), ROOM).unwrap();
            copy.take(&home.changes(None, 9, usize::MAX).unwrap())
                .unwrap();
            Self {
                copy,
                sent: 0,
                asked: Vec::new(),
                during: None,
                between: None,
                old: false,
            }
        }

        fn copied(&self) -> Vec<u8> {
            let mut copied = Vec::new();
            (self.copy.read_session("a", "one.jsonl", &mut copied)).unwrap();
            copied
        }
    }

    impl Way for Direct {
        type Stop = anyhow::Error;

        fn ask(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
            self.asked.push(method.to_owned());
            let text = |name: &str| params[name].as_str().unwrap_or_default();
            let name = text("name");
            let folder = params["folder"].as_str().filter(|_| !self.old);
            let chat = Owner {
                chat: text("chat"),
                folder,
            };
            Ok(match method {
                "log_session_at" => {
                    if let Some(folder) = folder {
                        self.copy.share_folder(chat.chat, folder)?;
                    }
                    let files = self.copy.sent_files(chat).ok();
                    json!({"files": files, "folder": folder, "looks": !self.old})
                }
                "log_session_pieces" => {
                    json!({"pieces": self.copy.sent_pieces(chat, name)?})
                }
                "log_session_looked" if !self.old => {
                    let count = |name: &str| params[name].as_u64().unwrap();
                    let goes_on = GoesOn {
                        state: params.get("state").cloned(),
                        said: params["said"].as_i64(),
                    };
                    (self.copy).looked(chat.chat, count("files"), count("left_out"), &goes_on)?;
                    json!({"taken": true})
                }
                "log_session_keep" if !self.old => {
                    let names: Vec<String> = serde_json::from_value(params["names"].clone())?;
                    (self.copy).keep_shared(chat.chat, folder.unwrap(), &names)?;
                    json!({"taken": true})
                }
                "log_session_put" => {
                    if let Some(during) = self.during.take() {
                        during();
                    }
                    let packed = params["data"].as_str().map(|data| STANDARD.decode(data));
                    let packed = packed.transpose()?;
                    let piece = packed.as_ref().map(|packed| NewPiece {
                        hash: text("hash"),
                        packed,
                    });
                    let from = params["from"].as_u64().unwrap();
                    let modified = params["modified"].as_i64();
                    let put = (self.copy).put_session(chat, name, from, piece.as_ref(), modified);
                    let taken = !matches!(put, Err(Error::NotNext));
                    if taken {
                        put?;
                        let files = self.copy.sent_files(chat)?;
                        let size = files.iter().find(|file| file.name == name).unwrap().size;
                        self.sent += (size - from) as usize;
                    }
                    json!({"taken": taken, "full": false})
                }
                other => panic!("{other}"),
            })
        }

        fn said(&mut self, _chat: &str) -> anyhow::Result<i64> {
            Ok(0)
        }

        fn first(&mut self) -> anyhow::Result<()> {
            if self.asked.iter().any(|asked| asked == "log_session_put")
                && let Some(between) = self.between.take()
            {
                between();
            }
            Ok(())
        }

        fn full(&self) -> anyhow::Error {
            anyhow::anyhow!("full")
        }
    }

    fn files(paths: &[&Path]) -> SessionFiles {
        SessionFiles {
            files: paths.iter().map(|path| file(path)).collect(),
            ..Default::default()
        }
    }

    fn file(path: &Path) -> SessionFile {
        let metadata = fs::metadata(path).unwrap();
        SessionFile {
            name: path.file_name().unwrap().to_str().unwrap().into(),
            // As a harness names it.
            path: fs::canonicalize(path).unwrap(),
            size: metadata.len(),
            modified: metadata.mtime() * 1_000_000_000 + metadata.mtime_nsec(),
        }
    }

    #[test]
    fn only_what_is_new_is_sent_and_a_file_written_anew_is_seen() {
        let folder = tempfile::tempdir().unwrap();
        let mut way = Direct::new(folder.path());
        let path = folder.path().join("one.jsonl");
        // No two pieces alike.
        let line = |n: usize| format!("{n:0>99}\n");
        let mut text: Vec<u8> = (0..10_000).flat_map(|n| line(n).into_bytes()).collect();
        fs::write(&path, &text).unwrap();
        let mut files = Files::default();
        let mut send = |files: &mut Files, text: &[u8], sent: usize| {
            way.sent = 0;
            files
                .send(&mut way, Owner::from("a"), &super::tests::files(&[&path]))
                .unwrap();
            assert!(way.copied() == text, "the copy is the file");
            assert_eq!(way.sent, sent);
            std::mem::take(&mut way.asked)
        };
        let whole = text.len();
        assert_eq!(send(&mut files, &text, whole).len(), 1 + 4);
        assert_eq!(send(&mut files, &text, 0), [] as [String; 0]);

        // It grew: the new bytes alone, whether this process sent the rest or an earlier one.
        for restarted in [false, true] {
            if restarted {
                files = Files::default();
            }
            text.extend(line(7).into_bytes());
            fs::write(&path, &text).unwrap();
            let asked = send(&mut files, &text, 100);
            assert_eq!(asked.contains(&"log_session_pieces".to_owned()), restarted);
        }

        // A line near its end went, as Claude does with a reply it takes back; then it grew more.
        text.drain(whole - 200..whole - 100);
        text.extend(line(8).repeat(3).into_bytes());
        fs::write(&path, &text).unwrap();
        send(&mut files, &text, text.len() - 3 * PIECE);
        // As long as before, and another.
        text[PIECE + 5] = b'x';
        fs::write(&path, &text).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        send(&mut files, &text, text.len() - PIECE);
        // Shorter, at a piece's end.
        text.truncate(PIECE);
        fs::write(&path, &text).unwrap();
        send(&mut files, &text, 0);
        // Emptied, it is as good as removed.
        fs::write(&path, b"").unwrap();
        send(&mut files, &text, 0);
        files
            .send(&mut way, Owner::from("a"), &SessionFiles::default())
            .unwrap();
        assert_eq!(way.copy.session_files("a").unwrap().len(), 1);
    }

    /// In place while it is being sent: a line is taken back, or a letter near the start is another,
    /// and more is written.
    #[test]
    fn a_file_changed_while_it_is_sent_is_right_at_the_next_look() {
        let line = |n: usize| format!("{n:0>99}\n").into_bytes();
        // One piece alone, and several.
        for (lines, between, taken_back) in [
            (1_000, false, true),
            (10_000, false, true),
            (10_000, true, true),
            (10_000, true, false),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let mut way = Direct::new(folder.path());
            let path = folder.path().join("one.jsonl");
            let text: Vec<u8> = (0..lines).flat_map(line).collect();
            fs::write(&path, &text).unwrap();
            let text_before = text.clone();
            let listed = files(&[&path]);
            let change: Box<dyn FnOnce()> = {
                let path = path.clone();
                Box::new(move || {
                    let mut text = text;
                    if taken_back {
                        // Shortly before the end of the first piece.
                        let at = (PIECE.min(text.len()) / 100 - 2) * 100;
                        text.drain(at..at + 100);
                    } else {
                        text[5] = b'x';
                    }
                    text.extend((0..5).flat_map(|n| line(n + 20_000)));
                    fs::write(&path, text).unwrap();
                })
            };
            *(if between {
                &mut way.between
            } else {
                &mut way.during
            }) = Some(change);
            let mut own = Files::default();
            own.send(&mut way, Owner::from("a"), &listed).unwrap();
            assert!(way.between.is_none() && way.during.is_none());
            // Should the file go now, or the computer: a mix is not said to be whole.
            let whole = way.copy.session_files("a").unwrap()[0].modified.is_some();
            assert!(!whole || way.copied() == text_before);
            own.send(&mut way, Owner::from("a"), &files(&[&path]))
                .unwrap();
            assert!(
                way.copied() == fs::read(&path).unwrap(),
                "{lines} lines, between {between}, taken back {taken_back}"
            );
        }
    }

    /// A database is written in the middle, and its old last page often stays as it was.
    #[test]
    fn a_database_that_grew_is_never_put_together_from_two_versions() {
        let folder = tempfile::tempdir().unwrap();
        let mut way = Direct::new(folder.path());
        let path = folder.path().join("one.jsonl");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE step (words BLOB); CREATE TABLE other (words BLOB);")
            .unwrap();
        let add = |table: &str, count: usize| {
            let sql = format!("INSERT INTO {table} VALUES (randomblob(1000))");
            db.execute_batch(&format!(
                "BEGIN; {} COMMIT;",
                format!("{sql};").repeat(count)
            ))
            .unwrap();
        };
        add("step", 400);
        add("other", 400);
        let mut own = Files::default();
        let mut send = || {
            let listed = SessionFiles {
                state: Some(ChatState {
                    name: "one.jsonl".into(),
                    ..Default::default()
                }),
                ..files(&[&path])
            };
            own.send(&mut way, Owner::from("a"), &listed).unwrap();
            assert!(way.copy.session_files("a").unwrap()[0].modified.is_some());
            assert!(
                way.copied() == fs::read(&path).unwrap(),
                "the copy is the file"
            );
        };
        send();
        let old = fs::read(&path).unwrap();
        add("step", 400);
        let new = fs::read(&path).unwrap();
        assert!(old.len() > 2 * PIECE && new.len() > old.len());
        assert!(old[..TAIL] != new[..TAIL]);
        let last = old.len() - TAIL..old.len();
        assert!(old[last.clone()] == new[last], "its old last page stays");
        send();
    }

    /// As when the computer sleeps: the next link goes on where the last one ended.
    #[test]
    fn one_cut_off_between_two_pieces_goes_on_there_and_the_copy_stays_whole() {
        let folder = tempfile::tempdir().unwrap();
        let mut way = Direct::new(folder.path());
        let path = folder.path().join("one.jsonl");
        let owner = Owner::from("a");
        let old = vec![b'a'; 2 * PIECE + 10];
        fs::write(&path, &old).unwrap();
        (Files::default().send(&mut way, owner, &files(&[&path]))).unwrap();
        let new: Vec<u8> = (0..3 * PIECE).map(|n| (n / PIECE) as u8).collect();
        let first = NewPiece {
            hash: &hash(&new[..PIECE]),
            packed: &pack(&new[..PIECE]).unwrap(),
        };
        way.copy
            .put_session("a", "one.jsonl", 0, Some(&first), None)
            .unwrap();
        assert!(way.copied() == old);
        fs::write(&path, &new).unwrap();
        way.sent = 0;
        (Files::default().send(&mut way, owner, &files(&[&path]))).unwrap();
        assert_eq!(way.sent, 2 * PIECE);
        assert!(way.copied() == new);
    }

    #[test]
    fn a_short_file_changed_before_its_end_is_sent_anew() {
        let folder = tempfile::tempdir().unwrap();
        let mut way = Direct::new(folder.path());
        let path = folder.path().join("one.jsonl");
        let mut own = Files::default();
        let mut text = vec![b'a'; 20_000];
        for grown in [10, PIECE, 0] {
            fs::write(&path, &text).unwrap();
            (own.send(&mut way, Owner::from("a"), &files(&[&path]))).unwrap();
            assert!(way.copied() == text);
            // Far before its last bytes, and it grows.
            text[5] ^= 1;
            text.resize(text.len() + grown, b'b');
        }
    }

    #[test]
    fn the_copy_hears_how_many_files_it_lacks() {
        let folder = tempfile::tempdir().unwrap();
        let mut way = Direct::new(folder.path());
        let [one, two] = ["one.jsonl", "two.jsonl"].map(|name| folder.path().join(name));
        for path in [&one, &two] {
            fs::write(path, "words").unwrap();
        }
        let owner = Owner::from("a");
        let mut own = Files::default();
        let mut look = |own: &mut Files, listed: &SessionFiles| {
            own.send(&mut way, owner, listed).unwrap();
            let now = own.count(owner, listed);
            own.tell(&mut way, "a", now, None).unwrap();
            let asked = std::mem::take(&mut way.asked);
            let told = asked.iter().any(|asked| asked == "log_session_looked");
            (told, way.copy.whole("a").unwrap().left_out)
        };
        // Listed, and not to be read: gone, a link, and one its harness could not even list.
        let mut listed = files(&[&one, &two]);
        fs::remove_file(&two).unwrap();
        assert_eq!(look(&mut own, &listed), (true, Some(1)));
        assert_eq!(look(&mut own, &listed), (false, Some(1)));
        std::os::unix::fs::symlink(&one, &two).unwrap();
        listed.left_out = 1;
        assert_eq!(look(&mut own, &listed), (true, Some(2)));
        assert_eq!(look(&mut own, &files(&[&one])), (true, Some(0)));
        // The next coordinator may know nothing of it.
        own.ask_again();
        assert_eq!(look(&mut own, &files(&[&one])), (true, Some(0)));
        way.old = true;
        own.ask_again();
        own.send(&mut way, owner, &listed).unwrap();
        own.tell(&mut way, "a", (2, 1), None).unwrap();
        assert_eq!(way.copy.whole("a").unwrap().left_out, Some(0));
    }

    #[test]
    fn only_a_listed_file_itself_is_opened() {
        let folder = tempfile::tempdir().unwrap();
        let mut way = Direct::new(folder.path());
        let (own, other) = (folder.path().join("own"), folder.path().join("other"));
        let mut all = SessionFiles::default();
        for name in ["behind", "pipe", "link", "gone"] {
            for folder in [&own, &other] {
                fs::create_dir_all(folder.join(name)).unwrap();
                fs::write(folder.join(name).join(name), "of the other").unwrap();
            }
            all.files.push(file(&own.join(name).join(name)));
        }
        // Since they were listed.
        let link = std::os::unix::fs::symlink::<PathBuf, PathBuf>;
        fs::remove_dir_all(own.join("behind")).unwrap();
        link(other.join("behind"), own.join("behind")).unwrap();
        for name in ["pipe", "link", "gone"] {
            fs::remove_file(own.join(name).join(name)).unwrap();
        }
        link(other.join("link/link"), own.join("link/link")).unwrap();
        let pipe = std::ffi::CString::new(own.join("pipe/pipe").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);

        // Those are counted, but for the one that is gone.
        let left_out = Files::default()
            .send(&mut way, Owner::from("a"), &all)
            .unwrap();
        assert_eq!(left_out, 3);
        assert_eq!(way.copy.session_files("a").unwrap(), []);
    }

    #[test]
    fn what_a_project_shares_is_sent_once_and_only_what_is_there_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mut way = Direct::new(dir.path());
        let (one, two) = (dir.path().join("one.md"), dir.path().join("two.md"));
        let owner = |chat| Owner {
            chat,
            folder: Some("/memory"),
        };
        let mut own = Files::default();
        let mut send = |own: &mut Files, chat, paths: &[&Path]| {
            own.send(&mut way, owner(chat), &files(paths)).unwrap();
            let there = way.copy.session_files(owner(chat)).unwrap();
            let there: Vec<String> = there.into_iter().map(|file| file.name).collect();
            (std::mem::take(&mut way.asked), there)
        };
        fs::write(&one, "one").unwrap();
        fs::write(&two, "two").unwrap();
        let both: [&Path; 2] = [&one, &two];
        let (asked, there) = send(&mut own, "a", &both);
        assert_eq!(asked.len(), 3);
        assert_eq!(there, ["one.md", "two.md"]);
        // The other chat only names the folder, once a link; what either sees new goes once.
        for asks in [&["log_session_at"][..], &[]] {
            assert_eq!(send(&mut own, "b", &both).0, asks);
        }
        fs::write(&one, "one more").unwrap();
        assert_eq!(send(&mut own, "b", &both).0, ["log_session_put"]);
        assert_eq!(send(&mut own, "a", &both).0, [] as [&str; 0]);
        // One taken back goes; a folder that lost all of them says nothing.
        let (asked, there) = send(&mut own, "a", &[&one]);
        assert_eq!(
            (asked, there),
            (vec!["log_session_keep".into()], vec!["one.md".into()])
        );
        assert_eq!(send(&mut own, "a", &[]).1, ["one.md"]);
        // One emptied is as good as removed, be it the last.
        fs::write(&one, "").unwrap();
        assert_eq!(send(&mut own, "a", &[&one]).1, [] as [&str; 0]);
        assert_eq!(way.copy.session_files("a").unwrap(), []);
    }

    #[test]
    fn an_older_coordinator_gets_the_chats_own_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut way = Direct::new(dir.path());
        way.old = true;
        let (own, memory) = (dir.path().join("one.jsonl"), dir.path().join("one.md"));
        let shared = Owner {
            chat: "a",
            folder: Some("/memory"),
        };
        let mut sent = Files::default();
        fs::write(&memory, "one").unwrap();
        // The second time it is not asked of the folder again.
        for (text, asks) in [("a", 3), ("ab", 1)] {
            fs::write(&own, text).unwrap();
            (sent.send(&mut way, Owner::from("a"), &files(&[&own]))).unwrap();
            assert_eq!(sent.send(&mut way, shared, &files(&[&memory])).unwrap(), 0);
            assert_eq!(std::mem::take(&mut way.asked).len(), asks);
            let there = way.copy.session_files("a").unwrap();
            assert_eq!(there.len(), 1);
            assert_eq!(way.copied(), text.as_bytes());
        }
        // Another one may stand there at the next link.
        way.old = false;
        sent.ask_again();
        sent.send(&mut way, shared, &files(&[&memory])).unwrap();
        assert_eq!(way.copy.session_files(shared).unwrap().len(), 1);
    }

    #[test]
    fn a_worktree_is_its_repository_s_and_a_folder_only_saying_so_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let write = |name: &str, text: &str| {
            fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
            fs::write(dir.join(name), text).unwrap();
        };
        let known = dir.join("tree/.git");
        for (git, place) in [("repo/.git", "repo"), ("bare.git", "bare.git")] {
            write(&format!("{git}/worktrees/tree/commondir"), "../..\n");
            write(
                &format!("{git}/worktrees/tree/gitdir"),
                &format!("{}\n", known.display()),
            );
            let points = format!("gitdir: {}/worktrees/tree\n", dir.join(git).display());
            write("tree/.git", &points);
            write("tree/sub/file", "");
            write("says so/.git", &points);
            assert_eq!(project_of(&dir.join("tree/sub")), Some(dir.join(place)));
            assert_eq!(project_of(&dir.join("says so")), Some(dir.join("says so")));
        }
        write("repo/sub/file", "");
        write("repo/.git/modules/part/HEAD", "");
        write("repo/part/.git", "gitdir: ../.git/modules/part\n");
        std::os::unix::fs::symlink(dir.join("repo"), dir.join("link")).unwrap();
        for (cwd, project) in [
            ("repo/sub", "repo"),
            ("link", "repo"),
            ("repo/part", "repo/part"),
        ] {
            assert_eq!(project_of(&dir.join(cwd)), Some(dir.join(project)));
        }
        // One the repository does not keep, though it points back.
        write(
            "other/gitdir",
            &format!("{}\n", dir.join("alone/.git").display()),
        );
        write("other/commondir", "../repo/.git\n");
        write("alone/.git", "gitdir: ../other\n");
        assert_eq!(project_of(&dir.join("alone")), Some(dir.join("alone")));
        write("plain/in/file", "");
        assert_eq!(
            project_of(&dir.join("plain/in")),
            Some(dir.join("plain/in"))
        );
        assert_eq!(project_of(&dir.join("gone")), None);
    }

    #[test]
    fn a_chat_that_fails_goes_behind_the_others() {
        let key = |name: &str| ("echo".to_owned(), name.to_owned());
        let chat = |name: &str, live, updated_ms| {
            let look = Look {
                chat: name.into(),
                transcript: None,
                live,
                updated_ms,
            };
            (key(name), look)
        };
        let all = || {
            [
                chat("live", true, 1),
                chat("new", false, 9),
                chat("old", false, 2),
            ]
        };
        let order = |files: &Files| {
            look(all());
            let next = || files.next().map(|(key, _)| key.1);
            std::iter::from_fn(next).collect::<Vec<_>>()
        };
        let mut files = Files::default();
        assert_eq!(order(&files), ["live", "new", "old"]);
        // Also when it is to be looked at anew.
        files.failed.insert(key("live"), 1);
        assert_eq!(order(&files), ["new", "old", "live"]);
        files.ask_again();
        assert_eq!(order(&files), ["live", "new", "old"]);
    }
}
