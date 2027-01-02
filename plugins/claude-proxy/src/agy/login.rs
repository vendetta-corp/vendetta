//! The admin's Antigravity login as `agy` keeps it: in the keyring (the
//! Secret Service item `service=gemini username=antigravity`, read with
//! `secret-tool`) or, without one, in its token file
//! (`~/.gemini/antigravity-cli/antigravity-oauth-token`). Both hold the same
//! JSON; only the Google access token and its expiry are read. Only the
//! admin's own agy refreshes it (`agy usage --json`, which refreshes and
//! saves an expiring token), never this plugin. The token stays in this
//! process's memory; nothing here logs it.

use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol_rt::child::LastingChild;

pub use crate::token::{Kept, Refresh, now_ms};

/// Refreshed once within this much of the expiry: Google's tokens last an
/// hour, and agy refreshes one only within five minutes of it.
pub const WINDOW_MS: u64 = 4 * 60 * 1000;
/// How long a request waits for a refresh another request started.
pub const WAIT: Duration = Duration::from_secs(30);
/// A refresh, or a keyring read, that takes longer is killed.
pub const DEADLINE: Duration = Duration::from_secs(60);
const KEYRING_READ: Duration = Duration::from_secs(10);
/// A keyring login is read again at most this often, and after a refresh.
const KEYRING_AGAIN: Duration = Duration::from_secs(30);
/// agy's token file, under the home folder.
pub const TOKEN_FILE: &str = ".gemini/antigravity-cli/antigravity-oauth-token";
/// The keyring item's attributes.
pub const KEYRING: [(&str, &str); 2] = [("service", "gemini"), ("username", "antigravity")];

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

/// Where the login is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The keyring, read with this `secret-tool`.
    Keyring(PathBuf),
    File(PathBuf),
    /// Where agy keeps it: the keyring, else the file.
    Either(PathBuf, PathBuf),
}

/// An RFC 3339 time (`2026-12-09T08:51:53.199+02:00`, or `Z`) in
/// milliseconds since the epoch.
pub fn rfc3339_ms(text: &str) -> Option<u64> {
    let (date, rest) = text.split_once('T')?;
    let mut parts = date.splitn(3, '-').map(str::parse::<i64>);
    let (year, month, day) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    let zone_at = rest.find(['Z', 'z', '+', '-'])?;
    let (clock, zone) = rest.split_at(zone_at);
    let (whole, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut clock = whole.splitn(3, ':').map(str::parse::<i64>);
    let (hour, minute, second) = (
        clock.next()?.ok()?,
        clock.next()?.ok()?,
        clock.next()?.ok()?,
    );
    let millis = format!("{fraction:0<3}")
        .get(..3)
        .and_then(|digits| digits.parse::<i64>().ok())?;
    let offset = match zone {
        "Z" | "z" => 0,
        _ => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (hours, minutes) = zone[1..].split_once(':')?;
            sign * (hours.parse::<i64>().ok()? * 60 + minutes.parse::<i64>().ok()?) * 60
        }
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let of_cycle = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    let days = era * 146_097 + of_cycle - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(seconds * 1000 + millis).ok()
}

/// The login in agy's JSON: the access token and its expiry. Its refresh
/// token and email are never read into a value.
pub fn parse(bytes: &[u8]) -> Kept<Token> {
    #[derive(serde::Deserialize)]
    struct Stored {
        token: Option<Inner>,
    }
    #[derive(serde::Deserialize)]
    struct Inner {
        access_token: Option<String>,
        expiry: Option<String>,
    }
    let Ok(stored) = serde_json::from_slice::<Stored>(bytes) else {
        return Kept::Unread;
    };
    let Some(inner) = stored.token else {
        return Kept::None;
    };
    match inner.access_token {
        Some(access) if access.is_empty() => Kept::None,
        None => Kept::None,
        Some(access) if access.len() <= 16384 && access.bytes().all(|b| b.is_ascii_graphic()) => {
            Kept::Login(Token {
                expires_ms: inner.expiry.as_deref().and_then(rfc3339_ms),
                access,
            })
        }
        Some(_) => Kept::Unread,
    }
}

/// The login in the keyring's item, read with `secret-tool lookup`, bounded.
/// That fails alike with no item and with a keyring that stayed locked;
/// `search` lists a locked item too, so one that lists nothing found none.
fn read_keyring(secret_tool: &Path) -> Kept<Token> {
    let ask = |how: &[&str]| {
        let mut command = Command::new(secret_tool);
        command.args(how);
        for (key, value) in KEYRING {
            command.args([key, value]);
        }
        read_secret(&mut command)
    };
    match ask(&["lookup"]) {
        Ok(bytes) => parse(&bytes),
        Err(Some(1)) if ask(&["search", "--all"]).is_ok_and(|listed| listed.is_empty()) => {
            Kept::None
        }
        Err(_) => Kept::Unread,
    }
}

/// What `command`, a keyring's own tool, prints, if it succeeds in time; else
/// what it exited with, if it did.
pub(crate) fn read_secret(command: &mut Command) -> Result<Vec<u8>, Option<i32>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| None)?;
    let mut stdout = child.stdout.take().ok_or(None)?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut stdout, &mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + KEYRING_READ;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let bytes = reader.join();
    match status {
        Some(status) if status.success() => bytes.ok().and_then(Result::ok).ok_or(None),
        status => Err(status.and_then(|status| status.code())),
    }
}

#[derive(Default)]
struct Read {
    /// A file's identity, or when the keyring was read.
    key: Option<(u64, i64, i64, u64)>,
    at: Option<Instant>,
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
    source: Source,
    agy: PathBuf,
    state: Mutex<State>,
    done: Condvar,
    /// When a request last asked for the token: refreshed ahead only while in use.
    used_ms: std::sync::atomic::AtomicU64,
}

impl Login {
    pub fn new(source: Source, agy: PathBuf) -> Self {
        Self {
            source,
            agy,
            state: Mutex::new(State::default()),
            done: Condvar::new(),
            used_ms: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn reread(source: &Source, read: &mut Read, force: bool) {
        match source {
            Source::File(path) => {
                let key = std::fs::metadata(path)
                    .ok()
                    .map(|meta| (meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.size()));
                if !force && key.is_some() && key == read.key {
                    return;
                }
                read.key = key;
                read.token = Kept::in_file(path, parse);
            }
            Source::Keyring(secret_tool) | Source::Either(secret_tool, _) => {
                if !force && read.at.is_some_and(|at| at.elapsed() < KEYRING_AGAIN) {
                    return;
                }
                read.at = Some(Instant::now());
                read.token = read_keyring(secret_tool);
                if let (None, Source::Either(_, path)) = (read.token.login(), source) {
                    match Kept::in_file(path, parse) {
                        Kept::None => {}
                        // Only where both have none is there none.
                        other => read.token = other,
                    }
                }
            }
        }
    }

    /// The token, read again when it may have changed.
    pub fn current(&self) -> Option<Token> {
        let mut state = self.state.lock().unwrap();
        Self::reread(&self.source, &mut state.read, false);
        state.read.token.login().cloned()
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

    /// Runs the admin's agy once for the current expiry, on its own thread.
    pub fn start_refresh(self: &Arc<Self>) {
        let due;
        {
            let mut state = self.state.lock().unwrap();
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
            .name("agy-refresh".into())
            .spawn(move || {
                let ok = crate::token::refresh_lock("agy").is_some_and(|_lock| {
                    let mut state = login.state.lock().unwrap();
                    Self::reread(&login.source, &mut state.read, true);
                    let renewed =
                        (state.read.token.login()).is_some_and(|token| token.expires_ms != due);
                    drop(state);
                    // Another proxy renewed it while this one waited.
                    renewed || run_refresh(&login.agy, matches!(login.source, Source::File(_)))
                });
                let mut state = login.state.lock().unwrap();
                Self::reread(&login.source, &mut state.read, true);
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

/// What a refresh's agy must not inherit: a target's routing to a proxy.
pub const TARGET_ENVIRONMENT: [&str; 3] = [
    "CLOUD_CODE_URL",
    "USER_INFO_OVERRIDE_URL",
    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
];

/// `agy usage --json` in an empty private folder, until it ends or
/// [`DEADLINE`] passes; its output is never read. agy refreshes an expiring
/// login before it asks for the usage, and saves it where it keeps it.
fn run_refresh(agy: &Path, file: bool) -> bool {
    let folder = vendetta_protocol_rt::state_directory().join("agy-proxy-refresh");
    if std::fs::create_dir_all(&folder).is_err() {
        return false;
    }
    let _ = std::fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let mut command = Command::new(agy);
    command
        .args(["usage", "--json"])
        .current_dir(&folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in TARGET_ENVIRONMENT {
        command.env_remove(name);
    }
    if file {
        command.env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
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

    #[test]
    fn the_login_is_the_access_token_and_its_expiry() {
        let stored = br#"{"token":{"access_token":"ya29.real","token_type":"Bearer",
            "refresh_token":"never-read","expiry":"2026-12-09T08:51:53.199661553+02:00",
            "expires_in":3599},"auth_method":"consumer","id_token_email":"never-read"}"#;
        let token = parse(stored);
        let token = token.login().unwrap();
        assert_eq!(token.access, "ya29.real");
        assert_eq!(token.expires_ms, Some(1_796_799_113_199));
        assert!(!format!("{token:?}").contains("ya29.real"));
        assert!(parse(br#"{"access_token":"legacy"}"#).is_none());
        // Not a token, and a file caught half written: not known.
        for odd in [&br#"{"token":{"access_token":"has space"}}"#[..], b"{\"tok"] {
            assert!(matches!(parse(odd), Kept::Unread));
        }
        assert_eq!(rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339_ms("2030-01-01T00:00:00Z"), Some(1_893_456_000_000));
        assert_eq!(
            rfc3339_ms("2030-01-01T02:00:00.5+02:00"),
            Some(1_893_456_000_500)
        );
        assert_eq!(rfc3339_ms("2030-13-01T00:00:00Z"), None);
    }

    /// A keyring that lists no item has no login, as a file that is not
    /// there; one that is locked, or can't be asked, says nothing of it.
    #[test]
    fn a_login_that_could_not_be_read_is_not_none() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("antigravity-oauth-token");
        // `lookup` fails alike each time; `search` tells them apart.
        let keyring = |name: &str, search: &str| {
            let tool = directory.path().join(name);
            let script = format!("#!/bin/sh\n[ \"$1\" = search ] || exit 1\n{search}\n");
            std::fs::write(&tool, script).unwrap();
            std::fs::set_permissions(&tool, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
            tool
        };
        let empty = keyring("empty", "exit 0");
        let locked = keyring(
            "locked",
            "echo '[/org/freedesktop/secrets/collection/login/1]'",
        );
        let broken = keyring("broken", "exit 1");
        let signed_out = |source| {
            let login = Login::new(source, "/bin/false".into());
            assert!(login.status().0.is_none());
            login.signed_out()
        };
        assert!(signed_out(Source::File(path.clone())));
        assert!(signed_out(Source::Keyring(empty.clone())));
        assert!(signed_out(Source::Either(empty.clone(), path.clone())));
        for unread in [locked, broken, directory.path().join("missing")] {
            assert!(!signed_out(Source::Keyring(unread.clone())));
            assert!(!signed_out(Source::Either(unread, path.clone())));
        }
        // The file is there, half written: that login may be the one.
        std::fs::write(&path, "{\"tok").unwrap();
        assert!(!signed_out(Source::Either(empty, path)));
    }
}
