//! What an `agy` command printed, read again in the background at most every
//! so often: `agy models` and `agy usage` ask Google's servers, so a caller
//! never waits on one and takes the last reading.

use std::{
    process::Command,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

/// How long one run may take before it is killed.
const RUN_LIMIT: Duration = Duration::from_secs(20);

pub struct Cached {
    arguments: &'static [&'static str],
    every: Duration,
    state: Mutex<State>,
    ended: Condvar,
}

/// One run's output, when it was read (ms), and whose login it ran on.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub text: String,
    pub at: i64,
    pub email: Option<String>,
}

impl Output {
    /// The email holds only if the login stayed the same all through the run.
    fn of(
        run: impl FnOnce() -> Option<String>,
        email: impl Fn() -> Option<String>,
    ) -> Option<Self> {
        let before = email();
        let text = run()?;
        Some(Self {
            text,
            at: chrono::Utc::now().timestamp_millis(),
            email: before.filter(|before| email().as_ref() == Some(before)),
        })
    }
}

#[derive(Default)]
struct State {
    output: Option<Output>,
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
            ended: Condvar::new(),
        }
    }

    /// Reads it again when that is due, and waits for that to end.
    pub fn renew(&'static self) {
        self.get();
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        drop(
            self.ended
                .wait_timeout_while(state, vendetta_harness::listing::RENEWAL, |state| {
                    state.running
                }),
        );
    }

    /// The last output, starting a new read in the background when it is older
    /// than its period.
    pub fn get(&'static self) -> Option<Output> {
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
                    let output = Output::of(|| run(self.arguments), email);
                    let mut state = self
                        .state
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner());
                    state.running = false;
                    state.output = output.or(state.output.take());
                    self.ended.notify_all();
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

/// The email agy keeps beside its login in a file; none where a keyring holds it.
fn email() -> Option<String> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
    email_in(&home, &vendetta_protocol_rt::state_directory())
}

fn email_in(home: &std::path::Path, state: &std::path::Path) -> Option<String> {
    // On the coordinator's login the file names whoever signed in here before.
    if !bridge_environment(home, state).is_empty() {
        return None;
    }
    let folder = home.join(".gemini/antigravity-cli");
    ["antigravity-oauth-token-unified", "antigravity-oauth-token"]
        .iter()
        .filter_map(|name| std::fs::read(folder.join(name)).ok())
        .filter_map(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .find_map(|stored| Some(stored["id_token_email"].as_str()?.to_owned()))
        .filter(|email| !email.is_empty())
}

/// `agy ARGUMENTS`'s standard output when it succeeds within the limit.
fn run(arguments: &[&str]) -> Option<String> {
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let mut command = Command::new("agy");
    command
        .args(arguments)
        .envs(bridge_environment(
            &home,
            &vendetta_protocol_rt::state_directory(),
        ))
        // Each probe otherwise may start agy's self-updater, about 190 MB, in
        // the worker's group.
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
        // `agy models` starts agy processes of its own: none is an agent.
        .env(vendetta_protocol::INTERNAL_ENV, "1")
        .current_dir(std::env::temp_dir());
    vendetta_harness::probe::output(command, "agy-probe", RUN_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_keeps_the_email_of_the_login_it_ran_on() {
        let login = std::cell::RefCell::new("one@example.com");
        let email = || Some(login.borrow().to_string());
        let first = Output::of(|| Some("one's".into()), email).unwrap();
        assert_eq!(first.email.as_deref(), Some("one@example.com"));
        // Signed in anew while it ran: nobody knows whose it is.
        let run = || {
            *login.borrow_mut() = "two@example.com";
            Some("one's or two's".into())
        };
        assert_eq!(Output::of(run, email).unwrap().email, None);
        // A failed run leaves the last one, with its own email.
        assert_eq!(Output::of(|| None, email), None);
        assert_eq!(first.email.as_deref(), Some("one@example.com"));
    }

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
        let email = || email_in(home.path(), state.path());
        assert_eq!(email(), None);
        let stored = |token: &str| {
            let stored = serde_json::json!({"token": {"access_token": token},
                "id_token_email": "me@example.com"});
            std::fs::write(&slot, stored.to_string()).unwrap();
        };
        stored("ya29.own");
        assert!(bridge_environment(home.path(), state.path()).is_empty());
        assert_eq!(email().as_deref(), Some("me@example.com"));
        stored("vendetta-agy-k");
        assert_eq!(email(), None);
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
