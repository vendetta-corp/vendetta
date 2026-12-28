//! Validated audio in, canonical 16-bit mono WAV out. Recorded WAV passes
//! through unchanged; other containers are decoded by a bounded ffmpeg.
use anyhow::{Result, anyhow, ensure};
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

pub const MAX_AUDIO_BYTES: usize = 32 * 1024 * 1024;
/// The most of one recording any caller may have transcribed; longer audio
/// is cut there, never refused.
pub const MAX_AUDIO_SECONDS: u32 = 1800;
/// What ffmpeg decodes other formats to.
const SAMPLE_RATE: u32 = 24_000;
const NORMALIZE_TIMEOUT: Duration = Duration::from_secs(60);

/// Deliberately neither Debug nor serializable: audio must not enter state or logs.
pub struct Audio {
    bytes: Vec<u8>,
    format: AudioFormat,
}

#[derive(Clone, Copy)]
enum AudioFormat {
    Ogg,
    WebM,
    Wav,
    Mp3,
    M4a,
}

/// 16-bit mono little-endian samples: the start of a recording, at most as
/// long as was asked for.
pub(crate) struct Pcm {
    pub(crate) samples: Vec<u8>,
    pub(crate) rate: u32,
    /// The recording went on past what was kept.
    pub(crate) cut: bool,
}

impl Pcm {
    /// Seconds kept, to the nearest second.
    pub(crate) fn seconds(&self) -> u32 {
        let samples = self.samples.len() as u64 / 2;
        let rate = u64::from(self.rate);
        ((samples + rate / 2) / rate) as u32
    }

    /// A canonical WAV file of the samples in `range` (byte offsets).
    pub(crate) fn wav(&self, range: std::ops::Range<usize>) -> Vec<u8> {
        wav_file(self.rate, &self.samples[range])
    }
}

impl Audio {
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_AUDIO_BYTES,
            "Audio is empty or exceeds 32 MiB"
        );
        let format = if bytes.starts_with(b"OggS") {
            validate_ogg(&bytes)?;
            AudioFormat::Ogg
        } else if bytes.starts_with(&EBML) {
            validate_webm(&bytes)?;
            AudioFormat::WebM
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

    /// The first `max_seconds` as PCM: already-canonical WAV as is, anything
    /// else decoded to 24 kHz. Longer audio is cut, and says so.
    pub(crate) fn into_pcm(
        self,
        max_seconds: u32,
        stop: &AtomicBool,
        deadline: Instant,
    ) -> Result<Pcm> {
        if let Some(pcm) = self.canonical_pcm(max_seconds).map_err(unreadable)? {
            return Ok(pcm);
        }
        let deadline = deadline.min(Instant::now() + NORMALIZE_TIMEOUT);
        let (samples, _, cut) =
            decode(&self.bytes, self.format, max_seconds, true, stop, deadline)?;
        Ok(Pcm {
            samples,
            rate: SAMPLE_RATE,
            cut,
        })
    }

    /// How long the recording is, in seconds, decoded within bounds and kept
    /// nowhere. Audio longer than [`MAX_AUDIO_SECONDS`] measures just past it.
    pub fn seconds(&self, stop: &AtomicBool, deadline: Instant) -> Result<f64> {
        if matches!(self.format, AudioFormat::Wav)
            && let Some((rate, data)) = canonical_wav(&self.bytes)?
        {
            return Ok(data.len() as f64 / 2.0 / f64::from(rate));
        }
        let deadline = deadline.min(Instant::now() + NORMALIZE_TIMEOUT);
        let (_, decoded, _) = decode(
            &self.bytes,
            self.format,
            MAX_AUDIO_SECONDS + 1,
            false,
            stop,
            deadline,
        )?;
        Ok(decoded as f64 / 2.0 / f64::from(SAMPLE_RATE))
    }

    fn canonical_pcm(&self, max_seconds: u32) -> Result<Option<Pcm>> {
        if !matches!(self.format, AudioFormat::Wav) {
            return Ok(None);
        }
        let Some((rate, data)) = canonical_wav(&self.bytes)? else {
            return Ok(None);
        };
        let limit = rate as usize * max_seconds as usize * 2;
        let kept = data.len().min(limit) & !1;
        ensure!(kept > 0, "Audio WAV holds no complete samples");
        Ok(Some(Pcm {
            samples: self.bytes[data.start..data.start + kept].to_vec(),
            rate,
            cut: data.len() > limit,
        }))
    }
}

/// The EBML magic that starts a WebM file.
const EBML: [u8; 4] = [0x1a, 0x45, 0xdf, 0xa3];

/// A valid WAV's rate and sample bytes, when it is 16-bit mono PCM.
fn canonical_wav(bytes: &[u8]) -> Result<Option<(u32, std::ops::Range<usize>)>> {
    let mut offset = 12;
    let mut format = None;
    let mut data = 0..0;
    while offset + 8 <= bytes.len() {
        let length = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let body = &bytes[offset + 8..offset + 8 + length];
        match &bytes[offset..offset + 4] {
            b"fmt " => {
                let field = |at: usize| u16::from_le_bytes([body[at], body[at + 1]]);
                let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                format = Some((field(0), field(2), rate, field(14)));
            }
            b"data" => data = offset + 8..offset + 8 + length,
            _ => {}
        }
        offset += 8 + length + (length & 1);
    }
    let Some((encoding, channels, rate, bits)) = format else {
        return Ok(None);
    };
    if encoding != 1 || channels != 1 || bits != 16 || !(8_000..=48_000).contains(&rate) {
        return Ok(None);
    }
    Ok(Some((rate, data)))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn decode(
    _bytes: &[u8],
    _format: AudioFormat,
    _max_seconds: u32,
    _keep: bool,
    _stop: &AtomicBool,
    _deadline: Instant,
) -> Result<Decoded> {
    Err(anyhow!(
        "Only 16-bit mono WAV can be transcribed on this system; other formats need ffmpeg on Linux or macOS"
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

/// An EBML variable-length integer at `offset`: its value and length. With
/// `marker`, the length bits stay (element IDs); without, they are cleared (sizes).
fn ebml_vint(bytes: &[u8], offset: usize, marker: bool) -> Option<(u64, usize)> {
    let first = *bytes.get(offset)?;
    let length = first.leading_zeros() as usize + 1;
    if length > 8 {
        return None;
    }
    let mut value = if marker {
        u64::from(first)
    } else {
        u64::from(first) & (0xff >> length)
    };
    for byte in bytes.get(offset + 1..offset + length)? {
        value = (value << 8) | u64::from(*byte);
    }
    Some((value, length))
}

/// The EBML header must name the `webm` document type; the bounded decoder
/// checks the rest. Recorders stream WebM with unknown sizes, so nothing past
/// the header is framed here.
fn validate_webm(bytes: &[u8]) -> Result<()> {
    let malformed = || anyhow!("Audio WebM header is malformed");
    let (size, length) = ebml_vint(bytes, 4, false).ok_or_else(malformed)?;
    let start = 4 + length;
    let end = start
        .checked_add(usize::try_from(size).map_err(|_| malformed())?)
        .filter(|end| *end <= bytes.len().min(4096))
        .ok_or_else(malformed)?;
    let mut offset = start;
    let mut doc_type = None;
    while offset < end {
        let (id, id_length) = ebml_vint(bytes, offset, true).ok_or_else(malformed)?;
        let (size, size_length) =
            ebml_vint(bytes, offset + id_length, false).ok_or_else(malformed)?;
        let body = offset + id_length + size_length;
        let next = body
            .checked_add(usize::try_from(size).map_err(|_| malformed())?)
            .filter(|next| *next <= end)
            .ok_or_else(malformed)?;
        if id == 0x4282 {
            doc_type = Some(&bytes[body..next]);
        }
        offset = next;
    }
    ensure!(
        doc_type == Some(b"webm".as_slice()),
        "Audio WebM document type is unsupported"
    );
    ensure!(end < bytes.len(), "Audio WebM has no samples");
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
    let fd = unsafe { memfd_create(c"vendetta-audio".as_ptr(), 1) }; // MFD_CLOEXEC
    ensure!(fd >= 0, "Could not allocate anonymous audio input");
    let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
    file.write_all(bytes)
        .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
        .map_err(|_| anyhow!("Could not prepare anonymous audio input"))?;
    Ok(file)
}

/// macOS has no memfd: a private file in the temporary folder, removed as soon
/// as it is open, so only the open descriptor ffmpeg reads names it.
#[cfg(target_os = "macos")]
fn memory_input(bytes: &[u8]) -> Result<std::fs::File> {
    use std::{
        io::{Seek, SeekFrom, Write},
        os::unix::fs::OpenOptionsExt,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut file = None;
    for _ in 0..8 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            ".vendetta-audio-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(opened) => {
                let removed = std::fs::remove_file(&path);
                ensure!(removed.is_ok(), "Could not prepare anonymous audio input");
                file = Some(opened);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => break,
        }
    }
    let mut file = file.ok_or_else(|| anyhow!("Could not allocate anonymous audio input"))?;
    file.write_all(bytes)
        .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
        .map_err(|_| anyhow!("Could not prepare anonymous audio input"))?;
    Ok(file)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn decode(
    bytes: &[u8],
    format: AudioFormat,
    max_seconds: u32,
    keep: bool,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<Decoded> {
    use std::{ops::ControlFlow, os::unix::process::CommandExt, process::Stdio};
    use vendetta_protocol_rt::child::{self, Failures, OwnedChild, Pace};
    const STOP_INTERVAL: Duration = Duration::from_millis(10);
    crate::check_running(stop, deadline)?;
    let demuxer = match format {
        AudioFormat::Ogg => "ogg",
        AudioFormat::WebM => "matroska",
        AudioFormat::Wav => "wav",
        AudioFormat::Mp3 => "mp3",
        AudioFormat::M4a => "mov",
    };
    let input = memory_input(bytes)?;
    let m4a = matches!(format, AudioFormat::M4a);
    crate::check_running(stop, deadline)?;
    let mut command = vendetta_instance::command("ffmpeg");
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
            // Each track costs tens of MiB, which nothing else bounds on macOS.
            "-max_streams",
            "8",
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
    unsafe {
        command.pre_exec(move || {
            #[repr(C)]
            struct Limit {
                current: u64,
                maximum: u64,
            }
            unsafe extern "C" {
                fn setrlimit(resource: i32, limit: *const Limit) -> i32;
            }
            // Bound CPU, core dumps and, on Linux, address space even for malformed
            // codecs; the parent independently enforces wall time and output size.
            // RLIMIT_CPU, RLIMIT_CORE and, on Linux, RLIMIT_AS.
            const LIMITS: &[(i32, u64)] = if cfg!(target_os = "macos") {
                // macOS refuses an address space below what is mapped already, and it
                // reserves hundreds of GiB in every process.
                &[(0, 60), (4, 0)]
            } else {
                &[(0, 60), (4, 0), (9, 2 * 1024 * 1024 * 1024)]
            };
            for &(resource, value) in LIMITS {
                let limit = Limit {
                    current: value,
                    maximum: value,
                };
                if setrlimit(resource, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let mut child = OwnedChild::spawn(&mut command).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            FfmpegUnusable(vendetta_protocol_rt::programs::Problem::Missing).into()
        }
        _ => anyhow!("Could not start bounded ffmpeg audio decoder"),
    })?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Audio decoder output unavailable"))?;
    child::nonblocking(&stdout, "Could not bound audio decoder output")?;
    let limit = SAMPLE_RATE as usize * max_seconds as usize * 2;
    let mut samples = Vec::new();
    let mut decoded = 0usize;
    let cut = child::pump(
        &mut child,
        Some(&mut stdout),
        Pace {
            chunk: 32 * 1024,
            idle: STOP_INTERVAL,
        },
        deadline,
        Failures {
            read: "Could not read decoded audio",
            wait: "Audio decoder failed",
            exit: MALFORMED,
        },
        || crate::check_running(stop, deadline),
        |chunk| {
            let room = limit - decoded;
            let kept = chunk.len().min(room);
            if keep {
                samples.extend_from_slice(&chunk[..kept]);
            }
            if chunk.len() > room {
                // What is kept is complete; the decoder ends with the child.
                decoded = limit;
                return Ok(ControlFlow::Break(()));
            }
            decoded += chunk.len();
            Ok(ControlFlow::Continue(()))
        },
    )
    .map_err(|error| {
        // One without the fd protocol refuses every input: say that, not that the audio is bad.
        match vendetta_protocol_rt::programs::problem("ffmpeg") {
            Some(problem) => FfmpegUnusable(problem).into(),
            None if error.to_string() == MALFORMED => unreadable(error),
            None => error,
        }
    })?;
    finish_pcm(samples, decoded, keep, cut.is_some()).map_err(unreadable)
}

const MALFORMED: &str = "Audio is malformed or cannot be decoded within limits";

/// The audio itself is at fault: another try reads it no better.
fn unreadable(error: anyhow::Error) -> anyhow::Error {
    crate::NotHeard::new(format!("{error:#}")).into()
}

/// ffmpeg is missing here, or too old to read audio from memory: what every format
/// but 16-bit mono WAV needs. Says which host, as `on` does with another name for it.
#[derive(Debug)]
pub struct FfmpegUnusable(pub vendetta_protocol_rt::programs::Problem);

impl FfmpegUnusable {
    /// What a person reads, naming the host as HOST.
    pub fn on(&self, host: &str) -> String {
        format!(
            "ffmpeg {} on {host}, so voice recordings cannot be read there. Install it there: {}",
            self.0.says(),
            vendetta_protocol_rt::programs::install_hint("ffmpeg")
        )
    }
}

impl std::fmt::Display for FfmpegUnusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.on(&vendetta_protocol_rt::programs::host_name()))
    }
}

impl std::error::Error for FfmpegUnusable {}

/// What a decode kept (nothing when measuring), how many sample bytes it
/// decoded, and whether it stopped short of the end.
type Decoded = (Vec<u8>, usize, bool);

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn finish_pcm(mut samples: Vec<u8>, decoded: usize, keep: bool, cut: bool) -> Result<Decoded> {
    let decoded = decoded & !1;
    ensure!(decoded > 0, "Audio decoder returned no complete samples");
    if keep {
        samples.truncate(decoded);
    }
    Ok((samples, decoded, cut))
}

/// A canonical 16-bit mono WAV file of `samples` at `rate`.
pub fn wav_file(rate: u32, samples: &[u8]) -> Vec<u8> {
    let size = samples.len() as u32;
    let mut wav = Vec::with_capacity(44 + samples.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(size + 36).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&size.to_le_bytes());
    wav.extend_from_slice(samples);
    wav
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use base64::Engine;

    pub(crate) fn fixture_wav() -> Vec<u8> {
        wav_file(SAMPLE_RATE, &vec![0; SAMPLE_RATE as usize * 2])
    }

    #[test]
    fn format_and_byte_limits_reject_malformed_audio() {
        let mut wav = fixture_wav();
        assert!(Audio::from_bytes(wav.clone()).is_ok());
        wav.pop();
        assert!(Audio::from_bytes(wav).is_err());
        assert!(Audio::from_bytes(b"https://private.example/audio".to_vec()).is_err());
        assert!(Audio::from_bytes(b"#EXTM3U\nfile:///private".to_vec()).is_err());
        assert!(Audio::from_bytes(vec![0; MAX_AUDIO_BYTES + 1]).is_err());
        let largest = wav_file(16_000, &vec![0; MAX_AUDIO_BYTES - 44]);
        assert!(Audio::from_bytes(largest).is_ok());
    }

    #[test]
    fn recorded_wav_passes_through_and_long_wav_is_cut_not_refused() {
        let wav = fixture_wav();
        let stop = AtomicBool::new(false);
        let deadline = Instant::now() + Duration::from_secs(1);
        let pcm = Audio::from_bytes(wav.clone())
            .unwrap()
            .into_pcm(MAX_AUDIO_SECONDS, &stop, deadline)
            .unwrap();
        assert_eq!(pcm.wav(0..pcm.samples.len()), wav);
        assert!(!pcm.cut && pcm.seconds() == 1);
        let mut stereo = wav.clone();
        stereo[22] = 2;
        assert!(canonical_wav(&stereo).unwrap().is_none());
        let mut float = wav.clone();
        float[20] = 3;
        assert!(canonical_wav(&float).unwrap().is_none());
        // Sixteen minutes at 16 kHz: cut at fifteen, measured whole.
        let long = Audio::from_bytes(wav_file(16_000, &vec![1; 16_000 * 2 * 960])).unwrap();
        assert_eq!(long.seconds(&stop, deadline).unwrap(), 960.0);
        let pcm = long.into_pcm(900, &stop, deadline).unwrap();
        assert!(pcm.cut && pcm.seconds() == 900 && pcm.rate == 16_000);
        assert_eq!(pcm.samples.len(), 16_000 * 2 * 900);
        // Exactly the limit is not a cut.
        let exact = Audio::from_bytes(wav_file(8_000, &vec![1; 8_000 * 2 * 900])).unwrap();
        assert!(!exact.into_pcm(900, &stop, deadline).unwrap().cut);
    }

    #[test]
    fn webm_needs_its_doc_type_and_samples() {
        // EBML header: version fields, then DocType "webm"; a Segment follows.
        let mut webm = vec![0x1a, 0x45, 0xdf, 0xa3, 0x8b];
        webm.extend_from_slice(&[0x42, 0x86, 0x81, 0x01]);
        webm.extend_from_slice(&[0x42, 0x82, 0x84]);
        webm.extend_from_slice(b"webm");
        let header = webm.clone();
        webm.extend_from_slice(&[0x18, 0x53, 0x80, 0x67, 0x01, 0xff]);
        assert!(Audio::from_bytes(webm.clone()).is_ok());
        assert!(Audio::from_bytes(header).is_err());
        let mut matroska = webm.clone();
        matroska[12..16].copy_from_slice(b"mkvx");
        assert!(Audio::from_bytes(matroska).is_err());
        let mut overlong = webm;
        overlong[4] = 0xff;
        assert!(Audio::from_bytes(overlong).is_err());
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

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn decoder_input_is_the_audio_from_its_start_and_named_by_no_file() {
        use std::io::Read;
        let mut input = memory_input(b"OggS audio").unwrap();
        let mut read = Vec::new();
        input.read_to_end(&mut read).unwrap();
        assert_eq!(read, b"OggS audio");
        // No name is left for it. Other tests of this process may be making theirs.
        let links = std::os::unix::fs::MetadataExt::nlink(&input.metadata().unwrap());
        assert_eq!(links, 0);
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[ignore = "requires local ffmpeg with fd protocol; synthetic audio only, no network"]
    fn ffmpeg_decodes_complete_opus_without_eos() {
        let decoded = Audio::from_bytes(opus_without_eos())
            .unwrap()
            .into_pcm(
                MAX_AUDIO_SECONDS,
                &AtomicBool::new(false),
                Instant::now() + NORMALIZE_TIMEOUT,
            )
            .unwrap();
        // Without EOS trim metadata, six 20 ms packets minus the 6.5 ms
        // Opus preskip decode to 2,724 mono samples at 24 kHz.
        assert_eq!(decoded.samples.len(), 2724 * 2);
        assert!(decoded.samples.iter().all(|sample| *sample == 0));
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
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[ignore = "requires local ffmpeg with fd protocol; synthetic audio only, no network"]
    fn ffmpeg_normalizes_stereo_wav() {
        let mut stereo = fixture_wav();
        stereo[22] = 2;
        stereo[32] = 4;
        let decoded = Audio::from_bytes(stereo)
            .unwrap()
            .into_pcm(
                MAX_AUDIO_SECONDS,
                &AtomicBool::new(false),
                Instant::now() + NORMALIZE_TIMEOUT,
            )
            .unwrap();
        assert_eq!(decoded.rate, SAMPLE_RATE);
        assert!(
            canonical_wav(&decoded.wav(0..decoded.samples.len()))
                .unwrap()
                .is_some()
        );
    }

    /// Every track costs the decoder memory, and macOS bounds none of it.
    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[ignore = "requires local ffmpeg with fd protocol; synthetic audio only, no network"]
    fn ffmpeg_refuses_audio_of_many_tracks() {
        let decoded = |tracks: usize| {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("tracks.m4a");
            let made = vendetta_instance::command("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
                .arg("sine=frequency=300:duration=1")
                .args(["-map", "0:a"].repeat(tracks))
                .args(["-c:a", "aac", "-y"])
                .arg(&path)
                .status()
                .unwrap();
            assert!(made.success());
            Audio::from_bytes(std::fs::read(&path).unwrap())
                .unwrap()
                .seconds(&AtomicBool::new(false), Instant::now() + NORMALIZE_TIMEOUT)
        };
        assert!((decoded(1).unwrap() - 1.0).abs() < 0.2);
        assert!(decoded(9).is_err());
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[ignore = "requires local ffmpeg with libopus; synthetic audio only, no network"]
    fn ffmpeg_cuts_twenty_minutes_of_webm_opus_at_fifteen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("note.webm");
        let made = vendetta_instance::command("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("sine=frequency=300:duration=1200")
            .args([
                "-c:a", "libopus", "-b:a", "24k", "-live", "1", "-f", "webm", "-y",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success());
        let audio = Audio::from_bytes(std::fs::read(&path).unwrap()).unwrap();
        let stop = AtomicBool::new(false);
        let deadline = Instant::now() + NORMALIZE_TIMEOUT;
        assert!((audio.seconds(&stop, deadline).unwrap() - 1200.0).abs() < 0.1);
        let pcm = audio.into_pcm(900, &stop, deadline).unwrap();
        assert!(pcm.cut);
        assert_eq!((pcm.seconds(), pcm.rate), (900, SAMPLE_RATE));
        assert!(pcm.samples.iter().any(|byte| *byte != 0));
    }
}
