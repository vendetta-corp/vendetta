//! Audio files an agent links in a final reply: what one holds and how long
//! it plays, read from its own headers with bounded reads, nothing decoded.
//! Only what iPhones and every browser play passes: AAC in MP4, MP3, PCM WAV,
//! and FLAC.
use anyhow::{Context, Result, bail, ensure};
use std::io::{BufReader, Read, Seek, SeekFrom};

use crate::video::{Movie, be32, child, parse_moov, read_boxes};

const MAX_CHUNKS: usize = 4096;
const RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;
const CHANNELS: std::ops::RangeInclusive<u16> = 1..=8;

/// What an audio file holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub mime: &'static str,
    pub extension: &'static str,
    pub duration_ms: u32,
}

/// Reads an audio file by its first bytes: FLAC, WAV, MP4, or else MP3.
pub fn probe<R: Read + Seek>(reader: &mut R, len: u64) -> Result<Info> {
    let mut head = [0u8; 12];
    let start = usize::try_from(len.min(12)).unwrap_or(12);
    reader.seek(SeekFrom::Start(0))?;
    reader
        .read_exact(&mut head[..start])
        .context("Truncated audio file")?;
    if head.starts_with(b"fLaC") {
        flac(reader, len)
    } else if head.starts_with(b"RIFF") && &head[8..12] == b"WAVE" {
        wav(reader, len)
    } else if &head[4..8] == b"ftyp" {
        let (ftyp, moov) = read_boxes(reader, len)?;
        from_movie(&ftyp, &parse_moov(&moov)?)
    } else {
        mp3(reader, len)
    }
}

fn milliseconds(units: u128, per_second: u128) -> Result<u32> {
    ensure!(per_second > 0, "No rate");
    let ms = units * 1000 / per_second;
    ensure!(
        ms > 0 && ms <= u128::from(u32::MAX),
        "The audio has no usable length"
    );
    Ok(ms as u32)
}

/// An MP4 with no video track: an ISO brand, every sound track AAC.
pub(crate) fn from_movie(ftyp: &[u8], movie: &Movie) -> Result<Info> {
    ensure!(movie.video.is_none(), "An audio file has a video track");
    const BRANDS: [&[u8; 4]; 15] = [
        b"M4A ", b"M4B ", b"isom", b"iso2", b"iso3", b"iso4", b"iso5", b"iso6", b"iso7", b"iso8",
        b"iso9", b"mp41", b"mp42", b"dash", b"M4V ",
    ];
    let major: &[u8; 4] = ftyp.get(..4).context("Invalid ftyp box")?.try_into()?;
    ensure!(major != b"qt  ", "A QuickTime audio file");
    let compatible = ftyp.get(8..).unwrap_or_default().as_chunks::<4>().0;
    ensure!(
        std::iter::once(major)
            .chain(compatible)
            .any(|brand| BRANDS.contains(&brand)),
        "Unsupported file brand"
    );
    ensure!(!movie.sound_aac.is_empty(), "No sound track");
    ensure!(movie.sound_aac.iter().all(|aac| *aac), "Not AAC");
    Ok(Info {
        mime: "audio/mp4",
        extension: "m4a",
        duration_ms: movie.duration_ms,
    })
}

/// Whether an `mp4a` sample entry's body (after its 8-byte box header)
/// declares AAC in its `esds`: object type 0x40 with audio object type 2
/// (LC), 5 (HE), or 29 (HE v2), or 0x67 (MPEG-2 AAC LC).
pub(crate) fn aac_entry(body: &[u8]) -> bool {
    (|| -> Result<bool> {
        // Reserved 6, data reference 2, then the sound description's version.
        let version = u16::from_be_bytes(body.get(8..10).context("Short entry")?.try_into()?);
        let fixed = match version {
            0 => 28,
            1 => 44,
            2 => 64,
            _ => bail!("Unknown sound entry version"),
        };
        let boxes = body.get(fixed..).context("Short entry")?;
        let esds = match child(boxes, b"esds")? {
            Some(esds) => esds,
            // QuickTime keeps it inside a `wave` box.
            None => {
                child(child(boxes, b"wave")?.context("No esds")?, b"esds")?.context("No esds")?
            }
        };
        esds_is_aac(esds.get(4..).context("Short esds")?)
    })()
    .unwrap_or(false)
}

/// One descriptor: its tag, and its body, and what follows it.
fn descriptor(data: &[u8]) -> Result<(u8, &[u8], &[u8])> {
    let tag = *data.first().context("No descriptor")?;
    let mut length = 0usize;
    let mut at = 1;
    loop {
        let byte = *data.get(at).context("Short descriptor")?;
        length = (length << 7) | usize::from(byte & 0x7f);
        at += 1;
        if byte & 0x80 == 0 {
            break;
        }
        ensure!(at <= 4, "Descriptor length too long");
    }
    let body = data
        .get(at..at + length)
        .context("Descriptor out of bounds")?;
    Ok((tag, body, &data[at + length..]))
}

fn esds_is_aac(data: &[u8]) -> Result<bool> {
    let (tag, es, _) = descriptor(data)?;
    ensure!(tag == 0x03, "No ES descriptor");
    let flags = *es.get(2).context("Short ES descriptor")?;
    let mut at = 3;
    if flags & 0x80 != 0 {
        at += 2;
    }
    if flags & 0x40 != 0 {
        at += 1 + usize::from(*es.get(at).context("Short ES descriptor")?);
    }
    if flags & 0x20 != 0 {
        at += 2;
    }
    let (tag, config, _) = descriptor(es.get(at..).context("Short ES descriptor")?)?;
    ensure!(tag == 0x04, "No decoder config");
    match *config.first().context("Short decoder config")? {
        0x67 => Ok(true),
        0x40 => {
            let (tag, specific, _) = descriptor(config.get(13..).context("No audio config")?)?;
            ensure!(tag == 0x05, "No audio config");
            let object = specific.first().context("Empty audio config")? >> 3;
            Ok(matches!(object, 2 | 5 | 29))
        }
        _ => Ok(false),
    }
}

fn flac<R: Read + Seek>(reader: &mut R, len: u64) -> Result<Info> {
    let mut head = [0u8; 4 + 4 + 34];
    reader.seek(SeekFrom::Start(0))?;
    ensure!(len >= head.len() as u64, "Truncated FLAC file");
    reader.read_exact(&mut head)?;
    // The first metadata block is STREAMINFO, 34 bytes.
    ensure!(head[4] & 0x7f == 0, "No STREAMINFO");
    ensure!(head[5..8] == [0, 0, 34], "Invalid STREAMINFO");
    let info = &head[8..];
    let rate =
        (u32::from(info[10]) << 12) | (u32::from(info[11]) << 4) | (u32::from(info[12]) >> 4);
    let channels = u16::from((info[12] >> 1) & 7) + 1;
    let bits = (((info[12] & 1) << 4) | (info[13] >> 4)) + 1;
    let samples = (u64::from(info[13] & 0x0f) << 32) | u64::from(be32(info, 14)?);
    ensure!(RATES.contains(&rate), "Unsupported sample rate");
    ensure!(CHANNELS.contains(&channels), "Unsupported channels");
    ensure!((4..=24).contains(&bits), "Unsupported sample size");
    ensure!(samples > 0, "Unknown length");
    Ok(Info {
        mime: "audio/flac",
        extension: "flac",
        duration_ms: milliseconds(samples.into(), rate.into())?,
    })
}

fn wav<R: Read + Seek>(reader: &mut R, len: u64) -> Result<Info> {
    const PCM: u16 = 1;
    const FLOAT: u16 = 3;
    const EXTENSIBLE: u16 = 0xfffe;
    const GUID_TAIL: [u8; 14] = [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
    let mut position = 12u64;
    let mut format: Option<(u16, u16, u32, u16)> = None;
    for _ in 0..MAX_CHUNKS {
        ensure!(len - position.min(len) >= 8, "No data chunk");
        reader.seek(SeekFrom::Start(position))?;
        let mut head = [0u8; 8];
        reader.read_exact(&mut head)?;
        let size = u64::from(u32::from_le_bytes(head[4..].try_into().unwrap()));
        let body = position + 8;
        match &head[..4] {
            b"fmt " => {
                ensure!(format.is_none(), "Two fmt chunks");
                ensure!(
                    (16..=64).contains(&size) && body + size <= len,
                    "Invalid fmt chunk"
                );
                let mut fmt = vec![0u8; size as usize];
                reader.read_exact(&mut fmt)?;
                let le16 = |at: usize| u16::from_le_bytes([fmt[at], fmt[at + 1]]);
                let mut tag = le16(0);
                let channels = le16(2);
                let rate = u32::from_le_bytes(fmt[4..8].try_into().unwrap());
                let align = le16(12);
                let bits = le16(14);
                if tag == EXTENSIBLE {
                    ensure!(size >= 40 && le16(16) >= 22, "Invalid extensible format");
                    ensure!(fmt[26..40] == GUID_TAIL, "Unsupported subformat");
                    tag = le16(24);
                }
                let sample = match (tag, bits) {
                    (PCM, 8 | 16 | 24) | (FLOAT, 32) => bits / 8,
                    _ => bail!("Unsupported WAV encoding"),
                };
                ensure!(CHANNELS.contains(&channels), "Unsupported channels");
                ensure!(RATES.contains(&rate), "Unsupported sample rate");
                ensure!(align == channels * sample, "Inconsistent block align");
                format = Some((tag, channels, rate, align));
            }
            b"data" => {
                let (_, _, rate, align) = format.context("data before fmt")?;
                // A writer that streamed leaves 0 or the largest size.
                let size = if size == 0 || body + size > len {
                    len - body
                } else {
                    size
                };
                let frames = size / u64::from(align);
                return Ok(Info {
                    mime: "audio/wav",
                    extension: "wav",
                    duration_ms: milliseconds(frames.into(), rate.into())?,
                });
            }
            _ => {}
        }
        position = body + size + (size & 1);
    }
    bail!("Too many WAV chunks")
}

/// An MPEG audio frame header, Layer III only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frame {
    /// 3 for MPEG-1, 2 for MPEG-2, 0 for MPEG-2.5.
    version: u8,
    rate: u32,
    length: u32,
    samples: u32,
    mono: bool,
}

fn frame(header: [u8; 4]) -> Option<Frame> {
    let word = u32::from_be_bytes(header);
    if word >> 21 != 0x7ff {
        return None;
    }
    let version = ((word >> 19) & 3) as u8;
    let layer = (word >> 17) & 3;
    let bitrate = ((word >> 12) & 15) as usize;
    let rate_index = ((word >> 10) & 3) as usize;
    let padding = (word >> 9) & 1;
    if version == 1 || layer != 1 || bitrate == 0 || bitrate == 15 || rate_index == 3 {
        return None;
    }
    const MPEG1: [u32; 15] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const MPEG2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let base = [44_100, 48_000, 32_000][rate_index];
    let (kbps, rate, factor, samples) = match version {
        3 => (MPEG1[bitrate], base, 144, 1152),
        2 => (MPEG2[bitrate], base / 2, 72, 576),
        _ => (MPEG2[bitrate], base / 4, 72, 576),
    };
    Some(Frame {
        version,
        rate,
        length: factor * kbps * 1000 / rate + padding,
        samples,
        mono: (word >> 6) & 3 == 3,
    })
}

fn same_stream(first: &Frame, next: &Frame) -> bool {
    first.version == next.version && first.rate == next.rate
}

/// A buffered reader that keeps its buffer across forward seeks: a seek from
/// the start always drops it, which would read 64 KiB for each frame header.
struct Walk<R> {
    reader: BufReader<R>,
    at: u64,
}

impl<R: Read + Seek> Walk<R> {
    fn goto(&mut self, at: u64) -> Result<()> {
        match i64::try_from(at.wrapping_sub(self.at)) {
            Ok(ahead) if at >= self.at => self.reader.seek_relative(ahead)?,
            _ => {
                self.reader.seek(SeekFrom::Start(at))?;
            }
        }
        self.at = at;
        Ok(())
    }

    fn read_exact(&mut self, buffer: &mut [u8]) -> Result<()> {
        self.reader.read_exact(buffer)?;
        self.at += buffer.len() as u64;
        Ok(())
    }
}

fn mp3<R: Read + Seek>(reader: &mut R, len: u64) -> Result<Info> {
    reader.seek(SeekFrom::Start(0))?;
    let mut reader = Walk {
        reader: BufReader::with_capacity(64 * 1024, reader),
        at: 0,
    };
    let mut start = 0u64;
    let mut id3 = [0u8; 10];
    if len >= 10 {
        reader.read_exact(&mut id3)?;
        if &id3[..3] == b"ID3" {
            ensure!(
                id3[6..].iter().all(|byte| byte & 0x80 == 0),
                "Invalid ID3 size"
            );
            let size = id3[6..]
                .iter()
                .fold(0u64, |size, byte| (size << 7) | u64::from(*byte));
            let footer = if id3[5] & 0x10 != 0 { 10 } else { 0 };
            start = 10 + size + footer;
        }
    }
    ensure!(start + 4 <= len, "Truncated MP3 file");
    let read_header = |reader: &mut Walk<&mut R>, at: u64| -> Result<Option<[u8; 4]>> {
        if at + 4 > len {
            return Ok(None);
        }
        reader.goto(at)?;
        let mut header = [0u8; 4];
        reader.read_exact(&mut header)?;
        Ok(Some(header))
    };
    let first_header = read_header(&mut reader, start)?.context("Truncated MP3 file")?;
    let first = frame(first_header).context("Not an MP3 file")?;
    ensure!(u64::from(first.length) >= 4, "Invalid frame");
    // A second frame where the first says, so a stray sync is not a file.
    let second = start + u64::from(first.length);
    let next = read_header(&mut reader, second)?
        .and_then(frame)
        .context("Not an MP3 file")?;
    ensure!(same_stream(&first, &next), "Not an MP3 file");
    // Xing/Info or VBRI in the first frame: its frame count.
    let side = match (first.version == 3, first.mono) {
        (true, false) => 32,
        (true, true) => 17,
        (false, false) => 17,
        (false, true) => 9,
    };
    let body = usize::try_from(first.length).unwrap_or(0).min(2048);
    reader.goto(start)?;
    let mut first_frame = vec![0u8; body];
    reader.read_exact(&mut first_frame)?;
    let tag = |at: usize, name: &[u8]| first_frame.get(at..at + name.len()) == Some(name);
    let counted = if tag(4 + side, b"Xing") || tag(4 + side, b"Info") {
        let flags = be32(&first_frame, 8 + side)?;
        (flags & 1 != 0)
            .then(|| be32(&first_frame, 12 + side))
            .transpose()?
    } else if tag(36, b"VBRI") {
        Some(be32(&first_frame, 36 + 14)?)
    } else {
        None
    };
    let frames = match counted {
        Some(frames) => u64::from(frames),
        None => {
            // Walk the frame headers to the end: one read of the file at most.
            let mut frames = 0u64;
            let mut at = start;
            while let Some(header) = read_header(&mut reader, at)? {
                let Some(found) = frame(header) else { break };
                if !same_stream(&first, &found) || at + u64::from(found.length) > len {
                    break;
                }
                frames += 1;
                at += u64::from(found.length);
            }
            frames
        }
    };
    Ok(Info {
        mime: "audio/mpeg",
        extension: "mp3",
        duration_ms: milliseconds(
            u128::from(frames) * u128::from(first.samples),
            first.rate.into(),
        )?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn probed(bytes: &[u8]) -> Result<Info> {
        probe(&mut Cursor::new(bytes), bytes.len() as u64)
    }

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/media")
                .join(name),
        )
        .unwrap()
    }

    fn info(mime: &'static str, extension: &'static str, duration_ms: u32) -> Info {
        Info {
            mime,
            extension,
            duration_ms,
        }
    }

    #[test]
    fn reads_each_format_and_its_length() {
        // ffprobe's lengths; a VBR file's count includes the encoder's
        // padding frames, which its LAME tag (not read) would trim.
        for (name, mime, extension, ms, slack) in [
            ("tiny.m4a", "audio/mp4", "m4a", 250, 0),
            ("tiny.mp3", "audio/mpeg", "mp3", 432, 0),
            ("tiny-vbr.mp3", "audio/mpeg", "mp3", 250, 216),
            ("tiny.wav", "audio/wav", "wav", 250, 0),
            ("tiny-float.wav", "audio/wav", "wav", 250, 0),
            ("tiny.flac", "audio/flac", "flac", 250, 0),
        ] {
            let found = probed(&fixture(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!((found.mime, found.extension), (mime, extension), "{name}");
            assert!(
                (ms..=ms + slack).contains(&found.duration_ms),
                "{name}: {}",
                found.duration_ms
            );
        }
        assert_eq!(
            probed(&fixture("tiny.wav")).unwrap(),
            info("audio/wav", "wav", 250)
        );
        assert_eq!(
            probed(&fixture("tiny.flac")).unwrap(),
            info("audio/flac", "flac", 250)
        );
    }

    #[test]
    fn refuses_alac_opus_and_others() {
        for name in ["tiny-alac.m4a", "tiny.opus", "tiny.mp4"] {
            assert!(probed(&fixture(name)).is_err(), "{name}");
        }
        assert!(probed(b"").is_err());
        assert!(probed(b"just some text, not audio at all").is_err());
    }

    fn wav_bytes(tag: u16, bits: u16, channels: u16, data: u32, body: usize) -> Vec<u8> {
        let align = channels * bits / 8;
        let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
        out.extend(b"LIST");
        out.extend(3u32.to_le_bytes());
        out.extend([1, 2, 3, 0]);
        out.extend(b"fmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(tag.to_le_bytes());
        out.extend(channels.to_le_bytes());
        out.extend(8000u32.to_le_bytes());
        out.extend((8000 * u32::from(align)).to_le_bytes());
        out.extend(align.to_le_bytes());
        out.extend(bits.to_le_bytes());
        out.extend(b"data");
        out.extend(data.to_le_bytes());
        out.extend(vec![0u8; body]);
        out
    }

    #[test]
    fn wav_lengths_and_refusals() {
        // 8000 frames of 16-bit stereo: one second.
        assert_eq!(
            probed(&wav_bytes(1, 16, 2, 32_000, 32_000))
                .unwrap()
                .duration_ms,
            1000
        );
        // A streamed writer's sizes: the data runs to the end of the file.
        assert_eq!(
            probed(&wav_bytes(1, 16, 2, 0, 16_000)).unwrap().duration_ms,
            500
        );
        assert_eq!(
            probed(&wav_bytes(1, 16, 2, u32::MAX, 16_000))
                .unwrap()
                .duration_ms,
            500
        );
        assert_eq!(
            probed(&wav_bytes(3, 32, 1, 32_000, 32_000))
                .unwrap()
                .duration_ms,
            1000
        );
        assert_eq!(
            probed(&wav_bytes(1, 24, 1, 24_000, 24_000))
                .unwrap()
                .duration_ms,
            1000
        );
        // ADPCM, µ-law, 32-bit integers, too many channels, no data.
        assert!(probed(&wav_bytes(2, 4, 1, 8000, 8000)).is_err());
        assert!(probed(&wav_bytes(7, 8, 1, 8000, 8000)).is_err());
        assert!(probed(&wav_bytes(1, 32, 1, 8000, 8000)).is_err());
        assert!(probed(&wav_bytes(1, 16, 9, 8000, 8000)).is_err());
        assert!(probed(&wav_bytes(1, 16, 1, 0, 0)).is_err());
        let mut rf64 = wav_bytes(1, 16, 1, 8000, 8000);
        rf64[..4].copy_from_slice(b"RF64");
        assert!(probed(&rf64).is_err());
        // Endless chunks stop at the bound.
        let mut many = b"RIFF\0\0\0\0WAVE".to_vec();
        for _ in 0..MAX_CHUNKS + 1 {
            many.extend(b"junk\0\0\0\0");
        }
        assert!(probed(&many).is_err());
        assert!(probed(&wav_bytes(1, 16, 1, 8000, 8000)[..30]).is_err());
    }

    #[test]
    fn flac_refuses_unknown_length_and_id3_in_front() {
        let good = fixture("tiny.flac");
        let mut unknown = good.clone();
        unknown[8 + 13] &= 0xf0;
        unknown[8 + 14..8 + 18].copy_from_slice(&[0; 4]);
        assert!(probed(&unknown).is_err());
        let mut tagged = b"ID3\x04\0\0\0\0\0\0".to_vec();
        tagged.extend(&good);
        assert!(probed(&tagged).is_err());
        assert!(probed(&good[..20]).is_err());
    }

    #[test]
    fn mp3_skips_id3_walks_cbr_and_refuses_strays() {
        let cbr = fixture("tiny.mp3");
        let length = probed(&cbr).unwrap().duration_ms;
        // An ID3v2 tag in front is skipped by its size.
        let mut tagged = b"ID3\x04\0\0\0\0\x01\0".to_vec();
        tagged.extend(vec![0u8; 128]);
        tagged.extend(&cbr);
        assert_eq!(probed(&tagged).unwrap().duration_ms, length);
        // An ID3v1 tag after the frames ends the walk.
        let mut trailing = cbr.clone();
        trailing.extend(b"TAG");
        trailing.extend(vec![0u8; 125]);
        assert_eq!(probed(&trailing).unwrap().duration_ms, length);
        // A tag claiming more than the file holds.
        let mut huge = b"ID3\x04\0\0\x7f\x7f\x7f\x7f".to_vec();
        huge.extend(&cbr);
        assert!(probed(&huge).is_err());
        // A lone sync word with nothing valid where its next frame should be.
        let mut stray = vec![0xff, 0xfb, 0x90, 0x64];
        stray.extend(vec![0u8; 600]);
        assert!(probed(&stray).is_err());
        // Layer II (MP2) is not MP3.
        let mut layer2 = cbr.clone();
        let mut at = 0;
        while let Some(found) = cbr
            .get(at..at + 4)
            .and_then(|h| frame(h.try_into().unwrap()))
        {
            layer2[at + 1] = (layer2[at + 1] & !0x06) | 0x04;
            at += found.length as usize;
        }
        assert!(probed(&layer2).is_err());
    }

    #[test]
    fn mp3_reads_the_xing_count_without_walking() {
        let vbr = fixture("tiny-vbr.mp3");
        let full = probed(&vbr).unwrap().duration_ms;
        // Cut the frames away: the count in the first frame still says.
        let first = frame(vbr[..4].try_into().unwrap()).unwrap();
        let mut cut = vbr[..first.length as usize * 2].to_vec();
        cut.truncate(first.length as usize * 2);
        assert_eq!(probed(&cut).unwrap().duration_ms, full);
    }

    /// A reader that counts the bytes it hands out.
    struct Counted {
        inner: Cursor<Vec<u8>>,
        read: u64,
    }

    impl Read for Counted {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let count = self.inner.read(buffer)?;
            self.read += count as u64;
            Ok(count)
        }
    }

    impl Seek for Counted {
        fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(to)
        }
    }

    #[test]
    fn mp3_walk_reads_the_file_about_once() {
        // MPEG-2.5 Layer III, 8 kbps at 8 kHz, mono, no Xing: 72-byte frames.
        let header = [0xff, 0xe3, 0x18, 0xc0];
        let mut bytes = Vec::new();
        for _ in 0..10_000 {
            bytes.extend(header);
            bytes.extend([0u8; 68]);
        }
        let len = bytes.len() as u64;
        let mut counted = Counted {
            inner: Cursor::new(bytes),
            read: 0,
        };
        let info = probe(&mut counted, len).unwrap();
        // 10,000 frames of 576 samples at 8 kHz.
        assert_eq!(info.duration_ms, 720_000);
        assert!(
            counted.read <= 2 * len,
            "{} bytes read for {len}",
            counted.read
        );
    }
}
