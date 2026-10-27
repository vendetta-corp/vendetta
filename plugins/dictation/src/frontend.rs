//! A session's frontend, as a child process or as this process's own stdio:
//! session lines go out one way, the frontend's controls and answers come
//! back as [`Message`]s.
use anyhow::{Context, Result};
use muxscope_dictation::{
    Message,
    frontend::{Input, Output, receive, send},
};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::Sender,
    thread,
    time::{Duration, Instant},
};

/// The frontend's own settings, as JSON.
pub const SETTINGS_ENV: &str = "MUXSCOPE_DICTATION_SETTINGS";
/// This plugin's executable, which a frontend runs to cancel from a key.
const PLUGIN_ENV: &str = "MUXSCOPE_DICTATION_PLUGIN";
/// Time for a frontend to show how the session ended and close.
const FINISH: Duration = Duration::from_secs(5);

/// Forward the frontend's lines until its output ends, then say so.
pub fn read(reader: impl BufRead + Send + 'static, messages: Sender<Message>) -> Result<()> {
    thread::Builder::new()
        .name("dictation-frontend".into())
        .spawn(move || {
            let mut reader = reader;
            while let Ok(Some(input)) = receive::<Input>(&mut reader) {
                let message = match input {
                    Input::Control { control } => Message::Control(control),
                    Input::Focus { pid } => Message::Focus(pid),
                    Input::Response {
                        id,
                        ok,
                        outcome,
                        error,
                    } => Message::Response {
                        id,
                        ok,
                        outcome,
                        error,
                    },
                };
                if messages.send(message).is_err() {
                    return;
                }
            }
            let _ = messages.send(Message::Closed);
        })?;
    Ok(())
}

pub struct Process {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl Process {
    /// Start `command` with `environment` (the trigger's, when it sent one)
    /// and `settings`.
    pub fn spawn(
        command: &[String],
        settings: &toml::Table,
        environment: &BTreeMap<String, String>,
        messages: Sender<Message>,
    ) -> Result<Self> {
        let mut process = Command::new(&command[0]);
        process
            .args(&command[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        if !environment.is_empty() {
            process.env_clear().envs(environment);
        }
        process.env(SETTINGS_ENV, serde_json::to_string(settings)?);
        if let Ok(executable) = std::env::current_exe() {
            // A replaced binary's link carries a suffix that is not its path.
            let executable = executable.to_string_lossy();
            process.env(
                PLUGIN_ENV,
                executable.strip_suffix(" (deleted)").unwrap_or(&executable),
            );
        }
        let mut child = process
            .spawn()
            .with_context(|| format!("Start the dictation frontend {}", command[0]))?;
        let stdout = child.stdout.take().context("Frontend output unavailable")?;
        let stdin = child.stdin.take();
        read(BufReader::new(stdout), messages)?;
        Ok(Self { child, stdin })
    }

    pub fn send(&mut self, line: Output) -> Result<()> {
        send(
            self.stdin
                .as_mut()
                .context("The dictation frontend closed")?,
            &line,
        )
    }

    /// Let the frontend show the ending and close, then make sure it is gone.
    pub fn finish(mut self) {
        drop(self.stdin.take());
        let deadline = Instant::now() + FINISH;
        while Instant::now() < deadline {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Session lines on this process's stdout, for a frontend that started us.
pub struct Stdout(std::io::Stdout);

impl Stdout {
    pub fn new() -> Self {
        Self(std::io::stdout())
    }

    pub fn send(&mut self, line: Output) -> Result<()> {
        let mut out = self.0.lock();
        send(&mut out, &line)?;
        out.flush()?;
        Ok(())
    }
}
