//! Pinned media: private copies of the photos, videos, and audio files the app
//! shows, the owner's voice recordings among them, each named by the SHA-256 of
//! its bytes, so a message always shows what it first showed, across restarts,
//! whatever the agent does to its file later. A copy removed to stay within
//! bounds is gone: nothing ever takes its place.
//!
//! `index.json` keeps each copy's metadata, the chats it was shown in, and
//! which file each reply exported, by chat, reply anchor, and path; the file of
//! changes it names has what came since ([`changes`]). They hold no message text.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use crate::app_wire as wire;
use vendetta_media::video::{self, Refusal};

mod changes;
mod rows;
use changes::{Change, Changes};
use rows::{Named, Rows};

pub(crate) use crate::app_wire::PINNED_PREFIX as PREFIX;
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
/// The room the smallest copy takes of it: its rows in the index cost memory too.
const LEAST_ROOM: u64 = 64 * 1024;
/// The newest removed copies still told from ones never kept, and as many of the messages all of
/// whose copies were removed. What shows a copy still kept is never forgotten.
const MAX_GONE: usize = 4096;
const MAX_REFUSED: usize = 4096;
/// The chats one copy remembers being shown in.
const MAX_TOPICS: usize = 64;
const INDEX: &str = "index.json";

/// A copy's metadata, kept in the index.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Meta {
    pub mime: String,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
    /// A video's frames a second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A subtitle track's cues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cues: Option<u32>,
    /// The chats it was shown in; the root chat is "".
    #[serde(default)]
    pub topics: Vec<String>,
    /// The owner sent it.
    #[serde(default)]
    pub owner: bool,
    pub pinned_ms: i64,
}

impl Meta {
    fn room(&self) -> u64 {
        self.size.max(LEAST_ROOM)
    }
}

/// One file a reply exported: what history copies of the reply show.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Export {
    topic: String,
    anchor: String,
    path: PathBuf,
    sha: String,
    /// What to list when the copy is gone.
    mime: String,
    width: u32,
    height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default)]
    size: u64,
    /// A video's subtitle tracks, in link order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tracks: Vec<Track>,
}

/// By its reply.
impl Named for Export {
    fn name(&self) -> &str {
        &self.anchor
    }
}

impl Export {
    fn is_of(&self, topic: &str, anchor: &str, path: &Path) -> bool {
        self.topic == topic && self.anchor == anchor && self.path == path
    }
}

/// What one of the owner's messages carried, by the row of the message log it became.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Sent {
    source: String,
    kind: wire::Kind,
    files: Vec<Export>,
    /// The recordings of a marked send, by their mark; none for the message's own text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    spoken: Vec<(Option<u32>, Export)>,
}

/// By the row it became.
impl Named for Sent {
    fn name(&self) -> &str {
        &self.source
    }
}

impl Sent {
    fn copies(&self) -> impl Iterator<Item = &Export> {
        let spoken = self.spoken.iter().map(|(_, copy)| copy);
        self.files.iter().chain(spoken)
    }

    /// Adds what the row is `known` to have carried, as other messages did that became it too.
    fn beside(&mut self, known: &Self) {
        let lacks = |one: &Self, other: &Self| {
            other.files.iter().any(|file| !one.files.contains(file))
                || other
                    .spoken
                    .iter()
                    .any(|spoken| !one.spoken.contains(spoken))
        };
        if !lacks(self, known) {
            return;
        }
        let more = lacks(known, self);
        let new = std::mem::replace(self, known.clone());
        for file in new.files {
            if !self.files.contains(&file) {
                self.files.push(file);
            }
        }
        for spoken in new.spoken {
            if !self.spoken.contains(&spoken) {
                self.spoken.push(spoken);
            }
        }
        if more {
            // An album has no player.
            let recorded = |file: &Export| file.path == Path::new(CLIP_PREFIX);
            self.kind = match self.files.iter().any(recorded) {
                true => wire::Kind::Text,
                false => wire::Kind::Album,
            };
        }
    }
}

/// What a row of the owner's draws of what it carried.
pub(crate) struct Carried {
    pub kind: wire::Kind,
    pub blobs: Vec<wire::BlobRef>,
    pub spoken: Vec<(Option<u32>, wire::BlobRef)>,
}

/// A subtitle track a video's export carries: what the app lists, and where
/// the agent sent it from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Track {
    pub sha: String,
    pub file_name: String,
    pub role: wire::SubtitleRole,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub source: PathBuf,
}

/// A reply's linked video that was not kept, and why: decided once, so the
/// reply renders the same on every delivery attempt.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ReplyRefusal {
    topic: String,
    anchor: String,
    path: PathBuf,
    reason: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    /// The number of the file with the changes since.
    #[serde(default)]
    changes: u64,
    #[serde(default)]
    blobs: BTreeMap<String, Meta>,
    #[serde(default)]
    exports: Rows<Export>,
    #[serde(default)]
    sent: Rows<Sent>,
    /// Files a history backfill could not keep, as they were then: not
    /// tried again while unchanged.
    #[serde(default)]
    refused: VecDeque<RefusedFile>,
    #[serde(default)]
    reply_refusals: VecDeque<ReplyRefusal>,
    /// Blob IDs of copies removed to stay within bounds, so they read as gone
    /// rather than unknown.
    #[serde(default)]
    removed: VecDeque<String>,
    /// The recordings, by hash, of each of the owner's messages that waits for its words: they stay
    /// whatever else needs room.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    awaited: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct RefusedFile {
    path: PathBuf,
    size: u64,
    modified_ns: i128,
}

/// What a reply's file was exported as.
#[derive(Debug, PartialEq)]
pub(crate) enum Exported {
    /// Still kept, with its blob ID.
    Kept(String),
    /// Its copy was removed: listed with `size: 0`, never pinned again.
    Gone(wire::BlobRef),
}

/// A video copied and checked, not yet in the store.
pub(crate) struct Staged {
    temporary: PathBuf,
    sha: String,
    meta: Meta,
}

impl Staged {
    /// The staged file, until it is committed.
    pub(crate) fn path(&self) -> &Path {
        &self.temporary
    }

    /// Its bytes.
    pub(crate) fn size(&self) -> u64 {
        self.meta.size
    }

    /// Names it, as its download is saved.
    pub(crate) fn named(mut self, name: String) -> Self {
        self.meta.name = Some(name);
        self
    }

    pub(crate) fn meta(&self) -> &Meta {
        &self.meta
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temporary);
    }
}

pub(crate) struct Store {
    directory: PathBuf,
    index: Index,
    /// None until the index is written whole again, as after a change that could not be saved.
    changes: Option<Changes>,
    /// The messages whose files were noted last, oldest first, each by its count.
    noted: VecDeque<(u64, Noted)>,
}

/// A message whose files are known since: its row of the message log may have gone out without them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Noted {
    pub topic: String,
    pub of: FilesOf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FilesOf {
    /// The final reply of this anchor.
    Reply(String),
    /// The owner's message that became the row of this request.
    Sent(String),
}

/// How many messages with files just noted are remembered.
const MAX_NOTED: usize = 32;

fn topic_key(topic: Option<&str>) -> String {
    topic.unwrap_or_default().to_owned()
}

pub(crate) fn blob_id(sha: &str) -> String {
    format!("{PREFIX}{}", &sha[..32])
}

/// The owner's voice recordings are kept like other copies, under IDs of their
/// own: the apps fetch and play them as the voice notes they sent, never as
/// an agent's audio file.
const CLIP_PREFIX: &str = "v-";

fn clip_id(sha: &str) -> String {
    format!("{CLIP_PREFIX}{}", &sha[..32])
}

/// A kept voice recording's ID.
pub(crate) fn is_clip(id: &str) -> bool {
    id.strip_prefix(CLIP_PREFIX)
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn is_pinned(id: &str) -> bool {
    id.strip_prefix(PREFIX)
        .is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn extension(mime: &str) -> &'static str {
    match mime {
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "audio/mp4" => "m4a",
        "audio/mpeg" => "mp3",
        "audio/wav" => "wav",
        "audio/flac" => "flac",
        "audio/ogg" => "ogg",
        "audio/webm" => "webm",
        "audio/aac" => "aac",
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "text/vtt" => "vtt",
        _ => "bin",
    }
}

use vendetta_protocol::now_ms_i64 as now_ms;

pub(crate) fn hex(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Store {
    pub(crate) fn open(directory: PathBuf) -> Result<Self> {
        vendetta_protocol_rt::private_state_directory(&directory)?;
        let mut index = read_or_none(&directory.join(INDEX))?
            .and_then(|bytes| serde_json::from_slice::<Index>(&bytes).ok())
            .unwrap_or_default();
        for change in Changes::read(&directory, index.changes)? {
            index.change(change);
        }
        let mut store = Self {
            directory,
            index,
            changes: None,
            noted: VecDeque::new(),
        };
        store.sweep();
        Ok(store)
    }

    /// Drops index entries without a file and files without an entry, as an
    /// interrupted pin leaves them.
    fn sweep(&mut self) {
        let directory = self.directory.clone();
        self.index
            .blobs
            .retain(|sha, meta| file_ok(&directory.join(file_name(sha, meta)), meta.size));
        // As a crash before the removal was saved leaves it.
        let shas = self.index.past_room("");
        self.index.change(Change::Removed { shas });
        self.index.forget_gone();
        // Unsaved, the files there are still what the index on the disk needs.
        if self.save().is_err() {
            return;
        }
        let changes = changes::name(self.index.changes);
        for entry in fs::read_dir(&self.directory)
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name == INDEX || name == changes {
                continue;
            }
            let known = name.split_once('.').is_some_and(|(sha, _)| {
                self.index
                    .blobs
                    .get(sha)
                    .is_some_and(|meta| file_name(sha, meta) == name)
            });
            if !known {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    /// Writes the index whole, with a new file for the changes from here on. Until it is written,
    /// the one before and its changes stay as they are.
    fn save(&mut self) -> Result<()> {
        let before = self.index.changes;
        let mut changes = Changes::create(&self.directory, before + 1)?;
        self.index.changes = before + 1;
        match save(&self.directory, &self.index) {
            Ok(whole) => changes.follow(whole),
            Err(error) => {
                self.index.changes = before;
                let _ = fs::remove_file(self.directory.join(changes::name(before + 1)));
                return Err(error);
            }
        }
        self.changes = Some(changes);
        // The index before may come back in a power cut until the folder is on the disk.
        if File::open(&self.directory)
            .and_then(|it| it.sync_all())
            .is_ok()
        {
            let _ = fs::remove_file(self.directory.join(changes::name(before)));
        }
        Ok(())
    }

    /// Makes a change once it is saved, and only then removes the files it makes room with.
    fn apply(&mut self, change: Change) -> Result<()> {
        match &self.changes {
            None => self.save()?,
            Some(changes) if changes.long() => {
                if let Err(error) = self.save() {
                    eprintln!("The media index goes on in its changes: {error:#}");
                }
            }
            Some(_) => {}
        }
        let about = change.about().to_owned();
        self.add(&change)?;
        self.index.change(change);
        let shas = self.index.past_room(&about);
        if shas.is_empty() {
            return Ok(());
        }
        let removal = Change::Removed { shas };
        if let Err(error) = self.add(&removal) {
            // The change itself is saved; the next one makes the room.
            eprintln!("No room was made for media: {error:#}");
            return Ok(());
        }
        for (sha, meta) in self.index.change(removal) {
            let _ = fs::remove_file(self.directory.join(file_name(&sha, &meta)));
        }
        self.index.forget_gone();
        Ok(())
    }

    fn add(&mut self, change: &Change) -> Result<()> {
        let changes = self.changes.as_mut().context("No media index")?;
        let added = changes.add(change);
        if added.is_err() {
            // Its line may be there in part: nothing may follow it.
            self.changes = None;
        }
        added
    }
}

/// A file's bytes, none where there is no file. Any other failure is one: what is there and not
/// read would be taken for nothing kept, and every copy removed.
fn read_or_none(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("Cannot read the media index"),
    }
}

/// Its size, once written.
fn save(directory: &Path, index: &Index) -> Result<u64> {
    let temporary = directory.join(format!(".index-{}.tmp", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let raw = serde_json::to_vec(index).context("Cannot save the media index")?;
    vendetta_protocol_rt::write_atomic(
        &temporary,
        &directory.join(INDEX),
        &raw,
        vendetta_protocol_rt::Atomic {
            sync_folder: false,
            ..vendetta_protocol_rt::Atomic::PRIVATE
        },
    )
    .context("Cannot save the media index")?;
    Ok(raw.len() as u64)
}

/// Adds the newest, and forgets the oldest past `most`.
fn push_within<T>(list: &mut VecDeque<T>, new: T, most: usize) {
    list.push_back(new);
    while list.len() > most {
        list.pop_front();
    }
}

impl Index {
    /// Makes a change, and returns the copies it removed.
    fn change(&mut self, change: Change) -> Vec<(String, Meta)> {
        match change {
            Change::Kept { sha, meta } => {
                self.blobs.insert(sha, meta);
            }
            Change::Shown { sha, topic, at_ms } => {
                if let Some(meta) = self.blobs.get_mut(&sha) {
                    meta.pinned_ms = at_ms;
                    meta.topics.retain(|known| *known != topic);
                    meta.topics.push(topic);
                    if meta.topics.len() > MAX_TOPICS {
                        meta.topics.remove(0);
                    }
                }
            }
            Change::Export(export) => self.exports.push(export),
            Change::Track {
                topic,
                anchor,
                video,
                track,
            } => {
                let of = |export: &Export| export.is_of(&topic, &anchor, &video);
                if let Some(export) = self.exports.newest_mut(&anchor, of) {
                    export.tracks.push(track);
                }
            }
            Change::Sent(sent) => {
                self.sent.remove(&sent.source);
                self.sent.push(sent);
            }
            Change::Refused(refused) => {
                self.refused.retain(|known| known.path != refused.path);
                push_within(&mut self.refused, refused, MAX_REFUSED);
            }
            Change::ReplyRefusal(refusal) => {
                push_within(&mut self.reply_refusals, refusal, MAX_REFUSED);
            }
            Change::AwaitWords { message, shas } => {
                self.awaited.insert(message, shas);
            }
            Change::HaveWords { message } => {
                self.awaited.remove(&message);
            }
            Change::Removed { shas } => {
                let mut removed = Vec::new();
                for sha in shas {
                    if let Some(meta) = self.blobs.remove(&sha) {
                        push_within(&mut self.removed, blob_id(&sha), MAX_GONE);
                        removed.push((sha, meta));
                    }
                }
                return removed;
            }
        }
        Vec::new()
    }

    /// The oldest copies but `keep` that must go for the rest to fit.
    fn past_room(&self, keep: &str) -> Vec<String> {
        let mut room: u64 = self.blobs.values().map(Meta::room).sum();
        if room <= MAX_TOTAL {
            return Vec::new();
        }
        let awaited: HashSet<&String> = self.awaited.values().flatten().collect();
        let mut oldest: Vec<(i64, &String)> = self
            .blobs
            .iter()
            .filter(|(sha, _)| sha.as_str() != keep && !awaited.contains(sha))
            .map(|(sha, meta)| (meta.pinned_ms, sha))
            .collect();
        oldest.sort_unstable();
        let mut old = Vec::new();
        for (_, sha) in oldest {
            if room <= MAX_TOTAL {
                break;
            }
            room -= self.blobs[sha].room();
            old.push(sha.clone());
        }
        old
    }

    /// Of what shows no kept copy, leaves the newest.
    fn forget_gone(&mut self) {
        let gone = |copy: &Export| !self.blobs.contains_key(&copy.sha);
        self.exports.keep_newest(MAX_GONE, gone);
        self.sent
            .keep_newest(MAX_GONE, |sent| sent.copies().all(gone));
    }
}

impl Store {
    /// A kept copy's full hash.
    pub(crate) fn sha(&self, id: &str) -> Option<String> {
        self.find(id).map(|(sha, _)| sha.clone())
    }

    fn find(&self, id: &str) -> Option<(&String, &Meta)> {
        let prefix = if is_pinned(id) {
            &id[PREFIX.len()..]
        } else if is_clip(id) {
            &id[CLIP_PREFIX.len()..]
        } else {
            return None;
        };
        self.index
            .blobs
            .range(prefix.to_owned()..)
            .next()
            .filter(|(sha, _)| sha.starts_with(prefix))
    }

    pub(crate) fn meta(&self, id: &str) -> Option<&Meta> {
        self.find(id).map(|(_, meta)| meta)
    }

    /// The private file of a kept copy.
    pub(crate) fn path(&self, id: &str) -> Option<PathBuf> {
        self.find(id)
            .map(|(sha, meta)| self.directory.join(file_name(sha, meta)))
    }

    pub(crate) fn blob_ref(&self, id: &str) -> Option<wire::BlobRef> {
        let (sha, meta) = self.find(id)?;
        let mut reference = reference(sha, meta);
        if is_clip(id) {
            reference.id = clip_id(sha);
        }
        Some(reference)
    }

    /// Whether a copy was shown in that chat.
    pub(crate) fn shown_in(&self, id: &str, topic: Option<&str>) -> bool {
        let topic = topic_key(topic);
        self.meta(id)
            .is_some_and(|meta| meta.topics.contains(&topic))
    }

    /// Opens a kept copy for reading, checking it is still the private file
    /// the index names.
    pub(crate) fn open_file(&self, id: &str) -> Option<(File, Meta)> {
        let (sha, meta) = self.find(id)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.directory.join(file_name(sha, meta)))
            .ok()?;
        let metadata = file.metadata().ok()?;
        (metadata.is_file()
            && metadata.uid() == vendetta_protocol_rt::process::uid()
            && metadata.len() == meta.size)
            .then(|| (file, meta.clone()))
    }

    /// Reads a kept image whole; videos stream instead.
    pub(crate) fn read_image(&self, id: &str) -> Option<(Vec<u8>, Meta)> {
        let (mut file, meta) = self.open_file(id)?;
        if !meta.mime.starts_with("image/") {
            return None;
        }
        let mut bytes = Vec::with_capacity(meta.size as usize);
        Read::by_ref(&mut file)
            .take(vendetta_media::MAX_IMAGE_BYTES as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 == meta.size).then_some((bytes, meta))
    }

    /// Reads an owner's kept voice recording whole, as transcription and the
    /// apps take it.
    pub(crate) fn read_clip(&self, id: &str) -> Option<(Vec<u8>, Meta)> {
        if !is_clip(id) {
            return None;
        }
        let (mut file, meta) = self.open_file(id)?;
        if !(meta.owner && meta.mime.starts_with("audio/")) {
            return None;
        }
        let mut bytes = Vec::with_capacity(meta.size as usize);
        Read::by_ref(&mut file)
            .take(vendetta_transcription::MAX_AUDIO_BYTES as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 == meta.size).then_some((bytes, meta))
    }

    /// The clips `ids` stay until the owner's `message` has their words ([`Self::have_words`]).
    pub(crate) fn await_words(&mut self, message: &str, ids: &[String]) -> Result<()> {
        let shas = ids.iter().filter(|id| is_clip(id));
        let shas: Vec<String> = shas
            .filter_map(|id| Some(self.find(id)?.0.clone()))
            .collect();
        if shas.is_empty() || self.index.awaited.get(message) == Some(&shas) {
            return Ok(());
        }
        self.apply(Change::AwaitWords {
            message: message.to_owned(),
            shas,
        })
    }

    /// `message` has its words, or never gets them: its clips stay as long as any other copy.
    pub(crate) fn have_words(&mut self, message: &str) -> Result<()> {
        if !self.index.awaited.contains_key(message) {
            return Ok(());
        }
        self.apply(Change::HaveWords {
            message: message.to_owned(),
        })
    }

    pub(crate) fn awaiting_words(&self) -> Vec<String> {
        self.index.awaited.keys().cloned().collect()
    }

    /// Keeps an owner's voice recording, a voice note or a marked send's clip,
    /// or finds it kept, and notes the chat it shows in: it replays as long as
    /// any other copy shows.
    pub(crate) fn pin_clip(
        &mut self,
        bytes: &[u8],
        mime: &str,
        name: Option<String>,
        duration: Option<u32>,
        topic: Option<&str>,
    ) -> Result<String> {
        ensure!(
            mime.starts_with("audio/") && bytes.len() <= vendetta_transcription::MAX_AUDIO_BYTES,
            "Not a voice recording"
        );
        let sha = hex(&Sha256::digest(bytes));
        let id = clip_id(&sha);
        if self.index.blobs.contains_key(&sha) {
            self.commit_known(&sha, topic)?;
            return Ok(id);
        }
        let staged = Staged {
            temporary: self.temporary()?,
            sha,
            meta: Meta {
                mime: mime.to_owned(),
                size: bytes.len() as u64,
                width: 0,
                height: 0,
                duration_ms: duration.map(|seconds| seconds.saturating_mul(1000)),
                frame_rate: None,
                name,
                cues: None,
                topics: Vec::new(),
                owner: true,
                pinned_ms: now_ms(),
            },
        };
        write_new(&staged.temporary, bytes)?;
        self.commit(staged, topic)?;
        Ok(id)
    }

    /// Keeps an image, or finds it kept, and notes the chat it shows in.
    pub(crate) fn pin_image(
        &mut self,
        image: &vendetta_media::Image,
        name: Option<String>,
        topic: Option<&str>,
        owner: bool,
    ) -> Result<String> {
        let bytes = image.bytes();
        let sha = hex(&Sha256::digest(bytes));
        let meta = Meta {
            mime: image.mime().into(),
            size: bytes.len() as u64,
            width: image.width() as u32,
            height: image.height() as u32,
            duration_ms: None,
            frame_rate: None,
            name,
            cues: None,
            topics: Vec::new(),
            owner,
            pinned_ms: now_ms(),
        };
        if !self.index.blobs.contains_key(&sha) {
            let temporary = self.temporary()?;
            let staged = Staged {
                temporary,
                sha,
                meta,
            };
            write_new(&staged.temporary, bytes)?;
            return self.commit(staged, topic);
        }
        self.commit_known(&sha, topic)
    }

    /// Keeps a normalized subtitle track, or finds it kept, and notes the chat.
    pub(crate) fn pin_track(
        &mut self,
        vtt: &str,
        name: &str,
        cues: u32,
        topic: Option<&str>,
    ) -> Result<String> {
        let bytes = vtt.as_bytes();
        let sha = hex(&Sha256::digest(bytes));
        if self.index.blobs.contains_key(&sha) {
            return self.commit_known(&sha, topic);
        }
        let staged = Staged {
            temporary: self.temporary()?,
            sha,
            meta: Meta {
                mime: "text/vtt".into(),
                size: bytes.len() as u64,
                width: 0,
                height: 0,
                duration_ms: None,
                frame_rate: None,
                name: Some(name.to_owned()),
                cues: Some(cues),
                topics: Vec::new(),
                owner: false,
                pinned_ms: now_ms(),
            },
        };
        write_new(&staged.temporary, bytes)?;
        self.commit(staged, topic)
    }

    /// Adds a track to the newest export of a reply's video, once by name.
    pub(crate) fn add_track(
        &mut self,
        topic: Option<&str>,
        anchor: &str,
        video: &Path,
        track: Track,
    ) -> Result<()> {
        let topic = topic_key(topic);
        let exports = self.index.exports.named(anchor);
        let export = exports
            .rev()
            .find(|export| export.is_of(&topic, anchor, video))
            .context("The video was not kept")?;
        let mut known = export.tracks.iter();
        if known.any(|known| known.file_name == track.file_name) {
            return Ok(());
        }
        self.apply(Change::Track {
            topic,
            anchor: anchor.to_owned(),
            video: video.to_owned(),
            track,
        })
    }

    /// The tracks a reply's video carries.
    pub(crate) fn tracks(&self, topic: Option<&str>, anchor: &str, video: &Path) -> Vec<Track> {
        let topic = topic_key(topic);
        self.index
            .exports
            .named(anchor)
            .rev()
            .find(|export| export.is_of(&topic, anchor, video))
            .map(|export| export.tracks.clone())
            .unwrap_or_default()
    }

    /// Tracks as the app lists them: a removed copy has no cues.
    pub(crate) fn subtitles(&self, tracks: &[Track]) -> Vec<wire::Subtitle> {
        tracks
            .iter()
            .map(|track| wire::Subtitle {
                id: blob_id(&track.sha),
                file_name: track.file_name.clone(),
                role: track.role,
                label: track.label.clone(),
                language: track.language.clone(),
                cues: self
                    .index
                    .blobs
                    .get(&track.sha)
                    .and_then(|meta| meta.cues)
                    .unwrap_or(0),
            })
            .collect()
    }

    /// What a reply's exported file shows: its copy, or `size: 0` once
    /// removed, a video with its tracks.
    pub(crate) fn export_ref(
        &self,
        topic: Option<&str>,
        anchor: &str,
        path: &Path,
    ) -> Option<wire::BlobRef> {
        let mut reference = match self.exported(topic, anchor, path)? {
            Exported::Kept(id) => self.blob_ref(&id)?,
            Exported::Gone(reference) => reference,
        };
        reference.subtitles = self.subtitles(&self.tracks(topic, anchor, path));
        Some(reference)
    }

    /// A track a video showed in this chat, by the video's and track's IDs.
    pub(crate) fn track_of(&self, topic: Option<&str>, video: &str, track: &str) -> Option<Track> {
        let topic = topic_key(topic);
        self.index
            .exports
            .iter()
            .rev()
            .filter(|export| export.topic == topic && blob_id(&export.sha) == video)
            .flat_map(|export| export.tracks.iter())
            .find(|known| blob_id(&known.sha) == track)
            .cloned()
    }

    /// A kept track's normalized WebVTT.
    pub(crate) fn read_track(&self, id: &str) -> Option<String> {
        let (mut file, meta) = self.open_file(id)?;
        if meta.mime != "text/vtt" {
            return None;
        }
        let mut text = String::new();
        Read::by_ref(&mut file)
            .take(2 * vendetta_media::subtitles::MAX_BYTES as u64)
            .read_to_string(&mut text)
            .ok()?;
        (text.len() as u64 == meta.size).then_some(text)
    }

    fn temporary(&self) -> Result<PathBuf> {
        let suffix = hex(&crate::random_bytes::<8>()?);
        Ok(self.directory.join(format!(".pin-{suffix}.tmp")))
    }

    /// Copies a linked video into a private file here, hashing it, and checks
    /// the copy. Runs without the store, which only `commit` needs.
    /// Copies and hashes a linked video or audio file, then reads the copy
    /// as its link's kind says, so what is checked is what is kept.
    pub(crate) fn stage_media(
        directory: &Path,
        source: &Path,
        kind: video::Linked,
    ) -> Result<Staged, Refusal> {
        Self::stage_media_as(directory, source, source, kind)
    }

    /// Copies and hashes `source` into a private file here, checking it as
    /// `kind` under `named` (so temporary files staged from another machine
    /// still probe and name by the original link's path).
    pub(crate) fn stage_media_as(
        directory: &Path,
        source: &Path,
        named: &Path,
        kind: video::Linked,
    ) -> Result<Staged, Refusal> {
        let (mut file, before) = if kind == video::Linked::File {
            video::open_within(
                source,
                vendetta_media::file::MAX_FILE_BYTES,
                Refusal::FileTooLarge,
            )?
        } else {
            video::open(source)?
        };
        let suffix = crate::random_bytes::<8>().map_err(|_| Refusal::Unreadable)?;
        let staged = Staged {
            temporary: directory.join(format!(".pin-{}.tmp", hex(&suffix))),
            sha: String::new(),
            meta: Meta {
                mime: String::new(),
                size: 0,
                width: 0,
                height: 0,
                duration_ms: None,
                frame_rate: None,
                name: named
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned),
                cues: None,
                topics: Vec::new(),
                owner: false,
                pinned_ms: now_ms(),
            },
        };
        let mut output = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&staged.temporary)
            .map_err(|_| Refusal::Unreadable)?;
        let mut digest = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        let mut total = 0u64;
        loop {
            let read = file.read(&mut buffer).map_err(|_| Refusal::Unreadable)?;
            if read == 0 {
                break;
            }
            total += read as u64;
            if total > video::MAX_VIDEO_BYTES {
                return Err(Refusal::TooLarge);
            }
            digest.update(&buffer[..read]);
            output
                .write_all(&buffer[..read])
                .map_err(|_| Refusal::Unreadable)?;
        }
        let after = file.metadata().map_err(|_| Refusal::Unreadable)?;
        let unchanged = before.dev() == after.dev()
            && before.ino() == after.ino()
            && before.len() == after.len()
            && before.mtime() == after.mtime()
            && before.mtime_nsec() == after.mtime_nsec()
            && total == before.len();
        if !unchanged {
            return Err(Refusal::Unreadable);
        }
        output.sync_all().map_err(|_| Refusal::Unreadable)?;
        output
            .seek(SeekFrom::Start(0))
            .map_err(|_| Refusal::Unreadable)?;
        let mut staged = staged;
        staged.sha = hex(&digest.finalize());
        staged.meta.size = total;
        if kind == video::Linked::File {
            staged.meta.mime = vendetta_media::file::probe(named, &mut output, total)
                .map_err(|_| Refusal::UnsupportedFile)?
                .into();
            return Ok(staged);
        }
        let probed = video::probe_linked(kind, &mut output, total).map_err(|_| match kind {
            video::Linked::Video | video::Linked::Subtitles | video::Linked::File => {
                Refusal::Unsupported
            }
            video::Linked::Audio => Refusal::UnsupportedAudio,
        })?;
        match probed {
            video::Probed::Video(info) => {
                staged.meta.mime = info.mime.into();
                staged.meta.width = info.width;
                staged.meta.height = info.height;
                staged.meta.duration_ms = Some(info.duration_ms);
                staged.meta.frame_rate = info.frame_rate;
            }
            video::Probed::Audio(info) => {
                staged.meta.mime = info.mime.into();
                staged.meta.duration_ms = Some(info.duration_ms);
            }
        }
        Ok(staged)
    }

    /// Hashes an owner's upload in place and, for a video, checks it as a
    /// linked video is checked once copied.
    pub(crate) fn check_upload(
        path: &Path,
        video: bool,
        mime: &str,
        file_name: Option<String>,
    ) -> Result<(String, Meta)> {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .context("The upload is unreadable")?;
        let total = file.metadata().context("The upload is unreadable")?.len();
        ensure!(
            total > 0 && total <= video::MAX_VIDEO_BYTES,
            "Uploads must be at most 256 MiB"
        );
        let mut digest = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        loop {
            let read = file.read(&mut buffer).context("The upload is unreadable")?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        let mut meta = Meta {
            mime: mime.to_owned(),
            size: total,
            width: 0,
            height: 0,
            duration_ms: None,
            frame_rate: None,
            name: file_name,
            cues: None,
            topics: Vec::new(),
            owner: true,
            pinned_ms: now_ms(),
        };
        if video {
            file.seek(SeekFrom::Start(0))?;
            let info = match video::probe_linked(video::Linked::Video, &mut file, total) {
                Ok(video::Probed::Video(info)) => info,
                _ => anyhow::bail!(
                    "Videos must be MP4 or MOV, H.264 or HEVC, with AAC audio or none"
                ),
            };
            meta.mime = info.mime.into();
            meta.width = info.width;
            meta.height = info.height;
            meta.duration_ms = Some(info.duration_ms);
            meta.frame_rate = info.frame_rate;
        }
        Ok((hex(&digest.finalize()), meta))
    }

    /// A checked upload staged to keep: linked here, so the upload itself
    /// may go or be sent again.
    pub(crate) fn stage_upload(
        directory: &Path,
        path: &Path,
        sha: &str,
        meta: &Meta,
    ) -> Result<Staged> {
        let suffix = hex(&crate::random_bytes::<8>()?);
        let temporary = directory.join(format!(".pin-{suffix}.tmp"));
        if fs::hard_link(path, &temporary).is_err() {
            let mut source = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)
                .context("The upload is gone")?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&temporary)
                .context("Cannot keep the video")?;
            std::io::copy(&mut source, &mut output).context("Cannot keep the video")?;
            output.sync_all()?;
        }
        let staged = Staged {
            temporary,
            sha: sha.to_owned(),
            meta: Meta {
                pinned_ms: now_ms(),
                ..meta.clone()
            },
        };
        let size = fs::metadata(&staged.temporary)
            .context("The upload is gone")?
            .len();
        ensure!(size == meta.size, "The upload changed");
        Ok(staged)
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    /// Moves a staged copy in, or keeps the one already here, notes the chat,
    /// and removes the oldest others past the bounds.
    pub(crate) fn commit(&mut self, mut staged: Staged, topic: Option<&str>) -> Result<String> {
        if self.index.blobs.contains_key(&staged.sha) {
            let sha = staged.sha.clone();
            return self.commit_known(&sha, topic);
        }
        let target = self.directory.join(file_name(&staged.sha, &staged.meta));
        let result = (|| -> Result<String> {
            fs::rename(&staged.temporary, &target).context("Cannot keep the media copy")?;
            File::open(&self.directory)?.sync_all()?;
            let sha = staged.sha.clone();
            let id = blob_id(&sha);
            let mut meta = std::mem::replace(&mut staged.meta, empty_meta());
            meta.pinned_ms = now_ms();
            meta.topics.push(topic_key(topic));
            self.apply(Change::Kept { sha, meta })?;
            Ok(id)
        })();
        if result.is_err() {
            // The index never named it: no file is left behind.
            let _ = fs::remove_file(&target);
        }
        result
    }

    fn commit_known(&mut self, sha: &str, topic: Option<&str>) -> Result<String> {
        self.apply(Change::Shown {
            sha: sha.to_owned(),
            topic: topic_key(topic),
            at_ms: now_ms(),
        })?;
        Ok(blob_id(sha))
    }

    /// What a reply's file was exported as, by chat, reply anchor, and the
    /// resolved path.
    pub(crate) fn exported(
        &self,
        topic: Option<&str>,
        anchor: &str,
        path: &Path,
    ) -> Option<Exported> {
        let topic = topic_key(topic);
        let mut exports = self.index.exports.named(anchor).rev();
        let export = exports.find(|export| export.is_of(&topic, anchor, path))?;
        Some(match self.index.blobs.get(&export.sha) {
            Some(_) => Exported::Kept(blob_id(&export.sha)),
            None => Exported::Gone(gone(export)),
        })
    }

    /// All a reply's files that were kept, as [`Self::export_ref`] shows each: as the reply `names`
    /// them, whose relative paths are given from `/`, then the others as they were copied.
    pub(crate) fn reply_files(
        &self,
        topic: Option<&str>,
        anchor: &str,
        names: impl FnOnce() -> Vec<PathBuf>,
    ) -> Vec<wire::BlobRef> {
        let key = topic_key(topic);
        let exports = self.index.exports.named(anchor);
        let mut paths: Vec<&Path> = Vec::new();
        for export in exports.filter(|export| export.topic == key) {
            if !paths.contains(&&*export.path) {
                paths.push(&export.path);
            }
        }
        // A conversion may be done after what the reply names later.
        if paths.len() > 1 {
            let names = names();
            paths.sort_by_key(|path| {
                let mut names = names.iter().map(|it| it.strip_prefix("/").unwrap_or(it));
                (names.position(|name| path.ends_with(name))).unwrap_or(usize::MAX)
            });
        }
        let files = paths.into_iter();
        files
            .filter_map(|path| self.export_ref(topic, anchor, path))
            .collect()
    }

    /// Notes what the owner's `message` carried under the row `source` it became, as far as it is
    /// kept here, beside what others carried that became it too. The row shows as a `kind`.
    pub(crate) fn record_sent(
        &mut self,
        source: &str,
        message: &wire::Message,
        kind: wire::Kind,
    ) -> Result<()> {
        let topic = message.topic.as_deref();
        let copy = |blob: &wire::BlobRef| {
            let copy = self.copy(topic, source, Path::new(""), &blob.id).ok()?;
            // A recording is told from a file by the name it is asked by.
            let path = PathBuf::from(if is_clip(&blob.id) { CLIP_PREFIX } else { "" });
            Some(Export { path, ..copy })
        };
        let spoken = message.spoken.iter();
        let mut sent = Sent {
            source: source.to_owned(),
            kind,
            files: message.blobs.iter().filter_map(copy).collect(),
            spoken: spoken
                .filter_map(|spoken| Some((spoken.mark, copy(spoken.blob.as_ref()?)?)))
                .collect(),
        };
        if sent.files.is_empty() && sent.spoken.is_empty() {
            return Ok(());
        }
        let known = self.index.sent.named(source).next();
        if let Some(known) = known {
            sent.beside(known);
            if *known == sent {
                return Ok(());
            }
        }
        self.apply(Change::Sent(sent))?;
        self.note(topic, FilesOf::Sent(source.to_owned()));
        Ok(())
    }

    /// What the owner's message carried that became the row `source`: a removed copy has `size: 0`.
    pub(crate) fn carried(&self, source: &str) -> Option<Carried> {
        let sent = self.index.sent.named(source).next()?;
        let shown = |copy: &Export| {
            let clip = copy.path == Path::new(CLIP_PREFIX);
            let id = if clip { clip_id } else { blob_id }(&copy.sha);
            let mut reference = self.blob_ref(&id).unwrap_or_else(|| gone(copy));
            reference.id = id;
            if clip {
                // Its seconds, as the live message has them.
                let length = reference.duration_ms.take();
                reference.duration = length.map(|ms| ms.div_ceil(1000));
            }
            reference
        };
        let spoken = sent.spoken.iter();
        Some(Carried {
            kind: sent.kind,
            blobs: sent.files.iter().map(shown).collect(),
            spoken: spoken.map(|(mark, copy)| (*mark, shown(copy))).collect(),
        })
    }

    /// Whether a blob ID names a copy that was kept and since removed, as
    /// opposed to one never kept here.
    pub(crate) fn was_removed(&self, id: &str) -> bool {
        self.find(id).is_none()
            && (self.index.removed.iter().any(|removed| removed == id)
                || self
                    .index
                    .exports
                    .iter()
                    .any(|export| blob_id(&export.sha) == id))
            || self.find(id).is_none() && {
                let copies = self.index.sent.iter().flat_map(Sent::copies);
                copies
                    .map(|copy| &copy.sha)
                    .any(|sha| blob_id(sha) == id || clip_id(sha) == id)
            }
    }

    /// Why a reply's linked video was not kept, when it was decided so.
    pub(crate) fn reply_refusal(
        &self,
        topic: Option<&str>,
        anchor: &str,
        path: &Path,
    ) -> Option<Refusal> {
        let topic = topic_key(topic);
        self.index
            .reply_refusals
            .iter()
            .rev()
            .find(|refusal| {
                refusal.topic == topic && refusal.anchor == anchor && refusal.path == path
            })
            .and_then(|refusal| Refusal::from_code(&refusal.reason))
    }

    /// The replies' videos whose conversion was waiting or running when the
    /// last decision about them was taken: `(topic, anchor, path)`.
    pub(crate) fn converting(&self) -> Vec<(Option<String>, String, PathBuf)> {
        let mut seen = std::collections::HashSet::new();
        let mut found = Vec::new();
        for refusal in self.index.reply_refusals.iter().rev() {
            if !seen.insert((&refusal.topic, &refusal.anchor, &refusal.path)) {
                continue;
            }
            if refusal.reason == Refusal::Converting.code() {
                found.push((
                    Some(refusal.topic.clone()).filter(|topic| !topic.is_empty()),
                    refusal.anchor.clone(),
                    refusal.path.clone(),
                ));
            }
        }
        found
    }

    pub(crate) fn record_reply_refusal(
        &mut self,
        topic: Option<&str>,
        anchor: &str,
        path: &Path,
        refusal: Refusal,
    ) -> Result<()> {
        let refusal = ReplyRefusal {
            topic: topic_key(topic),
            anchor: anchor.to_owned(),
            path: path.to_owned(),
            reason: refusal.code().to_owned(),
        };
        self.apply(Change::ReplyRefusal(refusal))
    }

    /// The bytes of the videos and audio files a reply kept so far.
    pub(crate) fn reply_bytes(&self, topic: Option<&str>, anchor: &str) -> u64 {
        let topic = topic_key(topic);
        self.index
            .exports
            .named(anchor)
            .filter(|export| {
                export.topic == topic
                    && (export.mime.starts_with("video/") || export.mime.starts_with("audio/"))
            })
            .map(|export| export.size)
            .sum()
    }

    /// Removes a copy as eviction would.
    #[cfg(test)]
    pub(crate) fn remove(&mut self, id: &str) {
        let sha = self.find(id).expect("kept").0.clone();
        self.index.blobs.remove(&sha);
        self.index.removed.push_back(blob_id(&sha));
        self.save().unwrap();
    }

    /// Whether a history backfill already found this file, as it is now,
    /// unfit to keep.
    pub(crate) fn was_refused(&self, path: &Path, size: u64, modified_ns: i128) -> bool {
        self.index.refused.iter().any(|refused| {
            refused.path == path && refused.size == size && refused.modified_ns == modified_ns
        })
    }

    pub(crate) fn record_refused(
        &mut self,
        path: &Path,
        size: u64,
        modified_ns: i128,
    ) -> Result<()> {
        let refused = RefusedFile {
            path: path.to_owned(),
            size,
            modified_ns,
        };
        self.apply(Change::Refused(refused))
    }

    /// The file a copy was last exported from, in that chat if it was there.
    pub(crate) fn source(&self, id: &str, topic: Option<&str>) -> Option<PathBuf> {
        let (sha, _) = self.find(id)?;
        let topic = topic_key(topic);
        let exports = || {
            self.index
                .exports
                .iter()
                .rev()
                .filter(|export| export.sha == *sha)
        };
        exports()
            .find(|export| export.topic == topic)
            .or_else(|| exports().next())
            .map(|export| export.path.clone())
    }

    pub(crate) fn record_export(
        &mut self,
        topic: Option<&str>,
        anchor: &str,
        path: &Path,
        id: &str,
    ) -> Result<()> {
        let export = self.copy(topic, anchor, path, id)?;
        let same = |known: &Export| {
            Export {
                tracks: Vec::new(),
                ..known.clone()
            } == export
        };
        if self.index.exports.named(anchor).any(same) {
            return Ok(());
        }
        self.apply(Change::Export(export))?;
        self.note(topic, FilesOf::Reply(anchor.to_owned()));
        Ok(())
    }

    /// Has the row of the reply `anchor` go out again: what it shows was just kept.
    pub(crate) fn note_reply(&mut self, topic: &str, anchor: &str) {
        self.note(Some(topic), FilesOf::Reply(anchor.to_owned()));
    }

    fn note(&mut self, topic: Option<&str>, of: FilesOf) {
        let Some(topic) = topic else {
            return;
        };
        let count = self.noted.back().map_or(0, |(count, _)| *count) + 1;
        let noted = Noted {
            topic: topic.to_owned(),
            of,
        };
        self.noted.retain(|(_, known)| *known != noted);
        self.noted.push_back((count, noted));
        if self.noted.len() > MAX_NOTED {
            self.noted.pop_front();
        }
    }

    /// The messages whose files were noted last, each by a count that only grows.
    pub(crate) fn noted(&self) -> Vec<(u64, Noted)> {
        self.noted.iter().cloned().collect()
    }

    /// What to list of a kept copy, also once it is gone.
    fn copy(&self, topic: Option<&str>, anchor: &str, path: &Path, id: &str) -> Result<Export> {
        let (sha, meta) = self.find(id).context("Unknown media copy")?;
        Ok(Export {
            topic: topic_key(topic),
            anchor: anchor.to_owned(),
            path: path.to_owned(),
            sha: sha.clone(),
            mime: meta.mime.clone(),
            width: meta.width,
            height: meta.height,
            duration_ms: meta.duration_ms,
            frame_rate: meta.frame_rate,
            name: meta.name.clone(),
            size: meta.size,
            tracks: Vec::new(),
        })
    }
}

/// A removed copy, as lists still name it.
fn gone(export: &Export) -> wire::BlobRef {
    wire::BlobRef {
        id: blob_id(&export.sha),
        mime: export.mime.clone(),
        size: 0,
        width: visual(&export.mime).then_some(export.width),
        height: visual(&export.mime).then_some(export.height),
        file_name: export.name.clone(),
        duration: None,
        subtitles: Vec::new(),
        duration_ms: export.duration_ms,
        frame_rate: export.frame_rate,
    }
}

fn empty_meta() -> Meta {
    Meta {
        mime: String::new(),
        size: 0,
        width: 0,
        height: 0,
        duration_ms: None,
        frame_rate: None,
        name: None,
        cues: None,
        topics: Vec::new(),
        owner: false,
        pinned_ms: 0,
    }
}

fn file_name(sha: &str, meta: &Meta) -> String {
    format!("{sha}.{}", extension(&meta.mime))
}

/// Whether a copy has a picture: audio and documents have no width or height.
fn visual(mime: &str) -> bool {
    mime.starts_with("image/") || mime.starts_with("video/") || mime == "text/vtt"
}

fn reference(sha: &str, meta: &Meta) -> wire::BlobRef {
    wire::BlobRef {
        id: blob_id(sha),
        mime: meta.mime.clone(),
        size: meta.size.min(u64::from(u32::MAX)) as u32,
        width: visual(&meta.mime).then_some(meta.width),
        height: visual(&meta.mime).then_some(meta.height),
        file_name: meta.name.clone(),
        duration: None,
        subtitles: Vec::new(),
        duration_ms: meta.duration_ms,
        frame_rate: meta.frame_rate,
    }
}

fn file_ok(path: &Path, size: u64) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_file()
            && metadata.uid() == vendetta_protocol_rt::process::uid()
            && metadata.len() == size
    })
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .context("Cannot create the media copy")?;
    file.write_all(bytes)?;
    file.sync_all()?;
    ensure!(
        file.metadata()?.len() == bytes.len() as u64,
        "The media copy changed while being written"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    pub(crate) fn png(width: u32, height: u32, shade: u8) -> vendetta_media::Image {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(png::ColorType::Grayscale);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&vec![shade; (width * height) as usize])
                .unwrap();
        }
        vendetta_media::Image::from_bytes(bytes).unwrap()
    }

    fn fixture() -> PathBuf {
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny.mp4")
    }

    #[test]
    fn pins_by_content_privately_and_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        let mut store = Store::open(root.clone()).unwrap();
        let image = png(4, 3, 9);
        let id = store
            .pin_image(&image, Some("plot.png".into()), Some("7"), false)
            .unwrap();
        assert!(is_pinned(&id));
        assert_eq!(store.pin_image(&image, None, None, false).unwrap(), id);
        assert!(store.shown_in(&id, Some("7")) && store.shown_in(&id, None));
        assert!(!store.shown_in(&id, Some("8")));
        let (bytes, meta) = store.read_image(&id).unwrap();
        assert_eq!(bytes, image.bytes());
        assert_eq!(
            (meta.width, meta.height, meta.mime.as_str()),
            (4, 3, "image/png")
        );
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&store.path(&id).unwrap()), 0o600);
        assert_eq!(mode(&root.join(INDEX)), 0o600);

        // An agent video: staged outside the lock, kept under its hash.
        let source = dir.path().join("intro.mp4");
        fs::copy(fixture(), &source).unwrap();
        let staged =
            Store::stage_media(&root, &source, vendetta_media::video::Linked::Video).unwrap();
        let video = store.commit(staged, Some("7")).unwrap();
        let reference = store.blob_ref(&video).unwrap();
        assert_eq!(
            (reference.mime.as_str(), reference.width, reference.height),
            ("video/mp4", Some(160), Some(90))
        );
        assert_eq!(reference.file_name.as_deref(), Some("intro.mp4"));
        assert_eq!(reference.frame_rate, Some(10.0));
        assert!(store.read_image(&video).is_none());
        store
            .record_export(Some("7"), "a1", &source, &video)
            .unwrap();

        // The agent rewrites its file: the copy stays what was shown.
        fs::write(&source, b"changed").unwrap();
        drop(store);
        fs::write(root.join(".pin-stale.tmp"), b"x").unwrap();
        fs::write(root.join("deadbeef.mp4"), b"x").unwrap();
        let store = Store::open(root.clone()).unwrap();
        assert!(!root.join(".pin-stale.tmp").exists() && !root.join("deadbeef.mp4").exists());
        assert_eq!(
            store.exported(Some("7"), "a1", &source),
            Some(Exported::Kept(video.clone()))
        );
        assert_eq!(store.exported(Some("8"), "a1", &source), None);
        let (mut file, meta) = store.open_file(&video).unwrap();
        let mut copy = Vec::new();
        file.read_to_end(&mut copy).unwrap();
        assert_eq!(copy, fs::read(fixture()).unwrap());
        assert_eq!(meta.duration_ms, reference.duration_ms);
        assert_eq!(meta.frame_rate, Some(10.0));
        assert_eq!(store.source(&video, Some("9")), Some(source.clone()));
        assert_eq!(store.source(&id, Some("7")), None);
    }

    #[test]
    fn refuses_what_is_not_a_playable_video() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        Store::open(root.clone()).unwrap();
        let text = dir.path().join("notes.mp4");
        fs::write(&text, b"not a video at all").unwrap();
        assert_eq!(
            Store::stage_media(&root, &text, vendetta_media::video::Linked::Video).err(),
            Some(Refusal::Unsupported)
        );
        assert_eq!(
            Store::stage_media(
                &root,
                &dir.path().join("missing.mp4"),
                vendetta_media::video::Linked::Video
            )
            .err(),
            Some(Refusal::Unreadable)
        );
        // Nothing staged is left behind.
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    }

    #[test]
    fn keeps_a_linked_document_only_when_it_is_what_its_name_says() {
        use vendetta_media::video::Linked;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        let mut store = Store::open(root.clone()).unwrap();
        let pdf = dir.path().join("Intro-Meeting-Plan.pdf");
        fs::write(&pdf, b"%PDF-1.7\n1 0 obj\n").unwrap();
        let staged = Store::stage_media(&root, &pdf, Linked::File).unwrap();
        let id = store.commit(staged, Some("7")).unwrap();
        let reference = store.blob_ref(&id).unwrap();
        assert_eq!(reference.mime, "application/pdf");
        assert_eq!(reference.size, 17);
        assert_eq!(
            reference.file_name.as_deref(),
            Some("Intro-Meeting-Plan.pdf")
        );
        assert_eq!((reference.width, reference.duration_ms), (None, None));
        // A page named as a PDF stays a link.
        let fake = dir.path().join("page.pdf");
        fs::write(&fake, b"<html><script>").unwrap();
        assert_eq!(
            Store::stage_media(&root, &fake, Linked::File).err(),
            Some(Refusal::UnsupportedFile)
        );
        // Past the bound, nothing is copied.
        let big = dir.path().join("big.txt");
        let file = File::create(&big).unwrap();
        file.set_len(vendetta_media::file::MAX_FILE_BYTES + 1)
            .unwrap();
        assert_eq!(
            Store::stage_media(&root, &big, Linked::File).err(),
            Some(Refusal::FileTooLarge)
        );
    }

    #[test]
    fn a_failed_save_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        let mut store = Store::open(root.clone()).unwrap();
        let first = store
            .pin_image(&png(2, 2, 1), None, Some("7"), false)
            .unwrap();
        // The index cannot be written: every change must fail whole.
        store.changes = None;
        fs::remove_file(root.join(INDEX)).unwrap();
        fs::create_dir(root.join(INDEX)).unwrap();
        assert!(
            store
                .pin_image(&png(2, 2, 1), None, Some("8"), false)
                .is_err()
        );
        assert!(
            !store.shown_in(&first, Some("8")),
            "a failed save noted the chat"
        );
        assert!(
            store
                .pin_image(&png(3, 3, 1), None, Some("7"), false)
                .is_err()
        );
        assert_eq!(store.index.blobs.len(), 1);
        let files: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        // The index, the changes before, and the first picture.
        assert_eq!(files.len(), 3, "a failed pin left its file: {files:?}");
        assert!(
            store
                .record_export(Some("7"), "a", Path::new("/x.png"), &first)
                .is_err()
        );
        assert!(store.index.exports.iter().next().is_none());
    }

    /// Whatever needs room, a recording stays until its message has its words, over a restart too.
    #[test]
    fn a_recording_stays_until_its_message_has_its_words() {
        let dir = tempfile::tempdir().unwrap();
        let directory = dir.path().join("media");
        let mut store = Store::open(directory.clone()).unwrap();
        let clip = |store: &mut Store, bytes: &[u8]| {
            let id = store.pin_clip(bytes, "audio/wav", None, Some(1), None);
            id.unwrap()
        };
        let (kept, other) = (clip(&mut store, b"kept"), clip(&mut store, b"other"));
        store.await_words("7", std::slice::from_ref(&kept)).unwrap();
        // Newer ones up to the bound, then one more, which needs room.
        let fill = |store: &mut Store, last: &[u8]| {
            let blobs = &mut store.index.blobs;
            let mut newer = blobs.values().next().unwrap().clone();
            newer.pinned_ms += 60_000;
            newer.size = MAX_TOTAL / 8;
            blobs.extend((0..8).map(|at| (format!("{at:064x}"), newer.clone())));
            clip(store, last);
        };
        fill(&mut store, b"one");
        assert!(store.read_clip(&kept).is_some() && store.read_clip(&other).is_none());
        let mut store = Store::open(directory).unwrap();
        assert_eq!(store.awaiting_words(), ["7"]);
        store.have_words("7").unwrap();
        assert!(store.read_clip(&kept).is_some() && store.awaiting_words().is_empty());
        fill(&mut store, b"two");
        assert!(store.read_clip(&kept).is_none());
    }

    /// Makes what is kept the oldest, and adds copies of `size` bytes no file has.
    fn fill(store: &mut Store, named: std::ops::Range<u64>, size: u64) {
        let blobs = &mut store.index.blobs;
        blobs.values_mut().for_each(|meta| meta.pinned_ms = 0);
        let mut later = blobs.values().next().unwrap().clone();
        (later.pinned_ms, later.size) = (1, size);
        blobs.extend(named.map(|at| (format!("{at:064x}"), later.clone())));
    }

    /// However many files there are, a reply's picture stays while they take less than the room, and
    /// so does what says the reply showed it.
    #[test]
    fn the_size_decides_not_the_count() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("media")).unwrap();
        let first = store.pin_image(&png(2, 2, 1), None, Some("7"), false);
        let first = first.unwrap();
        let path = Path::new("/x/one.png");
        store.record_export(Some("7"), "a1", path, &first).unwrap();
        let sent = Sent {
            source: "s1".into(),
            kind: wire::Kind::Image,
            files: store.index.exports.iter().cloned().collect(),
            spoken: Vec::new(),
        };
        store.apply(Change::Sent(sent.clone())).unwrap();
        let shows = |store: &Store| {
            let sent = store.carried("s1").map(|sent| sent.blobs[0].size);
            let reply = store.export_ref(Some("7"), "a1", path);
            (reply.map(|blob| blob.size > 0), sent.map(|size| size > 0))
        };
        fill(&mut store, 1..10_000, 200 * 1024);
        let shown = store.index.exports.iter().next().unwrap().clone();
        for at in 1..10_000 {
            let (sha, anchor) = (format!("{at:064x}"), format!("b{at}"));
            let export = Export {
                sha,
                anchor,
                ..shown.clone()
            };
            store.index.sent.push(Sent {
                source: format!("t{at}"),
                files: vec![export.clone()],
                ..sent.clone()
            });
            store.index.exports.push(export);
        }
        let more = store.pin_image(&png(3, 3, 1), None, None, false).unwrap();
        store.record_export(None, "c", path, &more).unwrap();
        assert_eq!(shows(&store), (Some(true), Some(true)));

        // Past the room it goes, and is listed gone; of what shows nothing kept, the newest stay.
        fill(&mut store, 10_000..10_008, MAX_TOTAL / 8);
        store.pin_image(&png(4, 3, 1), None, None, false).unwrap();
        assert_eq!(store.index.exports.iter().count(), MAX_GONE);
        assert_eq!(store.index.sent.iter().count(), MAX_GONE);
        assert_eq!(shows(&store), (None, None));
        let newest = store.exported(Some("7"), "b9999", path);
        assert!(matches!(newest, Some(Exported::Gone(_))), "{newest:?}");
    }

    /// Room made, or not yet made when the app ended, is the same after a restart.
    #[test]
    fn what_made_room_stays_removed_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        let mut store = Store::open(root.clone()).unwrap();
        let pin = |store: &mut Store, shade| {
            let id = store.pin_image(&png(2, 2, shade), None, Some("7"), false);
            let id = id.unwrap();
            let path = Path::new("/x/one.png");
            store.record_export(Some("7"), &id, path, &id).unwrap();
            id
        };
        let (first, second) = (pin(&mut store, 1), pin(&mut store, 2));
        // Seven eighths, and the last but for the first two: the third needs the first one's room.
        fill(&mut store, 1..8, MAX_TOTAL / 8);
        let mut last = store.index.blobs[&format!("{:064x}", 1)].clone();
        last.size = MAX_TOTAL / 8 - 2 * LEAST_ROOM;
        store.index.blobs.insert(format!("{:064x}", 8), last);
        let second_sha = store.sha(&second).unwrap();
        store.index.blobs.get_mut(&second_sha).unwrap().pinned_ms = 1;
        let third = pin(&mut store, 3);
        assert!(store.meta(&first).is_none() && store.meta(&third).is_some());
        assert!(store.meta(&second).is_some());
        let number = store.index.changes;
        drop(store);
        let store = Store::open(root).unwrap();
        assert_eq!(store.index.changes, number + 1);
        assert!(store.was_removed(&first) && store.meta(&third).is_some());
        let shown = store.export_ref(Some("7"), &first, Path::new("/x/one.png"));
        assert_eq!(shown.map(|blob| blob.size), Some(0));
    }

    /// A change that cannot be written is not made, and the next one starts from a whole index; a
    /// whole index that cannot be written leaves the changes going on.
    #[test]
    fn failed_writes_lose_nothing_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        let mut store = Store::open(root.clone()).unwrap();
        let mut kept = Vec::new();
        kept.push(store.pin_image(&png(2, 2, 1), None, None, false).unwrap());
        store.changes.as_mut().unwrap().file = File::open(root.join(INDEX)).unwrap();
        assert!(store.pin_image(&png(2, 2, 2), None, None, false).is_err());
        assert_eq!(store.index.blobs.len(), 1);
        kept.push(store.pin_image(&png(2, 2, 3), None, None, false).unwrap());

        // Nothing can take the place of a folder.
        let number = store.index.changes;
        let index = fs::read(root.join(INDEX)).unwrap();
        fs::remove_file(root.join(INDEX)).unwrap();
        fs::create_dir(root.join(INDEX)).unwrap();
        store.changes.as_mut().unwrap().bytes = u64::MAX / 2;
        kept.push(store.pin_image(&png(2, 2, 4), None, None, false).unwrap());
        assert_eq!(store.index.changes, number);
        drop(store);
        // Unreadable is not empty: nothing is removed.
        assert!(Store::open(root.clone()).is_err());
        fs::remove_dir(root.join(INDEX)).unwrap();
        fs::write(root.join(INDEX), index).unwrap();
        let store = Store::open(root).unwrap();
        assert!(kept.iter().all(|id| store.read_image(id).is_some()));
        assert_eq!(store.index.blobs.len(), 3);
    }

    /// A change writes its own line; the index is written whole once the lines outgrow it. What was
    /// cut short by a crash is dropped, with what a stale file of changes says.
    #[test]
    fn changes_are_written_alone_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("media");
        let mut store = Store::open(root.clone()).unwrap();
        let whole = fs::read(root.join(INDEX)).unwrap();
        let path = Path::new("/x/one.png");
        let id = store.pin_image(&png(2, 2, 1), None, Some("7"), false);
        let id = id.unwrap();
        store
            .pin_image(&png(2, 2, 1), None, Some("8"), false)
            .unwrap();
        store.record_export(Some("7"), "a1", path, &id).unwrap();
        store.record_refused(path, 1, 2).unwrap();
        store
            .record_reply_refusal(None, "a2", path, Refusal::TooLarge)
            .unwrap();
        let track = Track {
            sha: "0".repeat(64),
            file_name: "one.vtt".into(),
            role: wire::SubtitleRole::Subtitles,
            label: "One".into(),
            language: None,
            source: path.into(),
        };
        store.add_track(Some("7"), "a1", path, track).unwrap();
        assert_eq!(fs::read(root.join(INDEX)).unwrap(), whole);
        let written = root.join(changes::name(store.index.changes));
        let mode = fs::metadata(&written).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let known = |store: &Store| {
            let mut index = serde_json::to_value(&store.index).unwrap();
            index["changes"] = 0.into();
            index
        };
        let before = known(&store);
        drop(store);
        let mut torn = OpenOptions::new().append(true).open(&written).unwrap();
        torn.write_all(b"{\"HaveWords\":{\"mess").unwrap();

        let mut store = Store::open(root.clone()).unwrap();
        assert_eq!(known(&store), before);
        assert!(!written.exists(), "the changes the index holds stayed");
        // An older file of changes is not read again.
        fs::write(&written, b"{\"HaveWords\":{\"message\":\"1\"}}\n").unwrap();
        store.await_words("1", &[]).unwrap();
        let clip = store.pin_clip(b"clip", "audio/wav", None, None, None);
        store.await_words("1", &[clip.unwrap()]).unwrap();
        let number = store.index.changes;
        let long = Path::new("/x").join("y".repeat(300_000));
        for at in 0..5 {
            store.record_refused(&long, at, 0).unwrap();
        }
        assert_eq!(store.index.changes, number + 1);
        let before = known(&store);
        drop(store);
        let store = Store::open(root).unwrap();
        assert_eq!(known(&store), before);
        assert_eq!(store.awaiting_words(), ["1"]);
    }

    #[test]
    fn removes_the_oldest_and_reports_them_gone() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("media")).unwrap();
        let first = store
            .pin_image(&png(2, 2, 1), None, Some("7"), false)
            .unwrap();
        store
            .record_export(Some("7"), "a1", Path::new("/x/one.png"), &first)
            .unwrap();
        // Make it the oldest by far, then fill the store up to its bound, and past it.
        fill(&mut store, 1..MAX_TOTAL / LEAST_ROOM, 1);
        let last = store
            .pin_image(&png(3, 2, 2), None, Some("7"), false)
            .unwrap();
        assert!(store.meta(&first).is_none() && store.path(&first).is_none());
        assert!(store.was_removed(&first) && !store.was_removed(&last));
        assert!(!store.was_removed("m-00000000000000000000000000000000"));
        assert!(store.meta(&last).is_some());
        assert_eq!(store.index.blobs.len() as u64, MAX_TOTAL / LEAST_ROOM);
        match store.exported(Some("7"), "a1", Path::new("/x/one.png")) {
            Some(Exported::Gone(reference)) => {
                assert_eq!((reference.id, reference.size), (first, 0));
            }
            other => panic!("{other:?}"),
        }
    }
}
