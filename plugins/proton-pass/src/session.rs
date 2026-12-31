//! The plugin's own pass-cli session, set up as `pass-cli-agent` sets up the
//! agents' shared one: its own session directories under Vendetta's state,
//! the keyring backend (over D-Bus on Linux) and nothing else, the login
//! keyring checked unlocked first, `info` before work, and, only when pass-cli
//! says the session is missing or expired, a fresh directory logged in with
//! the token from the GNOME keyring or the macOS login keychain (passed in the
//! environment, never argv). It never logs out, never logs in any other way,
//! and never changes a backend.

use crate::{
    fault::{self, Fault},
    run::{self, Failure, Output, Run},
};
use sha2::{Digest, Sha256};
use std::os::unix::ffi::OsStringExt;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{Duration, Instant, SystemTime},
};
use vendetta_protocol::secrets::ErrorCode;
use zeroize::Zeroizing;

/// How long a good `info` covers the calls after it.
const VERIFIED_FOR: Duration = Duration::from_secs(10);
/// A token that failed to log in is not tried again sooner, unless the
/// keyring's token changed.
const LOGIN_BACKOFF: Duration = Duration::from_secs(60);
const COMMAND: Duration = Duration::from_secs(20);
const LOGIN: Duration = Duration::from_secs(45);
const KEYRING: Duration = Duration::from_secs(5);
/// Old session directories nothing points at go after this.
const PRUNE_AFTER: Duration = Duration::from_secs(7 * 24 * 3600);
/// `security`'s exit for an item that is not there (`errSecItemNotFound`).
const NO_ITEM: i32 = 44;
const CURRENT: &str = "current";
const PREFIX: &str = "session-";
/// What the plugin's own environment never passes to pass-cli: the key
/// backend, session, token, and reason are the plugin's to set.
const CLEARED_PREFIX: &str = "PROTON_PASS_";
const CLEARED: [&str; 1] = ["PASS_LOG_LEVEL"];
/// pass-cli's limit on a reason, in characters.
const MAX_REASON: usize = 300;

/// The programs the plugin runs, each an argv prefix, and the environment
/// they start from.
pub struct Tools {
    pub pass_cli: Vec<OsString>,
    pub keyring: Keyring,
    pub base_env: Vec<(OsString, OsString)>,
}

/// Where the token is kept, and how it is read.
// Each system makes one of the two; the tests make both everywhere.
#[allow(dead_code)]
pub enum Keyring {
    /// The Secret Service (GNOME keyring) over D-Bus.
    SecretService {
        secret_tool: Vec<OsString>,
        busctl: Vec<OsString>,
    },
    /// The macOS login keychain, through `security`.
    Keychain {
        security: Vec<OsString>,
        /// Whether it is locked, asked without a dialog; none when it cannot tell.
        locked: fn() -> Option<bool>,
    },
}

impl Keyring {
    fn here() -> Self {
        #[cfg(target_os = "macos")]
        return Self::Keychain {
            security: vec!["/usr/bin/security".into()],
            locked: vendetta_protocol_rt::keychain::locked,
        };
        #[cfg(not(target_os = "macos"))]
        Self::SecretService {
            secret_tool: vec!["secret-tool".into()],
            busctl: vec!["busctl".into()],
        }
    }
}

impl Tools {
    /// For the plugin: `pass_cli` as configured, the keyring's tools from
    /// PATH, and this process's environment without pass-cli's settings, with
    /// the session bus filled in when it lacks one.
    pub fn new(pass_cli: PathBuf) -> Self {
        Self {
            pass_cli: vec![pass_cli.into()],
            keyring: Keyring::here(),
            base_env: base_environment(std::env::vars_os()),
        }
    }
}

/// `variables` without pass-cli's settings, and with this user's session
/// bus and runtime directory when they name none and the bus is there.
pub fn base_environment(
    variables: impl Iterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut out: Vec<(OsString, OsString)> = variables
        .filter(|(key, _)| {
            let key = key.to_string_lossy();
            !key.starts_with(CLEARED_PREFIX) && !CLEARED.contains(&key.as_ref())
        })
        .collect();
    let named = |out: &[(OsString, OsString)], name: &str| out.iter().any(|(key, _)| key == name);
    // SAFETY: getuid has no failure mode.
    let uid = unsafe { libc::getuid() };
    let runtime = format!("/run/user/{uid}");
    if !named(&out, "DBUS_SESSION_BUS_ADDRESS") {
        use std::os::unix::fs::FileTypeExt;
        let bus = format!("{runtime}/bus");
        if fs::symlink_metadata(&bus)
            .is_ok_and(|meta| meta.file_type().is_socket() && meta.uid() == uid)
        {
            out.push((
                "DBUS_SESSION_BUS_ADDRESS".into(),
                format!("unix:path={bus}").into(),
            ));
        }
    }
    if !named(&out, "XDG_RUNTIME_DIR") && Path::new(&runtime).is_dir() {
        out.push(("XDG_RUNTIME_DIR".into(), runtime.into()));
    }
    out
}

/// A reason as pass-cli takes it: one line, at most 300 characters, never empty.
pub fn reason_text(reason: &str) -> String {
    let line: String = reason
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let line = line.trim();
    let line = if line.is_empty() { "Vendetta" } else { line };
    line.chars().take(MAX_REASON).collect()
}

/// A pass-cli command: its arguments, the reason pass-cli records for an
/// item's access, what goes on its stdin, and how much it may print.
pub struct Command<'a> {
    pub args: &'a [OsString],
    pub reason: Option<&'a str>,
    pub stdin: Option<&'a [u8]>,
    pub stdout_limit: usize,
}

enum Info {
    Ready(Option<String>),
    SignedOut,
}

struct LoginFailure {
    at: Instant,
    token: [u8; 32],
    fault: Fault,
}

pub struct Session {
    root: PathBuf,
    pub(crate) tools: Tools,
    keyring: Vec<(String, String)>,
    verified: Option<Instant>,
    verified_for: Duration,
    account: Option<String>,
    failed_login: Option<LoginFailure>,
}

impl Session {
    /// `root` is the plugin's private folder; `keyring` the attributes the
    /// token is stored under.
    pub fn new(root: PathBuf, tools: Tools, keyring: Vec<(String, String)>) -> Self {
        Self {
            root,
            tools,
            keyring,
            verified: None,
            verified_for: VERIFIED_FOR,
            account: None,
            failed_login: None,
        }
    }

    /// As made, checking the session with `info` again once `every` passed.
    #[cfg(test)]
    pub fn checking_every(mut self, every: Duration) -> Self {
        self.verified_for = every;
        self
    }

    /// The signed-in account's name, once a session answered `info`.
    pub fn account(&self) -> Option<&str> {
        self.account.as_deref()
    }

    /// The session directory to run commands in, checked with `info` (unless
    /// one was just now and `fresh` is false), logged in anew when pass-cli
    /// says it ended.
    pub fn ensure(
        &mut self,
        fresh: bool,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<PathBuf, Fault> {
        if !fresh
            && self
                .verified
                .is_some_and(|at| at.elapsed() < self.verified_for)
            && let Some(dir) = self.current()?
        {
            return Ok(dir);
        }
        self.verified = None;
        vendetta_protocol_rt::private_state_directory(&self.root)
            .map_err(|_| Fault::failed("the plugin's state folder is not private"))?;
        self.check_keyring(deadline, stop)?;
        if let Some(dir) = self.current()? {
            match self.info(&dir, deadline, stop)? {
                Info::Ready(account) => {
                    self.account = account;
                    self.verified = Some(Instant::now());
                    return Ok(dir);
                }
                Info::SignedOut => {}
            }
        }
        self.login(deadline, stop)
    }

    /// Runs `command` with pass-cli in session `dir`. A program that ran
    /// answers `Ok`, its success or failure in the output.
    pub fn pass(
        &self,
        dir: &Path,
        command: &Command<'_>,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Output, Fault> {
        let mut env = self.env(dir);
        if let Some(reason) = command.reason {
            env.push((
                "PROTON_PASS_AGENT_REASON".into(),
                reason_text(reason).into(),
            ));
        }
        self.run_pass(
            command.args,
            &env,
            command.stdin,
            command.stdout_limit,
            deadline.min(Instant::now() + COMMAND),
            stop,
        )
    }

    fn run_pass(
        &self,
        args: &[OsString],
        env: &[(OsString, OsString)],
        stdin: Option<&[u8]>,
        stdout_limit: usize,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Output, Fault> {
        let argv: Vec<OsString> = self.tools.pass_cli.iter().chain(args).cloned().collect();
        run::run(Run {
            argv: &argv,
            env,
            stdin,
            stdout_limit,
            deadline,
            stop,
        })
        .map_err(|failure| match failure {
            Failure::Start => fault::NOT_INSTALLED,
            Failure::TimedOut => fault::TIMED_OUT,
            Failure::Stopped => fault::STOPPED,
            Failure::TooLarge => fault::TOO_LARGE,
            Failure::Io => Fault::failed("pass-cli could not be run"),
        })
    }

    /// pass-cli's environment for session `dir`: the keyring backend over
    /// D-Bus, always.
    fn env(&self, dir: &Path) -> Vec<(OsString, OsString)> {
        let mut env = self.tools.base_env.clone();
        env.extend([
            ("PROTON_PASS_KEY_PROVIDER".into(), "keyring".into()),
            ("PROTON_PASS_LINUX_KEYRING".into(), "dbus".into()),
            ("PROTON_PASS_SESSION_DIR".into(), dir.as_os_str().to_owned()),
        ]);
        env
    }

    fn has_bus(&self) -> bool {
        self.tools
            .base_env
            .iter()
            .any(|(key, value)| key == "DBUS_SESSION_BUS_ADDRESS" && !value.is_empty())
    }

    /// The login keyring, unlocked: only a `true` answer is `locked`.
    fn check_keyring(&self, deadline: Instant, stop: &AtomicBool) -> Result<(), Fault> {
        let is_locked = Fault::new(ErrorCode::Locked, "the login keyring is locked; unlock it");
        let busctl = match &self.tools.keyring {
            Keyring::SecretService { busctl, .. } => busctl,
            Keyring::Keychain { locked, .. } => {
                return match locked() {
                    Some(false) => Ok(()),
                    Some(true) => Err(is_locked),
                    None => Err(Fault::failed("the login keychain is unreachable")),
                };
            }
        };
        let unreachable = Fault::failed("the keyring is unreachable over the session bus");
        if !self.has_bus() {
            return Err(unreachable);
        }
        let mut argv = busctl.clone();
        argv.extend(
            [
                "--user",
                "get-property",
                "org.freedesktop.secrets",
                "/org/freedesktop/secrets/collection/login",
                "org.freedesktop.Secret.Collection",
                "Locked",
            ]
            .map(OsString::from),
        );
        let output = run::run(Run {
            argv: &argv,
            env: &self.tools.base_env,
            stdin: None,
            stdout_limit: 256,
            deadline: deadline.min(Instant::now() + KEYRING),
            stop,
        })
        .map_err(|_| unreachable)?;
        match (
            output.success,
            String::from_utf8_lossy(&output.stdout).trim(),
        ) {
            (true, "b false") => Ok(()),
            (true, "b true") => Err(is_locked),
            _ => Err(unreachable),
        }
    }

    /// The directory `current` points at: a `session-*` folder of the root's own.
    fn current(&self) -> Result<Option<PathBuf>, Fault> {
        let link = self.root.join(CURRENT);
        let unexpected = Fault::failed("the plugin's session pointer is not its own");
        match fs::symlink_metadata(&link) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => Err(unexpected),
            Ok(meta) if meta.file_type().is_symlink() => {
                let target = fs::read_link(&link).map_err(|_| unexpected)?;
                let name = target.to_str().ok_or(unexpected)?;
                if !name.starts_with(PREFIX) || name.contains('/') {
                    return Err(unexpected);
                }
                let dir = self.root.join(name);
                match fs::symlink_metadata(&dir) {
                    Ok(meta) if meta.is_dir() => Ok(Some(dir)),
                    // Gone: a new login makes another.
                    Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
                    _ => Err(unexpected),
                }
            }
            Ok(_) => Err(unexpected),
        }
    }

    fn info(&self, dir: &Path, deadline: Instant, stop: &AtomicBool) -> Result<Info, Fault> {
        let output = self.run_pass(
            &["info".into(), "--output".into(), "json".into()],
            &self.env(dir),
            None,
            64 * 1024,
            deadline.min(Instant::now() + COMMAND),
            stop,
        )?;
        if output.success {
            return Ok(Info::Ready(account(&output.stdout)));
        }
        let diagnostic = output.diagnostic();
        if fault::signed_out_marker(&diagnostic) {
            return Ok(Info::SignedOut);
        }
        Err(fault::classify(&diagnostic, false))
    }

    /// The token, read from the keyring into memory, zeroed when dropped.
    pub(crate) fn token(
        &self,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Zeroizing<String>, Fault> {
        let missing = Fault::new(
            ErrorCode::SignedOut,
            "no Proton Pass token in the keyring; see Proton Pass in docs/plugins.md",
        );
        let refused = Fault::failed(
            "the login keychain did not let `security` read the token; delete the item and store it again, as Proton Pass in docs/plugins.md says",
        );
        let keychain = matches!(self.tools.keyring, Keyring::Keychain { .. });
        let argv = match &self.tools.keyring {
            Keyring::SecretService { secret_tool, .. } => {
                let mut argv = secret_tool.clone();
                argv.push("lookup".into());
                for (name, value) in &self.keyring {
                    argv.push(name.into());
                    argv.push(value.into());
                }
                argv
            }
            Keyring::Keychain { security, .. } => {
                let mut argv = security.clone();
                argv.push("find-generic-password".into());
                for (name, value) in &self.keyring {
                    argv.push(if name == "service" { "-s" } else { "-a" }.into());
                    argv.push(value.into());
                }
                // Prints the password alone.
                argv.push("-w".into());
                argv
            }
        };
        let output = run::run(Run {
            argv: &argv,
            env: &self.tools.base_env,
            stdin: None,
            stdout_limit: 4096,
            deadline: deadline.min(Instant::now() + KEYRING),
            stop,
        })
        .map_err(|failure| match failure {
            Failure::Start => Fault::failed("the keyring's tool could not be started"),
            // It waits on a dialog asking whether `security` may read the item.
            Failure::TimedOut if keychain => refused,
            _ => missing,
        })?;
        let mut output = output;
        if !output.success {
            return Err(if keychain && output.code != Some(NO_ITEM) {
                refused
            } else {
                missing
            });
        }
        let read = Zeroizing::new(std::mem::take(&mut output.stdout));
        let token = std::str::from_utf8(&read).map_err(|_| missing)?.trim();
        if !token.starts_with("pst_")
            || !token.contains("::")
            || token
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(Fault::new(
                ErrorCode::SignedOut,
                "the keyring's Proton Pass token is not one",
            ));
        }
        Ok(Zeroizing::new(token.to_owned()))
    }

    /// A fresh session directory, logged in with the keyring's token, made
    /// `current` once `info` answers in it.
    fn login(&mut self, deadline: Instant, stop: &AtomicBool) -> Result<PathBuf, Fault> {
        let token = self.token(deadline, stop)?;
        let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        if let Some(failed) = &self.failed_login
            && failed.token == hash
            && failed.at.elapsed() < LOGIN_BACKOFF
        {
            return Err(failed.fault);
        }
        let dir = self.fresh_directory()?;
        let mut env = self.env(&dir);
        env.push((
            "PROTON_PASS_PERSONAL_ACCESS_TOKEN".into(),
            token.as_str().into(),
        ));
        drop(token);
        let ran = self.run_pass(
            &["login".into()],
            &env,
            None,
            64 * 1024,
            deadline.min(Instant::now() + LOGIN),
            stop,
        );
        // The copy in the environment goes the way the token did.
        for (_, value) in env {
            drop(Zeroizing::new(value.into_vec()));
        }
        let failure = match ran {
            Ok(output) if output.success => None,
            Ok(output) if fault::classify(&output.diagnostic(), false) == fault::UNREACHABLE => {
                Some(fault::UNREACHABLE)
            }
            Ok(_) => Some(Fault::new(
                ErrorCode::SignedOut,
                "Proton Pass refused the token; make a new one",
            )),
            Err(fault) => Some(fault),
        };
        if let Some(fault) = failure {
            // Never pointed at, so nothing else uses it.
            let _ = fs::remove_dir_all(&dir);
            if fault.code == ErrorCode::SignedOut || fault == fault::UNREACHABLE {
                self.failed_login = Some(LoginFailure {
                    at: Instant::now(),
                    token: hash,
                    fault,
                });
            }
            return Err(fault);
        }
        self.failed_login = None;
        let Info::Ready(account) = self.info(&dir, deadline, stop)? else {
            return Err(Fault::failed("the new Proton Pass session did not answer"));
        };
        self.point_at(&dir)?;
        self.prune(&dir);
        self.account = account;
        self.verified = Some(Instant::now());
        eprintln!("vendetta-proton-pass: signed in with the keyring's token");
        Ok(dir)
    }

    fn fresh_directory(&self) -> Result<PathBuf, Fault> {
        for attempt in 0..16u32 {
            let nanos = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default();
            let dir = self.root.join(format!(
                "{PREFIX}{}-{nanos:x}-{attempt}",
                std::process::id()
            ));
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(dir),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }
        }
        Err(Fault::failed("a session folder could not be made"))
    }

    fn point_at(&self, dir: &Path) -> Result<(), Fault> {
        let name = dir.file_name().unwrap_or(OsStr::new(""));
        let pending = self.root.join(format!("{CURRENT}.new"));
        let _ = fs::remove_file(&pending);
        std::os::unix::fs::symlink(name, &pending)
            .and_then(|()| fs::rename(&pending, self.root.join(CURRENT)))
            .map_err(|_| Fault::failed("the new session could not be kept"))
    }

    /// Removes week-old session folders other than `keep`.
    fn prune(&self, keep: &Path) {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let old = entry.file_name().to_string_lossy().starts_with(PREFIX)
                && path != keep
                && fs::symlink_metadata(&path).is_ok_and(|meta| {
                    meta.is_dir()
                        && meta
                            .modified()
                            .ok()
                            .and_then(|modified| modified.elapsed().ok())
                            .is_some_and(|age| age > PRUNE_AFTER)
                });
            if old {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }
}

/// The account `info --output json` names: the token's name, else the
/// user's email or name.
fn account(stdout: &[u8]) -> Option<String> {
    let info: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    let name = ["personal_access_token_name", "email", "username"]
        .iter()
        .find_map(|key| info[*key].as_str().filter(|text| !text.trim().is_empty()))?;
    let name = name.strip_prefix("[Agent] ").unwrap_or(name);
    Some(
        name.chars()
            .filter(|character| !character.is_control())
            .take(200)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_one_bounded_line() {
        assert_eq!(reason_text(""), "Vendetta");
        assert_eq!(reason_text(" \n\t"), "Vendetta");
        assert_eq!(reason_text("publish\nv1.2"), "publish v1.2");
        assert_eq!(reason_text(&"x".repeat(400)).chars().count(), MAX_REASON);
    }

    #[test]
    fn accounts_read_from_info() {
        assert_eq!(
            account(br#"{"personal_access_token_name": "[Agent] vendetta", "id": "N/A"}"#)
                .as_deref(),
            Some("vendetta")
        );
        assert_eq!(account(br#"{"email": "a@b.c"}"#).as_deref(), Some("a@b.c"));
        assert_eq!(account(b"not json"), None);
    }

    #[test]
    fn the_environment_drops_pass_cli_settings() {
        let env = base_environment(
            [
                ("PATH", "/bin"),
                ("PROTON_PASS_PERSONAL_ACCESS_TOKEN", "pst_x::y"),
                ("PROTON_PASS_KEY_PROVIDER", "fs"),
                ("PASS_LOG_LEVEL", "trace"),
                ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/x"),
                ("XDG_RUNTIME_DIR", "/x"),
            ]
            .into_iter()
            .map(|(key, value)| (key.into(), value.into())),
        );
        let keys: Vec<String> = env
            .iter()
            .map(|(key, _)| key.to_string_lossy().into())
            .collect();
        assert_eq!(
            keys,
            ["PATH", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"]
        );
    }
}
