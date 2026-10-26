//! Any local program as a backend: it reads one 16-bit mono WAV recording on
//! stdin and prints the transcript on stdout. Its stderr is discarded.
use crate::{Audio, MAX_TEXT_BYTES, Transcriber};
use anyhow::{Result, anyhow, bail, ensure};
use serde::Deserialize;
use std::{
    io::{ErrorKind, Read, Write},
    os::fd::AsRawFd,
    process::Stdio,
    sync::atomic::AtomicBool,
    thread,
    time::Duration,
};

const STOP_INTERVAL: Duration = Duration::from_millis(10);
/// The language hint, when one is configured.
const LANGUAGE_ENV: &str = "MUXSCOPE_TRANSCRIPTION_LANGUAGE";

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Literal argv; no shell.
    pub command: Vec<String>,
    pub language: Option<String>,
    #[serde(default = "crate::default_timeout")]
    pub timeout_seconds: u64,
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        crate::validate_timeout(self.timeout_seconds)?;
        crate::validate_language(self.language.as_deref())?;
        ensure!(
            self.command
                .first()
                .is_some_and(|program| !program.is_empty())
                && self.command.iter().all(|argument| !argument.contains('\0')),
            "transcription.command must name a program"
        );
        Ok(())
    }
}

pub(crate) struct Command {
    settings: Settings,
}

impl Command {
    pub(crate) fn new(settings: &Settings) -> Self {
        Self {
            settings: settings.clone(),
        }
    }
}

struct OwnedChild(std::process::Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Transcriber for Command {
    fn transcribe(&self, audio: Audio, stop: &AtomicBool) -> Result<String> {
        let deadline = crate::deadline(self.settings.timeout_seconds);
        let wav = audio.into_wav(stop, deadline)?;
        crate::check_running(stop, deadline)?;
        let argv = &self.settings.command;
        let mut command = std::process::Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_remove(LANGUAGE_ENV);
        if let Some(language) = &self.settings.language {
            command.env(LANGUAGE_ENV, language);
        }
        exit_with_parent(&mut command);
        let mut child = OwnedChild(
            command
                .spawn()
                .map_err(|_| anyhow!("Could not start the transcription command"))?,
        );
        let mut stdin = child
            .0
            .stdin
            .take()
            .ok_or_else(|| anyhow!("Transcription command input unavailable"))?;
        // A program that never reads its input ends the writer when it is killed.
        let writer = thread::Builder::new()
            .name("transcription-input".into())
            .spawn(move || {
                let _ = stdin.write_all(&wav);
            })?;
        let mut stdout = child
            .0
            .stdout
            .take()
            .ok_or_else(|| anyhow!("Transcription command output unavailable"))?;
        nonblocking(&stdout)?;
        let mut output = Vec::new();
        let mut buffer = [0u8; 16 * 1024];
        let mut status = None;
        let mut eof = false;
        loop {
            crate::check_running(stop, deadline)?;
            let mut progressed = false;
            match stdout.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(count) => {
                    ensure!(
                        output.len() + count <= MAX_TEXT_BYTES,
                        "Transcription command printed oversized text"
                    );
                    output.extend_from_slice(&buffer[..count]);
                    progressed = true;
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => bail!("Could not read the transcription command's output"),
            }
            if status.is_none() {
                status = child
                    .0
                    .try_wait()
                    .map_err(|_| anyhow!("Transcription command failed"))?;
            }
            if let Some(status) = status {
                ensure!(status.success(), "Transcription command failed");
                if eof {
                    break;
                }
            }
            if !progressed {
                thread::sleep(STOP_INTERVAL);
            }
        }
        drop(child);
        let _ = writer.join();
        let text = String::from_utf8(output)
            .map_err(|_| anyhow!("Transcription command printed invalid UTF-8"))?;
        crate::clean_text(text)
    }
}

/// End the program if this process dies, where the system supports it.
fn exit_with_parent(command: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id() as i32;
        unsafe {
            command.pre_exec(move || {
                unsafe extern "C" {
                    fn prctl(
                        option: i32,
                        arg2: usize,
                        arg3: usize,
                        arg4: usize,
                        arg5: usize,
                    ) -> i32;
                    fn getppid() -> i32;
                }
                if prctl(1, 9, 0, 0, 0) != 0 || getppid() != parent {
                    return Err(std::io::Error::other("Transcription owner exited"));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

fn nonblocking(pipe: &impl AsRawFd) -> Result<()> {
    #[cfg(target_os = "linux")]
    const NONBLOCK: i32 = 0x800;
    #[cfg(not(target_os = "linux"))]
    const NONBLOCK: i32 = 0x4;
    unsafe extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    let fd = pipe.as_raw_fd();
    let flags = unsafe { fcntl(fd, 3) };
    ensure!(
        flags >= 0 && unsafe { fcntl(fd, 4, flags | NONBLOCK) } >= 0,
        "Could not bound the transcription command's output"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tests::fixture_wav;
    use std::time::Instant;

    fn backend(script: &str, timeout_seconds: u64) -> Command {
        Command::new(&Settings {
            command: vec!["sh".into(), "-c".into(), script.into()],
            language: Some("en".into()),
            timeout_seconds,
        })
    }

    fn run(backend: &Command) -> Result<String> {
        backend.transcribe(
            Audio::from_bytes(fixture_wav()).unwrap(),
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn reads_wav_on_stdin_and_prints_the_transcript() {
        let size = fixture_wav().len();
        let text = run(&backend(
            r#"bytes=$(wc -c); printf ' %s %s \n' "$bytes" "$MUXSCOPE_TRANSCRIPTION_LANGUAGE""#,
            5,
        ))
        .unwrap();
        assert_eq!(text, format!("{size} en"));
    }

    #[test]
    fn failures_timeouts_and_floods_are_errors() {
        for script in [
            "echo private-detail; exit 1",
            "printf ''",
            "head -c 70000 /dev/zero",
        ] {
            let error = run(&backend(script, 5)).unwrap_err();
            assert!(!format!("{error:#}").contains("private-detail"), "{script}");
        }
        let start = Instant::now();
        assert!(run(&backend("sleep 5", 1)).is_err());
        assert!(start.elapsed() < Duration::from_secs(3));
        // A program that ignores its input still ends within the deadline.
        assert!(run(&backend("exec sleep 5", 1)).is_err());
    }
}
