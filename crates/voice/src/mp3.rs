//! How long MP3 audio plays, from its MPEG Layer III frame headers.

/// Kilobits per second by bitrate index: MPEG-1, then MPEG-2 and 2.5.
const BITRATES: [[u32; 15]; 2] = [
    [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ],
    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
];
/// Hertz by sample rate index: MPEG-1, MPEG-2, MPEG-2.5.
const RATES: [[u32; 3]; 3] = [
    [44_100, 48_000, 32_000],
    [22_050, 24_000, 16_000],
    [11_025, 12_000, 8_000],
];

/// The seconds `audio` plays, or `None` when it holds no Layer III frame. A
/// leading ID3v2 tag is skipped; the walk stops at the first byte that does
/// not start a frame, such as a trailing ID3v1 tag.
pub fn seconds(audio: &[u8]) -> Option<f64> {
    let mut at = 0;
    if audio.starts_with(b"ID3") && audio.len() >= 10 {
        let size = audio[6..10]
            .iter()
            .fold(0usize, |size, byte| (size << 7) | usize::from(byte & 0x7f));
        let footer = if audio[5] & 0x10 != 0 { 10 } else { 0 };
        at = 10 + size + footer;
    }
    let mut seconds = 0.0;
    let mut frames = 0;
    while let Some(header) = audio.get(at..at + 4) {
        let Some((length, samples, rate)) = frame(header) else {
            break;
        };
        if at + length > audio.len() {
            break;
        }
        seconds += f64::from(samples) / f64::from(rate);
        frames += 1;
        at += length;
    }
    (frames > 0).then_some(seconds)
}

/// A Layer III frame header's frame length in bytes, samples, and sample rate.
fn frame(header: &[u8]) -> Option<(usize, u32, u32)> {
    if header[0] != 0xff || header[1] & 0xe0 != 0xe0 {
        return None;
    }
    let version = (header[1] >> 3) & 0b11;
    let layer = (header[1] >> 1) & 0b11;
    let bitrate = usize::from(header[2] >> 4);
    let rate = usize::from((header[2] >> 2) & 0b11);
    let padding = u32::from((header[2] >> 1) & 1);
    // Version 01 is reserved; layer 01 is Layer III; bitrate 0 is free format.
    if version == 0b01 || layer != 0b01 || bitrate == 0 || bitrate == 15 || rate == 3 {
        return None;
    }
    let mpeg1 = version == 0b11;
    let kbps = BITRATES[usize::from(!mpeg1)][bitrate];
    let hertz = RATES[match version {
        0b11 => 0,
        0b10 => 1,
        _ => 2,
    }][rate];
    let (samples, per) = if mpeg1 { (1152, 144) } else { (576, 72) };
    let length = (per * kbps * 1000 / hertz + padding) as usize;
    Some((length, samples, hertz))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// `frames` MPEG-1 Layer III frames at 128 kbit/s and 44.1 kHz, unpadded:
    /// 417 bytes and 1,152 samples each.
    pub(crate) fn silence(frames: usize) -> Vec<u8> {
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        frame.repeat(frames)
    }

    #[test]
    fn frames_add_up_past_tags() {
        let one = 1152.0 / 44_100.0;
        assert!((seconds(&silence(10)).unwrap() - 10.0 * one).abs() < 1e-9);
        let mut tagged = b"ID3\x04\x00\x00\x00\x00\x00\x05abcde".to_vec();
        tagged.extend(silence(3));
        tagged.extend(b"TAG");
        tagged.extend([0u8; 125]);
        assert!((seconds(&tagged).unwrap() - 3.0 * one).abs() < 1e-9);
        // MPEG-2 at 64 kbit/s and 22.05 kHz: 208 bytes and 576 samples.
        let mut frame = vec![0u8; 208];
        frame[..4].copy_from_slice(&[0xff, 0xf3, 0x80, 0x00]);
        assert!((seconds(&frame.repeat(4)).unwrap() - 4.0 * 576.0 / 22_050.0).abs() < 1e-9);
    }

    #[test]
    fn other_audio_is_not_mp3() {
        assert_eq!(seconds(b""), None);
        assert_eq!(seconds(b"RIFF\x24\x00\x00\x00WAVEfmt "), None);
        assert_eq!(seconds(b"OggS\x00\x02"), None);
        // A header whose frame runs past the end.
        assert_eq!(seconds(&silence(1)[..100]), None);
        // Layer II.
        assert_eq!(seconds(&[0xff, 0xfd, 0x90, 0x00]), None);
    }
}
