use anyhow::{Result, anyhow, bail, ensure};
use serde::Deserialize;
use std::{
    io::{ErrorKind, Read},
    os::fd::AsRawFd,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

mod secret_ref;
mod worker;

pub use secret_ref::{DEFAULT_FIELD, SecretRef, SecretSource, service_for, valid_scheme};

/// How long a lookup may take; `VENDETTA_TEST_CREDENTIAL_TIMEOUT_MS` in a test.
const CREDENTIAL_TIMEOUT: Duration = Duration::from_secs(8);

fn credential_timeout() -> Duration {
    std::env::var("VENDETTA_TEST_CREDENTIAL_TIMEOUT_MS")
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(CREDENTIAL_TIMEOUT, Duration::from_millis)
}
const MAX_CREDENTIAL: usize = 256;
const STOP_INTERVAL: Duration = Duration::from_millis(25);

// Deliberately not Debug: command arguments may contain sensitive information.
#[derive(Clone, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum TokenSource {
    Env {
        env: String,
    },
    Command {
        command: Vec<String>,
    },
    /// `{ secret = "SCHEME://VAULT/ITEM[/FIELD]" }`: read through the worker
    /// (`secret_config`), once the owner confirmed the config naming it.
    Secret {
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
            Self::Env { env } => std::env::var(env)
                .map_err(|_| anyhow!("Credential environment variable is unavailable"))?,
            Self::Command { command } => {
                load_command(command, stop, deadline, max_bytes, environment)?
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

fn load_command(
    argv: &[String],
    stop: &AtomicBool,
    deadline: Instant,
    max_bytes: usize,
    environment: &[(String, String)],
) -> Result<String> {
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
        .envs(environment.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Inherit the environment, but never invoke an implicit shell or include
    // command arguments or output in diagnostics.
    #[cfg(target_os = "linux")]
    let parent = std::process::id() as i32;
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 || libc::getppid() != parent
            {
                return Err(std::io::Error::other("Credential worker exited"));
            }
            Ok(())
        });
    }
    check_lookup(stop, deadline)?;
    let mut child = command
        .spawn()
        .map_err(|_| anyhow!("Could not start credential lookup"))?;
    let result = (|| -> Result<String> {
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("Credential output unavailable"))?;
        // Nonblocking pipe reads avoid both output-buffer deadlocks and leaked
        // reader threads when a credential command stalls or inherits a pipe.
        let fd = stdout.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        ensure!(
            flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
            "Could not bound credential output"
        );
        let mut buffer = [0; 4096];
        let mut output = Vec::with_capacity(max_bytes.min(buffer.len()));
        let mut exited = false;
        let mut eof = false;
        loop {
            check_lookup(stop, deadline)?;
            let read_limit = buffer
                .len()
                .min((max_bytes - output.len()).saturating_add(1));
            match stdout.read(&mut buffer[..read_limit]) {
                Ok(0) => eof = true,
                Ok(count) => {
                    ensure!(
                        count <= max_bytes - output.len(),
                        "Credential output exceeds limit"
                    );
                    output.extend_from_slice(&buffer[..count]);
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => bail!("Could not read credential output"),
            }
            if !exited
                && let Some(status) = child
                    .try_wait()
                    .map_err(|_| anyhow!("Credential lookup failed"))?
            {
                ensure!(status.success(), "Credential lookup failed");
                exited = true;
            }
            if exited && eof {
                check_lookup(stop, deadline)?;
                return String::from_utf8(output).map_err(|_| anyhow!("Credential is not UTF-8"));
            }
            thread::sleep(STOP_INTERVAL.min(deadline.saturating_duration_since(Instant::now())));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    result
}

#[cfg(test)]
mod tests;
