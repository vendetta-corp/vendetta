//! Timed text an agent links beside a video: SRT or WebVTT, checked within
//! tight bounds and normalized to a small WebVTT every client can read; and
//! what a subtitle file's name says: its video, role, language, and label.
use anyhow::{Result, ensure};
use std::path::Path;

pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_CUES: usize = 5000;
pub const MAX_CUE_CHARS: usize = 1000;
pub const MAX_CUE_LINES: usize = 8;
/// How far past the video's end a cue may end.
pub const SLACK_MS: u32 = 5000;
/// The most tracks one video takes.
pub const MAX_TRACKS: usize = 6;
/// The most subtitle links one reply attaches.
pub const MAX_LINKS: usize = 16;
/// A cue's raw size before its tags go: far past what 1,000 scalars and
/// their tags take, so a cue is never cleaned beyond it.
const MAX_RAW_CUE: usize = 16 * 1024;

#[cfg(test)]
thread_local! {
    /// Bytes `clean` looked at, so a test can bound its work.
    static LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a track's text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Narration,
    Onscreen,
    Subtitles,
}

impl Role {
    /// Its name, as a label and in the prompt's track line.
    pub fn name(self) -> &'static str {
        match self {
            Self::Narration => "Narration",
            Self::Onscreen => "On-screen text",
            Self::Subtitles => "Subtitles",
        }
    }

    /// The words the prompt uses before "cue".
    pub fn words(self) -> &'static str {
        match self {
            Self::Narration => "narration",
            Self::Onscreen => "on-screen text",
            Self::Subtitles => "subtitle",
        }
    }
}

/// Why a subtitle file was not attached, beyond its video's matching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    NotText,
    TooLarge,
    TooManyCues,
    /// The cue, by its number, has bad times, order, or text.
    BadCue(usize),
    /// The cue, by its number, ends after the video.
    PastEnd(usize),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotText => f.write_str("not UTF-8 SRT or WebVTT"),
            Self::TooLarge => f.write_str("larger than 1 MiB"),
            Self::TooManyCues => f.write_str("more than 5,000 cues"),
            Self::BadCue(n) => write!(f, "cue {n} is not valid (its times, order, or text)"),
            Self::PastEnd(n) => write!(f, "cue {n} ends after the video"),
        }
    }
}

impl std::error::Error for Refusal {}

/// One cue: its times and its plain text, lines joined by `\n`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: u32,
    pub end_ms: u32,
    pub text: String,
}

/// Whether a file's extension makes it a subtitle candidate.
pub fn is_subtitle(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("srt") || extension.eq_ignore_ascii_case("vtt")
        })
}

/// Reads an SRT or WebVTT file's bytes (`vtt` by its extension) for a video
/// of `duration_ms`: its cues, in file order.
pub fn parse(bytes: &[u8], vtt: bool, duration_ms: u32) -> Result<Vec<Cue>, Refusal> {
    if bytes.len() > MAX_BYTES {
        return Err(Refusal::TooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Refusal::NotText)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\0') {
        return Err(Refusal::NotText);
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    // A line of spaces between cues separates them as an empty one does.
    let text: String = text
        .split('\n')
        .map(|line| if line.trim().is_empty() { "" } else { line })
        .collect::<Vec<_>>()
        .join("\n");
    let mut blocks = text.split("\n\n").map(|block| block.trim_matches('\n'));
    if vtt {
        let header = blocks.next().unwrap_or_default();
        let first = header.lines().next().unwrap_or_default();
        if !(first == "WEBVTT" || first.starts_with("WEBVTT ") || first.starts_with("WEBVTT\t")) {
            return Err(Refusal::NotText);
        }
    }
    let mut cues: Vec<Cue> = Vec::new();
    for block in blocks.filter(|block| !block.trim().is_empty()) {
        if vtt
            && ["NOTE", "STYLE", "REGION"].iter().any(|word| {
                block == *word
                    || (block.starts_with(word)
                        && block[word.len()..].starts_with([' ', '\t', '\n']))
            })
        {
            continue;
        }
        let number = cues.len() + 1;
        if number > MAX_CUES {
            return Err(Refusal::TooManyCues);
        }
        let bad = Refusal::BadCue(number);
        if block.len() > MAX_RAW_CUE {
            return Err(bad);
        }
        let mut lines = block.lines();
        let mut timing = lines.next().ok_or(bad.clone())?;
        if !timing.contains("-->") {
            // An SRT counter or a WebVTT identifier comes first.
            if !vtt
                && !(timing.trim().bytes().all(|b| b.is_ascii_digit()) && !timing.trim().is_empty())
            {
                return Err(bad);
            }
            timing = lines.next().ok_or(bad.clone())?;
        }
        let (start, rest) = timing.split_once("-->").ok_or(bad.clone())?;
        // WebVTT settings follow the end time.
        let end = rest.split_whitespace().next().ok_or(bad.clone())?;
        let start_ms = time(start.trim(), vtt).ok_or(bad.clone())?;
        let end_ms = time(end, vtt).ok_or(bad.clone())?;
        let lines: Vec<String> = lines
            .map(clean)
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect();
        let text = lines.join("\n");
        let chars = text.chars().count();
        if start_ms >= end_ms
            || cues.last().is_some_and(|last| last.start_ms > start_ms)
            || chars == 0
            || chars > MAX_CUE_CHARS
            || lines.len() > MAX_CUE_LINES
            || text.chars().any(|ch| ch.is_control() && ch != '\n')
        {
            return Err(bad);
        }
        if end_ms > duration_ms.saturating_add(SLACK_MS) {
            return Err(Refusal::PastEnd(number));
        }
        cues.push(Cue {
            start_ms,
            end_ms,
            text,
        });
    }
    if cues.is_empty() {
        return Err(Refusal::NotText);
    }
    Ok(cues)
}

/// `hh:mm:ss,mmm` (SRT) or `[hh:]mm:ss.mmm` (WebVTT), in milliseconds.
fn time(text: &str, vtt: bool) -> Option<u32> {
    let (clock, millis) = text.split_once(if vtt { '.' } else { ',' })?;
    if millis.len() != 3 || !millis.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let parts: Vec<&str> = clock.split(':').collect();
    let (hours, minutes, seconds) = match (vtt, parts.as_slice()) {
        (_, [h, m, s]) => (*h, *m, *s),
        (true, [m, s]) => ("0", *m, *s),
        _ => return None,
    };
    let number = |part: &str, two: bool| -> Option<u32> {
        (part.bytes().all(|b| b.is_ascii_digit()) && !part.is_empty() && (!two || part.len() == 2))
            .then(|| part.parse().ok())
            .flatten()
    };
    let (hours, minutes, seconds) = (
        number(hours, false)?,
        number(minutes, true)?,
        number(seconds, true)?,
    );
    if minutes > 59 || seconds > 59 || hours > 99 {
        return None;
    }
    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + millis.parse::<u32>().ok()?)
}

/// A cue line's plain text: tags, ASS overrides, and entities gone. Linear:
/// once no closing `>` or `}` is left, none is looked for again.
fn clean(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    let (mut angles, mut braces) = (true, true);
    let find = |rest: &str, close: char| {
        let found = rest.find(close);
        #[cfg(test)]
        LOOKED.with(|looked| looked.set(looked.get() + found.map_or(rest.len(), |end| end + 1)));
        found
    };
    while let Some(ch) = rest.chars().next() {
        #[cfg(test)]
        LOOKED.with(|looked| looked.set(looked.get() + 1));
        if ch == '<' && angles {
            match find(rest, '>') {
                Some(end) => {
                    rest = &rest[end + 1..];
                    continue;
                }
                None => angles = false,
            }
        }
        if ch == '{' && braces && rest[1..].starts_with('\\') {
            match find(rest, '}') {
                Some(end) => {
                    rest = &rest[end + 1..];
                    continue;
                }
                None => braces = false,
            }
        }
        if ch == '&' {
            let entity = [
                ("&amp;", "&"),
                ("&lt;", "<"),
                ("&gt;", ">"),
                ("&nbsp;", "\u{a0}"),
                ("&lrm;", "\u{200e}"),
                ("&rlm;", "\u{200f}"),
            ]
            .into_iter()
            .find(|(name, _)| rest.starts_with(name));
            if let Some((name, value)) = entity {
                out.push_str(value);
                rest = &rest[name.len()..];
                continue;
            }
        }
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

/// The normalized WebVTT kept for a track: numbered cues, plain text escaped.
pub fn normalize(cues: &[Cue]) -> String {
    let mut out = String::from("WEBVTT\n");
    for (index, cue) in cues.iter().enumerate() {
        let escaped = cue
            .text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        out.push_str(&format!(
            "\n{}\n{} --> {}\n{}\n",
            index + 1,
            vtt_time(cue.start_ms),
            vtt_time(cue.end_ms),
            escaped
        ));
    }
    out
}

fn vtt_time(ms: u32) -> String {
    let (hours, rest) = (ms / 3_600_000, ms % 3_600_000);
    format!(
        "{hours:02}:{:02}:{:02}.{:03}",
        rest / 60_000,
        rest % 60_000 / 1000,
        rest % 1000
    )
}

/// The WebVTT a track is kept as, within the size [`read_normalized`] reads
/// back: escaping and added hours can grow a file that fit.
pub fn kept(cues: &[Cue]) -> Result<String, Refusal> {
    let vtt = normalize(cues);
    if vtt.len() > MAX_BYTES {
        return Err(Refusal::TooLarge);
    }
    Ok(vtt)
}

/// Reads back a track [`normalize`] wrote.
pub fn read_normalized(text: &str) -> Result<Vec<Cue>> {
    let cues = parse(text.as_bytes(), true, u32::MAX - SLACK_MS)
        .map_err(|refusal| anyhow::anyhow!("{refusal}"))?;
    ensure!(!cues.is_empty(), "An empty track");
    Ok(cues)
}

/// What a subtitle file's name says, after its video's base name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub role: Role,
    pub language: Option<String>,
    /// Words that are neither a role nor a language, as a label.
    pub words: Option<String>,
}

/// The parts of a subtitle file's name after `base` (a video's file stem):
/// `None` unless the name is `base[.part…].srt|vtt`.
pub fn named(file_name: &str, base: &str) -> Option<Named> {
    let stem = file_name.rsplit_once('.')?.0;
    let rest = stem.strip_prefix(base)?;
    if !(rest.is_empty() || rest.starts_with('.')) {
        return None;
    }
    let mut role = None;
    let mut language = None;
    let mut words = Vec::new();
    for part in rest.split('.').filter(|part| !part.is_empty()) {
        let lower = part.to_ascii_lowercase();
        let found = match lower.as_str() {
            "narration" | "voiceover" | "voice-over" | "vo" => Some(Role::Narration),
            "onscreen" | "on-screen" | "on_screen" | "screen" | "overlay" | "text" | "titles" => {
                Some(Role::Onscreen)
            }
            "captions" | "subtitles" | "subs" | "cc" => Some(Role::Subtitles),
            _ => None,
        };
        if let Some(found) = found {
            role.get_or_insert(found);
        } else if is_language(part) && language.is_none() {
            language = Some(part.to_owned());
        } else {
            words.push(part.replace(['-', '_'], " "));
        }
    }
    let words = (!words.is_empty()).then(|| {
        let joined = words.join(" ");
        let mut chars = joined.chars();
        chars
            .next()
            .map(|first| first.to_uppercase().chain(chars).collect())
            .unwrap_or_default()
    });
    Some(Named {
        role: role.unwrap_or(Role::Subtitles),
        language,
        words,
    })
}

/// A two-letter language, optionally with a region or script.
fn is_language(part: &str) -> bool {
    let mut pieces = part.split('-');
    let primary = pieces.next().unwrap_or_default();
    if !(primary.len() == 2 || (primary.len() == 3 && part.contains('-')))
        || !primary.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return false;
    }
    let rest: Vec<&str> = pieces.collect();
    rest.len() <= 3
        && rest.iter().all(|piece| {
            (1..=8).contains(&piece.len()) && piece.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// The video a subtitle file goes with, among the reply's attached videos'
/// file stems: by name, the longest base first; else the only video.
pub fn video_for(file_name: &str, stems: &[&str]) -> Result<usize, Matching> {
    let matches: Vec<usize> = (0..stems.len())
        .filter(|&index| named(file_name, stems[index]).is_some())
        .collect();
    let longest = matches.iter().map(|&index| stems[index].len()).max();
    let best: Vec<usize> = matches
        .into_iter()
        .filter(|&index| Some(stems[index].len()) == longest)
        .collect();
    match (best.as_slice(), stems.len()) {
        ([one], _) => Ok(*one),
        ([], 1) => Ok(0),
        ([], _) => Err(Matching::None),
        (many, _) => Err(Matching::Several(many.to_vec())),
    }
}

/// Why a subtitle goes with no video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Matching {
    None,
    Several(Vec<usize>),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/media")
                .join(name),
        )
        .unwrap()
    }

    fn cue(start_ms: u32, end_ms: u32, text: &str) -> Cue {
        Cue {
            start_ms,
            end_ms,
            text: text.into(),
        }
    }

    #[test]
    fn reads_srt_and_webvtt_to_plain_cues() {
        let srt = parse(&fixture("tiny.narration.srt"), false, 1000).unwrap();
        assert_eq!(
            srt,
            [
                cue(0, 300, "Most people never drove one."),
                cue(300, 650, "Scroll the comments\non any post."),
                cue(650, 1000, "Tom & Jerry <3"),
            ]
        );
        let vtt = parse(&fixture("tiny.onscreen.vtt"), true, 1000).unwrap();
        assert_eq!(
            vtt,
            [
                cue(0, 400, "50% OFF"),
                cue(200, 700, "Only today"),
                cue(700, 1000, "Link in bio"),
            ]
        );
        // Normalized and read back, the same cues.
        assert_eq!(read_normalized(&normalize(&srt)).unwrap(), srt);
        assert_eq!(
            normalize(&srt[2..]),
            "WEBVTT\n\n1\n00:00:00.650 --> 00:00:01.000\nTom &amp; Jerry &lt;3\n"
        );
    }

    #[test]
    fn refuses_what_is_out_of_bounds() {
        let srt = |body: &str| parse(body.as_bytes(), false, 10_000);
        assert_eq!(
            srt("1\n00:00:01,000 --> 00:00:02,000\nHi\n").unwrap().len(),
            1
        );
        // A BOM and CRLF are fine.
        assert!(
            parse(
                "\u{feff}1\r\n00:00:01,000 --> 00:00:02,000\r\nHi\r\n".as_bytes(),
                false,
                10_000
            )
            .is_ok()
        );
        assert_eq!(parse(&[0xe9, b'a'], false, 10_000), Err(Refusal::NotText));
        assert_eq!(
            srt("1\n00:00:01,000 --> 00:00:02,000\nA\0\n"),
            Err(Refusal::NotText)
        );
        assert_eq!(
            srt("1\n00:00:02,000 --> 00:00:01,000\nBack\n"),
            Err(Refusal::BadCue(1))
        );
        assert_eq!(
            srt("1\n00:00:05,000 --> 00:00:06,000\nA\n\n2\n00:00:01,000 --> 00:00:02,000\nB\n"),
            Err(Refusal::BadCue(2))
        );
        assert_eq!(
            srt("1\n00:00:14,000 --> 00:00:15,001\nLate\n"),
            Err(Refusal::PastEnd(1))
        );
        assert_eq!(
            srt("1\n00:00:01.000 --> 00:00:02.000\nDots\n"),
            Err(Refusal::BadCue(1))
        );
        assert_eq!(
            srt("x\n00:00:01,000 --> 00:00:02,000\nA\n"),
            Err(Refusal::BadCue(1))
        );
        let long = "é".repeat(MAX_CUE_CHARS + 1);
        assert_eq!(
            srt(&format!("1\n00:00:01,000 --> 00:00:02,000\n{long}\n")),
            Err(Refusal::BadCue(1))
        );
        let lines = "a\n".repeat(MAX_CUE_LINES + 1);
        assert_eq!(
            srt(&format!("1\n00:00:01,000 --> 00:00:02,000\n{lines}")),
            Err(Refusal::BadCue(1))
        );
        let many: String = (0..=MAX_CUES)
            .map(|i| format!("{}\n00:00:00,000 --> 00:00:01,000\nx\n\n", i + 1))
            .collect();
        assert_eq!(srt(&many), Err(Refusal::TooManyCues));
        assert_eq!(
            parse(&vec![b'a'; MAX_BYTES + 1], false, 0),
            Err(Refusal::TooLarge)
        );
        assert_eq!(
            parse(
                b"1\n00:00:01,000 --> 00:00:02,000\nNo header\n",
                true,
                10_000
            ),
            Err(Refusal::NotText)
        );
        assert_eq!(srt(""), Err(Refusal::NotText));
        // WebVTT: notes and styles skipped, settings dropped, short times.
        let vtt = "WEBVTT - title\n\nNOTE hi\n\nSTYLE\n::cue { color: red }\n\nid\n01:02.500 --> 01:03.000 line:0 align:start\n<v Ann><i>Hey</i></v> {\\an8}there\n";
        assert_eq!(
            parse(vtt.as_bytes(), true, 70_000).unwrap(),
            [cue(62_500, 63_000, "Hey there")]
        );
    }

    #[test]
    fn a_name_says_its_video_role_language_and_label() {
        let named = |name: &str| named(name, "intro").unwrap();
        assert_eq!(
            named("intro.srt"),
            Named {
                role: Role::Subtitles,
                language: None,
                words: None
            }
        );
        assert_eq!(named("intro.narration.srt").role, Role::Narration);
        assert_eq!(named("intro.VO.srt").role, Role::Narration);
        assert_eq!(
            named("intro.onscreen.bg.vtt"),
            Named {
                role: Role::Onscreen,
                language: Some("bg".into()),
                words: None
            }
        );
        assert_eq!(named("intro.pt-BR.srt").language.as_deref(), Some("pt-BR"));
        assert_eq!(
            named("intro.zh-Hant.srt").language.as_deref(),
            Some("zh-Hant")
        );
        assert_eq!(
            named("intro.director_cut.srt"),
            Named {
                role: Role::Subtitles,
                language: None,
                words: Some("Director cut".into())
            }
        );
        // Three letters alone are a label word, not a language.
        assert_eq!(named("intro.sfx.srt").words.as_deref(), Some("Sfx"));
        assert_eq!(super::named("introduction.srt", "intro"), None);
        assert_eq!(super::named("outro.srt", "intro"), None);
    }

    #[test]
    fn a_subtitle_goes_with_one_video() {
        assert_eq!(video_for("intro.en.srt", &["intro", "outro"]), Ok(0));
        // The longest base wins: intro.final takes its own track.
        assert_eq!(
            video_for("intro.final.narration.srt", &["intro", "intro.final"]),
            Ok(1)
        );
        assert_eq!(video_for("anything.srt", &["intro"]), Ok(0));
        assert_eq!(
            video_for("anything.srt", &["intro", "outro"]),
            Err(Matching::None)
        );
        assert_eq!(
            video_for("intro.srt", &["intro", "intro"]),
            Err(Matching::Several(vec![0, 1]))
        );
        assert_eq!(video_for("intro.srt", &[]), Err(Matching::None));
    }

    #[test]
    fn cleaning_looks_at_each_byte_a_bounded_number_of_times() {
        for line in [
            "<".repeat(100_000),
            "{\\".repeat(50_000),
            format!("{}<b>x</b>", "<a".repeat(40_000)),
        ] {
            LOOKED.with(|looked| looked.set(0));
            let _ = clean(&line);
            let looked = LOOKED.with(std::cell::Cell::get);
            assert!(
                looked <= 4 * line.len(),
                "{looked} for {} bytes",
                line.len()
            );
        }
        // A cue far past what its text may hold is refused before cleaning.
        let huge = format!(
            "1\n00:00:01,000 --> 00:00:02,000\n{}\n",
            "<".repeat(MAX_BYTES - 64)
        );
        LOOKED.with(|looked| looked.set(0));
        assert_eq!(
            parse(huge.as_bytes(), false, 10_000),
            Err(Refusal::BadCue(1))
        );
        assert_eq!(LOOKED.with(std::cell::Cell::get), 0);
    }

    #[test]
    fn a_line_of_spaces_separates_cues() {
        let srt =
            "1\n00:00:01,000 --> 00:00:02,000\nA\n  \t\n2\n00:00:03,000 --> 00:00:04,000\nB\n";
        assert_eq!(
            parse(srt.as_bytes(), false, 10_000).unwrap(),
            [cue(1000, 2000, "A"), cue(3000, 4000, "B")]
        );
    }

    #[test]
    fn a_kept_track_always_reads_back() {
        // A file under 1 MiB of bare '&', which escaping makes five times larger.
        let srt: String = (1..=1000)
            .map(|n| {
                format!(
                    "{n}\n00:00:00,000 --> 00:00:01,000\n{}\n\n",
                    "&".repeat(1000)
                )
            })
            .collect();
        assert!(srt.len() <= MAX_BYTES);
        let cues = parse(srt.as_bytes(), false, 10_000).unwrap();
        assert!(read_normalized(&normalize(&cues)).is_err());
        assert_eq!(kept(&cues), Err(Refusal::TooLarge));
        let fine = parse(&fixture("tiny.narration.srt"), false, 1000).unwrap();
        assert_eq!(read_normalized(&kept(&fine).unwrap()).unwrap(), fine);
    }
}
