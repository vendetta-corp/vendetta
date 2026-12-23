//! The admin's Claude login as Claude keeps it: the access token and its
//! expiry from the credentials file, re-read when the file changes, and
//! refreshed only by the admin's own Claude (one minimal `claude -p`
//! request, [`REFRESH_ARGS`]), never here. The token stays in this process's memory; nothing here logs it.

use serde::Deserialize;
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol_rt::child::LastingChild;

/// Claude refreshes only within this much of the expiry.
pub const WINDOW_MS: u64 = 5 * 60 * 1000;
/// How long a request waits for a refresh another request started.
pub const WAIT: Duration = Duration::from_secs(30);
/// A refresh that takes longer is killed.
pub const DEADLINE: Duration = Duration::from_secs(60);
/// How soon a refresh that left the token as it was runs again: Claude may
/// keep a token still minutes from expiry, and one try would let it lapse.
pub const RETRY: Duration = Duration::from_secs(60);
/// What the admin's Claude runs to refresh: one short reply with no tools,
/// plugins, hooks, MCP servers, or saved session. `claude auth status` no
/// longer refreshes (2.1.341 reports the login and leaves the token due);
/// a request does.
pub const REFRESH_ARGS: [&str; 10] = [
    "-p",
    "Reply with OK",
    "--safe-mode",
    "--model",
    "haiku",
    "--tools",
    "",
    "--no-session-persistence",
    "--max-turns",
    "1",
];

pub use vendetta_socket_proxy::now_ms;

#[derive(Clone, PartialEq, Eq)]
pub struct Token {
    pub access: String,
    pub expires_ms: Option<u64>,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Token")
            .field("expires_ms", &self.expires_ms)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    Running,
    Ok,
    Failed,
}

impl Refresh {
    pub fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Ok => "ok",
            Self::Failed => "failed",
        }
    }
}

/// What the file held when last read, keyed by what `stat` says of it.
#[derive(Default)]
struct Read {
    key: Option<(u64, i64, i64, u64)>,
    token: Option<Token>,
}

#[derive(Default)]
struct State {
    read: Read,
    refresh: Option<Refresh>,
    refreshed_ms: Option<u64>,
    /// When a refresh last ran, and for which expiry: one per expiry each
    /// [`RETRY`], so a run that left the token as it was runs again.
    tried: Option<(Option<u64>, Instant)>,
}

/// The login under a synced `claude` credential (#39; docs/coordinator.md,
/// "Synced credentials"): off unless the owner synced it. Then the worker
/// holding the strict `refresh:claude` lease refreshes from its own
/// credentials file and pushes the new token back sealed; every other worker
/// takes the token from the version synced to it and never refreshes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Synced {
    #[default]
    Off,
    Holder,
    Follower(Option<Token>),
}

pub struct Login {
    path: PathBuf,
    synced: Mutex<Synced>,
    /// The refresh whose token was pushed last, by when it ended.
    pushed_for: Mutex<Option<u64>>,
    claude: PathBuf,
    /// `CLAUDE_CONFIG_DIR` for the refresh, when the file is not in `~/.claude`.
    config_dir: Option<PathBuf>,
    state: Mutex<State>,
    done: Condvar,
    retry: Duration,
}

#[derive(Deserialize)]
struct File {
    #[serde(rename = "claudeAiOauth")]
    oauth: Option<Oauth>,
}

#[derive(Deserialize)]
struct Oauth {
    #[serde(rename = "accessToken")]
    access: Option<String>,
    #[serde(rename = "expiresAt")]
    expires: Option<u64>,
}

/// The token in a credentials file's bytes: `claudeAiOauth.accessToken` and
/// `expiresAt` only. Nothing else of the file is read into a value.
pub fn parse(bytes: &[u8]) -> Option<Token> {
    let file: File = serde_json::from_slice(bytes).ok()?;
    let oauth = file.oauth?;
    let access = oauth.access.filter(|access| {
        !access.is_empty()
            && access.len() <= 4096
            && access.bytes().all(|byte| byte.is_ascii_graphic())
    })?;
    Some(Token {
        access,
        expires_ms: oauth.expires,
    })
}

impl Login {
    pub fn new(path: PathBuf, claude: PathBuf, home: Option<&Path>) -> Self {
        let default = home.map(|home| home.join(".claude"));
        let config_dir = path
            .parent()
            .filter(|parent| Some(*parent) != default.as_deref())
            .map(Path::to_path_buf);
        Self {
            path,
            synced: Mutex::new(Synced::Off),
            pushed_for: Mutex::new(None),
            claude,
            config_dir,
            state: Mutex::new(State::default()),
            done: Condvar::new(),
            retry: RETRY,
        }
    }

    /// The token, re-read when the file changed since the last read; a
    /// follower's is the synced one.
    pub fn current(&self) -> Option<Token> {
        if let Synced::Follower(token) = &*self.synced.lock().unwrap() {
            return token.clone();
        }
        self.file_token()
    }

    /// What Claude's own credentials file holds here, synced or not.
    pub fn file_token(&self) -> Option<Token> {
        let mut state = self.state.lock().unwrap();
        Self::reread(&self.path, &mut state.read);
        state.read.token.clone()
    }

    /// What the worker said of a synced `claude` credential.
    pub fn set_synced(&self, synced: Synced) {
        let refreshed = self.state.lock().unwrap().refreshed_ms;
        let before = std::mem::replace(&mut *self.synced.lock().unwrap(), synced.clone());
        // Holding anew: only refreshes from now on are pushed.
        if synced == Synced::Holder && before != Synced::Holder {
            *self.pushed_for.lock().unwrap() = refreshed;
        }
    }

    pub fn synced(&self) -> Synced {
        self.synced.lock().unwrap().clone()
    }

    /// The holder's token from a refresh that succeeded since the last
    /// push, once: what it pushes back.
    pub fn to_push(&self) -> Option<Token> {
        if *self.synced.lock().unwrap() != Synced::Holder {
            return None;
        }
        let state = self.state.lock().unwrap();
        let ended = state.refreshed_ms?;
        if state.refresh != Some(Refresh::Ok) {
            return None;
        }
        let mut pushed = self.pushed_for.lock().unwrap();
        if *pushed == Some(ended) {
            return None;
        }
        *pushed = Some(ended);
        state.read.token.clone()
    }

    fn reread(path: &Path, read: &mut Read) {
        let key = std::fs::metadata(path)
            .ok()
            .map(|meta| (meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.size()));
        if key.is_some() && key == read.key {
            return;
        }
        read.key = key;
        read.token = key
            .and_then(|_| std::fs::read(path).ok())
            .and_then(|bytes| parse(&bytes));
    }

    pub fn status(&self) -> (Option<Token>, Option<Refresh>, Option<u64>) {
        let token = self.current();
        let state = self.state.lock().unwrap();
        (token, state.refresh, state.refreshed_ms)
    }

    fn due(token: &Token, now: u64) -> bool {
        token
            .expires_ms
            .is_some_and(|expires| expires <= now + WINDOW_MS)
    }

    /// A token for one request: refreshing first when it is within Claude's
    /// window, waiting up to [`WAIT`] for that refresh. `None` when there is no
    /// login or it expired and could not be refreshed.
    pub fn for_request(self: &Arc<Self>) -> Option<Token> {
        let token = self.current()?;
        let now = now_ms();
        if !Self::due(&token, now) {
            return Some(token);
        }
        // A follower never refreshes: the holder's next version brings it.
        if matches!(self.synced(), Synced::Follower(_)) {
            let expired = token.expires_ms.is_some_and(|expires| expires <= now);
            return (!expired).then_some(token);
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
        let token = state.read.token.clone()?;
        let expired = token.expires_ms.is_some_and(|expires| expires <= now_ms());
        (!expired).then_some(token)
    }

    /// The token as it is, unless it expired: never refreshed for this.
    pub fn unexpired(&self) -> Option<Token> {
        self.current()
            .filter(|token| token.expires_ms.is_none_or(|expires| expires > now_ms()))
    }

    /// The periodic check: refresh ahead while targets are in use.
    pub fn refresh_ahead(self: &Arc<Self>) {
        if self
            .current()
            .is_some_and(|token| Self::due(&token, now_ms()))
        {
            self.start_refresh();
        }
    }

    /// Runs the admin's Claude ([`REFRESH_ARGS`]) once for the current expiry, on
    /// its own thread. A second call for the same expiry does nothing.
    pub fn start_refresh(self: &Arc<Self>) {
        if matches!(self.synced(), Synced::Follower(_)) {
            return;
        }
        let claude = self.claude.clone();
        let config_dir = self.config_dir.clone();
        {
            let mut state = self.state.lock().unwrap();
            Self::reread(&self.path, &mut state.read);
            let Some(token) = state.read.token.clone() else {
                return;
            };
            let tried = state.tried.is_some_and(|(expiry, at)| {
                expiry == token.expires_ms && at.elapsed() < self.retry
            });
            if state.refresh == Some(Refresh::Running) || tried {
                return;
            }
            state.tried = Some((token.expires_ms, Instant::now()));
            state.refresh = Some(Refresh::Running);
        }
        let login = self.clone();
        let spawned = thread::Builder::new()
            .name("claude-refresh".into())
            .spawn(move || {
                let ok = run_refresh(&claude, config_dir.as_deref());
                let mut state = login.state.lock().unwrap();
                Self::reread(&login.path, &mut state.read);
                let fresh = state
                    .read
                    .token
                    .as_ref()
                    .is_some_and(|token| !Self::due(token, now_ms()));
                state.refresh = Some(if ok && fresh {
                    Refresh::Ok
                } else {
                    eprintln!(
                        "vendetta-claude-proxy: Claude's refresh {}; the login stays due, tried again in {} s",
                        if ok { "left the token as it was" } else { "failed" },
                        RETRY.as_secs()
                    );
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

/// [`REFRESH_ARGS`] in an empty private folder, with nothing of
/// a target's environment, its output discarded, killed at [`DEADLINE`].
fn run_refresh(claude: &Path, config_dir: Option<&Path>) -> bool {
    let folder = vendetta_protocol_rt::state_directory().join("claude-proxy-refresh");
    if std::fs::create_dir_all(&folder).is_err() {
        return false;
    }
    let _ = std::fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let mut command = Command::new(claude);
    command
        .args(REFRESH_ARGS)
        .current_dir(&folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        if name.starts_with("ANTHROPIC_")
            || name == "CLAUDE_CODE_OAUTH_TOKEN"
            || name == "CLAUDE_CONFIG_DIR"
            || name == "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"
        {
            command.env_remove(name.as_ref());
        }
    }
    if let Some(config_dir) = config_dir {
        command.env("CLAUDE_CONFIG_DIR", config_dir);
    }
    // Cut between the new token and its saving, the login would be lost.
    let Ok(mut child) = LastingChild::spawn(&mut command) else {
        return false;
    };
    matches!(child.wait_until(Instant::now() + DEADLINE), Ok(Some(status)) if status.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn write(path: &Path, access: &str, expires: u64) {
        let text = serde_json::json!({"claudeAiOauth": {"accessToken": access,
            "refreshToken": "never-read", "expiresAt": expires}});
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, text.to_string()).unwrap();
        std::fs::rename(&temporary, path).unwrap();
    }

    #[test]
    fn parse_reads_the_access_token_and_expiry_only() {
        let token =
            parse(br#"{"claudeAiOauth":{"accessToken":"a-b","expiresAt":5,"refreshToken":"r"}}"#)
                .unwrap();
        assert_eq!((token.access.as_str(), token.expires_ms), ("a-b", Some(5)));
        assert!(parse(b"{}").is_none());
        assert!(parse(br#"{"claudeAiOauth":{"accessToken":""}}"#).is_none());
        assert!(parse(br#"{"claudeAiOauth":{"accessToken":"a\nb"}}"#).is_none());
        assert!(
            !format!("{token:?}").contains("a-b"),
            "Debug hides the token"
        );
    }

    #[test]
    fn a_replaced_file_is_read_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        let login = Login::new(path.clone(), "/bin/false".into(), None);
        assert!(login.current().is_none());
        write(&path, "first", now_ms() + 3_600_000);
        assert_eq!(login.current().unwrap().access, "first");
        write(&path, "second", now_ms() + 3_600_000);
        assert_eq!(login.current().unwrap().access, "second");
        std::fs::remove_file(&path).unwrap();
        assert!(login.current().is_none());
    }

    /// A stand-in `claude` that rewrites the file as a refresh would.
    fn stand_in(directory: &Path, body: &str) -> PathBuf {
        let path = directory.join("claude");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn an_expiring_token_is_refreshed_once_and_waited_for() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        write(&path, "old", now_ms() + 60_000);
        let fresh = now_ms() + 8 * 3_600_000;
        let count = directory.path().join("count");
        let claude = stand_in(
            directory.path(),
            &format!(
                "echo x >> '{}'; [ \"$1 $3\" = '-p --safe-mode' ] || exit 3; sleep 0.3; \
                 printf '{{\"claudeAiOauth\":{{\"accessToken\":\"new\",\"expiresAt\":{fresh}}}}}' > \"$CLAUDE_CONFIG_DIR/.credentials.json\"",
                count.display()
            ),
        );
        let login = Arc::new(Login::new(path.clone(), claude, None));
        let threads: Vec<_> = (0..3)
            .map(|_| {
                let login = login.clone();
                thread::spawn(move || login.for_request().map(|token| token.access))
            })
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap().as_deref(), Some("new"));
        }
        assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 1);
        assert_eq!(login.status().1, Some(Refresh::Ok));
    }

    #[test]
    fn under_sync_a_follower_never_refreshes_and_the_holder_pushes_each_refresh_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        write(&path, "mine", now_ms() + 60_000);
        let fresh = now_ms() + 8 * 3_600_000;
        let count = directory.path().join("count");
        let claude = stand_in(
            directory.path(),
            &format!(
                "echo x >> '{}'; [ \"$1 $3\" = '-p --safe-mode' ] || exit 3; \
                 printf '{{\"claudeAiOauth\":{{\"accessToken\":\"refreshed\",\"expiresAt\":{fresh}}}}}' > \"$CLAUDE_CONFIG_DIR/.credentials.json\"",
                count.display()
            ),
        );
        let login = Arc::new(Login::new(path.clone(), claude, None));
        // A follower serves the synced token, expiring or not, and runs no refresh.
        let synced = Token {
            access: "synced".into(),
            expires_ms: Some(now_ms() + 60_000),
        };
        login.set_synced(Synced::Follower(Some(synced)));
        assert_eq!(login.for_request().unwrap().access, "synced");
        login.refresh_ahead();
        login.start_refresh();
        assert!(!count.exists(), "a follower ran claude");
        assert_eq!(login.to_push(), None);
        // The holder refreshes from its own file and pushes that refresh once.
        login.set_synced(Synced::Holder);
        assert_eq!(login.to_push(), None, "nothing refreshed since it holds");
        assert_eq!(login.for_request().unwrap().access, "refreshed");
        assert_eq!(login.to_push().unwrap().access, "refreshed");
        assert_eq!(login.to_push(), None, "pushed once");
        // Off again, the file is the login, as without a coordinator.
        login.set_synced(Synced::Off);
        assert_eq!(login.current().unwrap().access, "refreshed");
    }

    #[test]
    fn a_failed_refresh_runs_once_per_retry_and_an_expired_token_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        write(&path, "old", now_ms().saturating_sub(1000));
        let count = directory.path().join("count");
        let claude = stand_in(
            directory.path(),
            &format!("echo x >> '{}'; exit 1", count.display()),
        );
        let login = Arc::new(Login::new(path.clone(), claude, None));
        assert!(login.for_request().is_none());
        assert!(login.for_request().is_none());
        assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 1);
        assert_eq!(login.status().1, Some(Refresh::Failed));
        // A new login (another expiry) is tried again.
        write(&path, "newer", now_ms() + 3_600_000);
        assert_eq!(login.for_request().unwrap().access, "newer");
    }

    #[test]
    fn a_refresh_that_left_the_token_runs_again() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        // Due, minutes from expiry: Claude keeps it the first time.
        write(&path, "old", now_ms() + 120_000);
        let fresh = now_ms() + 8 * 3_600_000;
        let count = directory.path().join("count");
        let claude = stand_in(
            directory.path(),
            &format!(
                "echo x >> '{count}'; [ $(wc -l < '{count}') -ge 2 ] || exit 0; \
                 printf '{{\"claudeAiOauth\":{{\"accessToken\":\"new\",\"expiresAt\":{fresh}}}}}' > \"$CLAUDE_CONFIG_DIR/.credentials.json\"",
                count = count.display()
            ),
        );
        let mut login = Login::new(path.clone(), claude, None);
        login.retry = Duration::from_millis(800);
        let login = Arc::new(login);
        let first = Instant::now();
        assert_eq!(login.for_request().unwrap().access, "old");
        assert_eq!(login.status().1, Some(Refresh::Failed));
        login.refresh_ahead();
        assert_eq!(
            login.for_request().unwrap().access,
            "old",
            "tried again too soon"
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        while login.for_request().unwrap().access != "new" {
            assert!(Instant::now() < deadline, "never tried again");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(first.elapsed() >= login.retry, "tried again too soon");
        assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 2);
    }

    #[test]
    fn the_config_dir_is_passed_only_away_from_home() {
        let home = Path::new("/home/owner");
        let login = Login::new(
            home.join(".claude/.credentials.json"),
            "/c".into(),
            Some(home),
        );
        assert_eq!(login.config_dir, None);
        let login = Login::new("/tmp/x/.credentials.json".into(), "/c".into(), Some(home));
        assert_eq!(login.config_dir.as_deref(), Some(Path::new("/tmp/x")));
    }
}
