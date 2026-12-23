//! Credential token sources, command helpers, and HTTP header formatting.

use anyhow::{Result, anyhow, ensure};
use serde::Deserialize;
use std::{
    collections::HashMap,
    ops::ControlFlow,
    process::Stdio,
    sync::{
        Arc, Condvar, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_child::{self as child, Failures, OwnedChild, Pace};

pub mod header;
mod secret_ref;
mod worker;

pub use secret_ref::{DEFAULT_FIELD, SecretRef, SecretSource, service_for, valid_scheme};

/// How long a lookup may take; `VENDETTA_TEST_CREDENTIAL_TIMEOUT_MS` in a test.
const CREDENTIAL_TIMEOUT: Duration = Duration::from_secs(8);

fn credential_timeout() -> Duration {
    vendetta_instance::var("VENDETTA_TEST_CREDENTIAL_TIMEOUT_MS")
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(CREDENTIAL_TIMEOUT, Duration::from_millis)
}
const MAX_CREDENTIAL: usize = 256;
const STOP_INTERVAL: Duration = Duration::from_millis(25);

/// Where a token comes from: an environment variable, a command, or the password manager.
// Deliberately not Debug: command arguments may contain sensitive information.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum TokenSource {
    /// The token in an environment variable.
    Env {
        /// The environment variable that holds the token.
        env: String,
    },
    /// The token a command prints.
    Command {
        /// The command, program and arguments, whose output is the token.
        command: Vec<String>,
    },
    /// `{ secret = "SCHEME://VAULT/ITEM[/FIELD]" }`: read through the worker,
    /// once you confirmed the config naming it.
    Secret {
        /// A password manager item's field: `SCHEME://VAULT/ITEM[/FIELD]`.
        secret: SecretRef,
    },
}

impl TokenSource {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Env { env } => {
                let mut bytes = env.bytes();
                ensure!(
                    bytes
                        .next()
                        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
                        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
                    "Invalid credential environment variable"
                );
            }
            Self::Command { command } => {
                ensure!(
                    command.first().is_some_and(|program| !program.is_empty())
                        && command.iter().all(|argument| !argument.contains('\0')),
                    "Invalid credential command"
                );
            }
            Self::Secret { .. } => {}
        }
        Ok(())
    }

    pub fn load(&self, stop: &AtomicBool) -> Result<String> {
        self.load_with_limits(stop, Instant::now() + credential_timeout(), MAX_CREDENTIAL)
    }

    pub fn load_with_limits(
        &self,
        stop: &AtomicBool,
        deadline: Instant,
        max_bytes: usize,
    ) -> Result<String> {
        self.load_with_environment(stop, deadline, max_bytes, &[])
    }

    /// As [`Self::load_with_limits`], a command running with `environment`
    /// set over the inherited one, such as a session bus address or a
    /// password manager's settings.
    pub fn load_with_environment(
        &self,
        stop: &AtomicBool,
        deadline: Instant,
        max_bytes: usize,
        environment: &[(String, String)],
    ) -> Result<String> {
        check_lookup(stop, deadline)?;
        self.validate()?;
        check_lookup(stop, deadline)?;
        let mut token = match self {
            Self::Env { env } => vendetta_instance::var(env)
                .map_err(|_| anyhow!("Credential environment variable is unavailable"))?,
            Self::Command { command } => {
                load_command_once(command, stop, deadline, max_bytes, environment)?
            }
            Self::Secret { secret } => worker::secret_config(secret, stop, deadline)?,
        };
        check_lookup(stop, deadline)?;
        ensure!(token.len() <= max_bytes, "Credential output exceeds limit");
        let start = token.len() - token.trim_start().len();
        let end = token.trim_end().len();
        ensure!(start < end, "Credential output is empty");
        token.truncate(end);
        if start != 0 {
            token.drain(..start);
        }
        check_lookup(stop, deadline)?;
        Ok(token)
    }
}

fn check_lookup(stop: &AtomicBool, deadline: Instant) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "Credential lookup cancelled");
    ensure!(Instant::now() < deadline, "Credential lookup timed out");
    Ok(())
}

/// A command's load in progress, which later callers of the same command
/// wait for instead of starting their own.
#[derive(Default)]
struct Flight {
    /// The token, or the error's text: errors never hold output.
    result: Mutex<Option<std::result::Result<String, String>>>,
    done: Condvar,
}

vendetta_instance::instance_local! {
    /// Loads in progress, by command and environment.
    static FLIGHTS: LazyLock<Mutex<HashMap<Vec<String>, Arc<Flight>>>> =
        LazyLock::new(Default::default);
}

/// Publishes the leader's result and ends its flight, even on unwinding.
struct Landing<'a> {
    key: &'a [String],
    flight: &'a Flight,
    result: Option<std::result::Result<String, String>>,
}

impl Drop for Landing<'_> {
    fn drop(&mut self) {
        FLIGHTS.lock().unwrap().remove(self.key);
        *self.flight.result.lock().unwrap() = Some(
            self.result
                .take()
                .unwrap_or_else(|| Err("Credential lookup failed".into())),
        );
        self.flight.done.notify_all();
    }
}

/// One load of a command at a time: a caller that finds the same command
/// loading waits for that load's result, within its own deadline, so a slow
/// password manager is asked once, not once per caller.
fn load_command_once(
    argv: &[String],
    stop: &AtomicBool,
    deadline: Instant,
    max_bytes: usize,
    environment: &[(String, String)],
) -> Result<String> {
    // Arguments hold no NUL (`validate`), so it parts them from the environment.
    let mut key = argv.to_vec();
    key.push("\0".into());
    key.extend(
        environment
            .iter()
            .map(|(name, value)| format!("{name}={value}")),
    );
    let (flight, leader) = {
        let mut flights = FLIGHTS.lock().unwrap();
        match flights.get(&key) {
            Some(flight) => (flight.clone(), false),
            None => {
                let flight = Arc::new(Flight::default());
                flights.insert(key.clone(), flight.clone());
                (flight, true)
            }
        }
    };
    if leader {
        let mut landing = Landing {
            key: &key,
            flight: &flight,
            result: None,
        };
        let result = load_command(argv, stop, deadline, max_bytes, environment);
        landing.result = Some(match &result {
            Ok(token) => Ok(token.clone()),
            Err(error) => Err(error.to_string()),
        });
        return result;
    }
    let mut result = flight.result.lock().unwrap();
    loop {
        if let Some(result) = &*result {
            return result.clone().map_err(|error| anyhow!(error));
        }
        check_lookup(stop, deadline)?;
        let wait = STOP_INTERVAL.min(deadline.saturating_duration_since(Instant::now()));
        result = flight.done.wait_timeout(result, wait).unwrap().0;
    }
}

fn load_command(
    argv: &[String],
    stop: &AtomicBool,
    deadline: Instant,
    max_bytes: usize,
    environment: &[(String, String)],
) -> Result<String> {
    let mut command = vendetta_instance::command(&argv[0]);
    command
        .args(&argv[1..])
        .envs(environment.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Inherit the environment, but never invoke an implicit shell or include
    // command arguments or output in diagnostics.
    check_lookup(stop, deadline)?;
    let mut child = OwnedChild::spawn(&mut command)
        .map_err(|_| anyhow!("Could not start credential lookup"))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("Credential output unavailable"))?;
    // Nonblocking pipe reads avoid both output-buffer deadlocks and leaked
    // reader threads when a credential command stalls or inherits a pipe.
    child::nonblocking(&stdout, "Could not bound credential output")?;
    let mut output = Vec::with_capacity(max_bytes.min(4096));
    child::pump(
        &mut child,
        Some(&mut stdout),
        Pace {
            chunk: 4096,
            idle: STOP_INTERVAL,
        },
        deadline,
        Failures {
            read: "Could not read credential output",
            wait: "Credential lookup failed",
            exit: "Credential lookup failed",
        },
        || check_lookup(stop, deadline),
        |chunk| {
            ensure!(
                chunk.len() <= max_bytes - output.len(),
                "Credential output exceeds limit"
            );
            output.extend_from_slice(chunk);
            Ok(ControlFlow::<()>::Continue(()))
        },
    )?;
    check_lookup(stop, deadline)?;
    String::from_utf8(output).map_err(|_| anyhow!("Credential is not UTF-8"))
}

#[cfg(test)]
mod tests;
