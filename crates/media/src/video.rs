//! Videos, audio files, and documents an agent links in a final reply: which links name
//! one, and what a video holds, read from its MP4/QuickTime boxes without
//! decoding anything. Only what iPhones and browsers play natively passes:
//! H.264 or HEVC video, AAC audio or none. An MP4 without a video track is an
//! audio file ([`crate::audio`]).
use anyhow::{Context, Result, bail, ensure};
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::{
    collections::HashSet,
    fs::{File, Metadata, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub const MAX_VIDEO_BYTES: u64 = 256 * 1024 * 1024;
/// The most videos one reply attaches.
pub const MAX_VIDEOS: usize = 10;
/// A link's text kept as a label, in bytes: a name, not a paragraph.
pub const MAX_LABEL: usize = 256;
/// The most audio files one reply attaches.
pub const MAX_AUDIO: usize = 20;
const MAX_MOOV: u64 = 16 * 1024 * 1024;
const MAX_TOP_BOXES: usize = 4096;
const MAX_SIDE: u32 = 16_384;
/// Links to these are videos: the first three play as they are when their
/// codecs do, the rest only once the app converts them.
const VIDEO_EXTENSIONS: [&str; 6] = ["mp4", "m4v", "mov", "webm", "mkv", "avi"];
const AUDIO_EXTENSIONS: [&str; 4] = ["m4a", "mp3", "wav", "flac"];

/// What a link's extension makes it a candidate for. A video's file may still
/// turn out to be audio (an MP4 with no video track).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Linked {
    Video,
    Audio,
    /// An SRT or WebVTT track for one of the reply's videos.
    Subtitles,
    /// A document ([`crate::file`]): linked by an absolute path only.
    File,
}

impl Linked {
    /// The word a refusal line starts with.
    pub fn noun(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Subtitles => "Subtitles",
            Self::File => "File",
        }
    }
}

/// Why a linked video stays a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    TooLarge,
    Unsupported,
    /// Not AAC M4A, MP3, PCM WAV, or FLAC.
    UnsupportedAudio,
    Unreadable,
    /// Vendetta could not keep its copy (a full or failing disk).
    Unkept,
    /// The reply's videos together would pass what one reply may keep.
    ReplyTooLarge,
    /// A video phones and browsers cannot play, being converted: it follows.
    Converting,
    /// A video that needs converting, with no ffmpeg to convert it.
    NoConverter,
    /// A video that needs converting while others wait for it.
    Busy,
    /// Its conversion failed, ran out of time, or came out too large.
    NotConverted,
    /// A file past [`crate::file::MAX_FILE_BYTES`].
    FileTooLarge,
    /// A file whose bytes are not what its name says.
    UnsupportedFile,
    /// A file past what the chat service takes.
    TooLargeHere,
}

impl Refusal {
    /// A stable name, for keeping a decision.
    pub fn code(self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::Unsupported => "unsupported",
            Self::UnsupportedAudio => "unsupported_audio",
            Self::Unreadable => "unreadable",
            Self::Unkept => "unkept",
            Self::ReplyTooLarge => "reply_too_large",
            Self::Converting => "converting",
            Self::NoConverter => "no_converter",
            Self::Busy => "busy",
            Self::NotConverted => "not_converted",
            Self::FileTooLarge => "file_too_large",
            Self::UnsupportedFile => "unsupported_file",
            Self::TooLargeHere => "too_large_here",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        [
            Self::TooLarge,
            Self::Unsupported,
            Self::UnsupportedAudio,
            Self::Unreadable,
            Self::Unkept,
            Self::ReplyTooLarge,
            Self::Converting,
            Self::NoConverter,
            Self::Busy,
            Self::NotConverted,
            Self::FileTooLarge,
            Self::UnsupportedFile,
            Self::TooLargeHere,
        ]
        .into_iter()
        .find(|refusal| refusal.code() == code)
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "larger than 256 MiB",
            Self::Unsupported => "not an H.264 or HEVC MP4/MOV",
            Self::UnsupportedAudio => "not AAC M4A, MP3, PCM WAV, or FLAC",
            Self::Unreadable => "the file could not be read",
            Self::Unkept => "Vendetta could not keep a copy",
            Self::ReplyTooLarge => "the reply's videos and audio pass 1 GiB together",
            Self::Converting => "it is being converted to play here, and follows",
            Self::NoConverter => {
                "not an H.264 or HEVC MP4/MOV, and ffmpeg, which would convert it, is not installed"
            }
            Self::Busy => "other videos are being converted; link it again later",
            Self::NotConverted => "it could not be converted to play here",
            Self::FileTooLarge => "larger than 64 MiB",
            Self::UnsupportedFile => "its contents are not what its name says",
            Self::TooLargeHere => "larger than this chat service takes",
        })
    }
}

impl std::error::Error for Refusal {}

/// What a video file holds, as displayed: width and height with its rotation
/// applied.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub mime: &'static str,
    pub extension: &'static str,
    pub width: u32,
    pub height: u32,
    /// Clockwise degrees: 0, 90, 180, or 270.
    pub rotation: u32,
    pub duration_ms: u32,
    /// The first video track's frames a second: its samples over
    /// their length (a variable rate's average), rounded to three decimals.
    pub frame_rate: Option<f64>,
}

/// A video or audio link as written: its target and its text (an image's alt
/// text), trimmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub target: String,
    pub label: String,
}

/// The video and audio links of a complete final reply, as written, in order
/// and without repeats. Code spans and blocks are text; web URLs are never
/// media. The caller bounds how many of each it takes.
pub fn media_references(text: &str) -> Vec<Reference> {
    let mut references = Vec::new();
    let mut seen = HashSet::new();
    // The link being read, while its text comes, and how deep in it.
    let mut open: Option<(Reference, usize)> = None;
    for event in Parser::new(text) {
        match event {
            Event::Start(Tag::Image { dest_url, .. } | Tag::Link { dest_url, .. }) => {
                if let Some((_, depth)) = &mut open {
                    *depth += 1;
                    continue;
                }
                // A link that is not a usable local file is skipped on its own.
                let Some((_, path)) = media_reference_path(dest_url.as_ref()) else {
                    continue;
                };
                if seen.insert(path) {
                    let reference = Reference {
                        target: dest_url.into_string(),
                        label: String::new(),
                    };
                    open = Some((reference, 0));
                }
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some((reference, _)) = &mut open {
                    // Whole characters, up to the bound.
                    for ch in text.chars() {
                        if reference.label.len() + ch.len_utf8() > MAX_LABEL {
                            break;
                        }
                        reference.label.push(ch);
                    }
                }
            }
            Event::End(TagEnd::Image | TagEnd::Link) => match open.take() {
                Some((reference, 0)) => references.push(Reference {
                    label: reference.label.trim().to_owned(),
                    ..reference
                }),
                Some((reference, depth)) => open = Some((reference, depth - 1)),
                None => {}
            },
            _ => {}
        }
    }
    references
}

/// A link's local video or audio path, by its extension: absolute, `file://`,
/// or relative (to the agent's working directory, which the caller resolves).
/// `None` for anything else, an overlong or badly encoded link included.
pub fn media_reference_path(target: &str) -> Option<(Linked, PathBuf)> {
    let path = if let Some(local) = target.strip_prefix("file://") {
        if !local.starts_with('/') {
            return None;
        }
        local
    } else {
        if target.contains(':') || target.starts_with("//") {
            return None;
        }
        target
    };
    if path.contains(['?', '#']) || target.len() > 4096 {
        return None;
    }
    let decoded = percent_decode_str(path).decode_utf8().ok()?;
    if decoded.contains('\0') {
        return None;
    }
    let path = Path::new(decoded.as_ref());
    let kind = linked(path)?;
    // Relative links to documents are mostly a project's own files.
    if kind == Linked::File && !path.is_absolute() {
        return None;
    }
    Some((kind, path.to_owned()))
}

/// What a file's extension makes it a candidate for, if anything.
pub fn linked(path: &Path) -> Option<Linked> {
    let extension = path.extension().and_then(|extension| extension.to_str())?;
    let is = |list: &[&str]| {
        list.iter()
            .any(|allowed| extension.eq_ignore_ascii_case(allowed))
    };
    if is(&VIDEO_EXTENSIONS) {
        Some(Linked::Video)
    } else if is(&AUDIO_EXTENSIONS) {
        Some(Linked::Audio)
    } else if crate::subtitles::is_subtitle(path) {
        Some(Linked::Subtitles)
    } else if crate::file::is_file(path) {
        Some(Linked::File)
    } else {
        None
    }
}

/// Opens a linked video or audio file without following its final symlink or
/// blocking on a FIFO: an owned regular file with one link, at most [`MAX_VIDEO_BYTES`].
pub fn open(path: &Path) -> Result<(File, Metadata), Refusal> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| Refusal::Unreadable)?;
    let metadata = file.metadata().map_err(|_| Refusal::Unreadable)?;
    if !(metadata.is_file()
        && metadata.uid() == vendetta_protocol::process::uid()
        && metadata.nlink() == 1
        && metadata.len() > 0)
    {
        return Err(Refusal::Unreadable);
    }
    if metadata.len() > MAX_VIDEO_BYTES {
        return Err(Refusal::TooLarge);
    }
    Ok((file, metadata))
}

/// What a linked file turned out to be.
#[derive(Clone, Debug, PartialEq)]
pub enum Probed {
    Video(Info),
    Audio(crate::audio::Info),
}

/// Reads a linked file as its link's kind says: a video's MP4/QuickTime boxes
/// (audio when it has no video track), or an audio file's own format.
pub fn probe_linked<R: Read + Seek>(kind: Linked, reader: &mut R, len: u64) -> Result<Probed> {
    match kind {
        Linked::Audio => crate::audio::probe(reader, len).map(Probed::Audio),
        Linked::Subtitles => bail!("A subtitle file is text, not media"),
        Linked::File => bail!("A document is checked by its name: file::probe"),
        Linked::Video => {
            let (ftyp, moov) = read_boxes(reader, len)?;
            let movie = parse_moov(&moov)?;
            if movie.video.is_none() {
                return crate::audio::from_movie(&ftyp, &movie).map(Probed::Audio);
            }
            video_info(&ftyp, &movie).map(Probed::Video)
        }
    }
}

/// Reads a video's boxes: `ftyp` first with an ISO or QuickTime brand, one
/// `moov`, a video track of H.264 or HEVC, any audio AAC, a positive length.
pub fn probe<R: Read + Seek>(reader: &mut R, len: u64) -> Result<Info> {
    let (ftyp, moov) = read_boxes(reader, len)?;
    video_info(&ftyp, &parse_moov(&moov)?)
}

fn video_info(ftyp: &[u8], movie: &Movie) -> Result<Info> {
    let (mime, extension) = file_brand(ftyp)?;
    let (width, height, rotation) = movie.video.context("No video track")?;
    ensure!(
        movie.sound_codecs.iter().all(|codec| codec == b"mp4a"),
        "Unsupported audio codec"
    );
    Ok(Info {
        mime,
        extension,
        width,
        height,
        rotation,
        duration_ms: movie.duration_ms,
        frame_rate: movie.frame_rate,
    })
}

/// The `ftyp` box's body and the one `moov` box's, walking the top level with
/// bounded seeks.
pub(crate) fn read_boxes<R: Read + Seek>(reader: &mut R, len: u64) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut position = 0u64;
    let mut ftyp = None;
    let mut moov = None;
    for index in 0.. {
        if position >= len {
            break;
        }
        ensure!(index < MAX_TOP_BOXES, "Too many top-level boxes");
        reader.seek(SeekFrom::Start(position))?;
        let mut head = [0u8; 16];
        reader
            .read_exact(&mut head[..8])
            .context("Truncated box header")?;
        let size32 = u32::from_be_bytes(head[..4].try_into().unwrap()) as u64;
        let kind: [u8; 4] = head[4..8].try_into().unwrap();
        let (size, header) = match size32 {
            0 => (len - position, 8),
            1 => {
                reader
                    .read_exact(&mut head[8..16])
                    .context("Truncated box header")?;
                (u64::from_be_bytes(head[8..16].try_into().unwrap()), 16)
            }
            size => (size, 8),
        };
        ensure!(
            size >= header && size <= len - position,
            "Box size out of bounds"
        );
        let body = size - header;
        if index == 0 {
            ensure!(&kind == b"ftyp", "Not an MP4 or QuickTime file");
            ensure!((8..=4096).contains(&body), "Invalid ftyp box");
            let mut data = vec![0; body as usize];
            reader.read_exact(&mut data)?;
            ftyp = Some(data);
        } else if &kind == b"moov" {
            ensure!(moov.is_none(), "More than one moov box");
            ensure!(body <= MAX_MOOV, "The moov box is too large");
            let mut data = vec![0; body as usize];
            reader.read_exact(&mut data).context("Truncated moov box")?;
            moov = Some(data);
        }
        position += size;
    }
    let ftyp = ftyp.context("Not an MP4 or QuickTime file")?;
    let moov = moov.context("No moov box")?;
    Ok((ftyp, moov))
}

fn file_brand(ftyp: &[u8]) -> Result<(&'static str, &'static str)> {
    const ISO: [&[u8; 4]; 14] = [
        b"isom", b"iso2", b"iso3", b"iso4", b"iso5", b"iso6", b"iso7", b"iso8", b"iso9", b"mp41",
        b"mp42", b"avc1", b"M4V ", b"M4VH",
    ];
    let major: &[u8; 4] = ftyp[..4].try_into().expect("checked length");
    if major == b"qt  " {
        return Ok(("video/quicktime", "mov"));
    }
    let brands = std::iter::once(major).chain(ftyp[8..].as_chunks::<4>().0);
    for brand in brands {
        if ISO.contains(&brand) || brand == b"M4VP" {
            return Ok(("video/mp4", "mp4"));
        }
    }
    bail!("Unsupported file brand")
}

pub(crate) struct Movie {
    /// Displayed width, height, and rotation of the first video track.
    pub(crate) video: Option<(u32, u32, u32)>,
    /// The first video track's frames a second.
    pub(crate) frame_rate: Option<f64>,
    pub(crate) duration_ms: u32,
    /// Each sound track's sample entry type.
    pub(crate) sound_codecs: Vec<[u8; 4]>,
    /// Whether each sound track is AAC in `mp4a`, by its `esds`.
    pub(crate) sound_aac: Vec<bool>,
}

/// Each child box of `data` as its type and body.
pub(crate) fn children(data: &[u8]) -> Result<Vec<([u8; 4], &[u8])>> {
    let mut boxes = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        ensure!(data.len() - at >= 8, "Truncated box");
        let size32 = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = data[at + 4..at + 8].try_into().unwrap();
        let (size, header) = match size32 {
            0 => (data.len() - at, 8),
            1 => {
                ensure!(data.len() - at >= 16, "Truncated box");
                let size = u64::from_be_bytes(data[at + 8..at + 16].try_into().unwrap());
                (usize::try_from(size).context("Box too large")?, 16)
            }
            size => (size, 8),
        };
        ensure!(
            size >= header && size <= data.len() - at,
            "Box size out of bounds"
        );
        boxes.push((kind, &data[at + header..at + size]));
        at += size;
        ensure!(boxes.len() <= 4096, "Too many boxes");
    }
    Ok(boxes)
}

pub(crate) fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Result<Option<&'a [u8]>> {
    Ok(children(data)?
        .into_iter()
        .find(|(found, _)| found == kind)
        .map(|(_, body)| body))
}

pub(crate) fn be32(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        data.get(at..at + 4)
            .context("Truncated box")?
            .try_into()
            .unwrap(),
    ))
}

fn be64(data: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_be_bytes(
        data.get(at..at + 8)
            .context("Truncated box")?
            .try_into()
            .unwrap(),
    ))
}

pub(crate) fn parse_moov(moov: &[u8]) -> Result<Movie> {
    let mvhd = child(moov, b"mvhd")?.context("No mvhd box")?;
    let (timescale, duration) = match mvhd.first() {
        Some(0) => (be32(mvhd, 12)?, u64::from(be32(mvhd, 16)?)),
        Some(1) => (be32(mvhd, 20)?, be64(mvhd, 24)?),
        _ => bail!("Unsupported mvhd version"),
    };
    ensure!(timescale > 0 && duration > 0, "The video has no length");
    let duration_ms = u128::from(duration) * 1000 / u128::from(timescale);
    ensure!(
        duration_ms > 0 && duration_ms <= u128::from(u32::MAX),
        "Unsupported video length"
    );
    let mut video = None;
    let mut frame_rate = None;
    let mut sound_codecs = Vec::new();
    let mut sound_aac = Vec::new();
    for (kind, trak) in children(moov)? {
        if &kind != b"trak" {
            continue;
        }
        let mdia = child(trak, b"mdia")?.context("No mdia box")?;
        let hdlr = child(mdia, b"hdlr")?.context("No hdlr box")?;
        let handler = hdlr.get(8..12).context("Truncated hdlr box")?;
        let entry = || -> Result<([u8; 4], &[u8])> {
            let stsd = child(mdia, b"minf")?
                .map(|minf| child(minf, b"stbl"))
                .transpose()?
                .flatten()
                .map(|stbl| child(stbl, b"stsd"))
                .transpose()?
                .flatten()
                .context("No stsd box")?;
            ensure!(be32(stsd, 4)? >= 1, "No sample entry");
            let entries = children(stsd.get(8..).context("Truncated stsd box")?)?;
            let (kind, body) = entries.first().context("No sample entry")?;
            Ok((*kind, *body))
        };
        match handler {
            b"vide" => {
                let (codec, body) = entry()?;
                ensure!(
                    [b"avc1", b"avc3", b"hvc1", b"hev1"].contains(&&codec),
                    "Unsupported video codec"
                );
                if video.is_none() {
                    let tkhd = child(trak, b"tkhd")?.context("No tkhd box")?;
                    video = Some(track_size(tkhd, body)?);
                    frame_rate = track_frame_rate(mdia);
                }
            }
            b"soun" => {
                let (codec, body) = entry()?;
                sound_aac.push(&codec == b"mp4a" && crate::audio::aac_entry(body));
                sound_codecs.push(codec);
            }
            _ => {}
        }
    }
    Ok(Movie {
        video,
        frame_rate,
        duration_ms: duration_ms as u32,
        sound_codecs,
        sound_aac,
    })
}

/// A video track's frames a second: its samples over their length in the
/// media's timescale, from `stts` and `mdhd`, rounded to three decimals.
/// A constant rate is exact (`30000/1001` gives 29.97); a variable one is
/// its average, as AVFoundation's `nominalFrameRate` reads it. None for a
/// track whose table is empty (a fragmented file), broken, or gives a rate
/// outside 1 to 1000.
fn frame_rate(frames: u64, ticks: u64, timescale: u32) -> Option<f64> {
    if frames == 0 || ticks == 0 || timescale == 0 {
        return None;
    }
    let rate = frames as f64 * f64::from(timescale) / ticks as f64;
    let rate = (rate * 1000.0).round() / 1000.0;
    (1.0..=1000.0).contains(&rate).then_some(rate)
}

fn track_frame_rate(mdia: &[u8]) -> Option<f64> {
    let mdhd = child(mdia, b"mdhd").ok()??;
    let timescale = match mdhd.first() {
        Some(0) => be32(mdhd, 12).ok()?,
        Some(1) => be32(mdhd, 20).ok()?,
        _ => return None,
    };
    let stbl = child(child(mdia, b"minf").ok()??, b"stbl").ok()??;
    let stts = child(stbl, b"stts").ok()??;
    let entries = be32(stts, 4).ok()? as usize;
    let (mut frames, mut ticks) = (0u64, 0u64);
    for entry in 0..entries {
        let count = u64::from(be32(stts, 8 + entry * 8).ok()?);
        let delta = u64::from(be32(stts, 12 + entry * 8).ok()?);
        frames = frames.checked_add(count)?;
        ticks = ticks.checked_add(count * delta)?;
    }
    frame_rate(frames, ticks, timescale)
}

/// Displayed width, height, and rotation from a video track's header, or its
/// sample entry when the header gives no size.
fn track_size(tkhd: &[u8], entry: &[u8]) -> Result<(u32, u32, u32)> {
    let matrix = match tkhd.first() {
        Some(0) => 40,
        Some(1) => 52,
        _ => bail!("Unsupported tkhd version"),
    };
    let value = |index: usize| -> Result<i32> { Ok(be32(tkhd, matrix + index * 4)? as i32) };
    const ONE: i32 = 0x10000;
    let rotation = match (value(0)?, value(1)?, value(3)?, value(4)?) {
        (0, ONE, m, 0) if m == -ONE => 90,
        (a, 0, 0, d) if a == -ONE && d == -ONE => 180,
        (0, b, ONE, 0) if b == -ONE => 270,
        _ => 0,
    };
    let mut width = be32(tkhd, matrix + 36)? >> 16;
    let mut height = be32(tkhd, matrix + 40)? >> 16;
    if width == 0 || height == 0 {
        // A visual sample entry: 8 bytes, 16 reserved, then width and height.
        let size = entry.get(24..28).context("Truncated sample entry")?;
        width = u32::from(u16::from_be_bytes([size[0], size[1]]));
        height = u32::from(u16::from_be_bytes([size[2], size[3]]));
    }
    ensure!(
        (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height),
        "Unsupported video size"
    );
    if rotation % 180 == 90 {
        std::mem::swap(&mut width, &mut height);
    }
    Ok((width, height, rotation))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn matrix(rotation: u32) -> [i32; 9] {
        const ONE: i32 = 0x10000;
        let (a, b, c, d) = match rotation {
            90 => (0, ONE, -ONE, 0),
            180 => (-ONE, 0, 0, -ONE),
            270 => (0, -ONE, ONE, 0),
            _ => (ONE, 0, 0, ONE),
        };
        [a, b, 0, c, d, 0, 0, 0, 0x4000_0000]
    }

    fn track(handler: &[u8; 4], codec: &[u8; 4], size: (u32, u32), rotation: u32) -> Vec<u8> {
        let mut tkhd = vec![0u8; 40];
        for value in matrix(rotation) {
            tkhd.extend_from_slice(&value.to_be_bytes());
        }
        tkhd.extend_from_slice(&(size.0 << 16).to_be_bytes());
        tkhd.extend_from_slice(&(size.1 << 16).to_be_bytes());
        let mut hdlr = vec![0u8; 8];
        hdlr.extend_from_slice(handler);
        hdlr.extend_from_slice(&[0; 12]);
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(boxed(codec, &[0; 70]));
        let stbl = boxed(b"stbl", &boxed(b"stsd", &stsd));
        let minf = boxed(b"minf", &stbl);
        let mdia = boxed(b"mdia", &[boxed(b"hdlr", &hdlr), minf].concat());
        boxed(b"trak", &[boxed(b"tkhd", &tkhd), mdia].concat())
    }

    /// A file of boxes alone: enough to probe, nothing to play.
    pub(crate) fn movie(brand: &[u8; 4], tracks: &[Vec<u8>], duration_ms: u32) -> Vec<u8> {
        let mut ftyp = brand.to_vec();
        ftyp.extend_from_slice(&[0, 0, 2, 0]);
        ftyp.extend_from_slice(b"isomiso2");
        let mut mvhd = vec![0u8; 12];
        mvhd.extend_from_slice(&1000u32.to_be_bytes());
        mvhd.extend_from_slice(&duration_ms.to_be_bytes());
        mvhd.extend_from_slice(&[0; 80]);
        let mut moov = boxed(b"mvhd", &mvhd);
        for track in tracks {
            moov.extend_from_slice(track);
        }
        [
            boxed(b"ftyp", &ftyp),
            boxed(b"moov", &moov),
            boxed(b"mdat", &[0; 32]),
        ]
        .concat()
    }

    pub(crate) fn sample(width: u32, height: u32, duration_ms: u32) -> Vec<u8> {
        movie(
            b"isom",
            &[
                track(b"vide", b"avc1", (width, height), 0),
                track(b"soun", b"mp4a", (0, 0), 0),
            ],
            duration_ms,
        )
    }

    fn probed(bytes: &[u8]) -> Result<Info> {
        probe(&mut Cursor::new(bytes), bytes.len() as u64)
    }

    #[test]
    fn reads_size_rotation_and_length() {
        assert_eq!(
            probed(&sample(1920, 1080, 12_480)).unwrap(),
            Info {
                mime: "video/mp4",
                extension: "mp4",
                width: 1920,
                height: 1080,
                rotation: 0,
                duration_ms: 12_480,
                frame_rate: None,
            }
        );
        let rotated = movie(b"qt  ", &[track(b"vide", b"hvc1", (1920, 1080), 90)], 2_000);
        let info = probed(&rotated).unwrap();
        assert_eq!(
            (info.mime, info.width, info.height, info.rotation),
            ("video/quicktime", 1080, 1920, 90)
        );
        for rotation in [180, 270] {
            let file = movie(b"mp42", &[track(b"vide", b"avc3", (640, 360), rotation)], 1);
            let info = probed(&file).unwrap();
            assert_eq!(info.rotation, rotation);
            assert_eq!(
                (info.width, info.height),
                if rotation == 270 {
                    (360, 640)
                } else {
                    (640, 360)
                }
            );
        }
    }

    #[test]
    fn refuses_other_codecs_containers_and_broken_files() {
        let av1 = movie(b"isom", &[track(b"vide", b"av01", (640, 360), 0)], 1000);
        let opus = movie(
            b"isom",
            &[
                track(b"vide", b"avc1", (640, 360), 0),
                track(b"soun", b"Opus", (0, 0), 0),
            ],
            1000,
        );
        let silent = movie(b"isom", &[track(b"soun", b"mp4a", (0, 0), 0)], 1000);
        let empty = sample(640, 360, 0);
        let brand = movie(b"webm", &[track(b"vide", b"avc1", (640, 360), 0)], 1000);
        for bad in [av1, opus, silent, empty] {
            assert!(probed(&bad).is_err());
        }
        // An unknown major brand passes only through a known compatible one.
        assert!(probed(&brand).is_ok());
        let mut unknown = brand.clone();
        unknown[16..24].copy_from_slice(b"xxxxyyyy");
        assert!(probed(&unknown).is_err());
        let whole = sample(640, 360, 1000);
        for cut in [4, 20, 40, whole.len() - 41] {
            assert!(probed(&whole[..cut]).is_err(), "{cut}");
        }
        assert!(probed(b"\x00\x00\x00\x08moov").is_err());
        let mut huge = whole.clone();
        huge[0..4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(probed(&huge).is_err());
    }

    #[test]
    fn reads_ffmpeg_files() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media");
        let read = |name: &str| {
            let (mut file, metadata) = open(&fixtures.join(name)).unwrap();
            probe(&mut file, metadata.len()).unwrap()
        };
        let plain = read("tiny.mp4");
        assert_eq!(
            (plain.mime, plain.width, plain.height, plain.rotation),
            ("video/mp4", 160, 90, 0)
        );
        assert!((900..=1100).contains(&plain.duration_ms), "{plain:?}");
        // ffmpeg's display rotation of 90 turns it a quarter counterclockwise.
        let rotated = read("tiny-rotated.mov");
        assert_eq!(
            (rotated.width, rotated.height, rotated.rotation),
            (90, 160, 270)
        );
    }

    #[test]
    fn reads_frame_rates_from_ffmpeg_files() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media");
        let rate = |name: &str| {
            let (mut file, metadata) = open(&fixtures.join(name)).unwrap();
            probe(&mut file, metadata.len()).unwrap().frame_rate
        };
        assert_eq!(rate("fps-24.mp4"), Some(24.0));
        assert_eq!(rate("fps-30.mp4"), Some(30.0));
        assert_eq!(rate("fps-60.mp4"), Some(60.0));
        assert_eq!(rate("tiny.mp4"), Some(10.0));
        // Ten frames at 30 a second, then ten at 15: 20 frames in 29/30 s.
        assert_eq!(rate("fps-variable.mp4"), Some(20.69));
    }

    #[test]
    fn frame_rates_round_and_stay_bounded() {
        assert_eq!(frame_rate(30, 30 * 1001, 30_000), Some(29.97));
        assert_eq!(frame_rate(24, 24 * 1001, 24_000), Some(23.976));
        assert_eq!(frame_rate(0, 0, 90_000), None);
        assert_eq!(frame_rate(10, 0, 90_000), None);
        assert_eq!(frame_rate(10, 10, 0), None);
        assert_eq!(frame_rate(1, 10, 1), None);
        assert_eq!(frame_rate(2000, 1, 1), None);
        // A file whose track has no sample table reads no rate.
        assert_eq!(probed(&sample(640, 360, 1000)).unwrap().frame_rate, None);
    }

    #[test]
    fn a_video_link_without_a_video_track_is_audio() {
        let read = |name: &str| {
            std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../fixtures/media")
                    .join(name),
            )
            .unwrap()
        };
        let linked = |kind: Linked, bytes: &[u8]| {
            probe_linked(kind, &mut Cursor::new(bytes), bytes.len() as u64)
        };
        let m4a = read("tiny.m4a");
        assert!(matches!(
            linked(Linked::Video, &m4a).unwrap(),
            Probed::Audio(crate::audio::Info {
                mime: "audio/mp4",
                ..
            })
        ));
        assert!(matches!(
            linked(Linked::Audio, &m4a).unwrap(),
            Probed::Audio(_)
        ));
        assert!(matches!(
            linked(Linked::Video, &read("tiny.mp4")).unwrap(),
            Probed::Video(_)
        ));
        // A file with video is never audio, nor ALAC either.
        assert!(linked(Linked::Audio, &read("tiny.mp4")).is_err());
        assert!(linked(Linked::Video, &read("tiny-alac.m4a")).is_err());
        // An audio-only QuickTime file stays refused.
        let mut quicktime = m4a.clone();
        quicktime[8..12].copy_from_slice(b"qt  ");
        assert!(linked(Linked::Video, &quicktime).is_err());
    }

    #[test]
    fn documents_are_linked_by_absolute_paths_only() {
        let found = media_references(
            "[Intro plan](/home/a/Intro-Meeting-Plan.pdf) [notes](file:///tmp/n%201.md) \
             [src](docs/plan.pdf) [code](/tmp/main.rs) `/tmp/x.pdf`",
        );
        let targets: Vec<&str> = found.iter().map(|found| found.target.as_str()).collect();
        assert_eq!(
            targets,
            ["/home/a/Intro-Meeting-Plan.pdf", "file:///tmp/n%201.md"]
        );
        assert_eq!(
            media_reference_path("file:///tmp/n%201.md"),
            Some((Linked::File, PathBuf::from("/tmp/n 1.md")))
        );
        assert_eq!(media_reference_path("docs/plan.pdf"), None);
    }

    #[test]
    fn extracts_explicit_local_media_links_in_order() {
        let found = media_references(
            "![intro](/tmp/out/intro.mp4) [again](/tmp/out/intro.mp4) \
             [ soft *one* ](/tmp/sfx/whoosh-1.WAV) [clip](file:///tmp/clip%20one.MOV) \
             ![rel](out/demo.m4v) [b](sfx/b.mp3) [c](/x/c.flac) [d](/x/d.m4a) \
             `/tmp/code.mp4` [web](https://example.com/a.mp3) ![pic](/tmp/a.png) [o](/x/a.ogg)",
        );
        let labels: Vec<&str> = found.iter().map(|found| found.label.as_str()).collect();
        assert_eq!(labels, ["intro", "soft one", "clip", "rel", "b", "c", "d"]);
        let references: Vec<&str> = found.iter().map(|found| found.target.as_str()).collect();
        assert_eq!(
            references,
            [
                "/tmp/out/intro.mp4",
                "/tmp/sfx/whoosh-1.WAV",
                "file:///tmp/clip%20one.MOV",
                "out/demo.m4v",
                "sfx/b.mp3",
                "/x/c.flac",
                "/x/d.m4a",
            ]
        );
        assert_eq!(
            media_reference_path("file:///tmp/clip%20one.MOV"),
            Some((Linked::Video, PathBuf::from("/tmp/clip one.MOV")))
        );
        assert_eq!(
            media_reference_path("/tmp/a.Mp3"),
            Some((Linked::Audio, PathBuf::from("/tmp/a.Mp3")))
        );
        assert_eq!(media_reference_path("local://a.mp4"), None);
        assert_eq!(media_reference_path("/tmp/a.mp4?x"), None);
        assert_eq!(media_reference_path("/tmp/a.opus"), None);
        // A long link text is cut at a character, within the bound.
        let long = format!("[{}](/tmp/a.mp3)", "é".repeat(5000));
        let label = &media_references(&long)[0].label;
        assert!(
            label.len() <= MAX_LABEL && label.chars().all(|ch| ch == 'é'),
            "{}",
            label.len()
        );
        assert_eq!(label.chars().count(), MAX_LABEL / 2);
        assert_eq!(
            media_reference_path("/tmp/intro.en.SRT"),
            Some((Linked::Subtitles, PathBuf::from("/tmp/intro.en.SRT")))
        );
        // One bad link never costs the reply its other media.
        let long = format!("/{}.mp4", "a".repeat(4100));
        assert_eq!(
            media_references(&format!(
                "[a](%FF) [b](/x/%FF.mp4) [c]({long}) [d](/x/a%00.mp4) ![v](/x/v.mp4)"
            )),
            [Reference {
                target: "/x/v.mp4".into(),
                label: "v".into()
            }]
        );
    }

    #[test]
    fn opens_only_owned_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.mp4");
        std::fs::write(&file, sample(64, 64, 10)).unwrap();
        assert!(open(&file).is_ok());
        std::os::unix::fs::symlink(&file, dir.path().join("link.mp4")).unwrap();
        assert_eq!(
            open(&dir.path().join("link.mp4")).unwrap_err(),
            Refusal::Unreadable
        );
        std::fs::hard_link(&file, dir.path().join("hard.mp4")).unwrap();
        assert_eq!(open(&file).unwrap_err(), Refusal::Unreadable);
        assert_eq!(
            open(&dir.path().join("missing.mp4")).unwrap_err(),
            Refusal::Unreadable
        );
    }
}
