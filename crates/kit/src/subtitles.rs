//! A video's subtitle tracks: the WebVTT Vendetta serves them as, what shows
//! when, the rough length new wording takes, cue edits as marks and the checks
//! Vendetta makes before it takes them, and how a sent cue mark reads. As the
//! iOS kit did it.
use crate::marks;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use vendetta_app_wire::{BlobRef, CueEdit, Mark, SubtitleRole};

/// One timed line of a track, numbered by its place in the file from 1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitCue {
    pub number: u32,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

impl KitCue {
    pub fn duration_ms(&self) -> i64 {
        self.end_ms - self.start_ms
    }
}

/// Tabs and space separators: Swift's `.whitespaces`.
fn is_space(c: char) -> bool {
    c == '\t' || (c.is_whitespace() && !is_newline(c))
}

/// Swift's `.newlines`.
fn is_newline(c: char) -> bool {
    matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Spaces and tabs off both ends.
pub fn trim_spaces(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// Line breaks off both ends.
pub fn trim_lines(text: &str) -> &str {
    text.trim_matches(is_newline)
}

/// The normalized WebVTT Vendetta serves a track as: `WEBVTT`, a blank line,
/// then per cue its number, `hh:mm:ss.mmm --> hh:mm:ss.mmm`, and its text with
/// `&`, `<`, `>` escaped. Read leniently: ids, settings and other blocks are
/// skipped, and cues are numbered by their place. Not WebVTT is none.
pub fn parse_vtt(text: &str) -> Option<Vec<KitCue>> {
    let body = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = body.strip_prefix('\u{FEFF}').unwrap_or(&body);
    if !body.starts_with("WEBVTT") {
        return None;
    }
    let mut cues = Vec::new();
    for block in body.split("\n\n").skip(1) {
        let lines: Vec<&str> = block
            .split('\n')
            .skip_while(|line| line.is_empty())
            .collect();
        let Some(timing) = lines.iter().position(|line| line.contains("-->")) else {
            continue;
        };
        let head = trim_spaces(lines[0]);
        if head.starts_with("NOTE") || head.starts_with("STYLE") || head.starts_with("REGION") {
            continue;
        }
        let parts: Vec<&str> = lines[timing].split("-->").collect();
        if parts.len() != 2 {
            continue;
        }
        let end = trim_spaces(parts[1]).split(' ').next().unwrap_or("");
        let (Some(start), Some(end)) = (time(parts[0]), time(end)) else {
            continue;
        };
        let words: Vec<String> = lines[timing + 1..]
            .iter()
            .map(|line| unescape(trim_spaces(&untagged(line))))
            .collect();
        cues.push(KitCue {
            number: cues.len() as u32 + 1,
            start_ms: start,
            end_ms: end,
            text: trim_lines(&words.join("\n")).to_owned(),
        });
    }
    Some(cues)
}

/// A whole number as Swift's `Int(_:)` reads one: an optional sign, then digits.
fn int(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// `[hh:]mm:ss.mmm` in milliseconds.
fn time(text: &str) -> Option<i64> {
    let pieces: Vec<&str> = trim_spaces(text)
        .split(':')
        .filter(|piece| !piece.is_empty())
        .collect();
    if !(2..=3).contains(&pieces.len()) {
        return None;
    }
    let seconds: Vec<&str> = pieces[pieces.len() - 1]
        .split('.')
        .filter(|piece| !piece.is_empty())
        .collect();
    if seconds.len() != 2 || seconds[1].chars().count() != 3 {
        return None;
    }
    let (s, ms) = (int(seconds[0])?, int(seconds[1])?);
    let numbers: Vec<i64> = pieces[..pieces.len() - 1]
        .iter()
        .map(|piece| int(piece))
        .collect::<Option<_>>()?;
    let hours = if pieces.len() == 3 { numbers[0] } else { 0 };
    let minutes = numbers[numbers.len() - 1];
    Some(((hours * 60 + minutes) * 60 + s) * 1000 + ms)
}

/// Tags dropped, as Vendetta drops them from what it keeps.
fn untagged(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        match rest[open..].find('>') {
            Some(close) => {
                out.push_str(&rest[..open]);
                rest = &rest[open + close + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", "\u{A0}")
        .replace("&amp;", "&")
}

/// The cues showing at `ms`, in order.
pub fn showing(cues: &[KitCue], ms: i64) -> impl Iterator<Item = &KitCue> {
    cues.iter()
        .filter(move |cue| cue.start_ms <= ms && ms < cue.end_ms)
}

/// What shows at `ms`: the cues there, a line each, or nothing.
pub fn caption(cues: &[KitCue], ms: i64) -> Option<String> {
    let lines: Vec<&str> = showing(cues, ms).map(|cue| cue.text.as_str()).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The last cue starting at or before `ms`: what an added cue at the play
/// head follows (0 for none).
pub fn before(cues: &[KitCue], ms: i64) -> u32 {
    cues.iter()
        .rev()
        .find(|cue| cue.start_ms <= ms)
        .map_or(0, |cue| cue.number)
}

/// A role as the agent's prompt words it.
pub fn role_words(role: Option<SubtitleRole>) -> &'static str {
    match role {
        Some(SubtitleRole::Narration) => "narration",
        Some(SubtitleRole::Onscreen) => "on-screen text",
        _ => "subtitle",
    }
}

/// A track's name in a switch: its label, with its language when there is one ("Narration · BG").
pub fn track_title(label: &str, language: Option<&str>) -> String {
    match language {
        Some(language) => format!("{label} · {}", language.to_uppercase()),
        None => label.to_owned(),
    }
}

/// A rough length for new wording, from how fast the cue was read.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitHint {
    /// Seconds the new text would take.
    pub estimate: f64,
    /// The cue's own seconds; none for an added cue.
    pub own: Option<f64>,
    /// Longer than the cue has room for: past its length × 1.2 + 0.3 s.
    pub long: bool,
    /// "≈ 3.4 s / 2.7 s", or "≈ 1.2 s" for an added cue.
    pub text: String,
}

fn hint_text(estimate: f64, own: Option<f64>) -> String {
    match own {
        Some(own) => format!("≈ {estimate:.1} s / {own:.1} s"),
        None => format!("≈ {estimate:.1} s"),
    }
}

fn scalars(text: &str) -> usize {
    text.chars().count()
}

/// Scalars per second of a cue; none when it has no length or text.
fn rate(cue: &KitCue) -> Option<f64> {
    let count = scalars(&cue.text);
    (cue.duration_ms() > 0 && count > 0).then(|| count as f64 / (cue.duration_ms() as f64 / 1000.0))
}

/// For a changed cue: its rate applied to the new text.
pub fn hint(cue: &KitCue, text: &str) -> Option<KitHint> {
    let rate = rate(cue)?;
    let own = cue.duration_ms() as f64 / 1000.0;
    let estimate = scalars(text) as f64 / rate;
    Some(KitHint {
        estimate,
        own: Some(own),
        long: estimate > own * 1.2 + 0.3 + 1e-9,
        text: hint_text(estimate, Some(own)),
    })
}

/// For an added cue: the track's median rate; never long.
pub fn added_hint(text: &str, cues: &[KitCue]) -> Option<KitHint> {
    let mut rates: Vec<f64> = cues.iter().filter_map(rate).collect();
    if rates.is_empty() {
        return None;
    }
    rates.sort_by(f64::total_cmp);
    let half = rates.len() / 2;
    let median = if rates.len() % 2 == 1 {
        rates[half]
    } else {
        (rates[half - 1] + rates[half]) / 2.0
    };
    let estimate = scalars(text) as f64 / median;
    Some(KitHint {
        estimate,
        own: None,
        long: false,
        text: hint_text(estimate, None),
    })
}

/// Wording as Vendetta compares it: each line trimmed, outer blank lines gone.
#[cfg_attr(feature = "ffi", uniffi::export(name = "subtitle_normalized"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = subtitleNormalized))]
pub fn normalized(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').map(trim_spaces).collect();
    trim_lines(&lines.join("\n")).to_owned()
}

/// What a cue mark does: its edit and suggested wording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueChange {
    pub edit: Option<CueEdit>,
    pub suggest: Option<String>,
}

/// The mark for what the owner did to a cue (a change, a removal, or neither
/// for a note), or none when it changes nothing: text edited back to what it
/// was, with no note, is no mark; with a note it is a note alone.
pub fn cue_change(
    edit: Option<CueEdit>,
    cue_text: &str,
    text: &str,
    note: &str,
    spoken: bool,
) -> Option<CueChange> {
    let has_note = !note.trim().is_empty() || spoken;
    let note_alone = has_note.then_some(CueChange {
        edit: None,
        suggest: None,
    });
    match edit {
        Some(CueEdit::Change) => {
            let suggested = normalized(text);
            if suggested == normalized(cue_text) || suggested.is_empty() {
                return note_alone;
            }
            Some(CueChange {
                edit: Some(CueEdit::Change),
                suggest: Some(suggested),
            })
        }
        Some(CueEdit::Remove) => Some(CueChange {
            edit: Some(CueEdit::Remove),
            suggest: None,
        }),
        Some(CueEdit::Add) | None => note_alone,
    }
}

/// The most lines a suggestion may have.
pub const MAX_LINES: usize = 8;
/// What Vendetta takes of the marks' typed parts: 48 KiB.
pub const MAX_BYTES: usize = 48 * 1024;

/// A suggestion as Vendetta takes it.
fn suggestion_problem(text: Option<&str>, number: u32) -> Option<String> {
    let Some(text) = text.filter(|text| !text.is_empty()) else {
        return Some(format!("Mark {number} needs the suggested wording."));
    };
    if marks::note_length(text) > marks::MAX_NOTE {
        return Some(format!(
            "Mark {number}'s wording is longer than {} characters.",
            marks::MAX_NOTE
        ));
    }
    if text.split('\n').count() > MAX_LINES {
        return Some(format!(
            "Mark {number}'s wording is more than {MAX_LINES} lines."
        ));
    }
    if marks::has_control(text) {
        return Some(format!("Mark {number}'s wording has a control character."));
    }
    None
}

/// Whether a mark is on a subtitle cue.
pub fn is_cue_mark(mark: &Mark) -> bool {
    mark.track.is_some() && mark.cue.is_some()
}

fn kept_track(blob: &BlobRef, track: &str) -> bool {
    let mut seen = HashSet::new();
    blob.subtitles
        .iter()
        .filter(|t| t.cues > 0 && seen.insert(&t.id))
        .any(|t| t.id == track)
}

/// One cue mark against its video and that track's cues (none while they
/// load). `spoken`: it carries a spoken note.
pub fn cue_problem(
    mark: &Mark,
    blob: &BlobRef,
    cues: Option<&[KitCue]>,
    spoken: bool,
) -> Option<String> {
    let number = mark.number;
    let (Some(track), Some(cue)) = (mark.track.as_deref(), mark.cue) else {
        return None;
    };
    if !blob.mime.starts_with("video/") || !kept_track(blob, track) {
        return Some(format!("Mark {number} is on subtitles that are gone."));
    }
    if mark.rect.is_some() || mark.stroke.is_some() {
        return Some(format!(
            "Mark {number}: a cue mark has no place on the picture."
        ));
    }
    let Some(cues) = cues else {
        return Some(format!("Mark {number}'s subtitles haven't loaded yet."));
    };
    let cue = cue as usize;
    if mark.cue_edit == Some(CueEdit::Add) {
        let at = mark.at_ms.filter(|_| cue <= cues.len());
        let Some(at) = at else {
            return Some(format!("Mark {number} adds a cue at no time."));
        };
        let earliest = if cue == 0 { 0 } else { cues[cue - 1].start_ms };
        let at = i64::from(at);
        if at < earliest || blob.duration_ms.is_some_and(|end| at > i64::from(end)) {
            return Some(format!("Mark {number} adds a cue outside the video."));
        }
        return suggestion_problem(mark.suggest.as_deref(), number);
    }
    if cue < 1 || cue > cues.len() {
        return Some(format!("Mark {number} is on a cue that isn't there."));
    }
    let shown = &cues[cue - 1];
    let times = (mark.start_ms.map(i64::from), mark.end_ms.map(i64::from));
    if mark.at_ms.is_some() || times != (Some(shown.start_ms), Some(shown.end_ms)) {
        return Some(format!("Mark {number} has its cue's times wrong."));
    }
    match mark.cue_edit {
        Some(CueEdit::Change) => {
            if let Some(problem) = suggestion_problem(mark.suggest.as_deref(), number) {
                return Some(problem);
            }
            (normalized(mark.suggest.as_deref().unwrap_or("")) == normalized(&shown.text))
                .then(|| format!("Mark {number}: that cue already says this."))
        }
        Some(CueEdit::Remove) => mark
            .suggest
            .is_some()
            .then(|| format!("Mark {number} removes a cue and suggests wording.")),
        _ => {
            (mark.note.trim().is_empty() && !spoken).then(|| format!("Mark {number} needs a note."))
        }
    }
}

/// Across the send: one change, remove, or note per video, track, and cue,
/// and the size Vendetta takes.
pub fn send_problem(
    marks: &[Mark],
    media: &[BlobRef],
    cues: &BTreeMap<String, Vec<KitCue>>,
) -> Option<String> {
    let mut seen = HashSet::new();
    for mark in marks.iter().filter(|mark| is_cue_mark(mark)) {
        if mark.cue_edit == Some(CueEdit::Add) {
            continue;
        }
        let key = (&mark.blob, &mark.track, mark.cue);
        if !seen.insert(key) {
            return Some(format!(
                "Mark {} is a second mark on the same cue.",
                mark.number
            ));
        }
    }
    (rendered_bytes(marks, media, cues) > MAX_BYTES)
        .then(|| "Too much for one message; send fewer marks.".to_owned())
}

/// A string's bytes as a JSON string, as Swift's encoder writes it (`/`
/// escaped), and a margin.
fn quoted(text: &str) -> usize {
    let escaped: usize = text
        .chars()
        .map(|c| match c {
            '"' | '\\' | '/' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            c if (c as u32) < 0x20 => 6,
            c => c.len_utf8(),
        })
        .sum();
    escaped + 2 + 16
}

/// A generous estimate of the marks block Vendetta renders from the typed
/// parts: each mark's line and notes, a cue's current and suggested text as
/// JSON strings, and each item's and track's header.
pub fn rendered_bytes(
    marks: &[Mark],
    media: &[BlobRef],
    cues: &BTreeMap<String, Vec<KitCue>>,
) -> usize {
    let subtitle = |id: &str| {
        media
            .iter()
            .find_map(|blob| blob.subtitles.iter().find(|track| track.id == id))
    };
    let mut bytes = 700;
    let mut blobs: Vec<&str> = marks.iter().map(|mark| mark.blob.as_str()).collect();
    blobs.sort_unstable();
    blobs.dedup();
    for blob in blobs {
        let name = media
            .iter()
            .find(|b| b.id == blob)
            .and_then(|b| b.file_name.as_deref())
            .map_or(0, str::len);
        bytes += 400 + name * 2;
    }
    let mut tracks: Vec<&str> = marks
        .iter()
        .filter(|mark| is_cue_mark(mark))
        .filter_map(|mark| mark.track.as_deref())
        .collect();
    tracks.sort_unstable();
    tracks.dedup();
    for track in tracks {
        let found = subtitle(track);
        bytes += 500 + found.map_or(0, |t| t.label.len() + t.file_name.len()) * 3;
    }
    for mark in marks {
        bytes += 260 + quoted(&mark.note);
        let (Some(track), Some(cue)) = (mark.track.as_deref(), mark.cue) else {
            continue;
        };
        bytes += subtitle(track).map_or(0, |t| t.label.len() + t.file_name.len()) * 2;
        if let Some(suggest) = &mark.suggest {
            bytes += quoted(suggest);
        }
        if mark.cue_edit != Some(CueEdit::Add)
            && let Some(text) = cues
                .get(track)
                .and_then(|list| list.iter().find(|c| c.number == cue))
        {
            bytes += quoted(&text.text);
        }
    }
    bytes
}

/// "Change narration cue 3", "New narration cue after 3, at 0:11.5", "Note on
/// narration cue 2".
pub fn cue_heading(
    edit: Option<CueEdit>,
    cue: u32,
    role: Option<SubtitleRole>,
    at_ms: Option<i64>,
) -> String {
    let role = role_words(role);
    match edit {
        Some(CueEdit::Change) => format!("Change {role} cue {cue}"),
        Some(CueEdit::Remove) => format!("Remove {role} cue {cue}"),
        Some(CueEdit::Add) => {
            let at = at_ms.map_or(String::new(), |ms| {
                format!(", at {}", marks::format_time(ms))
            });
            if cue == 0 {
                format!("New {role} cue first{at}")
            } else {
                format!("New {role} cue after {cue}{at}")
            }
        }
        None => format!("Note on {role} cue {cue}"),
    }
}

/// The cue's words now and the suggestion: "“now” → “then”"; a new cue's
/// words; a removed or noted cue's words.
pub fn cue_words(
    edit: Option<CueEdit>,
    current: Option<&str>,
    suggest: Option<&str>,
) -> Option<String> {
    let quoted = |text: &str| format!("\u{201C}{text}\u{201D}");
    match edit {
        Some(CueEdit::Change) => {
            let words: Vec<String> = [current, suggest]
                .into_iter()
                .flatten()
                .map(quoted)
                .collect();
            Some(words.join(" \u{2192} "))
        }
        Some(CueEdit::Add) => suggest.map(quoted),
        _ => current.map(quoted),
    }
}

/// A send's marks and media as the wire has them, and the loaded cues by track.
pub type Send = (Vec<Mark>, Vec<BlobRef>, BTreeMap<String, Vec<KitCue>>);

/// A send's marks and media as the wire has them, and the loaded cues by track, from JSON.
pub fn read_send(marks: &str, media: &str, cues: &str) -> Option<Send> {
    Some((
        serde_json::from_str(marks).ok()?,
        serde_json::from_str(media).ok()?,
        serde_json::from_str(cues).ok()?,
    ))
}
