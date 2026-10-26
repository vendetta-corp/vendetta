//! Validated audio in, canonical 16-bit mono WAV out. Recorded WAV passes
//! through unchanged; other containers are decoded by a bounded ffmpeg.
use anyhow::{Result, anyhow, ensure};
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

pub const MAX_AUDIO_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_AUDIO_SECONDS: u32 = 300;
/// What ffmpeg decodes other formats to.
#[cfg(any(target_os = "linux", test))]
const SAMPLE_RATE: u32 = 24_000;
#[cfg(any(target_os = "linux", test))]
const MAX_PCM_BYTES: usize = MAX_AUDIO_SECONDS as usize * SAMPLE_RATE as usize * 2;
const NORMALIZE_TIMEOUT: Duration = Duration::from_secs(30);

/// Deliberately neither Debug nor serializable: audio must not enter state or logs.
pub struct Audio {
    bytes: Vec<u8>,
    format: AudioFormat,
}

#[derive(Clone, Copy)]
enum AudioFormat {
    Ogg,
    Wav,
    Mp3,
    M4a,
}

impl Audio {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_AUDIO_BYTES,
            "Audio is empty or exceeds 20 MiB"
        );
        let format = if bytes.starts_with(b"OggS") {
            validate_ogg(&bytes)?;
            AudioFormat::Ogg
        } else if bytes.starts_with(b"RIFF") {
            validate_wav(&bytes)?;
            AudioFormat::Wav
        } else if bytes.get(4..8) == Some(b"ftyp") {
            validate_m4a(&bytes)?;
            AudioFormat::M4a
        } else {
            validate_mp3(&bytes)?;
            AudioFormat::Mp3
        };
        Ok(Self { bytes, format })
    }

    /// The validated bytes as received, to hand them to another process.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// 16-bit mono PCM WAV for upload: already-canonical WAV as is, anything
    /// else decoded to 24 kHz.
    pub(crate) fn into_wav(self, stop: &AtomicBool, deadline: Instant) -> Result<Vec<u8>> {
        if matches!(self.format, AudioFormat::Wav) && canonical_wav(&self.bytes)? {
            return Ok(self.bytes);
        }
        normalize(self, stop, deadline.min(Instant::now() + NORMALIZE_TIMEOUT))
    }
}

/// Whether a valid WAV is already 16-bit mono PCM within the length limit.
fn canonical_wav(bytes: &[u8]) -> Result<bool> {
    let mut offset = 12;
    let mut format = None;
    let mut samples = 0;
    while offset + 8 <= bytes.len() {
        let length = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let body = &bytes[offset + 8..offset + 8 + length];
        match &bytes[offset..offset + 4] {
            b"fmt " => {
                let field = |at: usize| u16::from_le_bytes([body[at], body[at + 1]]);
                let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                format = Some((field(0), field(2), rate, field(14)));
            }
            b"data" => samples = length,
            _ => {}
        }
        offset += 8 + length + (length & 1);
    }
    let Some((encoding, channels, rate, bits)) = format else {
        return Ok(false);
    };
    if encoding != 1 || channels != 1 || bits != 16 || !(8_000..=48_000).contains(&rate) {
        return Ok(false);
    }
    ensure!(
        samples / 2 <= rate as usize * MAX_AUDIO_SECONDS as usize,
        "Audio exceeds 300 seconds; it was not truncated"
    );
    Ok(true)
}

#[cfg(not(target_os = "linux"))]
fn normalize(_audio: Audio, _stop: &AtomicBool, _deadline: Instant) -> Result<Vec<u8>> {
    Err(anyhow!(
        "Only 16-bit mono WAV can be transcribed on this system; other formats need Linux's ffmpeg"
    ))
}

fn validate_wav(bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() >= 12
            && &bytes[8..12] == b"WAVE"
            && u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize + 8 == bytes.len(),
        "Audio WAV container is malformed"
    );
    let mut offset = 12;
    let mut format = false;
    let mut data = false;
    while offset < bytes.len() {
        ensure!(bytes.len() - offset >= 8, "Audio WAV chunk is malformed");
        let length = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let end = offset
            .checked_add(8)
            .and_then(|start| start.checked_add(length))
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| anyhow!("Audio WAV chunk exceeds its container"))?;
        match &bytes[offset..offset + 4] {
            b"fmt " => {
                ensure!(!format && length >= 16, "Audio WAV format is malformed");
                format = true;
            }
            b"data" => {
                ensure!(!data && length > 0, "Audio WAV data is malformed");
                data = true;
            }
            _ => {}
        }
        offset = end + (length & 1);
        ensure!(offset <= bytes.len(), "Audio WAV padding is malformed");
    }
    ensure!(format && data, "Audio WAV is missing format or samples");
    Ok(())
}

fn validate_ogg(bytes: &[u8]) -> Result<()> {
    let mut offset = 0;
    let mut serial = None;
    let mut sequence = 0u32;
    let mut ended = false;
    let mut unfinished_packet = false;
    while offset < bytes.len() {
        ensure!(
            !ended
                && bytes.len() - offset >= 27
                && &bytes[offset..offset + 4] == b"OggS"
                && bytes[offset + 4] == 0,
            "Audio Ogg page is malformed"
        );
        let segments = bytes[offset + 26] as usize;
        let payload = offset + 27 + segments;
        ensure!(
            payload <= bytes.len(),
            "Audio Ogg segment table is truncated"
        );
        let size: usize = bytes[offset + 27..payload]
            .iter()
            .map(|n| *n as usize)
            .sum();
        let end = payload + size;
        ensure!(end <= bytes.len(), "Audio Ogg page is truncated");
        if segments > 0 {
            unfinished_packet = bytes[payload - 1] == 255;
        }
        let page_serial = u32::from_le_bytes(bytes[offset + 14..offset + 18].try_into().unwrap());
        let page_sequence = u32::from_le_bytes(bytes[offset + 18..offset + 22].try_into().unwrap());
        let flags = bytes[offset + 5];
        ensure!(flags & !7 == 0, "Audio Ogg page flags are invalid");
        if offset == 0 {
            ensure!(
                flags == 2
                    && segments == 1
                    && size >= 19
                    && &bytes[payload..payload + 8] == b"OpusHead",
                "Audio Ogg must contain one Opus stream"
            );
            serial = Some(page_serial);
        } else {
            ensure!(
                flags & 2 == 0 && serial == Some(page_serial),
                "Audio Ogg must contain one Opus stream"
            );
        }
        ensure!(
            page_sequence == sequence,
            "Audio Ogg pages are missing or out of order"
        );
        sequence = sequence
            .checked_add(1)
            .ok_or_else(|| anyhow!("Audio Ogg page count exceeds limit"))?;
        ended = flags & 4 != 0;
        offset = end;
    }
    // Recorders can omit EOS even when all pages and packets are complete.
    // Keep framing checks here; the bounded decoder validates the codec/CRC.
    ensure!(
        sequence > 1 && !unfinished_packet,
        "Audio Ogg stream has no payload or ends inside a packet"
    );
    Ok(())
}

fn validate_mp3(bytes: &[u8]) -> Result<()> {
    let mut offset = 0;
    if bytes.starts_with(b"ID3") {
        ensure!(
            bytes.len() >= 10
                && (2..=4).contains(&bytes[3])
                && bytes[6..10].iter().all(|b| *b < 128),
            "Audio MP3 tag is malformed"
        );
        let length = bytes[6..10]
            .iter()
            .fold(0usize, |size, byte| (size << 7) | *byte as usize);
        offset = 10 + length;
        if bytes[3] == 4 && bytes[5] & 0x10 != 0 {
            offset += 10;
        }
    }
    let frame = bytes
        .get(offset..offset.saturating_add(4))
        .ok_or_else(|| anyhow!("Audio format is unsupported or truncated"))?;
    ensure!(
        frame[0] == 0xff
            && frame[1] & 0xe0 == 0xe0
            && frame[1] & 0x18 != 0x08
            && frame[1] & 0x06 == 0x02
            && frame[2] & 0xf0 != 0xf0
            && frame[2] & 0x0c != 0x0c,
        "Audio format must be Ogg/Opus, WAV, MP3, or M4A"
    );
    Ok(())
}

fn validate_m4a(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() >= 16, "Audio M4A header is truncated");
    let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    ensure!(
        (16..=4096).contains(&size) && size <= bytes.len() && size.is_multiple_of(4),
        "Audio M4A brand box is malformed"
    );
    ensure!(
        bytes[8..size]
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .any(|(index, brand)| index != 1
                && matches!(
                    brand,
                    b"M4A " | b"M4B " | b"isom" | b"iso2" | b"mp41" | b"mp42" | b"qt  "
                )),
        "Audio M4A brand is unsupported"
    );
    let mut offset = size;
    let mut movie = false;
    let mut data = false;
    while offset < bytes.len() {
        ensure!(bytes.len() - offset >= 8, "Audio M4A box is truncated");
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let (length, header) = if length == 1 {
            ensure!(bytes.len() - offset >= 16, "Audio M4A box is truncated");
            (
                u64::from_be_bytes(bytes[offset + 8..offset + 16].try_into().unwrap()),
                16,
            )
        } else if length == 0 {
            ((bytes.len() - offset) as u64, 8)
        } else {
            (length as u64, 8)
        };
        ensure!(
            length >= header && length <= (bytes.len() - offset) as u64,
            "Audio M4A box is malformed"
        );
        movie |= &bytes[offset + 4..offset + 8] == b"moov";
        data |= &bytes[offset + 4..offset + 8] == b"mdat" && length > header;
        offset += length as usize;
    }
    ensure!(movie && data, "Audio M4A is missing metadata or samples");
    Ok(())
}

/// Anonymous, seekable memory lets ffmpeg read non-faststart M4A without a disk
/// recording or enabling the file/cache/network protocols. Requires ffmpeg's fd protocol.
#[cfg(target_os = "linux")]
fn memory_input(bytes: &[u8]) -> Result<std::fs::File> {
    use std::{
        io::{Seek, SeekFrom, Write},
        os::fd::FromRawFd,
    };
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
    }
    let fd = unsafe { memfd_create(c"muxscope-audio".as_ptr(), 1) }; // MFD_CLOEXEC
    ensure!(fd >= 0, "Could not allocate anonymous audio input");
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.write_all(bytes)
        .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
        .map_err(|_| anyhow!("Could not prepare anonymous audio input"))?;
    Ok(file)
}

#[cfg(target_os = "linux")]
struct OwnedChild(std::process::Child);
#[cfg(target_os = "linux")]
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(target_os = "linux")]
fn normalize(audio: Audio, stop: &AtomicBool, deadline: Instant) -> Result<Vec<u8>> {
    use anyhow::bail;
    use std::{
        io::{ErrorKind, Read},
        os::{fd::AsRawFd, unix::process::CommandExt},
        process::{Command, Stdio},
        thread,
    };
    // Linux O_NONBLOCK, matching the other bounded subprocess readers.
    const NONBLOCK: i32 = 0x800;
    const STOP_INTERVAL: Duration = Duration::from_millis(10);
    crate::check_running(stop, deadline)?;
    let demuxer = match audio.format {
        AudioFormat::Ogg => "ogg",
        AudioFormat::Wav => "wav",
        AudioFormat::Mp3 => "mp3",
        AudioFormat::M4a => "mov",
    };
    let input = memory_input(&audio.bytes)?;
    let m4a = matches!(audio.format, AudioFormat::M4a);
    drop(audio);
    crate::check_running(stop, deadline)?;
    let mut command = Command::new("ffmpeg");
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-xerror",
        "-max_alloc",
        "33554432",
        "-cpucount",
        "1",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-filter_complex_threads",
        "1",
        "-err_detect",
        "explode",
        "-protocol_whitelist",
        "fd",
        "-format_whitelist",
        demuxer,
        "-probesize",
        "1048576",
        "-analyzeduration",
        "5000000",
        "-f",
        demuxer,
    ]);
    if m4a {
        command.args(["-enable_drefs", "0", "-use_absolute_path", "0"]);
    }
    command
        .args([
            "-fd",
            "0",
            "-i",
            "fd:",
            "-map",
            "0:a:0",
            "-vn",
            "-sn",
            "-dn",
            "-map_metadata",
            "-1",
            "-ac",
            "1",
            "-ar",
            "24000",
            "-c:a",
            "pcm_s16le",
            "-threads",
            "1",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env_remove("FFREPORT");
    let parent = std::process::id() as i32;
    unsafe {
        command.pre_exec(move || {
            #[repr(C)]
            struct Limit {
                current: u64,
                maximum: u64,
            }
            unsafe extern "C" {
                fn setrlimit(resource: i32, limit: *const Limit) -> i32;
                fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
                fn getppid() -> i32;
            }
            // Bound CPU, virtual address space and core dumps even for malformed
            // codecs; the parent independently enforces wall time and output size.
            for (resource, value) in [(0, 30), (4, 0), (9, 2 * 1024 * 1024 * 1024)] {
                let limit = Limit {
                    current: value,
                    maximum: value,
                };
                if setrlimit(resource, &limit) != 0 {
                    return Err(std::io::Error::other("Could not bound audio decoder"));
                }
            }
            if prctl(1, 9, 0, 0, 0) != 0 || getppid() != parent {
                return Err(std::io::Error::other("Audio owner exited"));
            }
            Ok(())
        });
    }
    let mut child = OwnedChild(
        command
            .spawn()
            .map_err(|_| anyhow!("Could not start bounded ffmpeg audio decoder"))?,
    );
    let mut stdout = child
        .0
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Audio decoder output unavailable"))?;
    unsafe extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let fd = stdout.as_raw_fd();
    let flags = unsafe { fcntl(fd, 3) };
    ensure!(
        flags >= 0 && unsafe { fcntl(fd, 4, flags | NONBLOCK) } >= 0,
        "Could not bound audio decoder output"
    );
    let mut wav = vec![0; 44];
    let mut buffer = [0u8; 32 * 1024];
    let mut status = None;
    let mut eof = false;
    loop {
        crate::check_running(stop, deadline)?;
        let mut made_progress = false;
        match stdout.read(&mut buffer) {
            Ok(0) => eof = true,
            Ok(count) => {
                append_pcm(&mut wav, &buffer[..count])?;
                made_progress = true;
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(_) => bail!("Could not read decoded audio"),
        }
        if status.is_none() {
            status = child
                .0
                .try_wait()
                .map_err(|_| anyhow!("Audio decoder failed"))?;
        }
        if let Some(status) = status {
            ensure!(
                status.success(),
                "Audio is malformed or cannot be decoded within limits"
            );
            if eof {
                break;
            }
        }
        if !made_progress {
            thread::sleep(STOP_INTERVAL);
        }
    }
    finish_wav(&mut wav)?;
    Ok(wav)
}

#[cfg(any(target_os = "linux", test))]
fn append_pcm(wav: &mut Vec<u8>, samples: &[u8]) -> Result<()> {
    ensure!(
        wav.len() + samples.len() <= MAX_PCM_BYTES + 44,
        "Audio exceeds 300 seconds; it was not truncated"
    );
    wav.extend_from_slice(samples);
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn finish_wav(wav: &mut [u8]) -> Result<()> {
    ensure!(
        wav.len() > 44 && (wav.len() - 44).is_multiple_of(2),
        "Audio decoder returned no complete samples"
    );
    let size = (wav.len() - 44) as u32;
    wav[..4].copy_from_slice(b"RIFF");
    wav[4..8].copy_from_slice(&(size + 36).to_le_bytes());
    wav[8..16].copy_from_slice(b"WAVEfmt ");
    wav[16..20].copy_from_slice(&16u32.to_le_bytes());
    wav[20..22].copy_from_slice(&1u16.to_le_bytes());
    wav[22..24].copy_from_slice(&1u16.to_le_bytes());
    wav[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav[28..32].copy_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav[32..34].copy_from_slice(&2u16.to_le_bytes());
    wav[34..36].copy_from_slice(&16u16.to_le_bytes());
    wav[36..40].copy_from_slice(b"data");
    wav[40..44].copy_from_slice(&size.to_le_bytes());
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use base64::Engine;

    pub(crate) fn fixture_wav() -> Vec<u8> {
        let mut wav = vec![0; 44 + SAMPLE_RATE as usize * 2];
        finish_wav(&mut wav).unwrap();
        wav
    }

    #[test]
    fn format_and_pcm_limits_reject_truncation_instead_of_trimming() {
        let mut wav = fixture_wav();
        assert!(Audio::from_bytes(wav.clone()).is_ok());
        wav.pop();
        assert!(Audio::from_bytes(wav).is_err());
        assert!(Audio::from_bytes(b"https://private.example/audio".to_vec()).is_err());
        assert!(Audio::from_bytes(b"#EXTM3U\nfile:///private".to_vec()).is_err());
        assert!(Audio::from_bytes(vec![0; MAX_AUDIO_BYTES + 1]).is_err());
        let mut maximum = vec![0; MAX_PCM_BYTES + 42];
        append_pcm(&mut maximum, &[0, 0]).unwrap();
        assert!(append_pcm(&mut maximum, &[0, 0]).is_err());
        finish_wav(&mut maximum).unwrap();
        assert!(Audio::from_bytes(maximum).is_ok());
    }

    #[test]
    fn recorded_wav_passes_through_and_other_wav_does_not() {
        let wav = fixture_wav();
        let stop = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            Audio::from_bytes(wav.clone())
                .unwrap()
                .into_wav(&stop, deadline)
                .unwrap(),
            wav
        );
        let mut stereo = wav.clone();
        stereo[22] = 2;
        assert!(!canonical_wav(&stereo).unwrap());
        let mut float = wav.clone();
        float[20] = 3;
        assert!(!canonical_wav(&float).unwrap());
        // 301 seconds at 8 kHz is within the byte limit but not the length limit.
        let mut long = vec![0; 44 + 8_000 * 2 * 301];
        finish_wav(&mut long).unwrap();
        long[24..28].copy_from_slice(&8_000u32.to_le_bytes());
        assert!(canonical_wav(&long).is_err());
    }

    fn opus_without_eos() -> Vec<u8> {
        // Owned 100 ms silent Opus recording, with EOS cleared and its CRC recomputed.
        base64::engine::general_purpose::STANDARD.decode(
            "T2dnUwACAAAAAAAAAACyG8RuAAAAAKbvbXsBE09wdXNIZWFkAQE4AYC7AAAAAABPZ2dTAAAAAAAAAAAAALIbxG4BAAAAlAN8hQE8T3B1c1RhZ3MMAAAATGF2ZjYzLjEuMTAxAQAAABwAAABlbmNvZGVyPUxhdmM2My4xLjEwMSBsaWJvcHVzT2dnUwAA+BMAAAAAAACyG8RuAgAAAHbgxX4GAwMDAwMD+P/++P/++P/++P/++P/++P/+"
        ).unwrap()
    }

    #[test]
    fn complete_opus_without_eos_preserves_truncation_checks() {
        let recording = opus_without_eos();
        Audio::from_bytes(recording.clone()).unwrap();
        let mut truncated = recording.clone();
        truncated.pop();
        assert!(Audio::from_bytes(truncated).is_err());
        let mut unfinished = recording;
        // Last page starts at 135; change its final packet to a complete
        // 255-byte segment without the next segment that terminates the packet.
        unfinished[167] = 255;
        unfinished.extend_from_slice(&[0; 252]);
        assert!(Audio::from_bytes(unfinished.clone()).is_err());
        unfinished[140] |= 4;
        assert!(Audio::from_bytes(unfinished).is_err());
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires local ffmpeg with fd protocol; synthetic audio only, no network"]
    fn ffmpeg_decodes_complete_opus_without_eos() {
        let decoded = normalize(
            Audio::from_bytes(opus_without_eos()).unwrap(),
            &AtomicBool::new(false),
            Instant::now() + NORMALIZE_TIMEOUT,
        )
        .unwrap();
        // Without EOS trim metadata, six 20 ms packets minus the 6.5 ms
        // Opus preskip decode to 2,724 mono samples at 24 kHz.
        assert_eq!(decoded.len(), 44 + 2724 * 2);
        assert!(decoded[44..].iter().all(|sample| *sample == 0));
    }

    #[test]
    fn encoded_containers_reject_incomplete_pages_tags_and_boxes() {
        // Container framing is checked here; codec/CRC validation belongs to
        // the bounded decoder rather than a second Opus implementation.
        fn page(sequence: u32, flags: u8, payload: &[u8]) -> Vec<u8> {
            let mut page = vec![0; 28];
            page[..4].copy_from_slice(b"OggS");
            page[5] = flags;
            page[14..18].copy_from_slice(&1u32.to_le_bytes());
            page[18..22].copy_from_slice(&sequence.to_le_bytes());
            page[26] = 1;
            page[27] = payload.len() as u8;
            page.extend_from_slice(payload);
            page
        }
        let mut head = vec![0; 19];
        head[..8].copy_from_slice(b"OpusHead");
        let first = page(0, 2, &head);
        let mut complete = first.clone();
        complete.extend_from_slice(&page(1, 4, &[0]));
        assert!(validate_ogg(&complete).is_ok());
        assert!(validate_ogg(&first).is_err());
        let mut missing_page = first.clone();
        missing_page.extend_from_slice(&page(2, 4, &[0]));
        assert!(validate_ogg(&missing_page).is_err());
        let mut chained = complete.clone();
        chained.extend_from_slice(&complete);
        assert!(validate_ogg(&chained).is_err());
        complete.pop();
        assert!(validate_ogg(&complete).is_err());

        assert!(Audio::from_bytes(b"ID3\x04\x00\x00\x7f\x7f\x7f\x7f".to_vec()).is_err());
        let mut m4a =
            b"\x00\x00\x00\x10ftypM4A \x00\x00\x00\x00\x00\x00\x00\x08moov\x00\x00\x00\x09mdat\x00"
                .to_vec();
        assert!(validate_m4a(&m4a).is_ok());
        m4a.pop();
        assert!(Audio::from_bytes(m4a).is_err());
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires local ffmpeg with fd protocol; synthetic audio only, no network"]
    fn ffmpeg_normalizes_stereo_wav() {
        let mut stereo = fixture_wav();
        stereo[22] = 2;
        stereo[32] = 4;
        let decoded = normalize(
            Audio::from_bytes(stereo).unwrap(),
            &AtomicBool::new(false),
            Instant::now() + NORMALIZE_TIMEOUT,
        )
        .unwrap();
        assert!(canonical_wav(&decoded).unwrap());
    }
}
