//! Any local program as a voice, such as Piper: it reads one piece of text on
//! stdin and writes MP3 audio to stdout, or to the file its `{output}`
//! argument names. Its stderr is discarded; each piece runs it once, within
//! the time and audio bounds.
use crate::{Audio, MAX_AUDIO_BYTES, Reading, Voice};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::Deserialize;
use std::{
    io::{Cursor, ErrorKind, Read, Write},
    os::fd::AsRawFd,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Where an argument names the file the program writes its audio to.
pub const OUTPUT: &str = "{output}";
const STOP_INTERVAL: Duration = Duration::from_millis(10);

/// `provider = "command"`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandSettings {
    /// Literal argv; no shell.
    pub command: Vec<String>,
    #[serde(default = "crate::default_timeout")]
    pub timeout_seconds: u64,
}

impl CommandSettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.command
                .first()
                .is_some_and(|program| !program.is_empty() && !program.contains(OUTPUT))
                && self.command.iter().all(|argument| !argument.contains('\0')),
            "Narration command must name a program"
        );
        ensure!(
            (5..=300).contains(&self.timeout_seconds),
            "Narration timeout must be 5 to 300 seconds"
        );
        Ok(())
    }

    fn writes_file(&self) -> bool {
        self.command
            .iter()
            .any(|argument| argument.contains(OUTPUT))
    }
}

/// A program that reads text aloud. Cheap to clone: readings hold one.
#[derive(Clone)]
pub struct Command(Arc<CommandSettings>);

impl Command {
    pub fn new(settings: &CommandSettings) -> Self {
        Self(Arc::new(settings.clone()))
    }
}

impl Voice for Command {
    fn begin(&self, _stop: &AtomicBool) -> Result<Box<dyn Reading + Send>> {
        Ok(Box::new(self.clone()))
    }
}

struct OwnedChild(std::process::Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn check_running(stop: &AtomicBool, deadline: Instant) -> Result<()> {
    ensure!(!stop.load(Ordering::Acquire), "Reading aloud was cancelled");
    ensure!(
        Instant::now() < deadline,
        "The narration command took too long"
    );
    Ok(())
}

impl Reading for Command {
    fn read(&mut self, piece: &str, stop: &AtomicBool) -> Result<Audio> {
        let settings = &self.0;
        let deadline = Instant::now() + Duration::from_secs(settings.timeout_seconds);
        check_running(stop, deadline)?;
        // A private folder of its own, gone with the piece.
        let folder = settings
            .writes_file()
            .then(tempfile::tempdir)
            .transpose()
            .context("Could not make the narration command's folder")?;
        let output = folder
            .as_ref()
            .map(|folder| folder.path().join("piece.mp3"));
        let argv: Vec<String> = settings
            .command
            .iter()
            .map(|argument| match &output {
                Some(path) => argument.replace(OUTPUT, &path.to_string_lossy()),
                None => argument.clone(),
            })
            .collect();
        let mut command = std::process::Command::new(&argv[0]);
        command
            .args(&argv[1..])
            // Never an agent: discovery skips processes carrying this marker.
            .env(vendetta_protocol::INTERNAL_ENV, "1")
            .stdin(Stdio::piped())
            .stdout(if output.is_some() {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stderr(Stdio::null());
        exit_with_parent(&mut command);
        let mut child = OwnedChild(
            command
                .spawn()
                .map_err(|_| anyhow!("Could not start the narration command"))?,
        );
        let mut stdin = child.0.stdin.take().context("No narration command input")?;
        let text = piece.as_bytes().to_vec();
        // A program that never reads its input ends the writer when it is killed.
        let writer = thread::Builder::new()
            .name("narration-input".into())
            .spawn(move || {
                let _ = stdin.write_all(&text);
            })?;
        let mut stdout = child.0.stdout.take();
        if let Some(stdout) = &stdout {
            nonblocking(stdout)?;
        }
        let mut audio = Vec::new();
        let mut buffer = [0u8; 16 * 1024];
        let mut eof = stdout.is_none();
        let mut status = None;
        loop {
            check_running(stop, deadline)?;
            let mut progressed = false;
            if let Some(pipe) = stdout.as_mut().filter(|_| !eof) {
                match pipe.read(&mut buffer) {
                    Ok(0) => eof = true,
                    Ok(count) => {
                        ensure!(
                            (audio.len() + count) as u64 <= MAX_AUDIO_BYTES,
                            "The narration command wrote too much audio"
                        );
                        audio.extend_from_slice(&buffer[..count]);
                        progressed = true;
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::WouldBlock | ErrorKind::Interrupted
                        ) => {}
                    Err(_) => bail!("Could not read the narration command's audio"),
                }
            }
            if status.is_none() {
                status = child
                    .0
                    .try_wait()
                    .map_err(|_| anyhow!("The narration command failed"))?;
            }
            if let Some(status) = status {
                ensure!(status.success(), "The narration command failed");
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
        if let Some(path) = &output {
            let file = std::fs::File::open(path)
                .map_err(|_| anyhow!("The narration command wrote no audio file"))?;
            file.take(MAX_AUDIO_BYTES + 1).read_to_end(&mut audio)?;
            ensure!(
                audio.len() as u64 <= MAX_AUDIO_BYTES,
                "The narration command wrote too much audio"
            );
        }
        ensure!(!audio.is_empty(), "The narration command wrote no audio");
        let seconds = vendetta_media::audio::probe(&mut Cursor::new(&audio), audio.len() as u64)
            .ok()
            .filter(|info| info.mime == "audio/mpeg")
            .context("The narration command's audio is not MP3")?
            .duration_ms;
        Ok(Audio {
            mime: "audio/mpeg",
            bytes: audio,
            seconds: f64::from(seconds) / 1000.0,
        })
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
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                    || libc::getppid() != parent
                {
                    return Err(std::io::Error::other("Narration owner exited"));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

fn nonblocking(pipe: &impl AsRawFd) -> Result<()> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
        "Could not bound the narration command's output"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `frames` MPEG-1 Layer III frames at 128 kbit/s and 44.1 kHz, unpadded:
    /// 417 bytes and 1,152 samples each.
    fn silence(frames: usize) -> Vec<u8> {
        let mut frame = vec![0u8; 417];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        frame.repeat(frames)
    }

    fn voice(command: &[&str], timeout_seconds: u64) -> Command {
        let settings = CommandSettings {
            command: command.iter().map(|part| (*part).to_owned()).collect(),
            timeout_seconds,
        };
        settings.validate().unwrap();
        Command::new(&settings)
    }

    fn sh(script: &str) -> Vec<&str> {
        vec!["/bin/sh", "-c", script]
    }

    /// A stand-in voice: it checks the text it reads, then writes `frames` of MP3.
    fn standin(directory: &std::path::Path, frames: usize) -> String {
        let audio = directory.join("audio.mp3");
        std::fs::write(&audio, silence(frames)).unwrap();
        audio.to_string_lossy().into_owned()
    }

    #[test]
    fn it_reads_text_on_stdin_and_audio_from_stdout_or_its_file() {
        let directory = tempfile::tempdir().unwrap();
        let audio = standin(directory.path(), 38);
        let stop = AtomicBool::new(false);
        let stdout = format!(
            "test \"$(cat)\" = 'Hello there.' && test \"$VENDETTA_INTERNAL\" = 1 && cat {audio}"
        );
        let mut reading = voice(&sh(&stdout), 10).begin(&stop).unwrap();
        let read = reading.read("Hello there.", &stop).unwrap();
        assert_eq!(read.mime, "audio/mpeg");
        assert_eq!(read.bytes, std::fs::read(&audio).unwrap());
        // 38 frames of 1,152 samples at 44.1 kHz.
        assert_eq!(read.seconds, 0.992);
        let file = format!("test \"$(cat)\" = 'Again.' && cp {audio} \"$1\"");
        let mut command = sh(&file);
        command.extend(["piper", "{output}"]);
        let mut reading = voice(&command, 10).begin(&stop).unwrap();
        assert_eq!(
            reading.read("Again.", &stop).unwrap().bytes,
            std::fs::read(&audio).unwrap()
        );
    }

    #[test]
    fn failures_and_odd_audio_are_refused() {
        let stop = AtomicBool::new(false);
        for script in [
            "cat >/dev/null; exit 3",
            "cat >/dev/null",
            "cat >/dev/null; printf 'RIFF....WAVEfmt '",
        ] {
            let mut reading = voice(&sh(script), 10).begin(&stop).unwrap();
            assert!(reading.read("Hi.", &stop).is_err(), "{script}");
        }
        let mut command = sh("cat >/dev/null");
        command.extend(["x", "{output}"]);
        let mut reading = voice(&command, 10).begin(&stop).unwrap();
        let error = reading.read("Hi.", &stop).unwrap_err().to_string();
        assert!(error.contains("no audio file"), "{error}");
        for bad in [vec![], vec![""], vec!["{output}"], vec!["a\0b"]] {
            let settings = CommandSettings {
                command: bad.iter().map(|part| (*part).to_owned()).collect(),
                timeout_seconds: 10,
            };
            assert!(settings.validate().is_err(), "{bad:?}");
        }
        let slow = CommandSettings {
            command: vec!["/bin/true".into()],
            timeout_seconds: 1,
        };
        assert!(slow.validate().is_err());
    }

    #[test]
    fn it_is_bounded_in_time_size_and_by_a_stop() {
        let stop = AtomicBool::new(false);
        let begun = Instant::now();
        let mut reading = voice(&sh("exec sleep 600"), 5).begin(&stop).unwrap();
        let error = reading.read("Hi.", &stop).unwrap_err().to_string();
        assert!(error.contains("too long"), "{error}");
        assert!(begun.elapsed() < Duration::from_secs(30));
        let mut reading = voice(&sh("cat >/dev/null; exec cat /dev/zero"), 30)
            .begin(&stop)
            .unwrap();
        let error = reading.read("Hi.", &stop).unwrap_err().to_string();
        assert!(error.contains("too much audio"), "{error}");
        let begun = Instant::now();
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                stop.store(true, Ordering::Release);
            });
            let mut reading = voice(&sh("exec sleep 600"), 60).begin(&stop).unwrap();
            let error = reading.read("Hi.", &stop).unwrap_err().to_string();
            assert!(error.contains("cancelled"), "{error}");
        });
        assert!(begun.elapsed() < Duration::from_secs(10));
    }
}
