use anyhow::{Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use muxscope_credentials::TokenSource;
use serde::Deserialize;
use std::{
    io::{ErrorKind, Read, Write},
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) const MAX_TEXT_BYTES: usize = 32 * 1024;
const MAX_TOKEN_BYTES: usize = 16 * 1024;
const SAMPLE_RATE: u32 = 24_000;
const MAX_PCM_BYTES: usize = SAMPLE_RATE as usize * 2 * 300;
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const HELPER: &str = include_str!("speech/realtime.py");

// No Debug/Serialize: configured credential commands must not enter logs/state.
#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub token: Option<TokenSource>,
    pub python: PathBuf,
    pub voice: String,
    pub timeout_seconds: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            token: None,
            python: PathBuf::from("python3"),
            voice: "cove".into(),
            timeout_seconds: 120,
        }
    }
}

pub(crate) fn validate(settings: &Settings) -> Result<()> {
    settings
        .token
        .as_ref()
        .ok_or_else(|| anyhow!("messaging.speech.token is required"))?
        .validate()?;
    ensure!(
        !settings.python.as_os_str().is_empty(),
        "messaging.speech.python is required"
    );
    ensure!(
        (1..=360).contains(&settings.timeout_seconds),
        "messaging.speech.timeout_seconds must be between 1 and 360"
    );
    ensure!(
        [
            "arbor", "breeze", "cove", "ember", "juniper", "maple", "sol", "spruce", "vale"
        ]
        .contains(&settings.voice.as_str()),
        "messaging.speech.voice is not a supported subscription voice"
    );
    Ok(())
}

/// Validated WAV bytes held only in memory, deliberately not Debug/Serialize.
pub(crate) struct Audio {
    pub bytes: Vec<u8>,
}

pub(crate) trait Synthesizer: Send {
    fn synthesize(&mut self, text: &str, stop: &AtomicBool) -> Result<Audio>;
}

pub(crate) fn create(settings: &Settings) -> Result<Box<dyn Synthesizer>> {
    validate(settings)?;
    Ok(Box::new(Subscription {
        settings: settings.clone(),
    }))
}

struct Subscription {
    settings: Settings,
}

impl Synthesizer for Subscription {
    fn synthesize(&mut self, text: &str, stop: &AtomicBool) -> Result<Audio> {
        ensure!(!text.trim().is_empty(), "The delivered reply is empty");
        ensure!(
            text.len() <= MAX_TEXT_BYTES,
            "The whole delivered reply exceeds the 32 KiB speech limit; nothing was synthesized"
        );
        let deadline = Instant::now() + Duration::from_secs(self.settings.timeout_seconds);
        check_running(stop, deadline)?;
        let token = self
            .settings
            .token
            .as_ref()
            .ok_or_else(|| anyhow!("Speech token source is missing"))?
            .load_with_limits(stop, deadline, MAX_TOKEN_BYTES)
            .map_err(|_| anyhow!("Could not load speech subscription credentials"))?;
        let account = subscription_account(&token)?;
        check_running(stop, deadline)?;
        let input = serde_json::to_vec(&serde_json::json!({
            "token": token, "account": account, "text": text,
            "voice": self.settings.voice,
            "timeout_seconds": deadline.saturating_duration_since(Instant::now()).as_secs_f64(),
        }))
        .map_err(|_| anyhow!("Could not prepare speech request"))?;
        run_helper(&self.settings.python, HELPER, &input, stop, deadline)
    }
}

fn subscription_account(token: &str) -> Result<String> {
    let invalid = || anyhow!("Speech requires an unexpired ChatGPT subscription access token");
    ensure!(
        !token.is_empty()
            && token.len() <= MAX_TOKEN_BYTES
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
        "Speech requires a ChatGPT subscription access token, not an API key"
    );
    let mut parts = token.split('.');
    let header = parts.next().ok_or_else(invalid)?;
    let payload = parts.next().ok_or_else(invalid)?;
    let signature = parts.next().ok_or_else(invalid)?;
    ensure!(
        !header.is_empty()
            && !payload.is_empty()
            && !signature.is_empty()
            && parts.next().is_none(),
        "Speech subscription token is invalid"
    );
    let header: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
    ensure!(header.is_object(), "Speech subscription token is invalid");
    URL_SAFE_NO_PAD.decode(signature).map_err(|_| invalid())?;
    let claims: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid())?
        .as_secs();
    ensure!(
        claims["exp"].as_u64().is_some_and(|expiry| expiry > now),
        "Speech subscription token has expired"
    );
    let account = claims["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .ok_or_else(invalid)?;
    ensure!(
        !account.is_empty()
            && account.len() <= 256
            && account.bytes().all(|b| b.is_ascii_graphic()),
        "Speech subscription account is invalid"
    );
    Ok(account.to_owned())
}

fn check_running(stop: &AtomicBool, deadline: Instant) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "Speech cancelled");
    ensure!(Instant::now() < deadline, "Speech deadline exceeded");
    Ok(())
}

struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn nonblocking(fd: i32) -> Result<()> {
    unsafe extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let flags = unsafe { fcntl(fd, 3) };
    ensure!(
        flags >= 0 && unsafe { fcntl(fd, 4, flags | 0x800) } >= 0,
        "Could not bound speech worker pipes"
    );
    Ok(())
}

fn run_helper(
    python: &PathBuf,
    source: &str,
    input: &[u8],
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<Audio> {
    check_running(stop, deadline)?;
    let mut command = Command::new(python);
    command
        .args(["-I", "-B", "-c", source])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    let parent = std::process::id() as i32;
    unsafe {
        command.pre_exec(move || {
            #[repr(C)]
            struct Limit {
                current: u64,
                maximum: u64,
            }
            unsafe extern "C" {
                fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
                fn getppid() -> i32;
                fn setrlimit(resource: i32, limit: *const Limit) -> i32;
            }
            // Linux: disable core dumps and cap the entire decoder process at
            // 1 GiB, including third-party RTP/SDP/library allocations.
            if prctl(1, 9, 0, 0, 0) != 0
                || getppid() != parent
                || setrlimit(
                    4,
                    &Limit {
                        current: 0,
                        maximum: 0,
                    },
                ) != 0
                || setrlimit(
                    9,
                    &Limit {
                        current: 1024 * 1024 * 1024,
                        maximum: 1024 * 1024 * 1024,
                    },
                ) != 0
            {
                return Err(std::io::Error::other("Could not isolate speech worker"));
            }
            Ok(())
        });
    }
    let mut worker = Worker(
        command
            .spawn()
            .map_err(|_| anyhow!("Could not start speech Python runtime"))?,
    );
    let stdin = worker
        .0
        .stdin
        .take()
        .ok_or_else(|| anyhow!("Speech input unavailable"))?;
    let mut stdout = worker
        .0
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Speech output unavailable"))?;
    nonblocking(stdin.as_raw_fd())?;
    nonblocking(stdout.as_raw_fd())?;
    let mut offset = 0;
    // Reserve a header, then accumulate PCM directly into its final WAV buffer.
    let mut wav = vec![0; 44];
    let mut buffer = [0; 16 * 1024];
    let mut eof = false;
    let mut exited = false;
    let mut stdin = Some(stdin);
    loop {
        check_running(stop, deadline)?;
        if let Some(pipe) = stdin.as_mut() {
            match pipe.write(&input[offset..]) {
                Ok(0) if offset < input.len() => bail!("Speech input closed unexpectedly"),
                Ok(count) => offset += count,
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => bail!("Could not write speech request"),
            }
            if offset == input.len() {
                stdin = None;
            }
        }
        let remaining = MAX_PCM_BYTES + 44 - wav.len();
        let limit = buffer.len().min(remaining + 1);
        match stdout.read(&mut buffer[..limit]) {
            Ok(0) => eof = true,
            Ok(count) => {
                ensure!(
                    count <= remaining,
                    "Speech exceeds the five-minute audio limit"
                );
                wav.extend_from_slice(&buffer[..count]);
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            Err(_) => bail!("Could not read speech audio"),
        }
        if !exited
            && let Some(status) = worker
                .0
                .try_wait()
                .map_err(|_| anyhow!("Speech worker failed"))?
        {
            ensure!(
                status.success(),
                "Subscription speech failed; check the Python aiortc/aiohttp/av runtime and subscription availability"
            );
            exited = true;
        }
        if exited && eof {
            check_running(stop, deadline)?;
            return finish_wav(wav);
        }
        thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
    }
}

fn finish_wav(mut bytes: Vec<u8>) -> Result<Audio> {
    ensure!(
        bytes.len() > 44
            && bytes.len() <= MAX_PCM_BYTES + 44
            && (bytes.len() - 44).is_multiple_of(2),
        "Speech returned empty, malformed or oversized audio"
    );
    let data_len = (bytes.len() - 44) as u32;
    bytes[0..4].copy_from_slice(b"RIFF");
    bytes[4..8].copy_from_slice(&(data_len + 36).to_le_bytes());
    bytes[8..16].copy_from_slice(b"WAVEfmt ");
    bytes[16..20].copy_from_slice(&16u32.to_le_bytes());
    bytes[20..22].copy_from_slice(&1u16.to_le_bytes());
    bytes[22..24].copy_from_slice(&1u16.to_le_bytes());
    bytes[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes[28..32].copy_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    bytes[32..34].copy_from_slice(&2u16.to_le_bytes());
    bytes[34..36].copy_from_slice(&16u16.to_le_bytes());
    bytes[36..40].copy_from_slice(b"data");
    bytes[40..44].copy_from_slice(&data_len.to_le_bytes());
    Ok(Audio { bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_tokens_reject_paid_keys_expiration_and_header_injection() {
        assert!(subscription_account("sk-paid-key").is_err());
        let token = |expiry, account| {
            format!(
                "{}.{}.eA",
                URL_SAFE_NO_PAD.encode(b"{}"),
                URL_SAFE_NO_PAD.encode(
                    serde_json::to_vec(&serde_json::json!({"exp":expiry,
                "https://api.openai.com/auth":{"chatgpt_account_id":account}}))
                    .unwrap()
                )
            )
        };
        assert!(subscription_account(&token(1u64, "account")).is_err());
        assert!(subscription_account(&token(u64::MAX, "account\r\nInjected: yes")).is_err());
        assert_eq!(
            subscription_account(&token(u64::MAX, "synthetic-account")).unwrap(),
            "synthetic-account"
        );
    }

    #[test]
    fn wav_keeps_all_samples_and_rejects_partial_or_excess_audio() {
        let mut pcm = vec![0; 44];
        pcm.extend_from_slice(&[1, 2, 3, 4]);
        let audio = finish_wav(pcm).unwrap();
        assert_eq!(&audio.bytes[44..], &[1, 2, 3, 4]);
        assert_eq!(&audio.bytes[40..44], &4u32.to_le_bytes());
        assert_eq!(&audio.bytes[24..28], &24_000u32.to_le_bytes());
        assert!(finish_wav(vec![0; 44]).is_err());
        assert!(finish_wav(vec![0; 45]).is_err());
        assert!(finish_wav(vec![0; MAX_PCM_BYTES + 46]).is_err());
        assert!(finish_wav(vec![0; MAX_PCM_BYTES + 44]).is_ok());
    }

    #[test]
    fn whole_text_is_rejected_before_loading_credentials() {
        let mut provider = Subscription {
            settings: Settings::default(),
        };
        let error = provider
            .synthesize(&"x".repeat(MAX_TEXT_BYTES + 1), &AtomicBool::new(false))
            .err()
            .unwrap();
        assert!(error.to_string().contains("whole delivered reply"));
        assert!(provider.synthesize(" ", &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn worker_is_atomic_on_failure_and_bounded_on_stall() {
        let stop = AtomicBool::new(false);
        let python = PathBuf::from("python3");
        let deadline = || Instant::now() + Duration::from_secs(3);
        let audio = run_helper(
            &python,
            "import sys; sys.stdin.buffer.read(); sys.stdout.buffer.write(bytes([1,2,3,4]))",
            b"{}",
            &stop,
            deadline(),
        )
        .unwrap();
        assert_eq!(&audio.bytes[44..], &[1, 2, 3, 4]);
        assert!(
            run_helper(
                &python,
                "import sys; sys.stdout.buffer.write(b'xx'); sys.stdout.flush(); sys.exit(1)",
                b"{}",
                &stop,
                deadline()
            )
            .is_err()
        );
        let start = Instant::now();
        assert!(
            run_helper(
                &python,
                "import time; time.sleep(60)",
                &vec![0; 128 * 1024],
                &stop,
                start + Duration::from_millis(100)
            )
            .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
        stop.store(true, Ordering::Relaxed);
        assert!(
            run_helper(
                &python,
                "raise Exception('must not run')",
                b"{}",
                &stop,
                deadline()
            )
            .is_err()
        );
    }
}
