//! Media replies carry: photos, videos, files, and subtitle tracks decided,
//! kept in the media store, and sent; history's copies of them.
use super::*;

/// Reply videos remembered in memory; the store's index keeps them too.
pub(super) const MAX_VIDEO_DECISIONS: usize = 1024;

/// What one reply's videos may keep together.
#[cfg(not(test))]
pub(super) const MAX_REPLY_VIDEO_BYTES: u64 = 1024 * 1024 * 1024;

#[cfg(test)]
pub(super) const MAX_REPLY_VIDEO_BYTES: u64 = 10_000;

/// One tick's history copying, bounded so a start with many agents never
/// holds the router: the rest waits for later ticks.
#[derive(Default)]
pub(super) struct Backfilled {
    files: usize,
    bytes: u64,
}

/// New files history backfills copy per router tick, and their bytes; the
/// first file of a tick may be larger. Both stay far below the store's
/// bounds, so a tick's copies never remove one another.
pub(super) const HISTORY_FILES_PER_TICK: usize = 4;

pub(super) const HISTORY_BYTES_PER_TICK: u64 = 64 * 1024 * 1024;

/// How long after a reply a file it links may still have been written to be the one it meant.
const REUSED_MS: i64 = 5 * 60 * 1000;

struct TrackInput<'a> {
    topic: Option<&'a str>,
    anchor: &'a str,
    video: &'a Path,
    duration_ms: u32,
    path: &'a Path,
    source: Option<&'a Path>,
    name: &'a str,
    label: &'a str,
}

impl App {
    pub(super) fn send_image(
        &mut self,
        destination: &Destination,
        image: &vendetta_media::Image,
        caption: Option<&str>,
    ) -> Result<()> {
        let mut state = self.hub.lock_within(SEND_WAIT)?;
        let topic = Self::check(&state, destination)?;
        let anchor = state.reply_anchor.get(&topic).cloned();
        let name = image
            .source()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(str::to_owned);
        let kept = (|| -> Result<wire::BlobRef> {
            let mut media = self.hub.media();
            let blob = media.pin_image(image, name.clone(), topic.as_deref(), false)?;
            if let Some(anchor) = &anchor {
                // One from another computer names no path here: it goes by its copy's own name.
                let path = image.source().unwrap_or(Path::new(&blob));
                media.record_export(topic.as_deref(), anchor, path, &blob)?;
            }
            media.blob_ref(&blob).context("The image was not kept")
        })();
        let id = state.next_id().to_string();
        // Nothing was shown yet, so this is known, never uncertain: the chat
        // says so, as for a video that stays a link.
        let reference = match kept {
            Ok(reference) => reference,
            Err(_) => {
                let mut message = wire::Message::new(
                    id,
                    topic,
                    Sender::Agent,
                    crate::app_devices::now_ms(),
                    Kind::Text,
                    format!(
                        "Image {} was not attached: {}.",
                        name.as_deref().unwrap_or("from the reply"),
                        vendetta_media::video::Refusal::Unkept
                    ),
                );
                message.format = TextFormat::Plain;
                message.quiet = state.quiet_in(message.topic.as_deref(), self.quiet || self.note);
                state.push_message(message);
                drop(state);
                self.hub.changed.notify_all();
                return Ok(());
            }
        };
        let mut message = wire::Message::new(
            id,
            topic,
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Image,
            caption.unwrap_or_default().into(),
        );
        if let Some(anchor) = &anchor {
            message.same.push(wire::media_key(anchor, &reference.id));
        }
        message.blobs.push(reference);
        message.quiet = state.quiet_in(message.topic.as_deref(), self.quiet || self.note);
        if !self.quiet {
            notify(&mut state, &message);
        }
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    pub(super) fn media_decision(
        &mut self,
        destination: &Destination,
        anchor: &str,
        path: &Path,
    ) -> Option<std::result::Result<wire::BlobRef, vendetta_media::video::Refusal>> {
        let topic = Self::check(&self.hub.lock(), destination).ok()?;
        let key = (topic.clone(), anchor.to_owned(), path.to_owned());
        if let Some(decided) = self.videos.get(&key) {
            return Some(decided.clone());
        }
        let media = self.hub.media();
        let decided = match media.exported(topic.as_deref(), anchor, path) {
            Some(crate::media_store::Exported::Kept(id)) => media
                .blob_ref(&id)
                .ok_or(vendetta_media::video::Refusal::Unkept),
            Some(crate::media_store::Exported::Gone(reference)) => Ok(reference),
            None => Err(media.reply_refusal(topic.as_deref(), anchor, path)?),
        };
        drop(media);
        if self.videos.len() >= MAX_VIDEO_DECISIONS {
            self.videos.clear();
        }
        self.videos.insert(key, decided.clone());
        Some(decided)
    }

    pub(super) fn pin_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &Path,
    ) -> std::result::Result<wire::BlobRef, vendetta_media::video::Refusal> {
        self.pin_media_from(destination, anchor, kind, path, None)
    }

    pub(super) fn pin_staged_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &Path,
        source: crate::StagedTemp,
    ) -> std::result::Result<wire::BlobRef, vendetta_media::video::Refusal> {
        self.pin_media_from(destination, anchor, kind, path, Some(source))
    }

    fn pin_media_from(
        &mut self,
        destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &Path,
        source: Option<crate::StagedTemp>,
    ) -> std::result::Result<wire::BlobRef, vendetta_media::video::Refusal> {
        use vendetta_media::video::Refusal;
        let topic = Self::check(&self.hub.lock(), destination).map_err(|_| Refusal::Unreadable)?;
        // A reply's videos and audio are decided once, at its first render,
        // so every later attempt to deliver it renders the same parts.
        let key = (topic.clone(), anchor.to_owned(), path.to_owned());
        if let Some(decided) = self.videos.get(&key) {
            return decided.clone();
        }
        let decided = self.decide_media(topic.as_deref(), anchor, kind, path, source.as_deref());
        if self.videos.len() >= MAX_VIDEO_DECISIONS {
            self.videos.clear();
        }
        self.videos.insert(key, decided.clone());
        decided
    }

    pub(super) fn record_media_refusal(
        &mut self,
        destination: &Destination,
        anchor: &str,
        path: &Path,
        refusal: vendetta_media::video::Refusal,
    ) {
        let Ok(topic) = Self::check(&self.hub.lock(), destination) else {
            return;
        };
        let _ = self
            .hub
            .media()
            .record_reply_refusal(topic.as_deref(), anchor, path, refusal);
        let key = (topic, anchor.to_owned(), path.to_owned());
        if self.videos.len() >= MAX_VIDEO_DECISIONS {
            self.videos.clear();
        }
        self.videos.insert(key, Err(refusal));
    }

    pub(super) fn track_decided(
        &self,
        destination: &Destination,
        anchor: &str,
        videos: &[(PathBuf, Option<usize>)],
        path: &Path,
    ) -> bool {
        let Ok(topic) = Self::check(&self.hub.lock(), destination) else {
            return false;
        };
        let key = (topic.clone(), anchor.to_owned(), path.to_owned());
        if self.tracks.contains_key(&key) {
            return true;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return false;
        };
        let media = self.hub.media();
        videos.iter().any(|(video, place)| {
            place.is_some()
                && media
                    .tracks(topic.as_deref(), anchor, video)
                    .iter()
                    .any(|track| track.file_name == name)
        })
    }

    pub(super) fn attach_tracks(
        &mut self,
        destination: &Destination,
        anchor: &str,
        videos: &[(PathBuf, Option<usize>)],
        attached: &mut [crate::Attached],
        subtitles: &[(PathBuf, String)],
    ) -> Vec<String> {
        let plain: Vec<(PathBuf, String, Option<crate::StagedTemp>)> = subtitles
            .iter()
            .map(|(path, label)| (path.clone(), label.clone(), None))
            .collect();
        self.attach_staged_tracks(destination, anchor, videos, attached, &plain)
    }

    pub(super) fn attach_staged_tracks(
        &mut self,
        destination: &Destination,
        anchor: &str,
        videos: &[(PathBuf, Option<usize>)],
        attached: &mut [crate::Attached],
        subtitles: &[(PathBuf, String, Option<crate::StagedTemp>)],
    ) -> Vec<String> {
        let Ok(topic) = Self::check(&self.hub.lock(), destination) else {
            return Vec::new();
        };
        let topic = topic.as_deref();
        let durations: Vec<(PathBuf, Option<u32>)> = videos
            .iter()
            .map(|(path, place)| {
                let kept = place
                    .and_then(|place| attached.get(place))
                    .filter(|media| media.blob.size > 0)
                    .and_then(|media| media.blob.duration_ms);
                (path.clone(), kept)
            })
            .collect();
        let notes = self.decide_tracks(topic, anchor, &durations, subtitles);
        let media = self.hub.media();
        for (path, place) in videos {
            if let Some(found) = place.and_then(|place| attached.get_mut(place)) {
                found.blob.subtitles = media.subtitles(&media.tracks(topic, anchor, path));
            }
        }
        notes
    }

    pub(super) fn send_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        media: &crate::Attached,
    ) -> Result<()> {
        let mut state = self.hub.lock_within(SEND_WAIT)?;
        let topic = Self::check(&state, destination)?;
        let id = state.next_id().to_string();
        let audio = media.blob.mime.starts_with("audio/");
        let video = media.blob.mime.starts_with("video/");
        // The link's text, when it says more than the file's name.
        let label = if !video
            && !media.label.is_empty()
            && media.blob.file_name.as_deref() != Some(media.label.as_str())
        {
            media.label.clone()
        } else {
            String::new()
        };
        let mut message = wire::Message::new(
            id,
            topic,
            Sender::Agent,
            crate::app_devices::now_ms(),
            match (audio, video) {
                (true, _) => Kind::Audio,
                (_, true) => Kind::Video,
                _ => Kind::Document,
            },
            label,
        );
        message.same.push(wire::media_key(anchor, &media.blob.id));
        message.blobs.push(media.blob.clone());
        message.quiet = state.quiet_in(message.topic.as_deref(), self.quiet || self.note);
        if !self.quiet && media.notify {
            notify(&mut state, &message);
        }
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }
}

impl App {
    /// A reply's video, as decided before (kept, kept and since removed, or
    /// refused) or now; a decision is recorded with the store.
    fn decide_media(
        &self,
        topic: Option<&str>,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &Path,
        source: Option<&Path>,
    ) -> std::result::Result<wire::BlobRef, vendetta_media::video::Refusal> {
        use crate::media_store::{Exported, Store};
        use vendetta_media::video::Refusal;
        let directory = {
            let media = self.hub.media();
            match media.exported(topic, anchor, path) {
                Some(Exported::Kept(id)) => return media.blob_ref(&id).ok_or(Refusal::Unkept),
                // Removed since: still the reply's video, listed unavailable.
                Some(Exported::Gone(reference)) => return Ok(reference),
                None => {}
            }
            if let Some(refusal) = media.reply_refusal(topic, anchor, path) {
                return Err(refusal);
            }
            media.directory().to_owned()
        };
        let refuse = |refusal: Refusal| {
            let _ = self
                .hub
                .media()
                .record_reply_refusal(topic, anchor, path, refusal);
            Err(refusal)
        };
        let read_path = source.unwrap_or(path);
        // A reply's videos and audio together stay well below the store's
        // bound, so keeping one never removes another before it is sent.
        let size = match fs::metadata(read_path) {
            Ok(metadata) => metadata.len(),
            Err(_) => return refuse(Refusal::Unreadable),
        };
        // A video too large to keep as it is may convert smaller.
        let convert = |refusal: Refusal| {
            let result = if let Some(staged) = source {
                super::convert::enqueue_staged(
                    &self.hub, topic, anchor, path, staged, size, self.quiet,
                )
            } else {
                super::convert::enqueue(&self.hub, topic, anchor, path, size, self.quiet)
            };
            match result {
                Ok(()) => refuse(Refusal::Converting),
                Err(Refusal::NoConverter) if refusal == Refusal::Unsupported => {
                    refuse(Refusal::NoConverter)
                }
                Err(Refusal::NoConverter) => refuse(refusal),
                Err(why) => refuse(why),
            }
        };
        if kind == vendetta_media::video::Linked::Video
            && size > vendetta_media::video::MAX_VIDEO_BYTES
        {
            if source.is_some() {
                return refuse(Refusal::TooLarge);
            }
            return convert(Refusal::TooLarge);
        }
        if kind != vendetta_media::video::Linked::File
            && self.hub.media().reply_bytes(topic, anchor) + size > MAX_REPLY_VIDEO_BYTES
        {
            return refuse(Refusal::ReplyTooLarge);
        }
        // Copying and hashing take the time; the store is locked only to keep it.
        let staged = match Store::stage_media_as(&directory, read_path, path, kind) {
            Ok(staged) => staged,
            // Phones and browsers cannot play it as it is: converted, it follows.
            Err(Refusal::Unsupported) if kind == vendetta_media::video::Linked::Video => {
                return convert(Refusal::Unsupported);
            }
            Err(refusal) => return refuse(refusal),
        };
        let mut media = self.hub.media();
        let kept = media.commit(staged, topic).and_then(|id| {
            media.record_export(topic, anchor, path, &id)?;
            media.blob_ref(&id).context("Unknown media copy")
        });
        drop(media);
        kept.or_else(|_| refuse(Refusal::Unkept))
    }

    pub(super) fn blob(&self, id: &str) -> Result<Arc<Vec<u8>>> {
        if crate::media_store::is_pinned(id) || crate::media_store::is_clip(id) {
            let media = self.hub.media();
            return media
                .read_image(id)
                .or_else(|| media.read_clip(id))
                .map(|(bytes, _)| Arc::new(bytes))
                .context("The attachment is no longer available; send it again");
        }
        let mut state = self.hub.lock();
        Ok(state
            .take_blob(id)
            .context("The attachment is no longer available; send it again")?
            .bytes)
    }

    /// Copies what the replies read from the log link, as far as one tick may.
    pub(super) fn copy_linked(&mut self) {
        let next = |app: &Self| app.hub.linked.lock().unwrap().pop_front();
        while let Some((topic, mut entry)) = next(self) {
            // Written well after the reply, it is another file at the path the reply had.
            let latest = u64::try_from(entry.ts_ms + REUSED_MS).unwrap_or_default();
            let latest = std::time::UNIX_EPOCH + Duration::from_millis(latest);
            let modified = |path: &PathBuf| fs::metadata(path)?.modified();
            entry
                .files
                .retain(|path| modified(path).is_ok_and(|at| at <= latest));
            match self.history_media(Some(&topic), std::slice::from_ref(&entry)) {
                Ok(_) => {}
                Err(error) if error.is::<crate::HistoryDeferred>() => {
                    self.hub.linked.lock().unwrap().push_front((topic, entry));
                    return;
                }
                Err(error) => eprintln!("What a reply links was not copied: {error:#}"),
            }
        }
    }

    /// The photos and videos each final reply in `entries` linked, by entry:
    /// the copies its live delivery kept, or, for a reply never delivered
    /// live, its files as they are now, kept from here on. Copies since
    /// removed are listed gone (`size: 0`). Copying new files stays within
    /// this tick's budget; past it, [`crate::HistoryDeferred`], and what was
    /// copied is found kept next time.
    pub(super) fn history_media(
        &mut self,
        topic: Option<&str>,
        entries: &[crate::HistoryEntry],
    ) -> Result<HashMap<usize, Vec<wire::BlobRef>>> {
        use std::os::unix::fs::MetadataExt;
        let replies: Vec<(usize, &str, &crate::HistoryEntry)> = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let anchor = entry
                    .anchor
                    .as_deref()
                    .filter(|anchor| valid_anchor(anchor))?;
                Some((index, anchor, entry))
            })
            .collect();
        // Copy what no delivery kept first, so a copy made now can only
        // remove older ones, never one this reply list shows.
        for (_, anchor, entry) in &replies {
            for path in &entry.files {
                // Tracks go with their videos, below.
                if vendetta_media::subtitles::is_subtitle(path)
                    || self.hub.media().exported(topic, anchor, path).is_some()
                {
                    continue;
                }
                let Ok(metadata) = fs::metadata(path) else {
                    continue;
                };
                let modified = i128::from(metadata.mtime()) * 1_000_000_000
                    + i128::from(metadata.mtime_nsec());
                if self.hub.media().was_refused(path, metadata.len(), modified) {
                    continue;
                }
                let budget = &self.backfilled;
                if budget.files >= HISTORY_FILES_PER_TICK
                    || (budget.files > 0 && budget.bytes + metadata.len() > HISTORY_BYTES_PER_TICK)
                {
                    return Err(crate::HistoryDeferred.into());
                }
                self.backfilled.files += 1;
                self.backfilled.bytes += metadata.len();
                if self.pin_history_file(topic, anchor, path).is_none() {
                    let _ = self
                        .hub
                        .media()
                        .record_refused(path, metadata.len(), modified);
                }
            }
        }
        // A reply's tracks, decided with its videos as a live delivery would.
        for (_, anchor, entry) in &replies {
            let labels: HashMap<String, String> =
                vendetta_media::video::media_references(&entry.text)
                    .into_iter()
                    .filter_map(|reference| {
                        let (_, path) =
                            vendetta_media::video::media_reference_path(&reference.target)?;
                        Some((
                            path.file_name()?.to_string_lossy().into_owned(),
                            reference.label,
                        ))
                    })
                    .collect();
            let subtitles: Vec<(PathBuf, String)> = entry
                .files
                .iter()
                .filter(|path| vendetta_media::subtitles::is_subtitle(path))
                .map(|path| {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned());
                    let label = name.and_then(|name| labels.get(&name).cloned());
                    (path.clone(), label.unwrap_or_default())
                })
                .collect();
            let videos: Vec<(PathBuf, Option<u32>)> = entry
                .files
                .iter()
                .filter(|path| {
                    vendetta_media::video::linked(path)
                        == Some(vendetta_media::video::Linked::Video)
                })
                .map(|path| {
                    let kept = self
                        .hub
                        .media()
                        .export_ref(topic, anchor, path)
                        .filter(|blob| blob.mime.starts_with("video/") && blob.size > 0);
                    (path.clone(), kept.and_then(|blob| blob.duration_ms))
                })
                .collect();
            // Files not decided yet count in this tick's budget, as copies do;
            // the rest wait for a later tick.
            let mut now = Vec::new();
            let mut deferred = false;
            for (path, label) in subtitles {
                let key = (topic.map(str::to_owned), (*anchor).to_owned(), path.clone());
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let known = self.tracks.contains_key(&key)
                    || videos.iter().any(|(video, _)| {
                        self.hub
                            .media()
                            .tracks(topic, anchor, video)
                            .iter()
                            .any(|track| track.file_name == name)
                    });
                if !known {
                    let size = fs::metadata(&path).map_or(0, |metadata| metadata.len());
                    let budget = &self.backfilled;
                    if budget.files >= HISTORY_FILES_PER_TICK
                        || (budget.files > 0 && budget.bytes + size > HISTORY_BYTES_PER_TICK)
                    {
                        deferred = true;
                        break;
                    }
                    self.backfilled.files += 1;
                    self.backfilled.bytes += size;
                }
                now.push((path, label, None));
            }
            if !now.is_empty() {
                self.decide_tracks(topic, anchor, &videos, &now);
            }
            if deferred {
                return Err(crate::HistoryDeferred.into());
            }
        }
        let mut found = HashMap::new();
        let media = self.hub.media();
        for (index, anchor, entry) in replies {
            let blobs: Vec<wire::BlobRef> = entry
                .files
                .iter()
                .filter_map(|path| media.export_ref(topic, anchor, path))
                .collect();
            if !blobs.is_empty() {
                found.insert(index, blobs);
            }
        }
        Ok(found)
    }

    /// Matches a reply's subtitle files to its videos (a duration when kept)
    /// and keeps each on its video's export, once per chat, reply, and file;
    /// returns a line for each that stays a link.
    fn decide_tracks(
        &mut self,
        topic: Option<&str>,
        anchor: &str,
        videos: &[(PathBuf, Option<u32>)],
        subtitles: &[(PathBuf, String, Option<crate::StagedTemp>)],
    ) -> Vec<String> {
        use vendetta_media::subtitles::{self as subs, Matching};
        let stem = |path: &Path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let kept: Vec<(&PathBuf, u32)> = videos
            .iter()
            .filter_map(|(path, duration)| Some((path, (*duration)?)))
            .collect();
        let stems: Vec<String> = kept.iter().map(|(path, _)| stem(path)).collect();
        let stems: Vec<&str> = stems.iter().map(String::as_str).collect();
        let mut notes = Vec::new();
        for (path, label, source) in subtitles {
            let key = (topic.map(str::to_owned), anchor.to_owned(), path.clone());
            if let Some(decided) = self.tracks.get(&key) {
                notes.extend(decided.clone());
                continue;
            }
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let refuse = |why: String| Some(format!("Subtitles {name} were not attached: {why}."));
            // Named for a video that stayed a link: never the only kept one instead.
            let named_kept = stems.iter().any(|kept| subs::named(&name, kept).is_some());
            let named_unkept = videos.iter().any(|(video, duration)| {
                duration.is_none() && subs::named(&name, &stem(video)).is_some()
            });
            let decided = match subs::video_for(&name, &stems) {
                _ if named_unkept && !named_kept => refuse("its video was not attached".into()),
                Err(Matching::None) => {
                    let linked = videos
                        .iter()
                        .any(|(video, _)| subs::named(&name, &stem(video)).is_some());
                    refuse(if linked {
                        "its video was not attached".into()
                    } else {
                        "no video in this reply matches its name".into()
                    })
                }
                Err(Matching::Several(found)) => refuse(format!(
                    "it matches more than one video ({})",
                    found
                        .iter()
                        .map(|&index| kept[index]
                            .0
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
                Ok(index) => {
                    let (video, duration) = kept[index];
                    self.keep_track(TrackInput {
                        topic,
                        anchor,
                        video,
                        duration_ms: duration,
                        path,
                        source: source.as_deref().map(Path::new),
                        name: &name,
                        label,
                    })
                    .err()
                    .and_then(refuse)
                }
            };
            if self.tracks.len() >= MAX_VIDEO_DECISIONS {
                self.tracks.clear();
            }
            self.tracks.insert(key, decided.clone());
            notes.extend(decided);
        }
        notes
    }

    /// Reads, checks, and keeps one subtitle file as a track of `video`.
    fn keep_track(&self, input: TrackInput<'_>) -> std::result::Result<(), String> {
        let TrackInput {
            topic,
            anchor,
            video,
            duration_ms,
            path,
            source,
            name,
            label,
        } = input;
        use vendetta_media::subtitles as subs;
        let known = self.hub.media().tracks(topic, anchor, video);
        if known.iter().any(|track| track.file_name == name) {
            return Ok(());
        }
        let video_name = video
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if known.len() >= subs::MAX_TRACKS {
            return Err(format!(
                "{video_name} already has {} subtitle tracks",
                subs::MAX_TRACKS
            ));
        }
        let unreadable = || vendetta_media::video::Refusal::Unreadable.to_string();
        let (mut file, metadata) =
            vendetta_media::video::open(source.unwrap_or(path)).map_err(|_| unreadable())?;
        if metadata.len() > subs::MAX_BYTES as u64 {
            return Err(subs::Refusal::TooLarge.to_string());
        }
        let mut bytes = Vec::new();
        std::io::Read::by_ref(&mut file)
            .take(subs::MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        let vtt = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("vtt"));
        let cues = subs::parse(&bytes, vtt, duration_ms).map_err(|refusal| refusal.to_string())?;
        let vtt = subs::kept(&cues).map_err(|refusal| refusal.to_string())?;
        // The parts after the video's name, or after the file's first word
        // when it goes with the reply's only video.
        let video_stem = video
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let named = subs::named(name, &video_stem)
            .or_else(|| subs::named(name, name.split('.').next().unwrap_or_default()))
            .unwrap_or(subs::Named {
                role: subs::Role::Subtitles,
                language: None,
                words: None,
            });
        // The link's text, unless it only repeats the name or a part of it.
        let repeats = name
            .to_lowercase()
            .split('.')
            .chain(std::iter::once(name.to_lowercase().as_str()))
            .any(|part| part == label.to_lowercase());
        let label = if !label.is_empty() && !repeats && label != video_stem {
            label.to_owned()
        } else {
            named
                .words
                .clone()
                .unwrap_or_else(|| named.role.name().to_owned())
        };
        let mut media = self.hub.media();
        let id = media
            .pin_track(&vtt, name, cues.len() as u32, topic)
            .map_err(|_| vendetta_media::video::Refusal::Unkept.to_string())?;
        let sha = media
            .sha(&id)
            .ok_or_else(|| vendetta_media::video::Refusal::Unkept.to_string())?;
        media
            .add_track(
                topic,
                anchor,
                video,
                crate::media_store::Track {
                    sha,
                    file_name: name.to_owned(),
                    role: match named.role {
                        subs::Role::Narration => wire::SubtitleRole::Narration,
                        subs::Role::Onscreen => wire::SubtitleRole::Onscreen,
                        subs::Role::Subtitles => wire::SubtitleRole::Subtitles,
                    },
                    label,
                    language: named.language,
                    source: path.to_owned(),
                },
            )
            .map_err(|_| vendetta_media::video::Refusal::Unkept.to_string())
    }

    fn pin_history_file(
        &self,
        topic: Option<&str>,
        anchor: &str,
        path: &Path,
    ) -> Option<wire::BlobRef> {
        use crate::media_store::Store;
        let id = if let Some(kind) = vendetta_media::video::linked(path) {
            let directory = self.hub.media().directory().to_owned();
            let staged = Store::stage_media(&directory, path, kind).ok()?;
            self.hub.media().commit(staged, topic).ok()?
        } else {
            let image = vendetta_media::Image::read(path).ok()?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned);
            self.hub
                .media()
                .pin_image(&image, name, topic, false)
                .ok()?
        };
        let mut media = self.hub.media();
        media.record_export(topic, anchor, path, &id).ok()?;
        media.blob_ref(&id)
    }
}

/// A marked item a history copy names that is no longer kept: listed with
/// what its prompt said, `size: 0`.
pub(super) fn gone(item: &crate::marks::Parsed) -> wire::BlobRef {
    use crate::marks::MediaKind;
    let kind = item.media.kind;
    let mime = match (item.extension.as_deref(), kind) {
        (Some("mov"), MediaKind::Video) => "video/quicktime",
        (_, MediaKind::Video) => "video/mp4",
        (Some("mp3"), MediaKind::Audio) => "audio/mpeg",
        (Some("wav"), MediaKind::Audio) => "audio/wav",
        (Some("flac"), MediaKind::Audio) => "audio/flac",
        (_, MediaKind::Audio) => "audio/mp4",
        (Some("png"), _) => "image/png",
        (Some("webp"), _) => "image/webp",
        _ => "image/jpeg",
    };
    let visual = kind != MediaKind::Audio;
    wire::BlobRef {
        id: item.id.clone(),
        mime: mime.into(),
        size: 0,
        width: visual.then_some(item.media.width),
        height: visual.then_some(item.media.height),
        file_name: Some(item.name.clone()),
        duration: None,
        subtitles: Vec::new(),
        duration_ms: item.media.duration_ms,
        frame_rate: None,
    }
}
