//! The owner's marks on photos, videos, and audio files an agent sent: their checks, the
//! block the agent's prompt carries, and reading that block back from a
//! transcript, so a history copy shows the same marks.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
};

use crate::app_wire::{CueEdit, Mark, MarkRect, MarkStroke, SubtitleRole};
use muxscope_media::subtitles::Cue;

pub(crate) const MAX_MARKS: usize = 20;
pub(crate) const MAX_NOTE: usize = 1000;
const MAX_POINTS: usize = 64;
const MAX_STROKE_WIDTH: f64 = 0.25;
/// What the block begins with, after the owner's text and a blank line.
pub(crate) const START: &str = "Muxscope marks: ";
const EPSILON: f64 = 1e-6;

/// What the header says when the owner's message above the block was spoken.
const SPOKEN_MESSAGE: &str = " The owner's message above was spoken.";
const SPOKEN: &str = " Spoken notes and messages are transcriptions; read past misheard words.";
/// What the header says for each role a cue mark touches.
const NARRATION: &str = " Narration cues are the voice-over's words: re-voice the lines that change and re-time the cut.";
const ONSCREEN: &str = " On-screen text cues are text drawn on the frames: change the text shown.";
const CAPTIONS: &str = " Subtitle cues are captions: change the caption text.";
const SUGGESTED: &str = " Suggested: lines are the owner's exact wording.";
/// A suggested cue's text.
pub(crate) const MAX_SUGGEST: usize = muxscope_media::subtitles::MAX_CUE_CHARS;
/// The block's typed parts, before any spoken note.
pub(crate) const MAX_TYPED_BLOCK: usize = 48 * 1024;

/// A subtitle track a cue mark is on, as the server knows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Track {
    pub id: String,
    /// The video it belongs to.
    pub video: String,
    pub file_name: String,
    pub role: SubtitleRole,
    pub label: String,
    pub cues: Vec<Cue>,
    /// Where the agent sent it from, already worded.
    pub sent_from: String,
    /// The private copy, already worded.
    pub pinned: String,
}

/// The tracks cue marks name, by the video and the track: byte-identical
/// tracks of two videos share an ID.
pub(crate) type Tracks = HashMap<(String, String), Track>;

/// How the prompt names a role: in a track's line, and before "cue".
fn role_words(role: SubtitleRole) -> (&'static str, &'static str) {
    match role {
        SubtitleRole::Narration => ("narration", "narration"),
        SubtitleRole::Onscreen => ("on-screen text", "on-screen text"),
        SubtitleRole::Subtitles => ("subtitles", "subtitle"),
    }
}

/// Whether a mark is on a subtitle cue.
pub(crate) fn is_cue_mark(mark: &Mark) -> bool {
    mark.track.is_some() || mark.cue.is_some() || mark.cue_edit.is_some() || mark.suggest.is_some()
}

fn check_text(text: &str, what: &str) -> Result<()> {
    ensure!(
        (1..=MAX_SUGGEST).contains(&text.chars().count()),
        "{what} is 1 to {MAX_SUGGEST} characters"
    );
    ensure!(
        text.lines().count() <= muxscope_media::subtitles::MAX_CUE_LINES,
        "{what} has at most {} lines",
        muxscope_media::subtitles::MAX_CUE_LINES
    );
    ensure!(
        !text.chars().any(|ch| ch.is_control() && ch != '\n'),
        "{what} has a control character"
    );
    Ok(())
}

/// Checks one cue mark against its track.
fn validate_cue(mark: &Mark, item: &Media, tracks: &Tracks, spoken: &[u32]) -> Result<()> {
    let track = mark
        .track
        .as_ref()
        .and_then(|id| tracks.get(&(mark.blob.clone(), id.clone())))
        .filter(|track| track.video == mark.blob && item.kind == MediaKind::Video)
        .context("A cue mark names a track of the video it marks")?;
    ensure!(
        mark.rect.is_none() && mark.stroke.is_none(),
        "A cue mark has no region"
    );
    let cue = mark.cue.context("A cue mark names its cue")?;
    let count = track.cues.len() as u32;
    let exact = |mark: &Mark| -> Result<&Cue> {
        let found = track
            .cues
            .get((cue as usize).wrapping_sub(1))
            .filter(|_| (1..=count).contains(&cue))
            .context("A cue mark names a cue the track does not have")?;
        ensure!(
            mark.at_ms.is_none()
                && mark.start_ms == Some(found.start_ms)
                && mark.end_ms == Some(found.end_ms),
            "A cue mark gives its cue's own times"
        );
        Ok(found)
    };
    match mark.cue_edit {
        Some(CueEdit::Change) => {
            let found = exact(mark)?;
            let suggest = mark
                .suggest
                .as_deref()
                .context("A changed cue has its new text")?;
            check_text(suggest, "A suggested cue")?;
            ensure!(suggest != found.text, "That cue already says this");
        }
        Some(CueEdit::Remove) => {
            exact(mark)?;
            ensure!(mark.suggest.is_none(), "A removed cue has no new text");
        }
        Some(CueEdit::Add) => {
            ensure!(cue <= count, "A new cue follows a cue the track has");
            let after = if cue == 0 {
                0
            } else {
                track.cues[cue as usize - 1].start_ms
            };
            let at = mark.at_ms.context("A new cue starts somewhere")?;
            ensure!(
                at >= after && at <= item.duration_ms.unwrap_or(0),
                "A new cue starts after the cue it follows, within the video"
            );
            ensure!(
                mark.start_ms.is_none() && mark.end_ms.is_none(),
                "A new cue has a start alone"
            );
            check_text(
                mark.suggest.as_deref().context("A new cue has its text")?,
                "A new cue",
            )?;
        }
        None => {
            exact(mark)?;
            ensure!(
                mark.suggest.is_none(),
                "A cue's new text says what to do with it"
            );
            ensure!(
                !mark.note.is_empty() || spoken.contains(&mark.number),
                "A note on a cue says something"
            );
        }
    }
    Ok(())
}

/// The owner's voice in a marked send, transcribed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Voice {
    /// The owner's message above the block was spoken.
    pub message: bool,
    /// Each spoken mark note, by mark number.
    pub notes: BTreeMap<u32, String>,
}

/// What a marked item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MediaKind {
    Photo,
    Video,
    Audio,
}

impl MediaKind {
    /// The word an item's header starts with.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Photo => "Photo",
            Self::Video => "Video",
            Self::Audio => "Audio",
        }
    }

    pub(crate) fn timed(self) -> bool {
        self != Self::Photo
    }
}

/// What the owner did with a kept copy, for its `Pinned copy:` line.
pub(crate) fn witnessed(kind: MediaKind) -> &'static str {
    if kind == MediaKind::Audio {
        "(what the owner heard)"
    } else {
        "(what the owner saw)"
    }
}

/// A marked photo, video, or audio file, as the server knows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Media {
    pub kind: MediaKind,
    pub width: u32,
    pub height: u32,
    pub duration_ms: Option<u32>,
}

/// Checks marks and the pictures that show them (each picture's mark
/// numbers, in attachment order) against what they mark.
pub(crate) fn validate(
    marks: &[Mark],
    pictures: &[Vec<u32>],
    media: &HashMap<String, Media>,
    tracks: &Tracks,
    spoken: &[u32],
) -> Result<()> {
    ensure!(
        (1..=MAX_MARKS).contains(&marks.len()),
        "Send 1 to {MAX_MARKS} marks"
    );
    for (index, mark) in marks.iter().enumerate() {
        ensure!(
            mark.number as usize == index + 1,
            "Marks are numbered 1 to N in order"
        );
        ensure!(
            mark.note.chars().count() <= MAX_NOTE,
            "A mark's note is at most {MAX_NOTE} characters"
        );
        ensure!(
            !mark.note.chars().any(|ch| ch.is_control() && ch != '\n'),
            "A mark's note has a control character"
        );
        let Some(item) = media.get(&mark.blob) else {
            bail!("A mark names media that message does not have");
        };
        if is_cue_mark(mark) {
            validate_cue(mark, item, tracks, spoken)?;
            continue;
        }
        ensure!(
            !(mark.rect.is_some() && mark.stroke.is_some()),
            "A mark has one place"
        );
        if let Some(rect) = &mark.rect {
            let finite = [rect.x, rect.y, rect.w, rect.h]
                .iter()
                .all(|value| value.is_finite());
            ensure!(
                finite
                    && rect.x >= 0.0
                    && rect.y >= 0.0
                    && rect.w > 0.0
                    && rect.h > 0.0
                    && rect.x + rect.w <= 1.0 + EPSILON
                    && rect.y + rect.h <= 1.0 + EPSILON,
                "A mark's rectangle must lie within the picture"
            );
        }
        if let Some(stroke) = &mark.stroke {
            ensure!(
                (2..=MAX_POINTS).contains(&stroke.points.len()),
                "A highlight has 2 to {MAX_POINTS} points"
            );
            ensure!(
                stroke.width.is_finite() && stroke.width > 0.0 && stroke.width <= MAX_STROKE_WIDTH,
                "A highlight's width is above 0 and at most {MAX_STROKE_WIDTH}"
            );
            ensure!(
                stroke
                    .points
                    .iter()
                    .flatten()
                    .all(|value| value.is_finite() && (0.0..=1.0).contains(value)),
                "A highlight must lie within the picture"
            );
        }
        let times = (mark.at_ms, mark.start_ms, mark.end_ms);
        if item.kind == MediaKind::Audio {
            ensure!(
                mark.rect.is_none() && mark.stroke.is_none(),
                "An audio mark is a time or a segment"
            );
        }
        if item.kind.timed() {
            let duration = item.duration_ms.unwrap_or(0);
            match times {
                (Some(at), None, None) => {
                    ensure!(at <= duration, "A mark's frame is past the video's end")
                }
                (None, Some(start), Some(end)) => ensure!(
                    start < end && end <= duration,
                    "A mark's segment must start before it ends, within the video"
                ),
                _ => bail!("A mark on a video or audio file names a time or a segment"),
            }
        } else {
            ensure!(times == (None, None, None), "A mark on a photo has no time");
            ensure!(
                mark.rect.is_some() || mark.stroke.is_some(),
                "A mark on a photo has a rectangle or a highlight"
            );
        }
    }
    // One change, removal, or note per cue; any number of new cues.
    let mut cues = std::collections::HashSet::new();
    for mark in marks.iter().filter(|mark| is_cue_mark(mark)) {
        if mark.cue_edit != Some(CueEdit::Add) {
            ensure!(
                cues.insert((&mark.blob, mark.track.clone(), mark.cue)),
                "One mark per cue, besides new cues"
            );
        }
    }
    let mut shown = vec![0usize; marks.len()];
    for picture in pictures {
        ensure!(!picture.is_empty(), "A marked picture names its marks");
        let mut frame = None;
        for number in picture {
            let mark = marks
                .get((*number as usize).wrapping_sub(1))
                .filter(|_| *number > 0);
            let Some(mark) = mark else {
                bail!("A marked picture names a mark that is not there");
            };
            ensure!(!is_cue_mark(mark), "A cue mark has no picture");
            ensure!(
                media
                    .get(&mark.blob)
                    .is_some_and(|item| item.kind != MediaKind::Audio),
                "An audio mark has no picture"
            );
            shown[*number as usize - 1] += 1;
            let at = (mark.blob.as_str(), mark.at_ms.or(mark.start_ms));
            ensure!(
                *frame.get_or_insert(at) == at,
                "A marked picture shows one photo or one video frame"
            );
        }
    }
    for (mark, count) in marks.iter().zip(shown) {
        let placed = mark.rect.is_some() || mark.stroke.is_some();
        ensure!(
            count <= 1 && (!placed || count == 1),
            "Each mark with a place is on exactly one picture"
        );
    }
    Ok(())
}

/// A marked item as the agent reads about it.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub id: String,
    pub media: Media,
    pub name: String,
    /// Where the agent sent it from, already worded.
    pub sent_from: String,
    /// The private copy, already worded.
    pub pinned: String,
    /// Its tracks that cue marks name, in first-mark order.
    pub tracks: Vec<Track>,
}

/// A marked send on its way to the agent: checked, with the owner's voice
/// still to be transcribed when it has any.
#[derive(Clone)]
pub(crate) struct Pending {
    pub marks: Vec<Mark>,
    pub items: Vec<Item>,
    pub pictures: Vec<Vec<u32>>,
    /// The recordings, in the order sent.
    pub clips: Vec<Clip>,
    /// Their transcripts, once every clip has one.
    pub heard: Option<Heard>,
}

/// A recording on a marked send: a mark's note, or the message's text.
#[derive(Clone)]
pub(crate) struct Clip {
    pub mark: Option<u32>,
    pub voice: crate::RemoteVoice,
}

/// A marked send's recordings, transcribed, and the agent they were for.
#[derive(Clone)]
pub(crate) struct Heard {
    /// The message's own text, spoken.
    pub said: Option<String>,
    pub notes: BTreeMap<u32, String>,
    /// The exact agent (ID, process, conversation) when the clips went out.
    pub agent: (String, String, String),
}

impl Pending {
    /// Recordings wait for their transcripts before the block can be written.
    pub(crate) fn awaiting(&self) -> bool {
        !self.clips.is_empty() && self.heard.is_none()
    }

    /// The block the agent's prompt carries.
    pub(crate) fn block(&self) -> String {
        let voice = self
            .heard
            .as_ref()
            .map_or_else(Voice::default, |heard| Voice {
                message: heard.said.is_some(),
                notes: heard.notes.clone(),
            });
        render(&self.marks, &self.items, &self.pictures, &voice)
    }

    /// What each clip said, by its mark (`None` for the message's text).
    pub(crate) fn transcripts(&self) -> Vec<(Option<u32>, String)> {
        let Some(heard) = &self.heard else {
            return Vec::new();
        };
        heard
            .said
            .iter()
            .map(|said| (None, said.clone()))
            .chain(
                heard
                    .notes
                    .iter()
                    .map(|(mark, note)| (Some(*mark), note.clone())),
            )
            .collect()
    }
}

/// Each marked blob, in first-mark order.
pub(crate) fn order(marks: &[Mark]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for mark in marks {
        if !ids.contains(&mark.blob) {
            ids.push(mark.blob.clone());
        }
    }
    ids
}

fn single_line(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { '?' } else { ch })
        .collect()
}

/// `m:ss.mmm`, or `h:mm:ss.mmm` from an hour.
pub(crate) fn clock(ms: u32) -> String {
    let (hours, rest) = (ms / 3_600_000, ms % 3_600_000);
    let (minutes, rest) = (rest / 60_000, rest % 60_000);
    let (seconds, millis) = (rest / 1000, rest % 1000);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{millis:03}")
    } else {
        format!("{minutes}:{seconds:02}.{millis:03}")
    }
}

/// A mark's region, normalized and clamped: a rectangle's own, or a
/// highlight's points widened by half its width in pixels.
fn region(mark: &Mark, media: &Media) -> Option<(f64, f64, f64, f64)> {
    if let Some(rect) = &mark.rect {
        return Some((rect.x, rect.y, rect.x + rect.w, rect.y + rect.h));
    }
    let stroke = mark.stroke.as_ref()?;
    let pad_x = stroke.width / 2.0;
    let pad_y = pad_x * f64::from(media.width) / f64::from(media.height.max(1));
    let xs = stroke.points.iter().map(|point| point[0]);
    let ys = stroke.points.iter().map(|point| point[1]);
    let min = |values: &mut dyn Iterator<Item = f64>| values.fold(f64::INFINITY, f64::min);
    let max = |values: &mut dyn Iterator<Item = f64>| values.fold(f64::NEG_INFINITY, f64::max);
    Some((
        (min(&mut xs.clone()) - pad_x).max(0.0),
        (min(&mut ys.clone()) - pad_y).max(0.0),
        (max(&mut xs.clone()) + pad_x).min(1.0),
        (max(&mut ys.clone()) + pad_y).min(1.0),
    ))
}

/// The block the agent's prompt carries after the owner's text. `pictures`
/// are the marked pictures' mark numbers in attachment order: picture K is
/// image K of the prompt.
pub(crate) fn render(
    marks: &[Mark],
    items: &[Item],
    pictures: &[Vec<u32>],
    voice: &Voice,
) -> String {
    let mut out = format!(
        "{START}the owner marked {} {} you sent. Act on each numbered note.",
        items.len(),
        if items.len() == 1 { "thing" } else { "things" }
    );
    match pictures.len() {
        0 => {}
        1 => {
            out.push_str(" Image 1 below shows where each mark is, with its number, not its note.")
        }
        count => {
            let _ = write!(
                out,
                " Images 1-{count} below show where each mark is, with its number, not its note."
            );
        }
    }
    // What a change means on each role the cue marks touch.
    let roles: Vec<SubtitleRole> = items
        .iter()
        .flat_map(|item| item.tracks.iter())
        .filter(|track| {
            marks
                .iter()
                .any(|mark| mark.track.as_deref() == Some(&track.id))
        })
        .map(|track| track.role)
        .collect();
    for (role, sentence) in [
        (SubtitleRole::Narration, NARRATION),
        (SubtitleRole::Onscreen, ONSCREEN),
        (SubtitleRole::Subtitles, CAPTIONS),
    ] {
        if roles.contains(&role) {
            out.push_str(sentence);
        }
    }
    if marks.iter().any(|mark| {
        matches!(mark.cue_edit, Some(CueEdit::Change | CueEdit::Add)) && mark.track.is_some()
    }) {
        out.push_str(SUGGESTED);
    }
    if voice.message {
        out.push_str(SPOKEN_MESSAGE);
    }
    if voice.message || !voice.notes.is_empty() {
        out.push_str(SPOKEN);
    }
    for (index, item) in items.iter().enumerate() {
        let media = &item.media;
        let _ = write!(
            out,
            "\n\n{} {} {}\n- Sent from: {}\n- Pinned copy: {}\n- ",
            media.kind.word(),
            index + 1,
            single_line(&item.name),
            single_line(&item.sent_from),
            single_line(&item.pinned),
        );
        if media.kind != MediaKind::Audio {
            let _ = write!(out, "{}x{}", media.width, media.height);
        }
        if let Some(duration) = media.duration_ms.filter(|_| media.kind.timed()) {
            if media.kind != MediaKind::Audio {
                out.push_str(", ");
            }
            let _ = write!(out, "{} ({duration} ms)", clock(duration));
        }
        for track in &item.tracks {
            let _ = write!(
                out,
                "\n- Track {} ({}) {}\n  Sent from: {}\n  Pinned copy: {}",
                json(&track.label),
                role_words(track.role).0,
                single_line(&track.file_name),
                single_line(&track.sent_from),
                single_line(&track.pinned),
            );
        }
        for mark in marks.iter().filter(|mark| mark.blob == item.id) {
            if is_cue_mark(mark) {
                render_cue(&mut out, mark, item, voice.notes.get(&mark.number));
                continue;
            }
            let _ = write!(out, "\n- Mark {}", mark.number);
            match (mark.at_ms, mark.start_ms, mark.end_ms) {
                (Some(at), _, _) => {
                    let _ = write!(out, " at {} ({at} ms)", clock(at));
                }
                (None, Some(start), Some(end)) => {
                    let _ = write!(
                        out,
                        " from {} to {} ({start}-{end} ms)",
                        clock(start),
                        clock(end)
                    );
                }
                _ => {}
            }
            if let Some((x0, y0, x1, y1)) = region(mark, media) {
                let timed = mark.at_ms.is_some() || mark.start_ms.is_some();
                let (width, height) = (f64::from(media.width), f64::from(media.height));
                let _ = write!(
                    out,
                    "{}{} x {x0:.4}-{x1:.4}, y {y0:.4}-{y1:.4} (pixels {},{} to {},{})",
                    if timed { "; " } else { " " },
                    if mark.rect.is_some() {
                        "rectangle"
                    } else {
                        "highlight over"
                    },
                    (x0 * width).round(),
                    (y0 * height).round(),
                    (x1 * width).round(),
                    (y1 * height).round(),
                );
            }
            if let Some(picture) = pictures
                .iter()
                .position(|picture| picture.contains(&mark.number))
            {
                let _ = write!(out, "; image {}", picture + 1);
            }
            let spoken = voice.notes.get(&mark.number);
            if !mark.note.is_empty() || spoken.is_none() {
                let _ = write!(
                    out,
                    ". Note: {}",
                    serde_json::to_string(&mark.note).unwrap_or_default()
                );
            }
            if let Some(spoken) = spoken {
                let _ = write!(
                    out,
                    ". Spoken note: {}",
                    serde_json::to_string(spoken).unwrap_or_default()
                );
            }
            if let Some(stroke) = &mark.stroke {
                let _ = write!(out, "\n  Highlight path (width {:.4}):", stroke.width);
                for point in &stroke.points {
                    let _ = write!(out, " {:.4},{:.4}", point[0], point[1]);
                }
            }
        }
    }
    out
}

fn json(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// A cue mark's lines: what to do to which cue of which track, the notes,
/// then the cue's text and the owner's.
fn render_cue(out: &mut String, mark: &Mark, item: &Item, spoken: Option<&String>) {
    let Some(track) = item
        .tracks
        .iter()
        .find(|track| Some(&track.id) == mark.track.as_ref())
    else {
        return;
    };
    let words = role_words(track.role).1;
    let named = format!("{} ({})", json(&track.label), single_line(&track.file_name));
    let cue = mark.cue.unwrap_or(0);
    let current = track
        .cues
        .get((cue as usize).wrapping_sub(1))
        .map(|cue| cue.text.as_str());
    let _ = write!(out, "\n- Mark {}: ", mark.number);
    match (mark.cue_edit, mark.at_ms, mark.start_ms, mark.end_ms) {
        (Some(CueEdit::Add), Some(at), _, _) => {
            let article = if words.starts_with(['a', 'e', 'i', 'o', 'u']) {
                "an"
            } else {
                "a"
            };
            let _ = write!(
                out,
                "add {article} {words} cue to {named} after cue {cue}, at {} ({at} ms).",
                clock(at)
            );
        }
        (edit, _, Some(start), Some(end)) => {
            let verb = match edit {
                Some(CueEdit::Change) => "change",
                Some(CueEdit::Remove) => "remove",
                _ => "note on",
            };
            let _ = write!(
                out,
                "{verb} {words} cue {cue} of {named}, from {} to {} ({start}-{end} ms).",
                clock(start),
                clock(end)
            );
        }
        _ => {}
    }
    if !mark.note.is_empty() {
        let _ = write!(out, " Note: {}", json(&mark.note));
    }
    if let Some(spoken) = spoken {
        let _ = write!(
            out,
            "{}Spoken note: {}",
            if mark.note.is_empty() { " " } else { ". " },
            json(spoken)
        );
    }
    if mark.cue_edit != Some(CueEdit::Add)
        && let Some(current) = current
    {
        let _ = write!(out, "\n  Current:   {}", json(current));
    }
    if let Some(suggest) = &mark.suggest {
        let _ = write!(out, "\n  Suggested: {}", json(suggest));
    }
}

/// A marked item read back from a block.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Parsed {
    pub id: String,
    pub media: Media,
    pub name: String,
    /// The pinned copy's file extension, when the block names its file.
    pub extension: Option<String>,
    /// Its tracks the block lists.
    pub tracks: Vec<ParsedTrack>,
}

/// A track read back from a block.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParsedTrack {
    pub id: String,
    pub file_name: String,
    pub role: SubtitleRole,
    pub label: String,
}

/// A prompt's marks block read back.
pub(crate) struct Read<'a> {
    /// The owner's text before it.
    pub before: &'a str,
    /// The block itself, as [`render`] wrote it.
    pub block: &'a str,
    pub marks: Vec<Mark>,
    pub items: Vec<Parsed>,
    pub voice: Voice,
}

/// The content key of a marked owner message, over its block: the same for
/// the live message and its history copy.
pub(crate) fn key(block: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("owner\nmarks\n{block}"));
    let hex: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}{hex}", crate::app_wire::MEDIA_KEY)
}

/// A prompt's marks block, or `None` when it has none that reads back whole.
pub(crate) fn parse(prompt: &str) -> Option<Read<'_>> {
    // The block comes last, and nothing in it starts a line with START, so
    // the last one is it, whatever the owner's text holds.
    let start = match prompt.rfind(&format!("\n\n{START}")) {
        Some(at) => at + 2,
        None if prompt.starts_with(START) => 0,
        None => return None,
    };
    let before = prompt[..start].trim_end_matches('\n');
    let whole = &prompt[start..];
    // The pictures' private files follow the block.
    let whole = match whole.find("\n\nMessaging photo delivered") {
        Some(end) => &whole[..end],
        None => whole,
    };
    let block = &whole[START.len()..];
    let mut marks = Vec::new();
    let mut items: Vec<Parsed> = Vec::new();
    let header = block.split("\n\n").next()?;
    let mut voice = Voice {
        message: header.contains(SPOKEN_MESSAGE),
        notes: BTreeMap::new(),
    };
    for paragraph in block.split("\n\n").skip(1) {
        let mut lines = paragraph.lines();
        let header = lines.next()?;
        let (kind, rest) = header.split_once(' ')?;
        let kind = match kind {
            "Video" => MediaKind::Video,
            "Photo" => MediaKind::Photo,
            "Audio" => MediaKind::Audio,
            _ => return None,
        };
        let (number, name) = rest.split_once(' ')?;
        if number.parse::<usize>().ok()? != items.len() + 1 {
            return None;
        }
        let mut item = Parsed {
            id: String::new(),
            media: Media {
                kind,
                width: 0,
                height: 0,
                duration_ms: None,
            },
            name: name.to_owned(),
            extension: None,
            tracks: Vec::new(),
        };
        let mut lines = lines.peekable();
        while let Some(line) = lines.next() {
            let line = line.strip_prefix("- ")?;
            if line.starts_with("Sent from: ") {
                continue;
            }
            if let Some(pinned) = line.strip_prefix("Pinned copy: ") {
                let (id, extension) = pinned_id(pinned)?;
                item.id = id;
                item.extension = extension;
            } else if let Some(rest) = line.strip_prefix("Track ") {
                let (label, rest) = json_string(rest)?;
                let (words, file_name) = rest.strip_prefix(" (")?.split_once(") ")?;
                let role = [
                    SubtitleRole::Narration,
                    SubtitleRole::Onscreen,
                    SubtitleRole::Subtitles,
                ]
                .into_iter()
                .find(|role| role_words(*role).0 == words)?;
                lines.next()?.strip_prefix("  Sent from: ")?;
                let pinned = lines.next()?.strip_prefix("  Pinned copy: ")?;
                let (id, _) = pinned_id(pinned)?;
                item.tracks.push(ParsedTrack {
                    id,
                    file_name: file_name.to_owned(),
                    role,
                    label,
                });
            } else if let Some((number, rest)) = line
                .strip_prefix("Mark ")
                .and_then(|mark| mark.split_once(": "))
                .filter(|(number, _)| number.bytes().all(|b| b.is_ascii_digit()))
            {
                let mut text = |label: &str| {
                    let found = lines
                        .peek()
                        .and_then(|next| next.strip_prefix(label))
                        .and_then(json_string)
                        .filter(|(_, rest)| rest.is_empty())
                        .map(|(text, _)| text);
                    if found.is_some() {
                        lines.next();
                    }
                    found
                };
                let current = text("  Current:   ");
                let suggested = text("  Suggested: ");
                let (mark, spoken) =
                    parse_cue(number.parse().ok()?, rest, &item, current, suggested)?;
                if let Some(spoken) = spoken {
                    voice.notes.insert(mark.number, spoken);
                }
                marks.push(mark);
            } else if let Some(mark) = line.strip_prefix("Mark ") {
                let path = lines
                    .peek()
                    .and_then(|next| next.strip_prefix("  Highlight path (width "))
                    .map(str::to_owned);
                if path.is_some() {
                    lines.next();
                }
                let (mark, spoken) = parse_mark(mark, path.as_deref(), &item)?;
                // An audio file has no picture to place a mark on.
                if kind == MediaKind::Audio && (mark.rect.is_some() || mark.stroke.is_some()) {
                    return None;
                }
                if let Some(spoken) = spoken {
                    voice.notes.insert(mark.number, spoken);
                }
                marks.push(mark);
            } else {
                let (size, length) = match (kind, line.split_once(", ")) {
                    (MediaKind::Audio, _) => (None, Some(line)),
                    (_, Some((size, length))) => (Some(size), Some(length)),
                    (_, None) => (Some(line), None),
                };
                if let Some(size) = size {
                    let (width, height) = size.split_once('x')?;
                    item.media.width = width.parse().ok()?;
                    item.media.height = height.parse().ok()?;
                }
                if let Some(length) = length {
                    let ms = length.split_once(" (")?.1.strip_suffix(" ms)")?;
                    item.media.duration_ms = Some(ms.parse().ok()?);
                }
            }
        }
        let sized = item.media.width > 0 && item.media.height > 0;
        let whole = match kind {
            MediaKind::Audio => item.media.duration_ms.is_some(),
            _ => sized,
        };
        if item.id.is_empty() || !whole {
            return None;
        }
        items.push(item);
    }
    // The block groups marks by what they mark; their numbers give the order.
    marks.sort_by_key(|mark| mark.number);
    let numbered = marks
        .iter()
        .enumerate()
        .all(|(index, mark)| mark.number as usize == index + 1);
    (!items.is_empty() && !marks.is_empty() && numbered).then_some(Read {
        before,
        block: whole,
        marks,
        items,
        voice,
    })
}

/// The blob ID a `Pinned copy:` line names: from its file's hash, or the ID
/// in parentheses.
fn pinned_id(pinned: &str) -> Option<(String, Option<String>)> {
    let id = |hex: &str| {
        // `get` rather than slicing: byte 32 may fall inside a character.
        let hex = hex.get(..32)?;
        hex.bytes()
            .all(|b| b.is_ascii_hexdigit())
            .then(|| format!("{}{hex}", crate::media_store::PREFIX))
    };
    let witnessed = [MediaKind::Video, MediaKind::Audio]
        .into_iter()
        .find_map(|kind| pinned.strip_suffix(witnessed(kind))?.strip_suffix(' '))
        .or_else(|| pinned.strip_suffix(TRACK_COPY)?.strip_suffix(' '));
    if let Some(inner) = pinned
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" (m-"))
        .map(|(_, inner)| inner)
        && witnessed.is_none()
    {
        return Some((id(inner)?, None));
    }
    let path = witnessed?;
    let file = path.rsplit('/').next()?;
    let (stem, extension) = file.split_once('.')?;
    Some((id(stem)?, Some(extension.to_owned())))
}

/// What a track's `Pinned copy:` line ends with.
pub(crate) const TRACK_COPY: &str = "(normalized WebVTT, what the owner saw)";

/// A cue mark's line after `Mark K: `, with the `Current:` and `Suggested:`
/// texts that followed it.
fn parse_cue(
    number: u32,
    text: &str,
    item: &Parsed,
    current: Option<String>,
    suggested: Option<String>,
) -> Option<(Mark, Option<String>)> {
    let (edit, rest) = if let Some(rest) = text.strip_prefix("change ") {
        (Some(CueEdit::Change), rest)
    } else if let Some(rest) = text.strip_prefix("remove ") {
        (Some(CueEdit::Remove), rest)
    } else if let Some(rest) = text.strip_prefix("note on ") {
        (None, rest)
    } else {
        let rest = text
            .strip_prefix("add a ")
            .or_else(|| text.strip_prefix("add an "))?;
        (Some(CueEdit::Add), rest)
    };
    let adding = edit == Some(CueEdit::Add);
    let (words, rest) = rest.split_once(if adding { " cue to " } else { " cue " })?;
    let (cue, rest) = if adding {
        (None, rest)
    } else {
        let (cue, rest) = rest.split_once(" of ")?;
        (Some(cue.parse::<u32>().ok()?), rest)
    };
    let (label, rest) = json_string(rest)?;
    let rest = rest.strip_prefix(" (")?;
    let (file_name, rest) = rest.split_once(if adding { ") after cue " } else { "), from " })?;
    let track = item
        .tracks
        .iter()
        .find(|track| track.file_name == file_name && track.label == label)?;
    if role_words(track.role).1 != words {
        return None;
    }
    let mut mark = Mark {
        number,
        blob: item.id.clone(),
        note: String::new(),
        at_ms: None,
        start_ms: None,
        end_ms: None,
        rect: None,
        stroke: None,
        track: Some(track.id.clone()),
        cue,
        cue_edit: edit,
        suggest: None,
    };
    let ms = |text: &str| -> Option<u32> { text.parse().ok() };
    let rest = if adding {
        let (after, rest) = rest.split_once(", at ")?;
        mark.cue = Some(ms(after)?);
        let (_, rest) = rest.split_once(" (")?;
        let (at, rest) = rest.split_once(" ms).")?;
        mark.at_ms = Some(ms(at)?);
        rest
    } else {
        let (_, rest) = rest.split_once(" (")?;
        let (range, rest) = rest.split_once(" ms).")?;
        let (start, end) = range.split_once('-')?;
        mark.start_ms = Some(ms(start)?);
        mark.end_ms = Some(ms(end)?);
        rest
    };
    let mut spoken = None;
    let rest = match rest.strip_prefix(" Note: ") {
        Some(rest) => {
            let (note, rest) = json_string(rest)?;
            mark.note = note;
            rest.strip_prefix(".").unwrap_or(rest)
        }
        None => rest,
    };
    if let Some(rest) = rest.strip_prefix(" Spoken note: ") {
        let (said, rest) = json_string(rest)?;
        if !rest.is_empty() {
            return None;
        }
        spoken = Some(said);
    } else if !rest.is_empty() {
        return None;
    }
    // Each kind has exactly its own texts.
    let whole = match edit {
        Some(CueEdit::Change) => current.is_some() && suggested.is_some(),
        Some(CueEdit::Remove) | None => current.is_some() && suggested.is_none(),
        Some(CueEdit::Add) => current.is_none() && suggested.is_some(),
    };
    if !whole {
        return None;
    }
    mark.suggest = suggested;
    Some((mark, spoken))
}

/// A JSON string at the start of `text`, and what follows it.
fn json_string(text: &str) -> Option<(String, &str)> {
    if !text.starts_with('"') {
        return None;
    }
    let mut strings = serde_json::Deserializer::from_str(text).into_iter::<String>();
    let value = strings.next()?.ok()?;
    Some((value, &text[strings.byte_offset()..]))
}

/// A mark's line, and its spoken note when it has one.
fn parse_mark(text: &str, path: Option<&str>, item: &Parsed) -> Option<(Mark, Option<String>)> {
    const TYPED: &str = ". Note: ";
    const SPOKEN: &str = ". Spoken note: ";
    // The place before the notes has no quotes, so the first label is theirs.
    let typed = text.find(TYPED);
    let spoken_at = text.find(SPOKEN);
    let (head, note, rest) = match (typed, spoken_at) {
        (Some(typed), spoken) if spoken.is_none_or(|spoken| typed < spoken) => {
            let (note, rest) = json_string(&text[typed + TYPED.len()..])?;
            (&text[..typed], note, rest)
        }
        (_, Some(spoken)) => (&text[..spoken], String::new(), &text[spoken..]),
        _ => return None,
    };
    let spoken = match rest {
        "" => None,
        rest => {
            let (spoken, rest) = json_string(rest.strip_prefix(SPOKEN)?)?;
            if !rest.is_empty() {
                return None;
            }
            Some(spoken)
        }
    };
    let digits = head.bytes().take_while(u8::is_ascii_digit).count();
    let number: u32 = head[..digits].parse().ok()?;
    let mut rest = &head[digits..];
    let mut mark = Mark {
        number,
        blob: item.id.clone(),
        note,
        at_ms: None,
        start_ms: None,
        end_ms: None,
        rect: None,
        track: None,
        cue: None,
        cue_edit: None,
        suggest: None,
        stroke: None,
    };
    if rest.starts_with(" at ") || rest.starts_with(" from ") {
        let open = rest.find(" (")?;
        let close = rest[open..].find(" ms)")? + open;
        let span = &rest[open + 2..close];
        match span.split_once('-') {
            Some((start, end)) => {
                mark.start_ms = Some(start.parse().ok()?);
                mark.end_ms = Some(end.parse().ok()?);
            }
            None => mark.at_ms = Some(span.parse().ok()?),
        }
        rest = &rest[close + 4..];
    }
    let rest = rest.split("; image ").next()?;
    let rest = rest.strip_prefix("; ").unwrap_or(rest).trim_start();
    if !rest.is_empty() {
        let (shape, rest) = if let Some(rest) = rest.strip_prefix("rectangle x ") {
            ("rect", rest)
        } else {
            ("stroke", rest.strip_prefix("highlight over x ")?)
        };
        let (xs, rest) = rest.split_once(", y ")?;
        let ys = rest.split_once(" (pixels")?.0;
        let range = |text: &str| -> Option<(f64, f64)> {
            let (low, high) = text.split_once('-')?;
            Some((low.parse().ok()?, high.parse().ok()?))
        };
        let ((x0, x1), (y0, y1)) = (range(xs)?, range(ys)?);
        if shape == "rect" {
            mark.rect = Some(MarkRect {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            });
        } else {
            let (width, points) = path?.split_once("):")?;
            let points = points
                .split_whitespace()
                .map(|point| {
                    let (x, y) = point.split_once(',')?;
                    Some([x.parse().ok()?, y.parse().ok()?])
                })
                .collect::<Option<Vec<[f64; 2]>>>()?;
            mark.stroke = Some(MarkStroke {
                width: width.parse().ok()?,
                points,
            });
        }
    }
    Some((mark, spoken))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: &str = "m-3f2a9c0d4b1e8f7a6c5d4e3f2a1b0c9d";
    const PHOTO: &str = "m-9b1e04c2d7a35f6e8b0c1d2e3f4a5b6c";
    const OTHER: &str = "m-55555555555555555555555555555555";
    const AUDIO: &str = "m-0e9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b";

    fn audio() -> Media {
        Media {
            kind: MediaKind::Audio,
            width: 0,
            height: 0,
            duration_ms: Some(1850),
        }
    }

    fn media() -> HashMap<String, Media> {
        HashMap::from([
            (
                VIDEO.to_owned(),
                Media {
                    kind: MediaKind::Video,
                    width: 1920,
                    height: 1080,
                    duration_ms: Some(12_480),
                },
            ),
            (
                PHOTO.to_owned(),
                Media {
                    kind: MediaKind::Photo,
                    width: 1600,
                    height: 900,
                    duration_ms: None,
                },
            ),
        ])
    }

    fn sample() -> Vec<Mark> {
        vec![
            Mark {
                number: 1,
                blob: VIDEO.into(),
                note: "Logo pops in too early".into(),
                at_ms: Some(3200),
                start_ms: None,
                end_ms: None,
                rect: Some(MarkRect {
                    x: 0.1,
                    y: 0.2,
                    w: 0.32,
                    h: 0.35,
                }),
                track: None,
                cue: None,
                cue_edit: None,
                suggest: None,
                stroke: None,
            },
            Mark {
                number: 2,
                blob: VIDEO.into(),
                note: "Make this part slower".into(),
                at_ms: None,
                start_ms: Some(5000),
                end_ms: Some(7500),
                rect: None,
                track: None,
                cue: None,
                cue_edit: None,
                suggest: None,
                stroke: None,
            },
            Mark {
                number: 3,
                blob: PHOTO.into(),
                note: "Label overlaps the axis".into(),
                at_ms: None,
                start_ms: None,
                end_ms: None,
                rect: None,
                track: None,
                cue: None,
                cue_edit: None,
                suggest: None,
                stroke: Some(MarkStroke {
                    width: 0.02,
                    points: vec![[0.30, 0.10], [0.32, 0.12], [0.41, 0.18], [0.48, 0.22]],
                }),
            },
        ]
    }

    fn items() -> Vec<Item> {
        let media = media();
        vec![
            Item {
                id: VIDEO.into(),
                media: media[VIDEO].clone(),
                name: "intro.mp4".into(),
                sent_from: "/home/owner/projects/site/out/intro.mp4".into(),
                pinned: format!(
                    "/state/media/{}0011223344556677889900aabbccddee.mp4 (what the owner saw)",
                    &VIDEO[2..]
                ),
                tracks: Vec::new(),
            },
            Item {
                id: PHOTO.into(),
                media: media[PHOTO].clone(),
                name: "plot.png".into(),
                sent_from: "/home/owner/projects/site/out/plot.png".into(),
                pinned: format!("kept by Muxscope, not readable in your machine ({PHOTO})"),
                tracks: Vec::new(),
            },
        ]
    }

    #[test]
    fn renders_the_block_agents_read() {
        let block = render(&sample(), &items(), &[vec![1], vec![3]], &Voice::default());
        let expected = format!(
            "Muxscope marks: the owner marked 2 things you sent. Act on each numbered note. Images 1-2 below show where each mark is, with its number, not its note.

Video 1 intro.mp4
- Sent from: /home/owner/projects/site/out/intro.mp4
- Pinned copy: /state/media/{}0011223344556677889900aabbccddee.mp4 (what the owner saw)
- 1920x1080, 0:12.480 (12480 ms)
- Mark 1 at 0:03.200 (3200 ms); rectangle x 0.1000-0.4200, y 0.2000-0.5500 (pixels 192,216 to 806,594); image 1. Note: \"Logo pops in too early\"
- Mark 2 from 0:05.000 to 0:07.500 (5000-7500 ms). Note: \"Make this part slower\"

Photo 2 plot.png
- Sent from: /home/owner/projects/site/out/plot.png
- Pinned copy: kept by Muxscope, not readable in your machine ({PHOTO})
- 1600x900
- Mark 3 highlight over x 0.2900-0.4900, y 0.0822-0.2378 (pixels 464,74 to 784,214); image 2. Note: \"Label overlaps the axis\"
  Highlight path (width 0.0200): 0.3000,0.1000 0.3200,0.1200 0.4100,0.1800 0.4800,0.2200",
            &VIDEO[2..]
        );
        assert_eq!(block, expected);
        assert_eq!(clock(3_725_004), "1:02:05.004");
    }

    fn spoken_voice() -> Voice {
        Voice {
            message: true,
            notes: BTreeMap::from([
                (2, "slow this down\nto \"half\" speed".to_owned()),
                (3, "and move it left. Note: \"no\"".to_owned()),
            ]),
        }
    }

    #[test]
    fn spoken_notes_and_messages_render_and_read_back() {
        let mut marks = sample();
        marks[1].note.clear();
        let voice = spoken_voice();
        let block = render(&marks, &items(), &[vec![1], vec![3]], &voice);
        let lines: Vec<&str> = block.lines().collect();
        assert_eq!(
            lines[0],
            "Muxscope marks: the owner marked 2 things you sent. Act on each numbered note. Images 1-2 below show where each mark is, with its number, not its note. The owner's message above was spoken. Spoken notes and messages are transcriptions; read past misheard words."
        );
        assert_eq!(
            lines[7],
            "- Mark 2 from 0:05.000 to 0:07.500 (5000-7500 ms). Spoken note: \"slow this down\\nto \\\"half\\\" speed\""
        );
        assert!(lines[13].ends_with(
            "image 2. Note: \"Label overlaps the axis\". Spoken note: \"and move it left. Note: \\\"no\\\"\""
        ));
        let prompt = format!("make the intro calmer\n\n{block}");
        let read = parse(&prompt).unwrap();
        assert_eq!(read.before, "make the intro calmer");
        assert_eq!(read.voice, voice);
        assert_eq!(read.marks, {
            let mut back = marks.clone();
            back[0].rect = read.marks[0].rect.clone();
            back
        });
        // Only notes: no spoken message line.
        let notes = Voice {
            message: false,
            ..voice.clone()
        };
        let block = render(&marks, &items(), &[vec![1], vec![3]], &notes);
        assert!(!block.contains("message above was spoken"));
        assert!(
            block
                .lines()
                .next()
                .unwrap()
                .ends_with("read past misheard words.")
        );
        assert_eq!(parse(&block).unwrap().voice, notes);
        // A spoken note that does not read back whole is plain text.
        for broken in [
            block.replace("Spoken note: \"slow", "Spoken note: slow"),
            block.replace("speed\"", "speed\" trailing"),
        ] {
            assert!(parse(&broken).is_none(), "{broken}");
        }
    }

    #[test]
    fn reads_the_block_back() {
        let marks = sample();
        let block = render(&marks, &items(), &[vec![1], vec![3]], &Voice::default());
        let prompt = format!(
            "Close. Fix these.\n\n{block}\n\nMessaging photo delivered as a private local image file (not a native attachment): \"/x.jpg\"\nRead it."
        );
        let read = parse(&prompt).unwrap();
        assert_eq!(read.before, "Close. Fix these.");
        assert_eq!(read.block, block);
        assert_eq!(key(read.block), key(&block));
        let (parsed, found) = (read.marks, read.items);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[1], marks[1]);
        let rect = parsed[0].rect.as_ref().unwrap();
        assert!((rect.w - 0.32).abs() < 1e-9 && (rect.h - 0.35).abs() < 1e-9);
        assert_eq!(parsed[0].at_ms, Some(3200));
        assert_eq!(parsed[2].stroke, marks[2].stroke);
        assert_eq!(
            found
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            [VIDEO, PHOTO]
        );
        assert_eq!(found[0].media, media()[VIDEO]);
        assert_eq!(found[0].extension.as_deref(), Some("mp4"));
        assert_eq!(
            (found[1].name.as_str(), found[1].extension.as_ref()),
            ("plot.png", None)
        );
        // A block alone, with no text before it.
        assert_eq!(parse(&block).unwrap().before, "");
        // Notes with quotes and newlines survive.
        let mut tricky = marks.clone();
        tricky[1].note = "a \"quoted\"\nline. Note: x".into();
        let quoted = render(&tricky, &items(), &[vec![1], vec![3]], &Voice::default());
        assert_eq!(parse(&quoted).unwrap().marks[1].note, tricky[1].note);
        // Anything that does not read back whole is plain text.
        for broken in [
            block.replace("Video 1", "Video 2"),
            block.replace("1920x1080", "wide"),
            block.replace("Note: \"Make", "Note: Make"),
            block.replace("- Mark 2", "- Mark 4"),
            "Just text".to_owned(),
        ] {
            assert!(parse(&broken).is_none(), "{broken}");
        }
    }

    /// A small seeded generator, so a failure repeats.
    pub(crate) struct Random(u64);

    impl Random {
        pub(crate) fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        pub(crate) fn below(&mut self, bound: u64) -> u64 {
            self.next() % bound.max(1)
        }

        /// Any UTF-8, weighted toward what the block is made of.
        pub(crate) fn text(&mut self, length: usize) -> String {
            const PIECES: [&str; 14] = [
                "0", "a", "f", "-", ".", " ", "\n", "\"", "(", ")", "/", "x", "é", "😀",
            ];
            (0..length)
                .map(|_| match self.below(4) {
                    0 => char::from_u32({
                        let code = self.below(0x11_0000);
                        code as u32
                    })
                    .unwrap_or('?')
                    .to_string(),
                    _ => PIECES[self.below(PIECES.len() as u64) as usize].to_owned(),
                })
                .collect()
        }
    }

    #[test]
    fn every_valid_set_of_marks_reads_back() {
        let media = HashMap::from([
            (VIDEO.to_owned(), media()[VIDEO].clone()),
            (PHOTO.to_owned(), media()[PHOTO].clone()),
            (
                OTHER.to_owned(),
                Media {
                    kind: MediaKind::Video,
                    width: 640,
                    height: 360,
                    duration_ms: Some(90_000),
                },
            ),
            (AUDIO.to_owned(), audio()),
        ]);
        let mut random = Random(0x0123_4567_89ab_cdef);
        let fraction = |random: &mut Random| random.below(10_001) as f64 / 10_000.0;
        for _ in 0..2_000 {
            let count = 1 + random.below(MAX_MARKS as u64) as usize;
            let mut marks = Vec::new();
            for number in 1..=count as u32 {
                let blob = [VIDEO, PHOTO, OTHER, AUDIO][random.below(4) as usize];
                let item = &media[blob];
                let mut mark = Mark {
                    number,
                    blob: blob.into(),
                    note: {
                        let length = random.below(40) as usize;
                        random.text(length)
                    }
                    .chars()
                    .map(|ch| {
                        if ch.is_control() && ch != '\n' {
                            'x'
                        } else {
                            ch
                        }
                    })
                    .collect(),
                    at_ms: None,
                    start_ms: None,
                    end_ms: None,
                    rect: None,
                    track: None,
                    cue: None,
                    cue_edit: None,
                    suggest: None,
                    stroke: None,
                };
                if item.kind.timed() {
                    let duration = u64::from(item.duration_ms.unwrap());
                    let start = random.below(duration) as u32;
                    if random.below(2) == 0 {
                        mark.at_ms = Some(start);
                    } else {
                        mark.start_ms = Some(start);
                        mark.end_ms =
                            Some(start + 1 + random.below(duration - u64::from(start)) as u32);
                    }
                }
                let places = match item.kind {
                    MediaKind::Video => 3,
                    MediaKind::Photo => 2,
                    MediaKind::Audio => 0,
                };
                // Audio takes no place.
                match (places > 0).then(|| random.below(places)) {
                    Some(0) => {
                        let (a, b) = (fraction(&mut random), fraction(&mut random));
                        let (c, d) = (fraction(&mut random), fraction(&mut random));
                        if a != b && c != d {
                            mark.rect = Some(MarkRect {
                                x: a.min(b),
                                y: c.min(d),
                                w: (a - b).abs(),
                                h: (c - d).abs(),
                            });
                        }
                    }
                    Some(1) => {
                        let points = 2 + random.below(63) as usize;
                        mark.stroke = Some(MarkStroke {
                            width: (1 + random.below(2_500)) as f64 / 10_000.0,
                            points: (0..points)
                                .map(|_| [fraction(&mut random), fraction(&mut random)])
                                .collect(),
                        });
                    }
                    _ => {}
                }
                if item.kind == MediaKind::Photo && mark.rect.is_none() && mark.stroke.is_none() {
                    mark.stroke = Some(MarkStroke {
                        width: 0.01,
                        points: vec![[0.1, 0.1], [0.2, 0.2]],
                    });
                }
                marks.push(mark);
            }
            let pictures: Vec<Vec<u32>> = marks
                .iter()
                .filter(|mark| mark.rect.is_some() || mark.stroke.is_some())
                .map(|mark| vec![mark.number])
                .collect();
            // Some of the video's marks are on its tracks' cues instead.
            let tracks = tracks();
            let mut used = std::collections::HashSet::new();
            for mark in marks.iter_mut().filter(|mark| mark.blob == VIDEO) {
                if random.below(3) != 0
                    || !pictures
                        .iter()
                        .all(|picture| !picture.contains(&mark.number))
                {
                    continue;
                }
                let track = [NARRATION_ID, ONSCREEN_ID][random.below(2) as usize];
                let cues = &tracks[track].cues;
                let cue = 1 + random.below(cues.len() as u64) as u32;
                let mut edit = [
                    Some(CueEdit::Change),
                    Some(CueEdit::Remove),
                    Some(CueEdit::Add),
                    None,
                ][random.below(4) as usize];
                if edit != Some(CueEdit::Add) && !used.insert((track, cue)) {
                    edit = Some(CueEdit::Add);
                }
                let found = &cues[cue as usize - 1];
                let mut lines = 0;
                let text: String = {
                    let length = 1 + random.below(30) as usize;
                    random.text(length)
                }
                .chars()
                .map(|ch| match ch {
                    '\n' if lines < 7 => {
                        lines += 1;
                        '\n'
                    }
                    ch if ch.is_control() => 'x',
                    ch => ch,
                })
                .collect();
                mark.rect = None;
                mark.stroke = None;
                mark.track = Some(track.into());
                mark.cue = Some(cue);
                mark.cue_edit = edit;
                (mark.at_ms, mark.start_ms, mark.end_ms) =
                    (None, Some(found.start_ms), Some(found.end_ms));
                match edit {
                    Some(CueEdit::Change) => mark.suggest = Some(text),
                    Some(CueEdit::Add) => {
                        (mark.at_ms, mark.start_ms, mark.end_ms) =
                            (Some(found.start_ms), None, None);
                        mark.suggest = Some(text);
                    }
                    Some(CueEdit::Remove) => {}
                    None if mark.note.is_empty() => mark.note = "n".into(),
                    None => {}
                }
            }
            validate(&marks, &pictures, &media, &keyed(&tracks), &[]).unwrap();
            let items: Vec<Item> = order(&marks)
                .into_iter()
                .map(|id| Item {
                    media: media[&id].clone(),
                    name: format!("{}.mp4", &id[2..8]),
                    sent_from: "/x".into(),
                    pinned: format!(
                        "/state/media/{}{}.mp4 {}",
                        &id[2..],
                        "0".repeat(32),
                        witnessed(media[&id].kind)
                    ),
                    tracks: [NARRATION_ID, ONSCREEN_ID]
                        .into_iter()
                        .filter(|track| {
                            id == VIDEO
                                && marks
                                    .iter()
                                    .any(|mark| mark.track.as_deref() == Some(*track))
                        })
                        .map(|track| tracks[track].clone())
                        .collect(),
                    id,
                })
                .collect();
            // Any of the notes, and the message, may be spoken.
            let mut voice = Voice {
                message: random.below(2) == 0,
                notes: BTreeMap::new(),
            };
            const TRICKY: [&str; 4] = [". Note: \"x\"", ". Spoken note: \"y\"", "\"", "\n"];
            for mark in &mut marks {
                match random.below(4) {
                    0 => {}
                    choice => {
                        let length = random.below(40) as usize;
                        let mut spoken: String = random
                            .text(length)
                            .chars()
                            .filter(|ch| !ch.is_control() || *ch == '\n')
                            .collect();
                        spoken.push_str(TRICKY[random.below(4) as usize]);
                        if choice == 1 {
                            mark.note.clear();
                        } else if choice == 2 {
                            mark.note.push_str(TRICKY[random.below(4) as usize]);
                        }
                        voice.notes.insert(mark.number, spoken);
                    }
                }
            }
            let block = render(&marks, &items, &pictures, &voice);
            let prompt = format!("Text.\n\n{block}");
            let read = parse(&prompt).unwrap_or_else(|| panic!("{block}"));
            assert_eq!(read.voice, voice, "{block}");
            assert_eq!(read.items.len(), items.len());
            assert_eq!(read.marks.len(), marks.len(), "{block}");
            for (back, mark) in read.marks.iter().zip(&marks) {
                assert_eq!(
                    (
                        &back.number,
                        &back.blob,
                        &back.note,
                        back.at_ms,
                        back.start_ms,
                        back.end_ms,
                        &back.stroke,
                        (&back.track, back.cue, back.cue_edit, &back.suggest)
                    ),
                    (
                        &mark.number,
                        &mark.blob,
                        &mark.note,
                        mark.at_ms,
                        mark.start_ms,
                        mark.end_ms,
                        &mark.stroke,
                        (&mark.track, mark.cue, mark.cue_edit, &mark.suggest)
                    ),
                    "{block}"
                );
                match (&back.rect, &mark.rect) {
                    (Some(back), Some(rect)) => assert!(
                        [
                            back.x - rect.x,
                            back.y - rect.y,
                            back.w - rect.w,
                            back.h - rect.h
                        ]
                        .iter()
                        .all(|difference| difference.abs() < 1e-9),
                        "{block}"
                    ),
                    (back, rect) => assert_eq!(back, rect),
                }
            }
        }
    }

    #[test]
    fn reading_back_never_panics_on_any_text() {
        // Byte 32 of a pinned copy's name inside a character.
        let hex = "0123456789abcdef0123456789abcde";
        for pinned in [
            format!("/state/media/{hex}é.mp4 (what the owner saw)"),
            format!("kept by Muxscope, not readable in your machine (m-{hex}é)"),
        ] {
            let block = format!(
                "{START}the owner marked 1 thing you sent.\n\nVideo 1 a.mp4\n- Pinned copy: {pinned}\n- 2x2, 0:00.010 (10 ms)\n- Mark 1 at 0:00.001 (1 ms). Note: \"n\""
            );
            assert!(parse(&block).is_none());
        }
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let plain = render(&sample(), &items(), &[vec![1], vec![3]], &Voice::default());
        let spoken = render(&sample(), &items(), &[vec![1], vec![3]], &spoken_voice());
        let plain: Vec<char> = plain.chars().collect();
        let spoken: Vec<char> = spoken.chars().collect();
        for round in 0..20_000 {
            let characters = if round % 2 == 0 { &plain } else { &spoken };
            // Random text, and the real block with random edits at random places.
            let length = random.below(200) as usize;
            let _ = parse(&format!("{START}{}", random.text(length)));
            let mut edited = characters.clone();
            for _ in 0..=random.below(4) {
                let at = random.below(edited.len() as u64 + 1) as usize;
                match random.below(3) {
                    0 if at < edited.len() => {
                        edited.remove(at);
                    }
                    _ => {
                        let count = 1 + random.below(3) as usize;
                        let insert: Vec<char> = random.text(count).chars().collect();
                        edited.splice(at..at, insert);
                    }
                }
            }
            let _ = parse(&edited.iter().collect::<String>());
        }
    }

    #[test]
    fn validates_places_times_and_pictures() {
        let media = media();
        let marks = sample();
        assert!(validate(&marks, &[vec![1], vec![3]], &media, &HashMap::new(), &[]).is_ok());
        // A time-only mark may be on a picture of its frame.
        assert!(
            validate(
                &marks,
                &[vec![1], vec![3], vec![2]],
                &media,
                &HashMap::new(),
                &[]
            )
            .is_ok()
        );
        let fails = |change: &dyn Fn(&mut Vec<Mark>), pictures: &[Vec<u32>]| {
            let mut changed = marks.clone();
            change(&mut changed);
            validate(&changed, pictures, &media, &HashMap::new(), &[]).is_err()
        };
        let ok = [vec![1], vec![3]];
        assert!(fails(&|m| m[0].number = 2, &ok));
        assert!(fails(&|m| m[0].note = "x".repeat(MAX_NOTE + 1), &ok));
        assert!(fails(&|m| m[0].note = "bell\u{7}".into(), &ok));
        assert!(fails(&|m| m[0].blob = "m-other".into(), &ok));
        assert!(fails(&|m| m[0].at_ms = Some(20_000), &ok));
        assert!(fails(&|m| m[1].end_ms = Some(4000), &ok));
        assert!(fails(&|m| m[1].at_ms = Some(1), &ok));
        assert!(fails(&|m| m[2].at_ms = Some(1), &ok));
        assert!(fails(&|m| m[2].stroke = None, &ok));
        assert!(fails(&|m| m[0].rect.as_mut().unwrap().w = 0.95, &ok));
        assert!(fails(&|m| m[0].rect.as_mut().unwrap().x = f64::NAN, &ok));
        assert!(fails(&|m| m[2].stroke.as_mut().unwrap().width = 0.3, &ok));
        assert!(fails(
            &|m| m[2].stroke.as_mut().unwrap().points.truncate(1),
            &ok
        ));
        assert!(fails(
            &|m| m[2].stroke.as_mut().unwrap().points[0] = [1.2, 0.0],
            &ok
        ));
        assert!(fails(&|m| m[0].stroke = m[2].stroke.clone(), &ok));
        assert!(fails(&|m| m.clear(), &[]));
        // Pictures: every placed mark on one, one frame each, real numbers.
        assert!(fails(&|_| {}, &[vec![1]]));
        assert!(fails(&|_| {}, &[vec![1], vec![3], vec![3]]));
        assert!(fails(&|_| {}, &[vec![1, 3]]));
        assert!(fails(&|_| {}, &[vec![1, 2], vec![3]]));
        assert!(fails(&|_| {}, &[vec![1], vec![3], vec![9]]));
        assert!(fails(&|_| {}, &[vec![1], vec![3], vec![]]));
        let too_many: Vec<Mark> = (1..=21)
            .map(|number| Mark {
                number,
                ..marks[1].clone()
            })
            .collect();
        assert!(validate(&too_many, &[], &media, &HashMap::new(), &[]).is_err());
    }

    #[test]
    fn audio_marks_are_times_named_by_their_file_and_read_back() {
        let media = HashMap::from([(AUDIO.to_owned(), audio())]);
        let at = Mark {
            number: 1,
            blob: AUDIO.into(),
            note: "Cut the attack here".into(),
            at_ms: Some(420),
            start_ms: None,
            end_ms: None,
            rect: None,
            track: None,
            cue: None,
            cue_edit: None,
            suggest: None,
            stroke: None,
        };
        let segment = Mark {
            number: 2,
            note: String::new(),
            at_ms: None,
            start_ms: Some(900),
            end_ms: Some(1600),
            ..at.clone()
        };
        let marks = vec![at.clone(), segment.clone()];
        validate(&marks, &[], &media, &HashMap::new(), &[]).unwrap();
        // No region, no picture, and a time within the file.
        let boxed = Mark {
            rect: Some(MarkRect {
                x: 0.1,
                y: 0.1,
                w: 0.2,
                h: 0.2,
            }),
            ..at.clone()
        };
        assert!(
            validate(
                &[boxed, segment.clone()],
                &[vec![1]],
                &media,
                &HashMap::new(),
                &[]
            )
            .is_err()
        );
        assert!(validate(&marks, &[vec![1]], &media, &HashMap::new(), &[]).is_err());
        let late = Mark {
            at_ms: Some(1851),
            ..at.clone()
        };
        assert!(validate(&[late], &[], &media, &HashMap::new(), &[]).is_err());
        let timeless = Mark {
            at_ms: None,
            ..at.clone()
        };
        assert!(validate(&[timeless], &[], &media, &HashMap::new(), &[]).is_err());

        let items = vec![Item {
            id: AUDIO.into(),
            media: audio(),
            name: "whoosh-2.mp3".into(),
            sent_from: "/home/owner/film/sfx/whoosh-2.mp3".into(),
            pinned: format!(
                "/state/media/{}0011223344556677889900aabbccddee.mp3 (what the owner heard)",
                &AUDIO[2..]
            ),
            tracks: Vec::new(),
        }];
        let voice = Voice {
            message: false,
            notes: BTreeMap::from([(2, "the tail is too long, fade it out".to_owned())]),
        };
        let block = render(&marks, &items, &[], &voice);
        let expected = format!(
            "Muxscope marks: the owner marked 1 thing you sent. Act on each numbered note. Spoken notes and messages are transcriptions; read past misheard words.

Audio 1 whoosh-2.mp3
- Sent from: /home/owner/film/sfx/whoosh-2.mp3
- Pinned copy: /state/media/{}0011223344556677889900aabbccddee.mp3 (what the owner heard)
- 0:01.850 (1850 ms)
- Mark 1 at 0:00.420 (420 ms). Note: \"Cut the attack here\"
- Mark 2 from 0:00.900 to 0:01.600 (900-1600 ms). Spoken note: \"the tail is too long, fade it out\"",
            &AUDIO[2..]
        );
        assert_eq!(block, expected);
        let prompt = format!("Use the second, but\n\n{block}");
        let read = parse(&prompt).unwrap();
        assert_eq!(read.before, "Use the second, but");
        assert_eq!(read.marks, marks);
        assert_eq!(read.voice, voice);
        assert_eq!(read.items[0].media, audio());
        assert_eq!(read.items[0].id, AUDIO);
        assert_eq!(read.items[0].extension.as_deref(), Some("mp3"));
        // A region on an audio item does not read back.
        let boxed = prompt.replace(
            "(420 ms).",
            "(420 ms); rectangle x 0.1000-0.2000, y 0.1000-0.2000 (pixels 0,0 to 0,0).",
        );
        assert!(parse(&boxed).is_none());
    }

    const NARRATION_ID: &str = "m-5d1c0b9a8f7e6d5c4b3a29180f1e2d3c";
    const ONSCREEN_ID: &str = "m-8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d";

    fn cue(start_ms: u32, end_ms: u32, text: &str) -> Cue {
        Cue {
            start_ms,
            end_ms,
            text: text.into(),
        }
    }

    /// Tracks by their video and ID, as the server keys them.
    fn keyed(tracks: &HashMap<String, Track>) -> Tracks {
        tracks
            .values()
            .map(|track| ((track.video.clone(), track.id.clone()), track.clone()))
            .collect()
    }

    fn tracks() -> HashMap<String, Track> {
        let track = |id: &str, file: &str, role, label: &str, cues| Track {
            id: id.into(),
            video: VIDEO.into(),
            file_name: file.into(),
            role,
            label: label.into(),
            cues,
            sent_from: format!("/home/owner/ads/out/{file}"),
            pinned: format!(
                "/state/media/{}{}.vtt {TRACK_COPY}",
                &id[2..],
                "0".repeat(32)
            ),
        };
        HashMap::from([
            (
                NARRATION_ID.to_owned(),
                track(
                    NARRATION_ID,
                    "intro.narration.srt",
                    SubtitleRole::Narration,
                    "Narration",
                    vec![
                        cue(0, 2500, "Hey."),
                        cue(3000, 5400, "Scroll the comments on any Tesla post."),
                        cue(
                            8200,
                            10_900,
                            "Most people who hate Teslas have never even driven one.",
                        ),
                    ],
                ),
            ),
            (
                ONSCREEN_ID.to_owned(),
                track(
                    ONSCREEN_ID,
                    "intro.onscreen.srt",
                    SubtitleRole::Onscreen,
                    "On-screen text",
                    vec![cue(0, 2500, "50% OFF"), cue(11_000, 12_400, "Link in bio")],
                ),
            ),
        ])
    }

    fn cue_mark(number: u32, track: &str, cue: u32, edit: Option<CueEdit>) -> Mark {
        let found = &tracks()[track].cues[(cue as usize).max(1) - 1];
        Mark {
            number,
            blob: VIDEO.into(),
            note: String::new(),
            at_ms: None,
            start_ms: Some(found.start_ms),
            end_ms: Some(found.end_ms),
            rect: None,
            stroke: None,
            track: Some(track.into()),
            cue: Some(cue),
            cue_edit: edit,
            suggest: None,
        }
    }

    fn cue_marks() -> Vec<Mark> {
        vec![
            Mark {
                suggest: Some("Most of them never drove one.".into()),
                ..cue_mark(1, NARRATION_ID, 3, Some(CueEdit::Change))
            },
            Mark {
                note: "too much".into(),
                ..cue_mark(2, NARRATION_ID, 1, Some(CueEdit::Remove))
            },
            Mark {
                start_ms: None,
                end_ms: None,
                at_ms: Some(11_500),
                suggest: Some("Link in bio.".into()),
                ..cue_mark(3, NARRATION_ID, 3, Some(CueEdit::Add))
            },
            Mark {
                suggest: Some("40% OFF".into()),
                ..cue_mark(4, ONSCREEN_ID, 1, Some(CueEdit::Change))
            },
            Mark {
                note: "different footage under this line".into(),
                ..cue_mark(5, NARRATION_ID, 2, None)
            },
        ]
    }

    #[test]
    fn cue_marks_check_each_kind_against_the_track() {
        let media = media();
        let tracks = tracks();
        let marks = cue_marks();
        validate(&marks, &[], &media, &keyed(&tracks), &[]).unwrap();
        let fails = |change: &dyn Fn(&mut Mark), index: usize| {
            let mut changed = marks.clone();
            change(&mut changed[index]);
            validate(&changed, &[], &media, &keyed(&tracks), &[]).is_err()
        };
        // Times other than the cue's own, a cue it lacks, a region.
        assert!(fails(&|mark| mark.start_ms = Some(8201), 0));
        assert!(fails(&|mark| mark.cue = Some(4), 0));
        assert!(fails(&|mark| mark.cue = Some(0), 0));
        assert!(fails(
            &|mark| mark.rect = Some(MarkRect {
                x: 0.0,
                y: 0.0,
                w: 0.5,
                h: 0.5
            }),
            0
        ));
        // A change that says what the cue says, or nothing, or too much.
        assert!(fails(
            &|mark| mark.suggest =
                Some("Most people who hate Teslas have never even driven one.".into()),
            0
        ));
        assert!(fails(&|mark| mark.suggest = None, 0));
        assert!(fails(
            &|mark| mark.suggest = Some("x".repeat(MAX_SUGGEST + 1)),
            0
        ));
        assert!(fails(&|mark| mark.suggest = Some("a\u{7}".into()), 0));
        assert!(fails(&|mark| mark.suggest = Some("a\n".repeat(9)), 0));
        // A removal with new text; a new cue before its cue, without text,
        // past the video, or with an end.
        assert!(fails(&|mark| mark.suggest = Some("x".into()), 1));
        assert!(fails(&|mark| mark.at_ms = Some(8000), 2));
        assert!(fails(&|mark| mark.suggest = None, 2));
        assert!(fails(&|mark| mark.at_ms = Some(12_481), 2));
        assert!(fails(&|mark| mark.end_ms = Some(12_000), 2));
        assert!(fails(&|mark| mark.cue = Some(4), 2));
        // A track of another video, or none.
        assert!(fails(&|mark| mark.blob = PHOTO.into(), 3));
        assert!(fails(&|mark| mark.track = Some(OTHER.into()), 3));
        // A note alone needs something said: typed, or spoken.
        assert!(fails(&|mark| mark.note.clear(), 4));
        let mut quiet = marks.clone();
        quiet[4].note.clear();
        assert!(validate(&quiet, &[], &media, &keyed(&tracks), &[5]).is_ok());
        // One mark per cue, but any number of new ones; no pictures.
        let mut twice = marks.clone();
        twice[4] = Mark {
            note: "again".into(),
            ..cue_mark(5, NARRATION_ID, 3, None)
        };
        assert!(validate(&twice, &[], &media, &keyed(&tracks), &[]).is_err());
        let mut adds = marks.clone();
        adds[4] = Mark {
            number: 5,
            at_ms: Some(12_000),
            ..marks[2].clone()
        };
        assert!(validate(&adds, &[], &media, &keyed(&tracks), &[]).is_ok());
        assert!(validate(&marks, &[vec![1]], &media, &keyed(&tracks), &[]).is_err());
    }

    fn cue_items() -> Vec<Item> {
        let tracks = tracks();
        vec![Item {
            tracks: vec![tracks[NARRATION_ID].clone(), tracks[ONSCREEN_ID].clone()],
            ..items()[0].clone()
        }]
    }

    #[test]
    fn cue_marks_say_which_change_on_which_track_and_read_back() {
        let marks = cue_marks();
        let voice = Voice {
            message: false,
            notes: BTreeMap::from([(5, "the red car shot".to_owned())]),
        };
        let block = render(&marks, &cue_items(), &[], &voice);
        let narration = &tracks()[NARRATION_ID].pinned;
        let onscreen = &tracks()[ONSCREEN_ID].pinned;
        let expected = format!(
            "Muxscope marks: the owner marked 1 thing you sent. Act on each numbered note. Narration cues are the voice-over's words: re-voice the lines that change and re-time the cut. On-screen text cues are text drawn on the frames: change the text shown. Suggested: lines are the owner's exact wording. Spoken notes and messages are transcriptions; read past misheard words.

Video 1 intro.mp4
- Sent from: /home/owner/projects/site/out/intro.mp4
- Pinned copy: /state/media/{}0011223344556677889900aabbccddee.mp4 (what the owner saw)
- 1920x1080, 0:12.480 (12480 ms)
- Track \"Narration\" (narration) intro.narration.srt
  Sent from: /home/owner/ads/out/intro.narration.srt
  Pinned copy: {narration}
- Track \"On-screen text\" (on-screen text) intro.onscreen.srt
  Sent from: /home/owner/ads/out/intro.onscreen.srt
  Pinned copy: {onscreen}
- Mark 1: change narration cue 3 of \"Narration\" (intro.narration.srt), from 0:08.200 to 0:10.900 (8200-10900 ms).
  Current:   \"Most people who hate Teslas have never even driven one.\"
  Suggested: \"Most of them never drove one.\"
- Mark 2: remove narration cue 1 of \"Narration\" (intro.narration.srt), from 0:00.000 to 0:02.500 (0-2500 ms). Note: \"too much\"
  Current:   \"Hey.\"
- Mark 3: add a narration cue to \"Narration\" (intro.narration.srt) after cue 3, at 0:11.500 (11500 ms).
  Suggested: \"Link in bio.\"
- Mark 4: change on-screen text cue 1 of \"On-screen text\" (intro.onscreen.srt), from 0:00.000 to 0:02.500 (0-2500 ms).
  Current:   \"50% OFF\"
  Suggested: \"40% OFF\"
- Mark 5: note on narration cue 2 of \"Narration\" (intro.narration.srt), from 0:03.000 to 0:05.400 (3000-5400 ms). Note: \"different footage under this line\". Spoken note: \"the red car shot\"
  Current:   \"Scroll the comments on any Tesla post.\"",
            &VIDEO[2..]
        );
        assert_eq!(block, expected);
        let prompt = format!("Fix these.\n\n{block}");
        let read = parse(&prompt).unwrap();
        assert_eq!(read.marks, marks);
        assert_eq!(read.voice, voice);
        assert_eq!(
            read.items[0].tracks,
            [
                ParsedTrack {
                    id: NARRATION_ID.into(),
                    file_name: "intro.narration.srt".into(),
                    role: SubtitleRole::Narration,
                    label: "Narration".into(),
                },
                ParsedTrack {
                    id: ONSCREEN_ID.into(),
                    file_name: "intro.onscreen.srt".into(),
                    role: SubtitleRole::Onscreen,
                    label: "On-screen text".into(),
                },
            ]
        );
        // A multi-line suggestion with quotes stays on its one line.
        let mut tricky = marks.clone();
        tricky[0].suggest = Some("He said \"no\".\nThen left.".into());
        let block = render(&tricky, &cue_items(), &[], &voice);
        assert!(
            block.contains("  Suggested: \"He said \\\"no\\\".\\nThen left.\"\n"),
            "{block}"
        );
        assert_eq!(parse(&block).unwrap().marks, tricky);
        // A removal that gained a Suggested: line, or a change that lost one,
        // reads back as text.
        let broken = expected.replace(
            "  Current:   \"Hey.\"",
            "  Current:   \"Hey.\"\n  Suggested: \"x\"",
        );
        assert!(parse(&broken).is_none());
        let lost = expected.replace("\n  Suggested: \"40% OFF\"", "");
        assert!(parse(&lost).is_none());
    }

    #[test]
    fn one_track_on_two_videos_takes_marks_on_each() {
        // Byte-identical tracks of two videos share an ID.
        let mut media = media();
        media.insert(OTHER.into(), media[VIDEO].clone());
        let mut tracks = keyed(&tracks());
        let on_other = Track {
            video: OTHER.into(),
            ..tracks[&(VIDEO.to_owned(), NARRATION_ID.to_owned())].clone()
        };
        tracks.insert((OTHER.into(), NARRATION_ID.into()), on_other);
        let first = Mark {
            note: "here".into(),
            ..cue_mark(1, NARRATION_ID, 2, None)
        };
        let second = Mark {
            number: 2,
            blob: OTHER.into(),
            ..first.clone()
        };
        validate(&[first.clone(), second], &[], &media, &tracks, &[]).unwrap();
        // The same cue twice on one video is still one mark too many.
        let again = Mark {
            number: 2,
            ..first.clone()
        };
        assert!(validate(&[first, again], &[], &media, &tracks, &[]).is_err());
    }
}
