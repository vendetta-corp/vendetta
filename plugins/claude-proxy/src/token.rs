//! The admin's Claude login as Claude keeps it: the access token and its
//! expiry from the credentials file, re-read when the file changes, or on a Mac
//! from the login keychain, where Claude signed in at the desktop keeps it, and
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

/// An idle login that serves only as a reserve ([`Login::keep_ready`]) is
/// renewed this near its expiry: later than one in use, so a coordinator on
/// the same login has renewed it first.
const RESERVE_WINDOW_MS: u64 = 2 * 60 * 1000;
/// A reserve that cannot be renewed is tried again after [`RETRY`], twice as
/// long after each failure, and no longer than this many doublings: an hour.
const RESERVE_DOUBLED: u32 = 6;
/// The keychain is read this often: nothing tells that it changed.
pub const KEYCHAIN_AGAIN: Duration = Duration::from_secs(60);
/// The item Claude keeps its login in on a Mac.
const KEYCHAIN_ITEM: &str = "Claude Code-credentials";
/// What `security` exits with where there is no such item.
const NO_ITEM: i32 = 44;

pub use vendetta_socket_proxy::now_ms;

/// The macOS login keychain, read through the tool Claude itself uses, which
/// alone reads the item without a dialog.
pub struct Keychain {
    /// `/usr/bin/security`.
    pub security: PathBuf,
    /// Locked, reading would put up its unlock dialog.
    pub locked: fn() -> Option<bool>,
}

impl Keychain {
    /// This Mac's; none elsewhere.
    pub fn here() -> Option<Self> {
        #[cfg(target_os = "macos")]
        return Some(Self {
            security: "/usr/bin/security".into(),
            locked: vendetta_protocol_rt::keychain::locked,
        });
        #[cfg(not(target_os = "macos"))]
        None
    }

    fn read(&self) -> Kept<Token> {
        let mut command = Command::new(&self.security);
        command.args(["find-generic-password", "-s", KEYCHAIN_ITEM, "-w"]);
        match crate::agy::login::read_secret(&mut command) {
            Ok(bytes) => parse(&bytes),
            Err(Some(NO_ITEM)) => Kept::None,
            Err(_) => Kept::Unread,
        }
    }
}

/// What a place a login is kept in held when last read.
#[derive(Debug, Default)]
pub enum Kept<T> {
    /// Not known: it could not be read, or was only partly written.
    #[default]
    Unread,
    /// It was read, and holds no login.
    None,
    Login(T),
}

impl<T> Kept<T> {
    /// The login in `path`, as `parse` finds it: no file is no login.
    pub fn in_file(path: &Path, parse: fn(&[u8]) -> Self) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => parse(&bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::None,
            Err(_) => Self::Unread,
        }
    }

    pub fn login(&self) -> Option<&T> {
        match self {
            Self::Login(login) => Some(login),
            _ => None,
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}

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

/// Tells a file written anew: inode, change time and size.
type Stat = (u64, i64, i64, u64);

fn stat(path: &Path) -> Option<Stat> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.size()))
}

/// What the file held when last read, keyed by what `stat` says of it.
#[derive(Default)]
struct Read {
    key: Option<Stat>,
    file: Kept<Token>,
    /// When the keychain was last read, and what it held.
    keychain_at: Option<Instant>,
    keychain: Kept<Token>,
}

impl Read {
    /// The login as Claude keeps it: of two, the one that lasts longer.
    fn token(&self) -> Option<Token> {
        [self.file.login(), self.keychain.login()]
            .into_iter()
            .flatten()
            .max_by_key(|token| token.expires_ms.unwrap_or(u64::MAX))
            .cloned()
    }
}

#[derive(Default)]
struct State {
    read: Read,
    refresh: Option<Refresh>,
    refreshed_ms: Option<u64>,
    /// When a refresh last ran, and for which expiry: one per expiry each
    /// [`RETRY`], so a run that left the token as it was runs again.
    tried: Option<(Option<u64>, Instant)>,
    /// Refreshes that failed since one succeeded.
    failed: u32,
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
    keychain: Option<Keychain>,
    synced: Mutex<Synced>,
    /// The refresh whose token was pushed last, by when it ended.
    pushed_for: Mutex<Option<u64>>,
    claude: PathBuf,
    /// `CLAUDE_CONFIG_DIR` for the refresh, when the file is not in `~/.claude`.
    config_dir: Option<PathBuf>,
    /// Where Claude names the account signed in, and what that said last.
    account_file: Option<PathBuf>,
    named: Mutex<(Option<Stat>, Kept<Named>)>,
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
pub fn parse(bytes: &[u8]) -> Kept<Token> {
    let Ok(file) = serde_json::from_slice::<File>(bytes) else {
        return Kept::Unread;
    };
    let Some(oauth) = file.oauth else {
        return Kept::None;
    };
    match oauth.access {
        Some(access) if access.is_empty() => Kept::None,
        None => Kept::None,
        Some(access) if access.len() <= 4096 && access.bytes().all(|b| b.is_ascii_graphic()) => {
            Kept::Login(Token {
                access,
                expires_ms: oauth.expires,
            })
        }
        Some(_) => Kept::Unread,
    }
}

/// The account a `.claude.json` names.
#[derive(Clone)]
struct Named {
    /// Its id and its organization's: a plan is of both.
    ids: String,
    email: Option<String>,
}

fn parse_account(bytes: &[u8]) -> Kept<Named> {
    #[derive(Deserialize)]
    struct File {
        #[serde(rename = "oauthAccount")]
        account: Option<Account>,
    }
    #[derive(Deserialize)]
    struct Account {
        #[serde(rename = "accountUuid")]
        id: Option<String>,
        #[serde(rename = "organizationUuid")]
        organization: Option<String>,
        #[serde(rename = "emailAddress")]
        email: Option<String>,
    }
    let name = |account: Account| {
        let organization = account.organization.unwrap_or_default();
        Some(Named {
            ids: format!("{} {organization}", account.id?),
            email: account.email.filter(|email| !email.is_empty()),
        })
    };
    match serde_json::from_slice::<File>(bytes) {
        Ok(file) => file.account.and_then(name).map_or(Kept::None, Kept::Login),
        Err(_) => Kept::Unread,
    }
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
            keychain: None,
            synced: Mutex::new(Synced::Off),
            pushed_for: Mutex::new(None),
            claude,
            account_file: (config_dir.as_deref().or(home)).map(|dir| dir.join(".claude.json")),
            named: Mutex::default(),
            config_dir,
            state: Mutex::new(State::default()),
            done: Condvar::new(),
            retry: RETRY,
        }
    }

    /// This login, read from `keychain` too.
    pub fn with_keychain(mut self, keychain: Option<Keychain>) -> Self {
        self.keychain = keychain;
        self
    }

    /// The token, re-read when the file changed since the last read; a
    /// follower's is the synced one.
    pub fn current(&self) -> Option<Token> {
        if let Synced::Follower(token) = &*self.synced.lock().unwrap() {
            return token.clone();
        }
        self.file_token()
    }

    /// What Claude itself keeps here, synced or not.
    pub fn file_token(&self) -> Option<Token> {
        let mut state = self.state.lock().unwrap();
        self.reread(&mut state.read, false);
        state.read.token()
    }

    /// Which login this is, the same after a refresh: the account Claude names
    /// in its `.claude.json`; for a follower, whose login is another
    /// computer's, the synced version. `None` while it can't be read.
    pub fn account(&self) -> Option<String> {
        if let Synced::Follower(token) = self.synced() {
            let version = token.and_then(|token| token.expires_ms);
            return Some(format!("synced {}", version.unwrap_or(0)));
        }
        self.file_token();
        if self.signed_out() {
            return Some("signed out".into());
        }
        let Some(path) = &self.account_file else {
            return Some("unnamed".into());
        };
        let key = stat(path);
        let mut named = self.named.lock().unwrap();
        if key.is_none() || key != named.0 {
            *named = (key, Kept::in_file(path, parse_account));
        }
        match &named.1 {
            Kept::Unread => None,
            Kept::None => Some("unnamed".into()),
            Kept::Login(account) => Some(format!("account {}", account.ids)),
        }
    }

    /// The email of the account [`Self::account`] last named.
    pub fn email(&self) -> Option<String> {
        if !self.account()?.starts_with("account ") {
            return None;
        }
        self.named.lock().unwrap().1.login()?.email.clone()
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
        state.read.token()
    }

    /// Reads the login again where it may have changed; `now`, the keychain
    /// too, however lately it was read.
    fn reread(&self, read: &mut Read, now: bool) {
        let key = stat(&self.path);
        if key.is_none() || key != read.key {
            read.key = key;
            read.file = Kept::in_file(&self.path, parse);
        }
        if let Some(keychain) = &self.keychain
            && (now
                || read
                    .keychain_at
                    .is_none_or(|at| at.elapsed() >= KEYCHAIN_AGAIN))
        {
            read.keychain_at = Some(Instant::now());
            if (keychain.locked)() == Some(false) {
                read.keychain = keychain.read();
            } else if read.keychain.is_none() {
                // Locked, a login it last held stands; that there is none, not.
                read.keychain = Kept::Unread;
            }
        }
    }

    pub fn status(&self) -> (Option<Token>, Option<Refresh>, Option<u64>) {
        let token = self.current();
        let state = self.state.lock().unwrap();
        (token, state.refresh, state.refreshed_ms)
    }

    /// Whether, when last read, there was surely no login.
    pub fn signed_out(&self) -> bool {
        if matches!(self.synced(), Synced::Follower(_)) {
            return false;
        }
        let read = &self.state.lock().unwrap().read;
        read.file.is_none() && (self.keychain.is_none() || read.keychain.is_none())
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
        self.reread(&mut state.read, false);
        let token = state.read.token()?;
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

    /// The periodic check of a login nothing uses, kept valid as a reserve:
    /// renewed as it expires, and ever more rarely while that fails, as on a
    /// computer offline or signed out.
    pub fn keep_ready(self: &Arc<Self>) {
        let due = self.current().is_some_and(|token| {
            token
                .expires_ms
                .is_some_and(|expires| expires <= now_ms() + RESERVE_WINDOW_MS)
        });
        let waits = {
            let state = self.state.lock().unwrap();
            let wait = self.retry * 2u32.pow(state.failed.min(RESERVE_DOUBLED));
            state.failed > 0 && state.tried.is_some_and(|(_, at)| at.elapsed() < wait)
        };
        if due && !waits {
            self.start_refresh();
        }
    }

    /// Runs the admin's Claude ([`REFRESH_ARGS`]) once for the current expiry, on
    /// its own thread. A second call for the same expiry does nothing.
    pub fn start_refresh(self: &Arc<Self>) {
        if matches!(self.synced(), Synced::Follower(_)) {
            return;
        }
        // Locked, Claude would bring up the keychain's unlock dialog.
        if (self.keychain.as_ref()).is_some_and(|keychain| (keychain.locked)() != Some(false)) {
            return;
        }
        let claude = self.claude.clone();
        let config_dir = self.config_dir.clone();
        let due;
        {
            let mut state = self.state.lock().unwrap();
            self.reread(&mut state.read, false);
            let Some(token) = state.read.token() else {
                return;
            };
            let tried = state.tried.is_some_and(|(expiry, at)| {
                expiry == token.expires_ms && at.elapsed() < self.retry
            });
            if state.refresh == Some(Refresh::Running) || tried {
                return;
            }
            due = token.expires_ms;
            state.tried = Some((due, Instant::now()));
            state.refresh = Some(Refresh::Running);
        }
        let login = self.clone();
        let spawned = thread::Builder::new()
            .name("claude-refresh".into())
            .spawn(move || {
                let ok = refresh_lock("claude").is_some_and(|_lock| {
                    let mut state = login.state.lock().unwrap();
                    login.reread(&mut state.read, true);
                    let renewed =
                        (state.read.token()).is_some_and(|token| token.expires_ms != due);
                    drop(state);
                    // Another proxy renewed it while this one waited.
                    renewed || run_refresh(&claude, config_dir.as_deref())
                });
                let mut state = login.state.lock().unwrap();
                login.reread(&mut state.read, true);
                let fresh = state
                    .read
                    .token()
                    .is_some_and(|token| !Self::due(&token, now_ms()));
                state.refresh = Some(if ok && fresh {
                    state.failed = 0;
                    Refresh::Ok
                } else {
                    state.failed = state.failed.saturating_add(1);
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

/// Holds `name`'s login while one refresh of it runs, against every other
/// proxy of this computer: a refresh token may be used once only, so one that
/// waited here reads the login again before it runs. `None` when the lock file
/// cannot be had, and then nothing is refreshed.
pub(crate) fn refresh_lock(name: &str) -> Option<std::fs::File> {
    let state = vendetta_protocol_rt::state_directory();
    let path = state.join(format!("{name}-refresh.lock"));
    let locked = std::fs::create_dir_all(&state).and_then(|()| {
        let file = (std::fs::OpenOptions::new().append(true).create(true)).open(&path)?;
        file.lock()?;
        Ok(file)
    });
    locked
        .inspect_err(|error| eprintln!("vendetta-claude-proxy: {}: {error}", path.display()))
        .ok()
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
            parse(br#"{"claudeAiOauth":{"accessToken":"a-b","expiresAt":5,"refreshToken":"r"}}"#);
        let token = token.login().unwrap();
        assert_eq!((token.access.as_str(), token.expires_ms), ("a-b", Some(5)));
        assert!(parse(b"{}").is_none());
        assert!(parse(br#"{"claudeAiOauth":{"accessToken":""}}"#).is_none());
        // Not a token, and a file caught half written: not known.
        for odd in [
            &br#"{"claudeAiOauth":{"accessToken":"a\nb"}}"#[..],
            b"{\"claudeAi",
            b"",
        ] {
            assert!(matches!(parse(odd), Kept::Unread));
        }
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

    #[test]
    fn limits_stay_with_their_login_and_go_with_it() {
        use crate::limits::PlanLimits;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        let sign_in = |account: &str, organization: &str, access: &str| {
            let named = serde_json::json!({"oauthAccount": {
                "accountUuid": account, "organizationUuid": organization,
                "emailAddress": format!("{account}@example.com")}});
            std::fs::write(directory.path().join(".claude.json"), named.to_string()).unwrap();
            write(&path, access, now_ms() + 3_600_000);
        };
        let login = Login::new(path.clone(), "/bin/false".into(), None);
        let weekly = |used: &str, reset: &str| {
            [("utilization", used), ("reset", reset)].map(|(what, value)| {
                let name = format!("anthropic-ratelimit-unified-7d-{what}");
                (name, value.as_bytes().to_vec())
            })
        };
        let used = |limits: &PlanLimits| {
            limits.belong_to(login.account().unwrap(), 10);
            (limits.all().iter().map(|limit| limit.used_percent)).collect::<Vec<_>>()
        };
        let restart = |limits: &PlanLimits| {
            let kept = serde_json::to_string(&limits.heard()).unwrap();
            PlanLimits::new(serde_json::from_str(&kept).unwrap())
        };

        sign_in("a", "own", "first");
        let limits = PlanLimits::default();
        assert!(used(&limits).is_empty());
        limits.learn(&weekly("0.9", "9000"), 1);
        // Claude renewed the token: still the same login, over a restart too.
        write(&path, "renewed", now_ms() + 7_200_000);
        assert_eq!(used(&limits), [90.0]);
        assert_eq!(used(&restart(&limits)), [90.0]);
        // Caught half written, it is not known to be another.
        std::fs::write(directory.path().join(".claude.json"), "{\"oau").unwrap();
        assert_eq!((login.account(), login.email()), (None, None));

        sign_in("b", "own", "other");
        assert_eq!(login.email().as_deref(), Some("b@example.com"));
        assert!(used(&restart(&limits)).is_empty());
        assert!(used(&limits).is_empty());
        // The keychain may still give the first login's token for a while.
        let settled = 10 + KEYCHAIN_AGAIN.as_millis() as i64;
        limits.learn(&weekly("0.9", "9000"), settled - 1);
        assert!(used(&limits).is_empty());
        // Its own, though they reset sooner than the other's.
        limits.learn(&weekly("0.1", "5000"), settled);
        assert_eq!(used(&limits), [10.0]);
        // The same account in another organization is on another plan.
        sign_in("b", "team", "third");
        assert!(used(&limits).is_empty());
        limits.learn(&weekly("0.1", "5000"), settled);
        assert_eq!(used(&limits), [10.0]);

        // A login synced from another computer isn't the one here.
        login.set_synced(Synced::Follower(login.file_token()));
        assert!(used(&limits).is_empty());
        login.set_synced(Synced::Off);
        assert!(used(&limits).is_empty());
        limits.learn(&weekly("0.1", "5000"), settled);
        assert_eq!(used(&limits), [10.0]);
        std::fs::remove_file(&path).unwrap();
        assert!(used(&limits).is_empty(), "signed out");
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
    fn two_proxies_of_one_computer_refresh_a_login_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        write(&path, "old", now_ms() + 60_000);
        let count = directory.path().join("count");
        let new = directory.path().join("new");
        write(&new, "new", now_ms() + 3_600_000);
        let claude = stand_in(
            directory.path(),
            &format!(
                "echo x >> '{}'; sleep 0.5; cp '{}' '{}'",
                count.display(),
                new.display(),
                path.display()
            ),
        );
        let [first, second] =
            [(); 2].map(|()| Arc::new(Login::new(path.clone(), claude.clone(), None)));
        first.start_refresh();
        second.start_refresh();
        for login in [first, second] {
            assert_eq!(login.for_request().unwrap().access, "new");
            let deadline = Instant::now() + Duration::from_secs(20);
            while login.status().1 != Some(Refresh::Ok) {
                assert!(Instant::now() < deadline, "{:?}", login.status().1);
                thread::sleep(Duration::from_millis(20));
            }
        }
        assert_eq!(std::fs::read_to_string(&count).unwrap().lines().count(), 1);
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
    fn an_idle_reserve_is_renewed_as_it_expires_and_ever_more_rarely_while_that_fails() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        // Due for a request, yet not for a reserve.
        write(&path, "old", now_ms() + 4 * 60_000);
        let count = directory.path().join("count");
        let claude = stand_in(
            directory.path(),
            &format!("echo x >> '{}'; exit 1", count.display()),
        );
        let runs = || std::fs::read_to_string(&count).map_or(0, |text| text.lines().count());
        let mut login = Login::new(path.clone(), claude, None);
        login.retry = Duration::from_millis(200);
        let login = Arc::new(login);
        login.keep_ready();
        assert_eq!((login.status().1, runs()), (None, 0));

        write(&path, "old", now_ms().saturating_sub(1000));
        let mut at = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while at.len() < 3 {
            assert!(Instant::now() < deadline, "tried {} times", at.len());
            login.keep_ready();
            if runs() > at.len() && login.status().1 == Some(Refresh::Failed) {
                // When it began: how long one takes varies.
                at.push(login.state.lock().unwrap().tried.unwrap().1);
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(at[1] - at[0] >= login.retry, "tried again too soon");
        assert!(at[2] - at[1] >= login.retry * 3, "it does not wait longer");
    }

    #[test]
    fn a_login_in_the_keychain_serves_and_the_one_that_lasts_longer_wins() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        // As Claude leaves the file on a Mac: other logins, none of its own.
        std::fs::write(&path, r#"{"mcpOAuth":{}}"#).unwrap();
        let item = directory.path().join("item");
        write(&item, "keychain", now_ms() + 3_600_000);
        let security = directory.path().join("security");
        std::fs::write(
            &security,
            format!(
                "#!/bin/sh\n[ \"$*\" = 'find-generic-password -s {KEYCHAIN_ITEM} -w' ] || exit 44\ncat '{}'\n",
                item.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
        let login = |locked| {
            Login::new(path.clone(), "/bin/false".into(), None).with_keychain(Some(Keychain {
                security: security.clone(),
                locked,
            }))
        };
        assert!(
            login(|| Some(true)).current().is_none(),
            "read while locked"
        );
        let login = login(|| Some(false));
        assert_eq!(login.current().unwrap().access, "keychain");
        write(&path, "file", now_ms() + 7_200_000);
        assert_eq!(login.current().unwrap().access, "file");
    }

    /// "Signed out" is said only where every place was read and holds none.
    #[test]
    fn signed_out_is_said_only_where_it_looked_and_there_is_none() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        let security = directory.path().join("security");
        let says = |exit: i32, locked: fn() -> Option<bool>| {
            std::fs::write(&security, format!("#!/bin/sh\nexit {exit}\n")).unwrap();
            std::fs::set_permissions(&security, std::fs::Permissions::from_mode(0o755)).unwrap();
            let login = Login::new(path.clone(), "/bin/false".into(), None);
            let login = login.with_keychain(Some(Keychain {
                security: security.clone(),
                locked,
            }));
            assert!(login.status().0.is_none());
            login.signed_out()
        };
        let open: fn() -> Option<bool> = || Some(false);
        assert!(says(44, open), "no file, no item");
        assert!(!says(1, open), "the keychain did not answer");
        assert!(!says(44, || Some(true)), "locked");
        assert!(!says(44, || None), "not known whether locked");
        std::fs::write(&path, r#"{"claudeAiOauth":{"acc"#).unwrap();
        assert!(!says(44, open), "a file half written");
        std::fs::write(&path, r#"{"mcpOAuth":{}}"#).unwrap();
        assert!(says(44, open), "a file without its login");

        // Beside a file alone; one that follows a synced login has not looked.
        let login = Login::new(path.clone(), "/bin/false".into(), None);
        assert!(login.status().0.is_none());
        assert!(login.signed_out());
        login.set_synced(Synced::Follower(None));
        assert!(!login.signed_out());
    }

    #[test]
    fn behind_a_locked_keychain_claude_is_not_run() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(".credentials.json");
        write(&path, "file", now_ms() + 1_000);
        for (locked, runs) in [(true, false), (false, true)] {
            let login = Login::new(path.clone(), "/bin/false".into(), None);
            let login = Arc::new(login.with_keychain(Some(Keychain {
                security: "/bin/false".into(),
                locked: if locked {
                    || Some(true)
                } else {
                    || Some(false)
                },
            })));
            login.keep_ready();
            assert_eq!(login.status().1.is_some(), runs, "locked: {locked}");
        }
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
