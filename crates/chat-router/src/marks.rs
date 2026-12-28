//! The owner's marks on photos, videos, and audio files an agent sent: their checks, the
//! block the agent's prompt carries, and reading that block back from a
//! transcript, so a history copy shows the same marks.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
};

use crate::app_wire::{CueEdit, Mark, MarkRect, MarkStroke, SubtitleRole};
use crate::places::Words;
use vendetta_app_wire::{quoted_json as json, single_line};
use vendetta_media::subtitles::Cue;

pub const MAX_MARKS: usize = 20;
pub(crate) const MAX_NOTE: usize = 1000;
const MAX_POINTS: usize = 64;
const MAX_STROKE_WIDTH: f64 = 0.25;
/// What the block begins with, after the owner's text and a blank line.
pub(crate) const START: &str = vendetta_app_wire::MARKS_START;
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
pub(crate) const MAX_SUGGEST: usize = vendetta_media::subtitles::MAX_CUE_CHARS;
/// The block's typed parts, before any spoken note.
pub const MAX_TYPED_BLOCK: usize = 48 * 1024;

/// A subtitle track a cue mark is on, as the server knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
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
pub type Tracks = HashMap<(String, String), Track>;

/// How the prompt names a role: in a track's line, and before "cue".
fn role_words(role: SubtitleRole) -> (&'static str, &'static str) {
    match role {
        SubtitleRole::Narration => ("narration", "narration"),
        SubtitleRole::Onscreen => ("on-screen text", "on-screen text"),
        SubtitleRole::Subtitles => ("subtitles", "subtitle"),
    }
}

/// Whether a mark is on a subtitle cue.
pub fn is_cue_mark(mark: &Mark) -> bool {
    mark.track.is_some() || mark.cue.is_some() || mark.cue_edit.is_some() || mark.suggest.is_some()
}

fn check_text(text: &str, what: &str) -> Result<()> {
    ensure!(
        (1..=MAX_SUGGEST).contains(&text.chars().count()),
        "{what} is 1 to {MAX_SUGGEST} characters"
    );
    ensure!(
        text.lines().count() <= vendetta_media::subtitles::MAX_CUE_LINES,
        "{what} has at most {} lines",
        vendetta_media::subtitles::MAX_CUE_LINES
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
pub struct Voice {
    /// The owner's message above the block was spoken.
    pub message: bool,
    /// Each spoken mark note, by mark number.
    pub notes: BTreeMap<u32, String>,
}

/// A spoken note: its words, or the recording whose words go there.
#[derive(Clone, Copy)]
enum Spoken<'a> {
    Words(&'a str),
    Place(&'a str),
}

impl Spoken<'_> {
    fn write(self, out: &mut Words) {
        match self {
            Self::Words(words) => out.push_str(&json(words)),
            Self::Place(id) => out.place(id.to_owned(), true),
        }
    }
}

/// What a marked item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
    Audio,
}

impl MediaKind {
    /// The word an item's header starts with.
    pub fn word(self) -> &'static str {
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
pub fn witnessed(kind: MediaKind) -> &'static str {
    if kind == MediaKind::Audio {
        "(what the owner heard)"
    } else {
        "(what the owner saw)"
    }
}

/// A marked photo, video, or audio file, as the server knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub kind: MediaKind,
    pub width: u32,
    pub height: u32,
    pub duration_ms: Option<u32>,
}

/// Checks marks and the pictures that show them (each picture's mark
/// numbers, in attachment order) against what they mark.
pub fn validate(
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
pub struct Item {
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
pub struct Pending {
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
pub struct Clip {
    pub mark: Option<u32>,
    pub voice: vendetta_media::RemoteVoice,
}

/// A marked send's recordings, transcribed, and the agent they were for.
#[derive(Clone)]
pub struct Heard {
    /// The message's own text, spoken.
    pub(crate) said: Option<String>,
    pub(crate) notes: BTreeMap<u32, String>,
    /// The exact agent (ID, process, conversation) when the clips went out.
    pub(crate) agent: (String, String, String),
}

impl Pending {
    /// Recordings wait for their transcripts before the block can be written.
    pub(crate) fn awaiting(&self) -> bool {
        !self.clips.is_empty() && self.heard.is_none()
    }

    /// The block the agent's prompt carries.
    pub fn block(&self) -> String {
        let voice = self
            .heard
            .as_ref()
            .map_or_else(Voice::default, |heard| Voice {
                message: heard.said.is_some(),
                notes: heard.notes.clone(),
            });
        render(&self.marks, &self.items, &self.pictures, &voice)
    }

    /// [`Self::block`] before its recordings are transcribed, each named by `id`.
    pub(crate) fn block_to_hear(&self, id: impl Fn(&Clip) -> String) -> Words {
        let clips = self.clips.iter();
        let ids: Vec<_> = clips.map(|clip| (clip.mark, id(clip))).collect();
        let notes = ids.iter();
        let notes = notes.filter_map(|(mark, id)| Some(((*mark)?, Spoken::Place(id))));
        compose(
            (&self.marks, &self.items, &self.pictures),
            ids.iter().any(|(mark, _)| mark.is_none()),
            &notes.collect(),
        )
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
pub fn order(marks: &[Mark]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for mark in marks {
        if !ids.contains(&mark.blob) {
            ids.push(mark.blob.clone());
        }
    }
    ids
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
pub fn render(marks: &[Mark], items: &[Item], pictures: &[Vec<u32>], voice: &Voice) -> String {
    let notes = voice.notes.iter();
    let notes = notes.map(|(mark, note)| (*mark, Spoken::Words(note)));
    compose((marks, items, pictures), voice.message, &notes.collect()).text
}

fn compose(
    (marks, items, pictures): (&[Mark], &[Item], &[Vec<u32>]),
    spoken_message: bool,
    notes: &BTreeMap<u32, Spoken<'_>>,
) -> Words {
    let mut out = Words::from(format!(
        "{START}the owner marked {} {} you sent. Act on each numbered note.",
        items.len(),
        if items.len() == 1 { "thing" } else { "things" }
    ));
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
    if spoken_message {
        out.push_str(SPOKEN_MESSAGE);
    }
    if spoken_message || !notes.is_empty() {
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
                render_cue(&mut out, mark, item, notes.get(&mark.number).copied());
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
            let spoken = notes.get(&mark.number).copied();
            if !mark.note.is_empty() || spoken.is_none() {
                let _ = write!(out, ". Note: {}", json(&mark.note));
            }
            if let Some(spoken) = spoken {
                out.push_str(". Spoken note: ");
                spoken.write(&mut out);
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

/// A cue mark's lines: what to do to which cue of which track, the notes,
/// then the cue's text and the owner's.
fn render_cue(out: &mut Words, mark: &Mark, item: &Item, spoken: Option<Spoken<'_>>) {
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
        out.push_str(if mark.note.is_empty() { " " } else { ". " });
        out.push_str("Spoken note: ");
        spoken.write(out);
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
pub struct Parsed {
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
pub struct ParsedTrack {
    pub id: String,
    pub file_name: String,
    pub role: SubtitleRole,
    pub label: String,
}

/// A prompt's marks block read back.
pub struct Read<'a> {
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
pub fn key(block: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("owner\nmarks\n{block}"));
    let hex: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{}{hex}", crate::app_wire::MEDIA_KEY)
}

/// A prompt's marks block, or `None` when it has none that reads back whole.
pub fn parse(prompt: &str) -> Option<Read<'_>> {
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
            .then(|| format!("{}{hex}", crate::app_wire::PINNED_PREFIX))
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
pub const TRACK_COPY: &str = "(normalized WebVTT, what the owner saw)";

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
    if let Some(rest) = rest.strip_prefix(" Spoken note:") {
        spoken = spoken_note(rest)?;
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

/// What follows a spoken note's label: its words, or none while it is still transcribed.
fn spoken_note(text: &str) -> Option<Option<String>> {
    if text.trim().is_empty() {
        return Some(None);
    }
    let (said, rest) = json_string(text.strip_prefix(' ')?)?;
    rest.is_empty().then_some(Some(said))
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
    const SPOKEN: &str = ". Spoken note:";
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
        rest => spoken_note(rest.strip_prefix(SPOKEN)?)?,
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
mod tests;
