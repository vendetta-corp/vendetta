//! Recordings kept until their text is delivered. A session writes each
//! segment's audio here as it is cut, so a failure, or a crash, never loses
//! what was said; delivery deletes it. A failed recording stays, with the
//! text of the segments already transcribed, until it is replayed or
//! discarded, or the store's bounds drop it. Everything is private: a 0700
//! directory under the state directory of 0600 files. Audio and text never
//! leave it, and the metadata holds neither.
use anyhow::{Context, Result, bail, ensure};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The most recordings kept; the oldest go first.
pub const MAX_RECORDINGS: usize = 20;
/// The most audio kept, over all recordings: more than the longest recording.
pub const MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// How long a failed recording is kept.
pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const META: &str = "recording.json";
const LOCK: &str = "lock";
const LOCK_WAIT: Duration = Duration::from_secs(3);

/// Where a recording's text was meant to go.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Destination {
    /// Pasted into the window that had focus; a replay copies it.
    #[default]
    Paste,
    /// An agent, found again by its conversation, or else its process.
    Agent {
        name: String,
        conversation_key: String,
        process_key: String,
    },
    /// Master, whichever agent that is when it is replayed.
    Master,
}

impl Destination {
    pub fn describe(&self) -> String {
        match self {
            Self::Paste => "the clipboard".into(),
            Self::Agent { name, .. } => name.clone(),
            Self::Master => "Master".into(),
        }
    }
}

/// The process that records or replays a recording.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Owner {
    boot: String,
    pid: u32,
    start: String,
}

impl Owner {
    fn current() -> Self {
        let pid = std::process::id();
        Self {
            boot: muxscope_protocol::process::boot_id().into(),
            pid,
            start: muxscope_protocol::process::process_start(pid),
        }
    }

    fn alive(&self) -> bool {
        !self.start.is_empty()
            && self.boot == muxscope_protocol::process::boot_id()
            && muxscope_protocol::process::process_start(self.pid) == self.start
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    created_ms: i64,
    recording_ms: u64,
    /// Audio files `0.wav`, `1.wav`, … in order.
    segments: usize,
    /// The first this many segments have their text in `0.txt`, `1.txt`, …
    transcribed: usize,
    destination: Destination,
    /// While a session records or replays it.
    owner: Option<Owner>,
    /// Why its text was not delivered; empty while it records.
    failure: String,
    /// An earlier delivery may have arrived.
    uncertain: bool,
}

/// A kept recording, as listed.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Kept {
    pub id: String,
    pub created_ms: i64,
    pub recording_ms: u64,
    pub destination: Destination,
    pub failure: String,
    /// An earlier delivery may have arrived: replaying may send it twice.
    pub uncertain: bool,
    /// A session records or replays it now.
    pub busy: bool,
    pub bytes: u64,
}

/// The store: one directory per recording, named by when it began.
#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// The store under Muxscope's state directory.
    pub fn open_default() -> Result<Self> {
        Self::open(muxscope_protocol::state_directory().join("dictation"))
    }

    pub fn open(dir: PathBuf) -> Result<Self> {
        private_directory(&dir)?;
        Ok(Self { dir })
    }

    /// A new recording, owned by this process until it is resolved.
    pub fn begin(&self) -> Result<Item> {
        let _lock = self.lock()?;
        let base = Local::now().format("%Y%m%d-%H%M%S").to_string();
        let id = (1..)
            .map(|n| {
                if n == 1 {
                    base.clone()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find(|id| !self.dir.join(id).exists())
            .context("No free recording name")?;
        let item = Item {
            store: self.clone(),
            id,
            meta: Meta {
                created_ms: now_ms(),
                recording_ms: 0,
                segments: 0,
                transcribed: 0,
                destination: Destination::Paste,
                owner: Some(Owner::current()),
                failure: String::new(),
                uncertain: false,
            },
            resolved: false,
        };
        fs::DirBuilder::new()
            .mode(0o700)
            .create(item.dir())
            .context("Create the recording's directory")?;
        item.save()?;
        Ok(item)
    }

    /// The kept recordings, newest first. Recordings whose session ended
    /// with its process are kept as failed, and the bounds drop the oldest.
    pub fn list(&self) -> Result<Vec<Kept>> {
        let _lock = self.lock()?;
        self.scan()
    }

    /// Take a kept recording to replay: `id`, or the newest.
    pub fn claim(&self, id: Option<&str>) -> Result<Item> {
        let _lock = self.lock()?;
        let kept = self.scan()?;
        let found = match id {
            Some(id) => kept.iter().find(|kept| kept.id == id),
            None => kept.iter().find(|kept| !kept.busy),
        };
        let Some(found) = found else {
            match id {
                Some(id) => bail!("No recording {id} is kept"),
                None => bail!("No recording is kept"),
            }
        };
        ensure!(!found.busy, "Recording {} is in use", found.id);
        let mut item = Item {
            store: self.clone(),
            id: found.id.clone(),
            meta: self.meta(&found.id)?,
            resolved: false,
        };
        item.meta.owner = Some(Owner::current());
        if let Err(error) = item.save() {
            // Unclaimed: it stays kept as it was.
            item.resolved = true;
            return Err(error);
        }
        Ok(item)
    }

    /// Delete a kept recording that no session uses.
    pub fn discard(&self, id: &str) -> Result<()> {
        let _lock = self.lock()?;
        let kept = self.scan()?;
        let found = kept
            .iter()
            .find(|kept| kept.id == id)
            .with_context(|| format!("No recording {id} is kept"))?;
        ensure!(!found.busy, "Recording {id} is in use");
        fs::remove_dir_all(self.dir.join(id)).context("Delete the recording")
    }

    fn scan(&self) -> Result<Vec<Kept>> {
        let mut kept = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !valid_id(&id) || !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path();
            let Ok(mut meta) = self.meta(&id) else {
                // Not a recording yet, or one this version cannot read: only
                // age drops it.
                let old = entry
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age > MAX_AGE));
                if old {
                    let _ = fs::remove_dir_all(&path);
                }
                continue;
            };
            // A session that ended with its process left its recording behind.
            if meta.owner.as_ref().is_some_and(|owner| !owner.alive()) {
                meta.owner = None;
                if meta.failure.is_empty() {
                    meta.failure = "The dictation stopped before its text was delivered".into();
                }
                write_private(&path, META, &serde_json::to_vec(&meta)?)?;
            }
            if meta.owner.is_none() && meta.segments == 0 {
                let _ = fs::remove_dir_all(&path);
                continue;
            }
            kept.push(Kept {
                id,
                created_ms: meta.created_ms,
                recording_ms: meta.recording_ms,
                destination: meta.destination,
                failure: meta.failure,
                uncertain: meta.uncertain,
                busy: meta.owner.is_some(),
                bytes: size(&path),
            });
        }
        kept.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(b.id.cmp(&a.id)));
        // Past the bounds the oldest idle recordings go.
        let oldest = now_ms().saturating_sub(MAX_AGE.as_millis() as i64);
        let mut total = 0;
        let mut count = 0;
        kept.retain(|recording| {
            count += 1;
            total += recording.bytes;
            let over = recording.created_ms < oldest || count > MAX_RECORDINGS || total > MAX_BYTES;
            if over && !recording.busy && fs::remove_dir_all(self.dir.join(&recording.id)).is_ok() {
                count -= 1;
                total -= recording.bytes;
                return false;
            }
            true
        });
        Ok(kept)
    }

    fn meta(&self, id: &str) -> Result<Meta> {
        let bytes = read_private(&self.dir.join(id), META, 64 * 1024)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn lock(&self) -> Result<File> {
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            if let Some(lock) = muxscope_protocol::lock_state_file(&self.dir, LOCK)? {
                return Ok(lock);
            }
            ensure!(
                Instant::now() < deadline,
                "The dictation store is busy; try again"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// One recording this process records or replays. Resolve it: delivered,
/// discarded, or kept. Dropped unresolved, it is kept.
pub struct Item {
    store: Store,
    id: String,
    meta: Meta,
    resolved: bool,
}

impl Item {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn destination(&self) -> &Destination {
        &self.meta.destination
    }

    /// An earlier delivery may have arrived.
    pub fn uncertain(&self) -> bool {
        self.meta.uncertain
    }

    pub fn segments(&self) -> usize {
        self.meta.segments
    }

    /// Keep the next segment's audio.
    pub fn add(&mut self, wav: &[u8]) -> Result<()> {
        write_private(&self.dir(), &format!("{}.wav", self.meta.segments), wav)?;
        self.meta.segments += 1;
        self.save()
    }

    pub fn set_recording_ms(&mut self, recording_ms: u64) {
        self.meta.recording_ms = recording_ms;
    }

    /// Segment `index`'s audio.
    pub fn audio(&self, index: usize) -> Result<Vec<u8>> {
        read_private(
            &self.dir(),
            &format!("{index}.wav"),
            muxscope_transcription::MAX_AUDIO_BYTES as u64,
        )
    }

    /// The texts of the segments transcribed before, in order.
    pub fn texts(&self) -> Result<Vec<String>> {
        (0..self.meta.transcribed.min(self.meta.segments))
            .map(|index| {
                let bytes = read_private(
                    &self.dir(),
                    &format!("{index}.txt"),
                    muxscope_transcription::MAX_TEXT_BYTES as u64,
                )?;
                String::from_utf8(bytes).context("A kept transcript is not text")
            })
            .collect()
    }

    /// The text reached where it was meant to go: nothing is kept.
    pub fn delivered(mut self) {
        self.remove();
    }

    /// The owner discarded the recording.
    pub fn discard(mut self) {
        self.remove();
    }

    /// Keep the recording to replay, with the text of its first segments.
    pub fn keep(
        mut self,
        texts: &[String],
        destination: Destination,
        failure: &str,
        uncertain: bool,
    ) -> Result<()> {
        self.resolved = true;
        let dir = self.dir();
        let texts = &texts[..texts.len().min(self.meta.segments)];
        for (index, text) in texts.iter().enumerate().skip(self.meta.transcribed) {
            write_private(&dir, &format!("{index}.txt"), text.as_bytes())?;
        }
        self.meta.transcribed = self.meta.transcribed.max(texts.len());
        self.meta.destination = destination;
        self.meta.failure = failure.into();
        // A delivery that may have arrived stays a possibility.
        self.meta.uncertain |= uncertain;
        self.release()
    }

    fn release(&mut self) -> Result<()> {
        // Even past a busy lock, a recording must not stay in use.
        let _lock = self.store.lock().ok();
        self.meta.owner = None;
        self.save()
    }

    fn remove(&mut self) {
        self.resolved = true;
        let _ = fs::remove_dir_all(self.dir());
    }

    fn dir(&self) -> PathBuf {
        self.store.dir.join(&self.id)
    }

    fn save(&self) -> Result<()> {
        write_private(&self.dir(), META, &serde_json::to_vec(&self.meta)?)
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        if !self.resolved {
            if self.meta.failure.is_empty() {
                self.meta.failure = "The dictation stopped before its text was delivered".into();
            }
            let _ = self.release();
        }
    }
}

/// A recording's name: when it began, `YYYYMMDD-HHMMSS`, and a count when
/// several began in the same second.
pub fn valid_id(id: &str) -> bool {
    let mut parts = id.split('-');
    let digits = |part: Option<&str>, length: Option<usize>| {
        part.is_some_and(|part| {
            !part.is_empty()
                && part.len() <= 15
                && length.is_none_or(|length| part.len() == length)
                && part.bytes().all(|byte| byte.is_ascii_digit())
        })
    };
    digits(parts.next(), Some(8))
        && digits(parts.next(), Some(6))
        && parts.next().is_none_or(|count| digits(Some(count), None))
        && parts.next().is_none()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

fn private_directory(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .context("Create the dictation store")?;
    let meta = fs::symlink_metadata(dir)?;
    ensure!(
        meta.is_dir()
            && meta.uid() == muxscope_protocol::process::uid()
            && meta.mode() & 0o077 == 0,
        "The dictation store {} must be a private directory of yours (mode 0700)",
        dir.display()
    );
    Ok(())
}

/// Replace `dir/name` with `bytes`, private and never through a link.
fn write_private(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let temporary = dir.join(format!(".{name}.tmp"));
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temporary, dir.join(name))?;
    Ok(())
}

fn read_private(dir: &Path, name: &str, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(name))?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == muxscope_protocol::process::uid()
            && meta.mode() & 0o077 == 0
            && meta.len() <= limit,
        "{name} is not a private kept file"
    );
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn size(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(|meta| meta.is_file())
        .map(|meta| meta.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().join("dictation")).unwrap();
        (root, store)
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().mode() & 0o777
    }

    #[test]
    fn a_failed_recording_is_kept_privately_with_its_texts_and_delivery_deletes_it() {
        let (_root, store) = store();
        assert_eq!(mode(&store.dir), 0o700);
        let mut item = store.begin().unwrap();
        let id = item.id().to_owned();
        assert!(valid_id(&id), "{id}");
        item.add(b"RIFF one").unwrap();
        item.add(b"RIFF two").unwrap();
        item.set_recording_ms(61_000);
        // While it records it is in use, and no one else takes it.
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].busy);
        assert!(store.claim(None).is_err() && store.discard(&id).is_err());
        let master = Destination::Master;
        item.keep(
            &["first".into()],
            master.clone(),
            "Transcription failed: HTTP 500",
            false,
        )
        .unwrap();
        for name in ["recording.json", "0.wav", "1.wav", "0.txt"] {
            assert_eq!(mode(&store.dir.join(&id).join(name)), 0o600, "{name}");
        }
        assert!(!store.dir.join(&id).join("1.txt").exists());
        // The metadata holds neither audio nor text.
        let meta = fs::read_to_string(store.dir.join(&id).join(META)).unwrap();
        assert!(!meta.contains("first") && !meta.contains("RIFF"), "{meta}");
        let listed = store.list().unwrap();
        assert_eq!(
            listed,
            [Kept {
                id: id.clone(),
                created_ms: listed[0].created_ms,
                recording_ms: 61_000,
                destination: master.clone(),
                failure: "Transcription failed: HTTP 500".into(),
                uncertain: false,
                busy: false,
                bytes: listed[0].bytes,
            }]
        );
        // A replay takes it, finds what was transcribed, and adds the rest.
        let item = store.claim(None).unwrap();
        assert_eq!((item.segments(), item.destination()), (2, &master));
        assert_eq!(item.texts().unwrap(), ["first"]);
        assert_eq!(item.audio(1).unwrap(), b"RIFF two");
        assert!(store.list().unwrap()[0].busy);
        item.keep(
            &["first".into(), "second".into()],
            master.clone(),
            "Master did not confirm it",
            true,
        )
        .unwrap();
        let item = store.claim(Some(&id)).unwrap();
        assert_eq!(item.texts().unwrap(), ["first", "second"]);
        // Uncertain stays until the text is delivered.
        item.keep(&[], master, "Master is not running", false)
            .unwrap();
        assert!(store.list().unwrap()[0].uncertain);
        store.claim(None).unwrap().delivered();
        assert!(store.list().unwrap().is_empty());
        assert!(!store.dir.join(&id).exists());
    }

    #[test]
    fn a_dropped_or_orphaned_recording_is_kept_and_an_empty_one_goes() {
        let (_root, store) = store();
        let mut item = store.begin().unwrap();
        item.add(b"RIFF").unwrap();
        drop(item);
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].busy);
        assert_eq!(
            listed[0].failure,
            "The dictation stopped before its text was delivered"
        );
        // A recording whose process ended, as after a crash.
        let item = store.begin().unwrap();
        let mut meta = item.meta.clone();
        meta.owner.as_mut().unwrap().start = "1".into();
        write_private(&item.dir(), META, &serde_json::to_vec(&meta).unwrap()).unwrap();
        std::mem::forget(item);
        // Nothing was recorded in it, so nothing is kept.
        assert_eq!(store.list().unwrap().len(), 1);
        store.begin().unwrap().discard();
        assert_eq!(store.list().unwrap().len(), 1);
        let id = store.list().unwrap()[0].id.clone();
        store.discard(&id).unwrap();
        assert!(store.list().unwrap().is_empty());
        assert!(store.discard(&id).is_err());
    }

    #[test]
    fn the_oldest_recordings_go_past_the_bounds() {
        let (_root, store) = store();
        let mut ids = Vec::new();
        for n in 0..MAX_RECORDINGS + 2 {
            let mut item = store.begin().unwrap();
            item.add(b"RIFF").unwrap();
            item.meta.created_ms = now_ms() - 1_000 + n as i64;
            ids.push(item.id().to_owned());
            item.keep(&[], Destination::Paste, "failed", false).unwrap();
        }
        let listed: Vec<String> = store
            .list()
            .unwrap()
            .into_iter()
            .map(|kept| kept.id)
            .collect();
        let newest: Vec<String> = ids.iter().rev().take(MAX_RECORDINGS).cloned().collect();
        assert_eq!(listed, newest);
        // A week old goes too.
        let mut item = store.claim(Some(&ids[5])).unwrap();
        item.meta.created_ms -= MAX_AGE.as_millis() as i64;
        item.keep(&[], Destination::Paste, "failed", false).unwrap();
        assert_eq!(store.list().unwrap().len(), MAX_RECORDINGS - 1);
        assert!(!store.dir.join(&ids[5]).exists());
    }

    #[test]
    fn only_recording_names_are_valid() {
        for good in ["20261103-212805", "20261103-212805-2"] {
            assert!(valid_id(good), "{good}");
        }
        for bad in [
            "",
            "..",
            "20261103",
            "20261103-21280",
            "20261103-212805-",
            "20261103-212805-x",
            "../20261103-212805",
            "20261103-212805-2-3",
        ] {
            assert!(!valid_id(bad), "{bad}");
        }
    }
}
