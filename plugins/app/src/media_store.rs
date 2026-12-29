//! Pinned media: private copies of the photos, videos, and audio files the app
//! shows, the owner's voice recordings among them, each named by the SHA-256 of
//! its bytes, so a message always shows what it first showed, across restarts,
//! whatever the agent does to its file later. A copy removed to stay within
//! bounds is gone: nothing ever takes its place.
//!
//! `index.json` keeps each copy's metadata, the chats it was shown in, and
//! which file each reply exported, by chat, reply anchor, and path. It holds
//! no message text.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use crate::app_wire as wire;
use vendetta_media::video::{self, Refusal};

pub(crate) use crate::app_wire::PINNED_PREFIX as PREFIX;
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
/// The index is written whole with each new file: at this many a write takes a few milliseconds.
const MAX_FILES: usize = 2048;
const MAX_EXPORTS: usize = 4096;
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

impl Sent {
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

#[derive(Clone, Default, Serialize, Deserialize)]
struct Index {
    #[serde(default)]
    blobs: BTreeMap<String, Meta>,
    #[serde(default)]
    exports: VecDeque<Export>,
    #[serde(default)]
    sent: VecDeque<Sent>,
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
        let index = fs::read(directory.join(INDEX))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Index>(&bytes).ok())
            .unwrap_or_default();
        let mut store = Self {
            directory,
            index,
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
        for entry in fs::read_dir(&self.directory)
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name == INDEX {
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
        let _ = self.save();
    }

    fn save(&self) -> Result<()> {
        save(&self.directory, &self.index)
    }

    /// Changes the index as a whole or not at all: the change and the
    /// evictions it needs are saved before they take effect here, and only
    /// then are evicted files removed.
    fn apply(&mut self, keep: &str, change: impl FnOnce(&mut Index) -> Result<()>) -> Result<()> {
        let mut next = self.index.clone();
        change(&mut next)?;
        let removed = evict(&mut next, keep);
        save(&self.directory, &next)?;
        self.index = next;
        for (sha, meta) in removed {
            let _ = fs::remove_file(self.directory.join(file_name(&sha, &meta)));
        }
        Ok(())
    }
}

fn save(directory: &Path, index: &Index) -> Result<()> {
    {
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
        .context("Cannot save the media index")
    }
}

/// Removes the oldest copies but `keep` past the bounds, returning them.
fn evict(index: &mut Index, keep: &str) -> Vec<(String, Meta)> {
    let mut removed = Vec::new();
    loop {
        let total: u64 = index.blobs.values().map(|meta| meta.size).sum();
        if total <= MAX_TOTAL && index.blobs.len() <= MAX_FILES {
            return removed;
        }
        let Some(oldest) = index
            .blobs
            .iter()
            .filter(|(sha, _)| sha.as_str() != keep)
            .filter(|(sha, _)| {
                !index
                    .awaited
                    .values()
                    .flatten()
                    .any(|awaited| awaited == *sha)
            })
            .min_by_key(|(_, meta)| meta.pinned_ms)
            .map(|(sha, _)| sha.clone())
        else {
            return removed;
        };
        let meta = index.blobs.remove(&oldest).expect("found");
        index.removed.push_back(blob_id(&oldest));
        while index.removed.len() > MAX_EXPORTS {
            index.removed.pop_front();
        }
        removed.push((oldest, meta));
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
        self.apply("", |index| {
            index.awaited.insert(message.to_owned(), shas);
            Ok(())
        })
    }

    /// `message` has its words, or never gets them: its clips stay as long as any other copy.
    pub(crate) fn have_words(&mut self, message: &str) -> Result<()> {
        if !self.index.awaited.contains_key(message) {
            return Ok(());
        }
        self.apply("", |index| {
            index.awaited.remove(message);
            Ok(())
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
        let at = self
            .index
            .exports
            .iter()
            .rposition(|export| {
                export.topic == topic && export.anchor == anchor && export.path == video
            })
            .context("The video was not kept")?;
        if self.index.exports[at]
            .tracks
            .iter()
            .any(|known| known.file_name == track.file_name)
        {
            return Ok(());
        }
        let sha = track.sha.clone();
        self.apply(&sha, |index| {
            index.exports[at].tracks.push(track);
            Ok(())
        })
    }

    /// The tracks a reply's video carries.
    pub(crate) fn tracks(&self, topic: Option<&str>, anchor: &str, video: &Path) -> Vec<Track> {
        let topic = topic_key(topic);
        self.index
            .exports
            .iter()
            .rev()
            .find(|export| export.topic == topic && export.anchor == anchor && export.path == video)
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
            let meta = std::mem::replace(&mut staged.meta, empty_meta());
            self.apply(&sha, |index| {
                index.blobs.insert(sha.clone(), meta);
                note(index, &sha, topic)
            })?;
            Ok(blob_id(&sha))
        })();
        if result.is_err() {
            // The index never named it: no file is left behind.
            let _ = fs::remove_file(&target);
        }
        result
    }

    fn commit_known(&mut self, sha: &str, topic: Option<&str>) -> Result<String> {
        self.apply(sha, |index| note(index, sha, topic))?;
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
        let export = self.index.exports.iter().rev().find(|export| {
            export.topic == topic && export.anchor == anchor && export.path == path
        })?;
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
        let exports = self.index.exports.iter();
        let mut paths: Vec<&Path> = Vec::new();
        for export in exports.filter(|export| export.topic == key && export.anchor == anchor) {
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
        let known = self.index.sent.iter().find(|known| known.source == source);
        if let Some(known) = known {
            sent.beside(known);
            if *known == sent {
                return Ok(());
            }
        }
        self.apply("", |index| {
            index.sent.retain(|known| known.source != sent.source);
            index.sent.push_back(sent);
            while index.sent.len() > MAX_EXPORTS {
                index.sent.pop_front();
            }
            Ok(())
        })?;
        self.note(topic, FilesOf::Sent(source.to_owned()));
        Ok(())
    }

    /// What the owner's message carried that became the row `source`: a removed copy has `size: 0`.
    pub(crate) fn carried(&self, source: &str) -> Option<Carried> {
        let sent = self.index.sent.iter().rev();
        let sent = sent.into_iter().find(|sent| sent.source == source)?;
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
                let sent = self.index.sent.iter();
                let copies = sent.flat_map(|sent| {
                    let spoken = sent.spoken.iter().map(|(_, copy)| copy);
                    sent.files.iter().chain(spoken)
                });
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
        self.apply("", |index| {
            index.reply_refusals.push_back(refusal);
            while index.reply_refusals.len() > MAX_EXPORTS {
                index.reply_refusals.pop_front();
            }
            Ok(())
        })
    }

    /// The bytes of the videos and audio files a reply kept so far.
    pub(crate) fn reply_bytes(&self, topic: Option<&str>, anchor: &str) -> u64 {
        let topic = topic_key(topic);
        self.index
            .exports
            .iter()
            .filter(|export| {
                export.topic == topic
                    && export.anchor == anchor
                    && (export.mime.starts_with("video/") || export.mime.starts_with("audio/"))
            })
            .map(|export| export.size)
            .sum()
    }

    /// Removes a copy as eviction would.
    #[cfg(test)]
    pub(crate) fn remove(&mut self, id: &str) {
        let sha = self.find(id).expect("kept").0.clone();
        self.apply("", |index| {
            index.blobs.remove(&sha);
            index.removed.push_back(blob_id(&sha));
            Ok(())
        })
        .unwrap();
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
        self.apply("", |index| {
            index.refused.retain(|known| known.path != refused.path);
            index.refused.push_back(refused);
            while index.refused.len() > MAX_EXPORTS {
                index.refused.pop_front();
            }
            Ok(())
        })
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
        if self.index.exports.iter().any(same) {
            return Ok(());
        }
        let sha = export.sha.clone();
        self.apply(&sha, |index| {
            index.exports.push_back(export);
            while index.exports.len() > MAX_EXPORTS {
                index.exports.pop_front();
            }
            Ok(())
        })?;
        self.note(topic, FilesOf::Reply(anchor.to_owned()));
        Ok(())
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

/// Marks a copy pinned now and shown in `topic`.
fn note(index: &mut Index, sha: &str, topic: Option<&str>) -> Result<()> {
    let meta = index.blobs.get_mut(sha).context("Unknown media copy")?;
    meta.pinned_ms = now_ms();
    let topic = topic_key(topic);
    meta.topics.retain(|known| *known != topic);
    meta.topics.push(topic);
    if meta.topics.len() > MAX_TOPICS {
        meta.topics.remove(0);
    }
    Ok(())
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
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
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
        // The index cannot be replaced: every change must fail whole.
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
        assert_eq!(files.len(), 2, "a failed pin left its file: {files:?}");
        assert!(
            store
                .record_export(Some("7"), "a", Path::new("/x.png"), &first)
                .is_err()
        );
        assert!(store.index.exports.is_empty());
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
        // Newer ones up to the file bound, then one more, which needs room.
        let fill = |store: &mut Store, last: &[u8]| {
            let blobs = &mut store.index.blobs;
            let mut newer = blobs.values().next().unwrap().clone();
            newer.pinned_ms += 60_000;
            blobs.extend((0..MAX_FILES).map(|at| (format!("{at:064x}"), newer.clone())));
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
        // Make it the oldest by far, then fill the store up to its file bound, and past it.
        let blobs = &mut store.index.blobs;
        let oldest = blobs.values_mut().next().unwrap();
        oldest.pinned_ms = 0;
        let mut later = oldest.clone();
        later.pinned_ms = 1;
        blobs.extend((1..MAX_FILES).map(|at| (format!("{at:064x}"), later.clone())));
        let last = store
            .pin_image(&png(3, 2, 2), None, Some("7"), false)
            .unwrap();
        assert!(store.meta(&first).is_none() && store.path(&first).is_none());
        assert!(store.was_removed(&first) && !store.was_removed(&last));
        assert!(!store.was_removed("m-00000000000000000000000000000000"));
        assert!(store.meta(&last).is_some());
        assert_eq!(store.index.blobs.len(), MAX_FILES);
        match store.exported(Some("7"), "a1", Path::new("/x/one.png")) {
            Some(Exported::Gone(reference)) => {
                assert_eq!((reference.id, reference.size), (first, 0));
            }
            other => panic!("{other:?}"),
        }
    }
}
