//! What an `agy` command printed, read again in the background at most every
//! so often: `agy models` and `agy usage` ask Google's servers, so a caller
//! never waits on one and takes the last reading.

use std::{
    io::Read,
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

/// How long one run may take before it is killed.
const RUN_LIMIT: Duration = Duration::from_secs(20);
/// The most of its output kept.
const MAX_OUTPUT: u64 = 1024 * 1024;

pub struct Cached {
    arguments: &'static [&'static str],
    every: Duration,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    output: Option<(String, i64)>,
    started: Option<Instant>,
    running: bool,
}

impl Cached {
    pub const fn new(arguments: &'static [&'static str], every: Duration) -> Self {
        Self {
            arguments,
            every,
            state: Mutex::new(State {
                output: None,
                started: None,
                running: false,
            }),
        }
    }

    /// The last output and when it was read (ms), starting a new read in the
    /// background when it is older than its period.
    pub fn get(&'static self) -> Option<(String, i64)> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let due = state
            .started
            .is_none_or(|started| started.elapsed() >= self.every);
        if due && !state.running {
            state.running = true;
            state.started = Some(Instant::now());
            let spawned = std::thread::Builder::new()
                .name("agy-read".into())
                .spawn(move || {
                    let output = run(self.arguments);
                    let mut state = self
                        .state
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner());
                    state.running = false;
                    if let Some(output) = output {
                        state.output = Some((output, chrono::Utc::now().timestamp_millis()));
                    }
                });
            if spawned.is_err() {
                state.running = false;
            }
        }
        state.output.clone()
    }
}

/// `agy ARGUMENTS`'s standard output when it succeeds within the limit.
fn run(arguments: &[&str]) -> Option<String> {
    let mut child = Command::new("agy")
        .args(arguments)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.take(MAX_OUTPUT).read_to_string(&mut text).ok()?;
        Some(text)
    });
    let deadline = Instant::now() + RUN_LIMIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let text = reader.join().ok().flatten()?;
    status.filter(|status| status.success()).map(|_| text)
}
