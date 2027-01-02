//! The admin's Codex login as Codex keeps it (`~/.codex/auth.json`): the
//! ChatGPT access token, its expiry, and the account it is for, re-read when
//! the file changes, and refreshed only by the admin's own Codex
//! (`codex app-server`'s `getAuthStatus` with `refreshToken`), which writes
//! the file itself, never here. The token stays in this process's memory;
//! nothing here logs it.

use base64::Engine as _;
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Condvar, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol_rt::child::LastingChild;

pub use crate::token::{Kept, Refresh, now_ms};

/// Refreshed once within this much of the expiry.
pub const WINDOW_MS: u64 = 60 * 60 * 1000;
/// How long a request waits for a refresh another request started.
pub const WAIT: Duration = Duration::from_secs(30);
/// A refresh that takes longer is killed.
pub const DEADLINE: Duration = Duration::from_secs(60);

/// The claims ChatGPT puts its account in.
const AUTH_CLAIM: &str = "https://api.openai.com/auth";

#[derive(Clone, PartialEq, Eq)]
pub struct Token {
    pub access: String,
    pub expires_ms: Option<u64>,
    /// `chatgpt_account_id`: what Codex sends as `ChatGPT-Account-ID`.
    pub account: String,
    pub user: String,
    pub plan: String,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Token")
            .field("expires_ms", &self.expires_ms)
            .field("plan", &self.plan)
            .finish_non_exhaustive()
    }
}

fn one_word(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text.bytes().all(|byte| byte.is_ascii_graphic())
}

/// A JWT's claims, unverified: the proxy only reads its own login's.
fn claims(jwt: &str) -> Option<Value> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The login in an `auth.json`'s bytes: the ChatGPT access token, its
/// expiry, and its account, user, and plan from the token's own claims.
/// Codex's refresh token and id token are never read into a value.
pub fn parse(bytes: &[u8]) -> Kept<Token> {
    #[derive(serde::Deserialize)]
    struct File {
        tokens: Option<Tokens>,
    }
    #[derive(serde::Deserialize)]
    struct Tokens {
        access_token: Option<String>,
        account_id: Option<String>,
    }
    let Ok(file) = serde_json::from_slice::<File>(bytes) else {
        return Kept::Unread;
    };
    let Some((access, account_id)) = file
        .tokens
        .and_then(|tokens| Some((tokens.access_token?, tokens.account_id)))
        .filter(|(access, _)| !access.is_empty())
    else {
        return Kept::None;
    };
    token(access, account_id).map_or(Kept::Unread, Kept::Login)
}

/// The login of an access token, read from its claims.
fn token(access: String, account_id: Option<String>) -> Option<Token> {
    if !one_word(&access, 16384) {
        return None;
    }
    let claims = claims(&access)?;
    let auth = &claims[AUTH_CLAIM];
    let account = account_id
        .or_else(|| auth["chatgpt_account_id"].as_str().map(str::to_owned))
        .filter(|account| one_word(account, 256))?;
    let text = |key: &str| {
        auth[key]
            .as_str()
            .filter(|value| one_word(value, 256))
            .unwrap_or_default()
            .to_owned()
    };
    Some(Token {
        expires_ms: claims["exp"].as_u64().map(|exp| exp.saturating_mul(1000)),
        user: text("chatgpt_user_id"),
        plan: text("chatgpt_plan_type"),
        account,
        access,
    })
}

#[derive(Default)]
struct Read {
    key: Option<(u64, i64, i64, u64)>,
    token: Kept<Token>,
}

#[derive(Default)]
struct State {
    read: Read,
    refresh: Option<Refresh>,
    refreshed_ms: Option<u64>,
    /// The expiry a refresh last ran for: at most one per value.
    tried_for: Option<Option<u64>>,
}

pub struct Login {
    path: PathBuf,
    codex: PathBuf,
    /// `CODEX_HOME` for the refresh, when the file is not in `~/.codex`.
    home: Option<PathBuf>,
    state: Mutex<State>,
    done: Condvar,
    /// When a request last asked for the token: refreshed ahead only while in use.
    used_ms: std::sync::atomic::AtomicU64,
}

impl Login {
    pub fn new(path: PathBuf, codex: PathBuf, home: Option<&Path>) -> Self {
        let default = home.map(|home| home.join(".codex"));
        let codex_home = path
            .parent()
            .filter(|parent| Some(*parent) != default.as_deref())
            .map(Path::to_path_buf);
        Self {
            path,
            codex,
            home: codex_home,
            state: Mutex::new(State::default()),
            done: Condvar::new(),
            used_ms: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// The token, re-read when the file changed since the last read.
    pub fn current(&self) -> Option<Token> {
        let mut state = self.state.lock().unwrap();
        Self::reread(&self.path, &mut state.read);
        state.read.token.login().cloned()
    }

    fn reread(path: &Path, read: &mut Read) {
        let key = std::fs::metadata(path)
            .ok()
            .map(|meta| (meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.size()));
        if key.is_some() && key == read.key {
            return;
        }
        read.key = key;
        read.token = Kept::in_file(path, parse);
    }

    pub fn status(&self) -> (Option<Token>, Option<Refresh>, Option<u64>) {
        let token = self.current();
        let state = self.state.lock().unwrap();
        (token, state.refresh, state.refreshed_ms)
    }

    /// Whether, when last read, there was surely no login.
    pub fn signed_out(&self) -> bool {
        self.state.lock().unwrap().read.token.is_none()
    }

    fn due(token: &Token, now: u64) -> bool {
        token
            .expires_ms
            .is_some_and(|expires| expires <= now + WINDOW_MS)
    }

    /// A token for one request, refreshed first within the window, waiting
    /// up to [`WAIT`]; `None` with no login, or one expired and not refreshed.
    pub fn for_request(self: &Arc<Self>) -> Option<Token> {
        self.used_ms
            .store(now_ms(), std::sync::atomic::Ordering::Relaxed);
        let token = self.current()?;
        if !Self::due(&token, now_ms()) {
            return Some(token);
        }
        self.start_refresh();
        let deadline = Instant::now() + WAIT;
        let mut state = self.state.lock().unwrap();
        while state.refresh == Some(Refresh::Running) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = self.done.wait_timeout(state, left).unwrap().0;
        }
        Self::reread(&self.path, &mut state.read);
        let token = state.read.token.login().cloned()?;
        let expired = token.expires_ms.is_some_and(|expires| expires <= now_ms());
        (!expired).then_some(token)
    }

    /// The periodic check: refresh ahead while a target used it within `in_use` ms.
    pub fn refresh_ahead(self: &Arc<Self>, in_use: u64) {
        let used = self.used_ms.load(std::sync::atomic::Ordering::Relaxed);
        if used > 0
            && used + in_use > now_ms()
            && self
                .current()
                .is_some_and(|token| Self::due(&token, now_ms()))
        {
            self.start_refresh();
        }
    }

    /// Runs the admin's Codex once for the current expiry, on its own thread.
    pub fn start_refresh(self: &Arc<Self>) {
        let due;
        {
            let mut state = self.state.lock().unwrap();
            Self::reread(&self.path, &mut state.read);
            let Some(token) = state.read.token.login().cloned() else {
                return;
            };
            if state.refresh == Some(Refresh::Running) || state.tried_for == Some(token.expires_ms)
            {
                return;
            }
            due = token.expires_ms;
            state.tried_for = Some(due);
            state.refresh = Some(Refresh::Running);
        }
        let login = self.clone();
        let spawned = thread::Builder::new()
            .name("codex-refresh".into())
            .spawn(move || {
                let ok = crate::token::refresh_lock("codex").is_some_and(|_lock| {
                    let mut state = login.state.lock().unwrap();
                    Self::reread(&login.path, &mut state.read);
                    let renewed =
                        (state.read.token.login()).is_some_and(|token| token.expires_ms != due);
                    drop(state);
                    // Another proxy renewed it while this one waited.
                    renewed || run_refresh(&login.codex, login.home.as_deref())
                });
                let mut state = login.state.lock().unwrap();
                Self::reread(&login.path, &mut state.read);
                let fresh = state
                    .read
                    .token
                    .login()
                    .is_some_and(|token| !Self::due(token, now_ms()));
                state.refresh = Some(if ok && fresh {
                    Refresh::Ok
                } else {
                    Refresh::Failed
                });
                state.refreshed_ms = Some(now_ms());
                drop(state);
                login.done.notify_all();
            });
        if spawned.is_err() {
            self.state.lock().unwrap().refresh = Some(Refresh::Failed);
            self.done.notify_all();
        }
    }
}

/// The lines `codex app-server` takes to refresh: its handshake, then
/// `getAuthStatus` asking for a refresh and no token.
pub const REFRESH_REQUESTS: [&str; 3] = [
    r#"{"id":1,"method":"initialize","params":{"clientInfo":{"name":"vendetta-claude-proxy","version":"1"}}}"#,
    r#"{"method":"initialized"}"#,
    r#"{"id":2,"method":"getAuthStatus","params":{"includeToken":false,"refreshToken":true}}"#,
];

/// `codex app-server` in an empty private folder, with nothing of a
/// target's login in its environment, until it answers `getAuthStatus` or
/// [`DEADLINE`] passes; its output past that answer's id is never read.
fn run_refresh(codex: &Path, home: Option<&Path>) -> bool {
    let folder = vendetta_protocol_rt::state_directory().join("codex-proxy-refresh");
    if std::fs::create_dir_all(&folder).is_err() {
        return false;
    }
    let _ = std::fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let mut command = Command::new(codex);
    command
        .arg("app-server")
        .current_dir(&folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in [
        "CODEX_ACCESS_TOKEN",
        "CODEX_API_KEY",
        "OPENAI_API_KEY",
        "CODEX_AUTHAPI_BASE_URL",
        "CODEX_HOME",
    ] {
        command.env_remove(name);
    }
    if let Some(home) = home {
        command.env("CODEX_HOME", home);
    }
    // Cut between the new token and its saving, the login would be lost.
    let Ok(mut child) = LastingChild::spawn(&mut command) else {
        return false;
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return false;
    };
    let (sender, answered) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("codex-refresh-read".into())
        .spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(value) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if value["id"] == 2 {
                    let _ = sender.send(value.get("result").is_some());
                    return;
                }
            }
            let _ = sender.send(false);
        });
    let wrote = REFRESH_REQUESTS
        .iter()
        .all(|line| writeln!(stdin, "{line}").is_ok())
        && stdin.flush().is_ok();
    wrote && answered.recv_timeout(DEADLINE).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn jwt(claims: &Value) -> String {
        let part = |value: &Value| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value.to_string())
        };
        format!(
            "{}.{}.signature",
            part(&serde_json::json!({"alg": "none"})),
            part(claims)
        )
    }

    #[test]
    fn the_login_is_the_access_token_its_expiry_and_its_account() {
        let access = jwt(&serde_json::json!({"exp": 2_000_000_000u64, AUTH_CLAIM: {
            "chatgpt_account_id": "acct-from-claims", "chatgpt_user_id": "user-1",
            "chatgpt_plan_type": "pro"}}));
        let file = serde_json::json!({"auth_mode": "chatgpt", "tokens": {"access_token": access,
            "refresh_token": "never-read", "id_token": "never-read", "account_id": "acct-1"}});
        let token = parse(file.to_string().as_bytes());
        let token = token.login().unwrap();
        assert_eq!(
            (
                token.expires_ms,
                token.account.as_str(),
                token.user.as_str(),
                token.plan.as_str()
            ),
            (Some(2_000_000_000_000), "acct-1", "user-1", "pro")
        );
        assert!(!format!("{token:?}").contains(&access));
        assert!(parse(br#"{"OPENAI_API_KEY":"sk-x","tokens":null}"#).is_none());
        // Not a token, and a file caught half written: not known.
        for odd in [
            &br#"{"tokens":{"access_token":"not a jwt","account_id":"a"}}"#[..],
            br#"{"tokens":{"acc"#,
        ] {
            assert!(matches!(parse(odd), Kept::Unread));
        }
    }
}
