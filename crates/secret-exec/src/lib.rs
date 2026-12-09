//! What `vendetta secret exec` and `vendetta secret save --from` run (docs/dev/plans/secrets.md,
//! "Agents"): a command given secret values without them entering its arguments or its
//! output, and a command whose output becomes a value without being shown. The CLI gets the
//! values from the worker (`secret_reveal`) and hands them here; this crate never talks to
//! the worker.
//!
//! ```no_run
//! use vendetta_secret_exec::{Error, Exec, Secret, exit_with};
//!
//! fn release(token: Secret, kubeconfig: Secret) -> Result<(), Error> {
//!     let status = Exec::new("gh", ["release", "create", "v1.2"])
//!         .env("GH_TOKEN", token)
//!         .file("KUBECONFIG", kubeconfig)
//!         .run()?;
//!     exit_with(status)
//! }
//! ```
//!
//! - [`Exec`]: `--env NAME` puts the value in the variable; `--stdin` writes it, exactly, to
//!   the command's stdin and closes it; `--file NAME` writes it to a 0600 file in this
//!   process's [`PrivateDir`] and puts the file's path in the variable. The command's stdout
//!   and stderr pass through a [`Redactor`] to this process's (or [`Exec::output`]'s sinks).
//!   The directory is removed as soon as the command exits. Signals another process sends
//!   this one are forwarded to the command; the terminal's reach it directly. On Linux the
//!   command gets SIGTERM if this process dies, or the thread that called `run`. This
//!   process makes no core dump and, on Linux, is not dumpable from the start of `run`.
//!   Output ending in a possible start of a value is held until more comes, so such a
//!   prompt shows late. [`Exec::run`] returns the command's status once its output has
//!   ended; [`exit_with`] exits with it, a signal included.
//! - [`Capture`]: runs a command and returns its stdout as a [`Secret`] (at most
//!   [`MAX_VALUE`], trailing line breaks dropped), never printed. Its stderr is held and
//!   printed with the value redacted once it exits.
//! - [`read_secret`]: a value piped to `save` on stdin, with the same limits.
//! - [`read_hidden`]: a line typed at the terminal with echo off: the owner's answer to an
//!   ask from `vendetta secret decide`.
//! - [`sweep_stale`]: removes the private directories of CLIs that are gone (a SIGKILLed
//!   one leaves its directory); the worker runs it at start and every minute.
//! - [`Redactor`] and [`redact`]: stream-safe redaction of values and their base64, usable
//!   on their own.
//!
//! Values live in buffers zeroed when dropped: [`Secret`], the redactor's held bytes and
//! automaton, the read buffers, the files' contents in memory. One copy is not: std's
//! [`std::process::Command`] copies `--env` values into its own buffers, freed without
//! zeroing when the command has started. Nothing here prints, logs, or puts a value in an
//! error.

mod dir;
mod hidden;
mod redact;
mod run;
mod signals;

#[cfg(test)]
mod tests;

pub use dir::{PrivateDir, secrets_root, sweep_stale, sweep_stale_in};
pub use hidden::read_hidden;
pub use redact::{MARKER, Patterns, Redactor, redact};
pub use run::{Capture, Exec, read_secret};
pub use signals::exit_with;
pub use vendetta_protocol::secrets::MAX_VALUE;

use std::{fmt, io, path::PathBuf, process::ExitStatus};
use vendetta_protocol::secrets::SecretValue;
use zeroize::Zeroizing;

/// A value, in a buffer zeroed when dropped. `Debug` shows only its length.
pub struct Secret(pub(crate) Zeroizing<Vec<u8>>);

impl Secret {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The value as text, moved out without a copy, for a `secret_save` field; the caller
    /// then holds it. `None` (and the value zeroed) when it is not UTF-8.
    pub fn into_string(mut self) -> Option<String> {
        std::str::from_utf8(&self.0).ok()?;
        String::from_utf8(std::mem::take(&mut *self.0)).ok()
    }
}

impl From<Vec<u8>> for Secret {
    fn from(bytes: Vec<u8>) -> Self {
        Self::new(bytes)
    }
}

impl From<String> for Secret {
    fn from(text: String) -> Self {
        Self::new(text.into_bytes())
    }
}

/// From `secret_reveal`'s answer, without a copy.
impl From<SecretValue> for Secret {
    fn from(value: SecretValue) -> Self {
        Self::from(value.into_inner())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "Secret({} bytes)", self.0.len())
    }
}

/// Why a command was not run or its value not taken. Never holds a value.
#[derive(Debug)]
pub enum Error {
    /// A variable name that is not letters, digits, and underscores, starting with no digit.
    Name(String),
    /// A variable named twice among `--env` and `--file`.
    Duplicate(String),
    /// More than one `--stdin`.
    Stdin,
    /// An `--env` value with a NUL byte, which no environment holds.
    Nul(String),
    /// A value, or a captured output, over [`MAX_VALUE`]: what it was for.
    TooLarge(String),
    /// No `$XDG_RUNTIME_DIR` for `--file`.
    NoRuntimeDirectory,
    /// The private directories' root is not this user's alone.
    Unsafe(PathBuf),
    /// Creating or writing the private directory, or waiting for the command, failed.
    Io(io::Error),
    /// The command could not start (`NotFound`, `PermissionDenied`, ...).
    Spawn(io::Error),
    /// A captured command failed.
    Exited(ExitStatus),
    /// A captured command printed nothing, or no value was given.
    Empty,
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => write!(out, "{name:?} is not a variable name"),
            Self::Duplicate(name) => write!(out, "{name} is given twice"),
            Self::Stdin => write!(out, "only one value can go on stdin"),
            Self::Nul(name) => write!(
                out,
                "{name}'s value has a NUL byte, which no environment variable holds"
            ),
            Self::TooLarge(what) => write!(out, "{what} is over {MAX_VALUE} bytes"),
            Self::NoRuntimeDirectory => write!(out, "XDG_RUNTIME_DIR is needed for --file"),
            Self::Unsafe(path) => write!(
                out,
                "{} must be your own directory, not a symlink, and closed to others (mode 0700)",
                path.display()
            ),
            Self::Io(error) => write!(out, "{error}"),
            Self::Spawn(error) => write!(out, "the command did not start: {error}"),
            Self::Exited(status) => write!(out, "the command failed ({status})"),
            Self::Empty => write!(out, "the value is empty"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) | Self::Spawn(error) => Some(error),
            _ => None,
        }
    }
}

/// A variable name: `[A-Za-z_][A-Za-z0-9_]*`, which also makes a safe file name.
pub fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
