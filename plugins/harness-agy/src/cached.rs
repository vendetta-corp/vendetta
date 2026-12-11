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

/// Where agy's agents go while this host takes the coordinator's login
/// (#299): its token file holds the worker's bridge key
/// (`src/worker/login_bridge.rs`), so `agy models` and `agy usage` go to the
/// bridge as its agents do, and read the login they run on.
pub fn bridge_environment(
    home: &std::path::Path,
    state: &std::path::Path,
) -> Vec<(String, String)> {
    let stored = std::fs::read(home.join(".gemini/antigravity-cli/antigravity-oauth-token"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let placeholder = stored
        .as_ref()
        .and_then(|stored| stored["token"]["access_token"].as_str());
    let bridge = std::fs::read(state.join("coordinator/login-bridge.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let (Some(placeholder), Some(bridge)) = (placeholder, bridge) else {
        return Vec::new();
    };
    let (Some(port), Some(key)) = (bridge["port"].as_u64(), bridge["agy_key"].as_str()) else {
        return Vec::new();
    };
    if placeholder != key {
        return Vec::new();
    }
    let origin = format!("http://127.0.0.1:{port}");
    vec![
        ("CLOUD_CODE_URL".into(), origin.clone()),
        (
            "USER_INFO_OVERRIDE_URL".into(),
            format!("{origin}/userinfo"),
        ),
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "1".into()),
    ]
}

/// `agy ARGUMENTS`'s standard output when it succeeds within the limit.
fn run(arguments: &[&str]) -> Option<String> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut command = Command::new("agy");
    command
        .args(arguments)
        .envs(bridge_environment(
            &home,
            &vendetta_protocol::state_directory(),
        ))
        // Each probe otherwise may start agy's self-updater, about 190 MB, in
        // the worker's group.
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
        .current_dir(std::env::temp_dir());
    // A probe takes about 256 MB: in a scope of its own, not the worker's service.
    let mut child = vendetta_instance::own_unit(command, "agy-probe")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_reads_through_the_bridge_only_on_its_key() {
        let home = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let slot = home
            .path()
            .join(".gemini/antigravity-cli/antigravity-oauth-token");
        std::fs::create_dir_all(slot.parent().unwrap()).unwrap();
        std::fs::create_dir_all(state.path().join("coordinator")).unwrap();
        std::fs::write(
            state.path().join("coordinator/login-bridge.json"),
            r#"{"port":4123,"codex_key":"at-vendetta-c","agy_key":"vendetta-agy-k"}"#,
        )
        .unwrap();
        assert!(bridge_environment(home.path(), state.path()).is_empty());
        std::fs::write(&slot, r#"{"token":{"access_token":"ya29.own"}}"#).unwrap();
        assert!(bridge_environment(home.path(), state.path()).is_empty());
        std::fs::write(&slot, r#"{"token":{"access_token":"vendetta-agy-k"}}"#).unwrap();
        assert_eq!(
            bridge_environment(home.path(), state.path()),
            [
                (
                    "CLOUD_CODE_URL".to_owned(),
                    "http://127.0.0.1:4123".to_owned()
                ),
                (
                    "USER_INFO_OVERRIDE_URL".to_owned(),
                    "http://127.0.0.1:4123/userinfo".to_owned()
                ),
                (
                    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(),
                    "1".to_owned()
                ),
            ]
        );
    }
}
