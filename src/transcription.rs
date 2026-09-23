use anyhow::{Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::{
    collections::hash_map::RandomState,
    fs::{File, OpenOptions},
    hash::BuildHasher,
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{fs::OpenOptionsExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(crate) const MAX_AUDIO_BYTES: usize = 20 * 1024 * 1024;
pub(crate) const MAX_AUDIO_SECONDS: u32 = 300;
const SAMPLE_RATE: u32 = 24_000;
const MAX_PCM_BYTES: usize = MAX_AUDIO_SECONDS as usize * SAMPLE_RATE as usize * 2;
const MAX_AUTH_BYTES: u64 = 1024 * 1024;
const MAX_TEXT_BYTES: usize = 65_536;
const MAX_RESPONSE_BYTES: u64 = 512 * 1024;
const NORMALIZE_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_INTERVAL: Duration = Duration::from_millis(10);
const ENDPOINT: &str = "https://chatgpt.com/backend-api/transcribe";
// Linux flags, matching the existing messaging safe-file and subprocess handling.
const NONBLOCK: i32 = 0x800;
const NOFOLLOW: i32 = 0x20000;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    #[default]
    OpenAI,
}

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub provider: Provider,
    pub auth_file: Option<PathBuf>,
    pub language: Option<String>,
    pub timeout_seconds: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            provider: Provider::OpenAI,
            auth_file: None,
            language: None,
            timeout_seconds: 60,
        }
    }
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    ensure!(
        (1..=120).contains(&settings.timeout_seconds),
        "messaging.transcription.timeout_seconds must be between 1 and 120"
    );
    if let Some(path) = &settings.auth_file {
        ensure!(
            path.is_absolute(),
            "messaging.transcription.auth_file must be absolute"
        );
    }
    if let Some(language) = &settings.language {
        ensure!((2..=35).contains(&language.len())
            && language.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric())),
            "messaging.transcription.language must be a language code");
    }
    Ok(())
}

/// Deliberately neither Debug nor serializable: audio must not enter state or logs.
pub(crate) struct Audio {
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
    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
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
}

pub(crate) trait Transcriber: Send {
    fn transcribe(&mut self, audio: Audio, stop: &AtomicBool) -> Result<String>;
}

pub(crate) fn create(settings: &Settings) -> Result<Box<dyn Transcriber>> {
    validate(settings)?;
    match settings.provider {
        Provider::OpenAI => Ok(Box::new(OpenAi::new(settings))),
    }
}

// Credentials are loaded for each upload, never refreshed or written by Muxscope.
struct OpenAi {
    settings: Settings,
    agent: ureq::Agent,
    #[cfg(test)]
    endpoint: Option<String>,
}

impl OpenAi {
    fn new(settings: &Settings) -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(16 * 1024)
            // Disable pooled connections so ureq cannot replay an uncertain POST.
            .max_idle_connections(0)
            .timeout_global(Some(Duration::from_secs(settings.timeout_seconds)))
            .build();
        Self {
            settings: settings.clone(),
            agent: ureq::Agent::new_with_config(config),
            #[cfg(test)]
            endpoint: None,
        }
    }

    fn upload(&self, wav: &[u8], stop: &AtomicBool, deadline: Instant) -> Result<String> {
        check_running(stop, deadline)?;
        let auth = read_auth(&auth_path(self.settings.auth_file.as_deref())?)?;
        check_running(stop, deadline)?;
        let boundary = format!(
            "muxscope-{:016x}{:016x}",
            RandomState::new().hash_one(wav.len()),
            RandomState::new().hash_one(wav.len())
        );
        let prefix = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dictation.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        );
        let mut suffix = format!("\r\n--{boundary}");
        if let Some(language) = &self.settings.language {
            suffix.push_str(&format!("\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\n{language}\r\n--{boundary}"));
        }
        suffix.push_str("--\r\n");
        let endpoint = ENDPOINT;
        #[cfg(test)]
        let endpoint = self.endpoint.as_deref().unwrap_or(endpoint);
        let request = self
            .agent
            .post(endpoint)
            .config()
            .timeout_global(Some(deadline.saturating_duration_since(Instant::now())));
        #[cfg(test)]
        let request = if self.endpoint.is_some() {
            request.https_only(false)
        } else {
            request
        };
        let mut authorization =
            ureq::http::HeaderValue::from_str(&format!("Bearer {}", auth.access_token))
                .map_err(|_| anyhow!("Codex ChatGPT access token is invalid"))?;
        authorization.set_sensitive(true);
        let mut request = request
            .build()
            .header("Authorization", authorization)
            .header("originator", "Codex Desktop")
            .header("User-Agent", "Codex Desktop/26.721 (Windows; x64)")
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header(
                "Content-Length",
                (prefix.len() + wav.len() + suffix.len()).to_string(),
            );
        if let Some(account) = &auth.account_id {
            let mut value = ureq::http::HeaderValue::from_str(account)
                .map_err(|_| anyhow!("Codex ChatGPT account identity is invalid"))?;
            value.set_sensitive(true);
            request = request.header("ChatGPT-Account-Id", value);
        }
        // Stream the already-owned WAV rather than building a second audio buffer.
        let mut body = CancellableReader {
            inner: prefix.as_bytes().chain(wav).chain(suffix.as_bytes()),
            stop,
            deadline,
        };
        let mut response = request
            .send(ureq::SendBody::from_reader(&mut body))
            // Never preserve HTTP error sources: they can contain headers/body fragments.
            .map_err(|_| anyhow!("Transcription transport failed; not retried"))?;
        check_running(stop, deadline)?;
        ensure!(
            response.status().is_success(),
            "Transcription service rejected the request (HTTP {})",
            response.status().as_u16()
        );
        let reader = response
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE_BYTES)
            .reader();
        let mut reader = CancellableReader {
            inner: reader,
            stop,
            deadline,
        };
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .map_err(|_| anyhow!("Transcription response could not be read within limits"))?;
        check_running(stop, deadline)?;
        parse_response(&bytes)
    }

    #[cfg(test)]
    fn for_test(settings: &Settings, address: std::net::SocketAddr) -> Result<Self> {
        ensure!(
            address.ip().is_loopback(),
            "Transcription test endpoint must be loopback"
        );
        validate(settings)?;
        let mut backend = Self::new(settings);
        backend.endpoint = Some(format!("http://{address}/backend-api/transcribe"));
        Ok(backend)
    }
}

impl Transcriber for OpenAi {
    fn transcribe(&mut self, audio: Audio, stop: &AtomicBool) -> Result<String> {
        let deadline = Instant::now() + Duration::from_secs(self.settings.timeout_seconds);
        let wav = normalize(
            audio,
            stop,
            deadline.min(Instant::now() + NORMALIZE_TIMEOUT),
        )?;
        self.upload(&wav, stop, deadline)
    }
}

struct CancellableReader<'a, R> {
    inner: R,
    stop: &'a AtomicBool,
    deadline: Instant,
}

impl<R: Read> Read for CancellableReader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) || Instant::now() >= self.deadline {
            return Err(std::io::Error::other("Transcription stopped"));
        }
        self.inner.read(bytes)
    }
}

#[derive(Deserialize)]
struct Response {
    text: String,
}

fn parse_response(bytes: &[u8]) -> Result<String> {
    let mut response: Response = serde_json::from_slice(bytes)
        .map_err(|_| anyhow!("Transcription service returned an invalid response"))?;
    ensure!(
        response.text.len() <= MAX_TEXT_BYTES && !response.text.trim().is_empty(),
        "Transcription service returned empty or oversized text"
    );
    let trimmed_end = response.text.trim_end().len();
    response.text.truncate(trimmed_end);
    let leading = response.text.len() - response.text.trim_start().len();
    response.text.drain(..leading);
    Ok(response.text)
}

#[derive(Deserialize)]
struct AuthFile {
    auth_mode: Option<String>,
    #[serde(rename = "authMode")]
    auth_mode_camel: Option<String>,
    tokens: Option<AuthTokens>,
}

// No Debug on any type containing subscription credentials or JWT claims.
#[derive(Deserialize)]
struct AuthTokens {
    access_token: String,
    account_id: Option<String>,
}

fn auth_path(configured: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = configured {
        return Ok(path.to_owned());
    }
    if let Some(home) = std::env::var_os("CODEX_HOME").filter(|home| !home.is_empty()) {
        return Ok(PathBuf::from(home).join("auth.json"));
    }
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or_else(|| anyhow!("Codex authentication location is unavailable"))?;
    Ok(PathBuf::from(home).join(".codex/auth.json"))
}

fn read_auth(path: &Path) -> Result<AuthTokens> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(NOFOLLOW | NONBLOCK)
        .open(path)
        .map_err(|_| anyhow!("Could not safely open Codex authentication"))?;
    let metadata = file
        .metadata()
        .map_err(|_| anyhow!("Could not inspect Codex authentication"))?;
    ensure!(
        metadata.is_file() && metadata.len() <= MAX_AUTH_BYTES,
        "Codex authentication must be a bounded regular file"
    );
    let mut bytes = Vec::new();
    file.take(MAX_AUTH_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow!("Could not read Codex authentication"))?;
    ensure!(
        bytes.len() as u64 <= MAX_AUTH_BYTES,
        "Codex authentication exceeds its size limit"
    );
    let parsed: AuthFile =
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("Codex authentication is invalid"))?;
    for mode in [parsed.auth_mode, parsed.auth_mode_camel]
        .into_iter()
        .flatten()
    {
        ensure!(
            matches!(mode.as_str(), "chatgpt" | "chatgpt_auth_tokens"),
            "Transcription requires Codex ChatGPT subscription authentication"
        );
    }
    let mut auth = parsed
        .tokens
        .ok_or_else(|| anyhow!("Codex ChatGPT access token is missing"))?;
    ensure!(
        !auth.access_token.is_empty()
            && auth.access_token.len() <= 16 * 1024
            && auth
                .access_token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b)),
        "Codex ChatGPT access token is invalid"
    );
    if auth
        .account_id
        .as_ref()
        .is_none_or(|account| account.trim().is_empty())
    {
        auth.account_id = account_from_jwt(&auth.access_token);
    }
    if let Some(account) = &auth.account_id {
        ensure!(
            !account.is_empty()
                && account.len() <= 256
                && account.bytes().all(|b| b.is_ascii_graphic()),
            "Codex ChatGPT account identity is invalid"
        );
    }
    Ok(auth)
}

#[derive(Deserialize)]
struct Claims {
    #[serde(rename = "https://api.openai.com/auth")]
    auth: Option<AccountClaim>,
}
#[derive(Deserialize)]
struct AccountClaim {
    chatgpt_account_id: Option<String>,
}

fn account_from_jwt(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: Claims = serde_json::from_slice(&bytes).ok()?;
    claims
        .auth?
        .chatgpt_account_id
        .filter(|id| !id.trim().is_empty())
}

fn check_running(stop: &AtomicBool, deadline: Instant) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "Transcription cancelled");
    ensure!(Instant::now() < deadline, "Transcription deadline exceeded");
    Ok(())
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
fn memory_input(bytes: &[u8]) -> Result<File> {
    unsafe extern "C" {
        fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
    }
    let fd = unsafe { memfd_create(c"muxscope-audio".as_ptr(), 1) }; // MFD_CLOEXEC
    ensure!(fd >= 0, "Could not allocate anonymous audio input");
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(bytes)
        .and_then(|()| file.seek(SeekFrom::Start(0)).map(|_| ()))
        .map_err(|_| anyhow!("Could not prepare anonymous audio input"))?;
    Ok(file)
}

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn normalize(audio: Audio, stop: &AtomicBool, deadline: Instant) -> Result<Vec<u8>> {
    check_running(stop, deadline)?;
    let demuxer = match audio.format {
        AudioFormat::Ogg => "ogg",
        AudioFormat::Wav => "wav",
        AudioFormat::Mp3 => "mp3",
        AudioFormat::M4a => "mov",
    };
    let input = memory_input(&audio.bytes)?;
    let m4a = matches!(audio.format, AudioFormat::M4a);
    drop(audio);
    check_running(stop, deadline)?;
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
        check_running(stop, deadline)?;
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

fn append_pcm(wav: &mut Vec<u8>, samples: &[u8]) -> Result<()> {
    ensure!(
        wav.len() + samples.len() <= MAX_PCM_BYTES + 44,
        "Audio exceeds 300 seconds; it was not truncated"
    );
    wav.extend_from_slice(samples);
    Ok(())
}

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
mod tests {
    use super::*;
    use std::{
        net::{TcpListener, TcpStream},
        os::unix::fs::symlink,
    };

    fn fixture_auth(file: &Path, token: &str, account: Option<&str>) {
        std::fs::write(
            file,
            serde_json::json!({"authMode":"chatgpt_auth_tokens",
            "tokens":{"access_token":token,"account_id":account}})
            .to_string(),
        )
        .unwrap();
    }

    fn fixture_wav() -> Vec<u8> {
        let mut wav = vec![0; 44 + SAMPLE_RATE as usize * 2];
        finish_wav(&mut wav).unwrap();
        wav
    }

    fn accept(listener: &TcpListener) -> TcpStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream
                        .set_write_timeout(Some(Duration::from_secs(3)))
                        .unwrap();
                    return stream;
                }
                Err(error)
                    if error.kind() == ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("Loopback request was not received: {error}"),
            }
        }
    }

    fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            headers.push(byte[0]);
            assert!(headers.len() < 32 * 1024);
        }
        let headers = String::from_utf8(headers).unwrap();
        let length: usize = headers
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().unwrap())
            })
            .unwrap();
        assert!(length < MAX_PCM_BYTES + 4096);
        let mut body = vec![0; length];
        stream.read_exact(&mut body).unwrap();
        (headers, body)
    }

    #[test]
    fn native_protocol_streams_audio_and_reloads_credentials() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("auth.json");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let mut stream = accept(&listener);
                requests.push(read_request(&mut stream));
                let body = br#"{"text":"  /cancel as literal dictation  "}"#;
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                stream.write_all(body).unwrap();
            }
            requests
        });
        let settings = Settings {
            auth_file: Some(path.clone()),
            language: Some("en".into()),
            ..Settings::default()
        };
        let backend = OpenAi::for_test(&settings, address).unwrap();
        let wav = fixture_wav();
        for (token, account) in [
            ("synthetic-first", "account-first"),
            ("synthetic-second", "account-second"),
        ] {
            fixture_auth(&path, token, Some(account));
            assert_eq!(
                backend
                    .upload(
                        &wav,
                        &AtomicBool::new(false),
                        Instant::now() + Duration::from_secs(3)
                    )
                    .unwrap(),
                "/cancel as literal dictation"
            );
        }
        let requests = server.join().unwrap();
        for ((headers, body), (token, account)) in requests.iter().zip([
            ("synthetic-first", "account-first"),
            ("synthetic-second", "account-second"),
        ]) {
            let lower = headers.to_ascii_lowercase();
            assert!(headers.starts_with("POST /backend-api/transcribe HTTP/1.1\r\n"));
            assert!(lower.contains(&format!("authorization: bearer {token}\r\n")));
            assert!(lower.contains(&format!("chatgpt-account-id: {account}\r\n")));
            assert!(lower.contains("originator: codex desktop\r\n"));
            assert!(lower.contains("user-agent: codex desktop/26.721 (windows; x64)\r\n"));
            let boundary = headers
                .lines()
                .find_map(|line| line.split_once("boundary=").map(|(_, b)| b))
                .unwrap();
            let expected_prefix = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dictation.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
            );
            let expected_suffix = format!(
                "\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nen\r\n--{boundary}--\r\n"
            );
            assert_eq!(&body[..expected_prefix.len()], expected_prefix.as_bytes());
            assert_eq!(
                &body[expected_prefix.len()..expected_prefix.len() + wav.len()],
                wav
            );
            assert_eq!(
                &body[expected_prefix.len() + wav.len()..],
                expected_suffix.as_bytes()
            );
        }
    }

    #[test]
    fn redirects_errors_and_large_responses_do_not_leak_or_retry() {
        for status in [302, 401, 429, 500, 200] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("auth.json");
            fixture_auth(&path, "synthetic-private-token", None);
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let redirect = TcpListener::bind("127.0.0.1:0").unwrap();
            redirect.set_nonblocking(true).unwrap();
            let address = listener.local_addr().unwrap();
            let location = redirect.local_addr().unwrap();
            let server = thread::spawn(move || {
                let mut stream = accept(&listener);
                read_request(&mut stream);
                // A valid oversized success body must fail because of the byte
                // limit, not merely because a short or malformed body fails JSON.
                let body = if status == 200 {
                    serde_json::json!({"text":"ok","padding":"x".repeat(MAX_RESPONSE_BYTES as usize)}).to_string()
                } else {
                    "private-provider-detail".into()
                };
                write!(stream, "HTTP/1.1 {status} Response\r\nLocation: http://{location}/secret\r\nRetry-After: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                let _ = stream.write_all(body.as_bytes());
                listener.set_nonblocking(true).unwrap();
                listener
            });
            let backend = OpenAi::for_test(
                &Settings {
                    auth_file: Some(path),
                    ..Settings::default()
                },
                address,
            )
            .unwrap();
            let error = backend
                .upload(
                    &fixture_wav(),
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(3),
                )
                .err()
                .unwrap();
            let rendered = format!("{error:#}");
            assert!(
                !rendered.contains("synthetic-private-token")
                    && !rendered.contains("private-provider-detail")
            );
            assert_eq!(redirect.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
            assert_eq!(
                server.join().unwrap().accept().unwrap_err().kind(),
                ErrorKind::WouldBlock
            );
        }
    }

    #[test]
    fn stalled_service_is_bounded_by_the_operation_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("auth.json");
        fixture_auth(&path, "synthetic-token", None);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let backend = OpenAi::for_test(
            &Settings {
                auth_file: Some(path),
                ..Settings::default()
            },
            listener.local_addr().unwrap(),
        )
        .unwrap();
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let server = thread::spawn(move || {
            let mut stream = accept(&listener);
            read_request(&mut stream);
            let _ = hold.recv_timeout(Duration::from_secs(2));
        });
        let start = Instant::now();
        let result = backend.upload(
            &fixture_wav(),
            &AtomicBool::new(false),
            start + Duration::from_millis(200),
        );
        let elapsed = start.elapsed();
        let _ = release.send(());
        server.join().unwrap();
        assert!(result.is_err());
        assert!(elapsed < Duration::from_secs(1));
    }

    #[test]
    fn auth_rejects_unsafe_files_modes_and_header_injection() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("auth.json");
        let link = directory.path().join("link.json");
        fixture_auth(&path, "synthetic-token", Some("account"));
        symlink(&path, &link).unwrap();
        assert!(read_auth(&link).is_err());
        assert!(read_auth(directory.path()).is_err());
        unsafe extern "C" {
            fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
        }
        let fifo = directory.path().join("fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(read_auth(&fifo).is_err());
        File::create(&path)
            .unwrap()
            .set_len(MAX_AUTH_BYTES + 1)
            .unwrap();
        assert!(read_auth(&path).is_err());
        for content in [
            r#"{"auth_mode":"apikey","tokens":{"access_token":"private-token"}}"#,
            r#"{"auth_mode":"chatgpt","authMode":"apikey","tokens":{"access_token":"private-token"}}"#,
            r#"{"tokens":{"access_token":"private-token\r\nInjected: yes"}}"#,
            r#"{"tokens":{"access_token":"private-token","account_id":"private-account\n"}}"#,
        ] {
            std::fs::write(&path, content).unwrap();
            let error = read_auth(&path).err().unwrap();
            assert!(!format!("{error:#}").contains("private-"));
        }
    }

    #[test]
    fn jwt_account_is_only_a_fallback_and_api_keys_are_not_accepted() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("auth.json");
        let payload = URL_SAFE_NO_PAD
            .encode(br#"{"https://api.openai.com/auth":{"chatgpt_account_id":"jwt-account"}}"#);
        let token = format!("header.{payload}.signature");
        fixture_auth(&path, &token, Some("explicit-account"));
        assert_eq!(
            read_auth(&path).unwrap().account_id.as_deref(),
            Some("explicit-account")
        );
        fixture_auth(&path, &token, Some(" "));
        assert_eq!(
            read_auth(&path).unwrap().account_id.as_deref(),
            Some("jwt-account")
        );
        std::fs::write(&path, r#"{"OPENAI_API_KEY":"private-key"}"#).unwrap();
        assert!(read_auth(&path).is_err());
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
    fn transcript_is_bounded_in_utf8_bytes_and_errors_hide_payloads() {
        let at_limit = "é".repeat(MAX_TEXT_BYTES / 2);
        assert_eq!(
            parse_response(serde_json::json!({"text":at_limit}).to_string().as_bytes()).unwrap(),
            at_limit
        );
        for value in [
            serde_json::json!({"text":format!("{at_limit}é")}),
            serde_json::json!({"text":" \n "}),
            serde_json::json!({"text":null,"error":"private-detail"}),
        ] {
            let error = parse_response(value.to_string().as_bytes()).unwrap_err();
            assert!(!format!("{error:#}").contains("private-detail"));
        }
        assert!(parse_response(b"private-non-json-response").is_err());
    }

    #[test]
    fn config_cannot_redirect_credentials_or_inject_multipart_fields() {
        assert!(toml::from_str::<Settings>("provider = 'elevenlabs'").is_err());
        assert!(toml::from_str::<Settings>("endpoint = 'http://127.0.0.1'").is_err());
        for timeout_seconds in [0, 121] {
            assert!(
                validate(&Settings {
                    timeout_seconds,
                    ..Settings::default()
                })
                .is_err()
            );
        }
        assert!(
            validate(&Settings {
                language: Some("en\r\n--boundary".into()),
                ..Settings::default()
            })
            .is_err()
        );
        assert!(OpenAi::for_test(&Settings::default(), "192.0.2.1:80".parse().unwrap()).is_err());
    }

    #[test]
    fn cancellation_prevents_audio_upload() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("auth.json");
        fixture_auth(&path, "synthetic-token", None);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let backend = OpenAi::for_test(
            &Settings {
                auth_file: Some(path),
                ..Settings::default()
            },
            listener.local_addr().unwrap(),
        )
        .unwrap();
        assert!(
            backend
                .upload(
                    &fixture_wav(),
                    &AtomicBool::new(true),
                    Instant::now() + Duration::from_secs(1)
                )
                .is_err()
        );
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }

    #[test]
    #[ignore = "requires local ffmpeg with fd protocol; synthetic audio only, no network"]
    fn ffmpeg_normalizes_synthetic_wav() {
        let wav = fixture_wav();
        let decoded = normalize(
            Audio::from_bytes(wav.clone()).unwrap(),
            &AtomicBool::new(false),
            Instant::now() + NORMALIZE_TIMEOUT,
        )
        .unwrap();
        assert_eq!(decoded, wav);
    }
}
