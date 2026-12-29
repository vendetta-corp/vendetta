//! Any local program as a backend: it reads one 16-bit mono WAV recording on
//! stdin and prints the transcript on stdout. Its stderr is discarded.
use crate::{MAX_TEXT_BYTES, long::Segmented};
use anyhow::{Result, anyhow, ensure};
use serde::Deserialize;
use std::{
    io::Write,
    ops::ControlFlow,
    process::Stdio,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use vendetta_protocol_rt::child::{self, Failures, OwnedChild, Pace};

const STOP_INTERVAL: Duration = Duration::from_millis(10);
/// The language hint, when one is configured.
const LANGUAGE_ENV: &str = "VENDETTA_TRANSCRIPTION_LANGUAGE";

#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The program and its arguments, never a shell line: it reads a 16-bit mono
    /// WAV recording on stdin and prints the transcript.
    pub command: Vec<String>,
    /// The language spoken, as a code such as `en`, passed to the program in
    /// `VENDETTA_TRANSCRIPTION_LANGUAGE`; detected when unset.
    #[schemars(extend("x-shared" = true))]
    pub language: Option<String>,
    /// How long each part of a recording may take, in seconds, 1 to 300.
    #[serde(default = "crate::default_timeout")]
    #[schemars(extend("x-shared" = true))]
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

impl Segmented for Command {
    fn timeout_seconds(&self) -> u64 {
        self.settings.timeout_seconds
    }

    fn segment(&self, wav: &[u8], stop: &AtomicBool, deadline: Instant) -> Result<String> {
        crate::check_running(stop, deadline)?;
        let wav = wav.to_vec();
        let argv = &self.settings.command;
        let mut command = vendetta_instance::command(&argv[0]);
        command
            .args(&argv[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_remove(LANGUAGE_ENV);
        if let Some(language) = &self.settings.language {
            command.env(LANGUAGE_ENV, language);
        }
        let mut child = OwnedChild::spawn(&mut command)
            .map_err(|_| anyhow!("Could not start the transcription command"))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("Transcription command input unavailable"))?;
        // A program that never reads its input ends the writer when it is killed.
        let writer = vendetta_instance::Builder::new()
            .name("transcription-input".into())
            .spawn(move || {
                let _ = stdin.write_all(&wav);
            })?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("Transcription command output unavailable"))?;
        child::nonblocking(
            &stdout,
            "Could not bound the transcription command's output",
        )?;
        let mut output = Vec::new();
        child::pump(
            &mut child,
            Some(&mut stdout),
            Pace {
                chunk: 16 * 1024,
                idle: STOP_INTERVAL,
            },
            deadline,
            Failures {
                read: "Could not read the transcription command's output",
                wait: "Transcription command failed",
                exit: "Transcription command failed",
            },
            || crate::check_running(stop, deadline),
            |chunk| {
                ensure!(
                    output.len() + chunk.len() <= MAX_TEXT_BYTES,
                    crate::NotHeard::new("Transcription command printed oversized text")
                );
                output.extend_from_slice(chunk);
                Ok(ControlFlow::<()>::Continue(()))
            },
        )?;
        drop(child);
        let _ = writer.join();
        let text = String::from_utf8(output)
            .map_err(|_| crate::NotHeard::new("Transcription command printed invalid UTF-8"))?;
        crate::bounded_text(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::tests::fixture_wav;
    use crate::{Audio, Transcriber};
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
            r#"bytes=$(wc -c); printf ' %s %s \n' "$bytes" "$VENDETTA_TRANSCRIPTION_LANGUAGE""#,
            5,
        ))
        .unwrap();
        assert_eq!(text, format!("{size} en"));
    }

    /// A silent recording is so for good; a program that fails may do better later.
    #[test]
    fn printing_nothing_is_an_answer_and_failing_is_not() {
        let not_heard =
            |script: &str| crate::NotHeard::of(&run(&backend(script, 5)).unwrap_err()).is_some();
        assert!(not_heard("cat >/dev/null"));
        assert!(not_heard("cat >/dev/null; printf ' \\n'"));
        assert!(not_heard("head -c 70000 /dev/zero"));
        assert!(!not_heard("cat >/dev/null; exit 1"));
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
