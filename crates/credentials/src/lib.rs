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

const CREDENTIAL_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_CREDENTIAL: usize = 256;
const STOP_INTERVAL: Duration = Duration::from_millis(25);

// Deliberately not Debug: command arguments may contain sensitive information.
#[derive(Clone, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum TokenSource {
    Env { env: String },
    Command { command: Vec<String> },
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
        }
        Ok(())
    }

    pub fn load(&self, stop: &AtomicBool) -> Result<String> {
        self.load_with_limits(stop, Instant::now() + CREDENTIAL_TIMEOUT, MAX_CREDENTIAL)
    }

    pub fn load_with_limits(
        &self,
        stop: &AtomicBool,
        deadline: Instant,
        max_bytes: usize,
    ) -> Result<String> {
        check_lookup(stop, deadline)?;
        self.validate()?;
        check_lookup(stop, deadline)?;
        let mut token = match self {
            Self::Env { env } => std::env::var(env)
                .map_err(|_| anyhow!("Credential environment variable is unavailable"))?,
            Self::Command { command } => load_command(command, stop, deadline, max_bytes)?,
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
) -> Result<String> {
    let mut command = Command::new(&argv[0]);
    command
        .args(&argv[1..])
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
            unsafe extern "C" {
                fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
                fn getppid() -> i32;
            }
            if prctl(1, 9, 0, 0, 0) != 0 || getppid() != parent {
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
        unsafe extern "C" {
            fn fcntl(fd: i32, command: i32, ...) -> i32;
        }
        #[cfg(target_os = "linux")]
        const NONBLOCK: i32 = 0x800;
        #[cfg(not(target_os = "linux"))]
        const NONBLOCK: i32 = 0x4;
        let fd = stdout.as_raw_fd();
        let flags = unsafe { fcntl(fd, 3) };
        ensure!(
            flags >= 0 && unsafe { fcntl(fd, 4, flags | NONBLOCK) } >= 0,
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
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::{ffi::OsStringExt, fs::PermissionsExt},
        path::Path,
    };

    fn script(directory: &Path, body: &str, args: &[&str]) -> TokenSource {
        let path = directory.join("credential-helper");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = vec![path.to_str().unwrap().to_owned()];
        command.extend(args.iter().map(|argument| (*argument).to_owned()));
        TokenSource::Command { command }
    }

    #[test]
    fn rejects_ambiguous_and_unknown_sources() {
        for text in [
            "{}",
            r#"{ "env": "TOKEN", "command": ["lookup"] }"#,
            r#"{ "env": "TOKEN", "extra": true }"#,
            r#"{ "command": ["lookup"], "extra": true }"#,
            r#"{ "token_env": "TOKEN" }"#,
            r#"{ "pass_item": "item" }"#,
            r#""literal-token""#,
        ] {
            assert!(serde_json::from_str::<TokenSource>(text).is_err());
        }
        for text in [
            r#"env = "TOKEN""#,
            r#"command = ["lookup", "argument with spaces"]"#,
        ] {
            toml::from_str::<TokenSource>(text)
                .unwrap()
                .validate()
                .unwrap();
        }
        for env in [
            "", "1TOKEN", " TOKEN", "TOKEN\n", "TO=KEN", "TOKEN\0", "TÖKEN",
        ] {
            assert!(TokenSource::Env { env: env.into() }.validate().is_err());
        }
        for command in [
            vec![],
            vec![String::new()],
            vec!["lookup".into(), "secret\0".into()],
        ] {
            assert!(TokenSource::Command { command }.validate().is_err());
        }
    }

    #[test]
    fn passes_literal_argv_and_trims_without_shell_expansion() {
        let directory = tempfile::tempdir().unwrap();
        let source = script(
            directory.path(),
            "[ \"$#\" -eq 2 ] || exit 1\n[ \"$1\" = 'space $HOME $(exit 7) ; *' ] || exit 2\n[ -z \"$2\" ] || exit 3\nprintf '\\342\\200\\203synthetic-token\\342\\200\\203\\n'",
            &["space $HOME $(exit 7) ; *", ""],
        );
        assert_eq!(
            source.load(&AtomicBool::new(false)).unwrap(),
            "synthetic-token"
        );
    }

    #[test]
    fn bounds_output_and_rejects_failed_or_invalid_credentials_privately() {
        let directory = tempfile::tempdir().unwrap();
        let stop = AtomicBool::new(false);
        let exact = "x".repeat(MAX_CREDENTIAL);
        let source = script(directory.path(), "printf '%s' \"$1\"", &[&exact]);
        assert_eq!(source.load(&stop).unwrap(), exact);
        for body in [
            "printf '%257s' secret-output",
            "while :; do printf secret-output; done",
            "printf secret-output; printf secret-stderr >&2; exit 7",
            "printf '\\377secret-output'",
            "printf ' \\t\\n'",
            "exit 0",
        ] {
            let source = script(directory.path(), body, &["secret-argument"]);
            let error = source.load(&stop).unwrap_err();
            for diagnostic in [error.to_string(), format!("{error:?}")] {
                assert!(!diagnostic.contains("secret"));
                assert!(!diagnostic.contains("credential-helper"));
            }
        }
        let source = TokenSource::Command {
            command: vec![
                directory
                    .path()
                    .join("secret-missing")
                    .to_str()
                    .unwrap()
                    .into(),
            ],
        };
        assert!(!format!("{:?}", source.load(&stop).unwrap_err()).contains("secret"));
    }

    #[test]
    fn caller_limit_accepts_subscription_sized_tokens_without_relaxing_bot_limit() {
        let directory = tempfile::tempdir().unwrap();
        let stop = AtomicBool::new(false);
        let token = "x".repeat(1738);
        let source = script(directory.path(), "printf '%s' \"$1\"", &[&token]);
        assert_eq!(
            source
                .load_with_limits(&stop, Instant::now() + CREDENTIAL_TIMEOUT, 16 * 1024)
                .unwrap(),
            token
        );
        assert!(source.load(&stop).is_err());
        assert!(
            source
                .load_with_limits(&stop, Instant::now() + CREDENTIAL_TIMEOUT, 0)
                .is_err()
        );
        let token = "x".repeat(16 * 1024);
        let source = script(directory.path(), "printf '%s' \"$1\"", &[&token]);
        assert_eq!(
            source
                .load_with_limits(&stop, Instant::now() + CREDENTIAL_TIMEOUT, token.len())
                .unwrap(),
            token
        );
        assert!(
            source
                .load_with_limits(&stop, Instant::now() + CREDENTIAL_TIMEOUT, token.len() - 1)
                .is_err()
        );
    }

    #[test]
    fn caller_deadline_rejects_buffered_token_and_reaps_helper() {
        let directory = tempfile::tempdir().unwrap();
        let pid_file = directory.path().join("pid");
        let source = script(
            directory.path(),
            "printf '%s' \"$$\" > \"$1\"\nprintf synthetic-token\nexec 1>&-\nexec sleep 30",
            &[pid_file.to_str().unwrap()],
        );
        let started = Instant::now();
        let deadline = started + Duration::from_millis(500);
        assert!(
            source
                .load_with_limits(&AtomicBool::new(false), deadline, 16 * 1024)
                .is_err()
        );
        assert!(Instant::now() >= deadline);
        assert!(started.elapsed() < Duration::from_secs(3));
        let pid = fs::read_to_string(&pid_file).unwrap();
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn expired_deadline_does_not_spawn_helper() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("spawned");
        let source = script(
            directory.path(),
            "printf spawned > \"$1\"\nprintf synthetic-token",
            &[marker.to_str().unwrap()],
        );
        assert!(
            source
                .load_with_limits(&AtomicBool::new(false), Instant::now(), 16 * 1024)
                .is_err()
        );
        assert!(!marker.exists());
    }

    #[test]
    fn cancellation_and_deadline_kill_and_reap_owned_helpers() {
        let directory = tempfile::tempdir().unwrap();
        let pid_file = directory.path().join("pid");
        let source = script(
            directory.path(),
            "printf '%s' \"$$\" > \"$1\"\nexec sleep 30",
            &[pid_file.to_str().unwrap()],
        );
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            let canceller = scope.spawn(|| {
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline
                    && !fs::read_to_string(&pid_file).is_ok_and(|pid| pid.parse::<u32>().is_ok())
                {
                    thread::sleep(Duration::from_millis(5));
                }
                stop.store(true, Ordering::Relaxed);
            });
            let started = Instant::now();
            assert!(source.load(&stop).is_err());
            canceller.join().unwrap();
            assert!(started.elapsed() < Duration::from_secs(6));
        });
        let pid = fs::read_to_string(&pid_file).unwrap();
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        fs::remove_file(&pid_file).unwrap();
        stop.store(false, Ordering::Relaxed);
        let source = script(
            directory.path(),
            "printf '%s' \"$$\" > \"$1\"\nprintf synthetic-token\nexec 1>&-\nexec sleep 30",
            &[pid_file.to_str().unwrap()],
        );
        let started = Instant::now();
        assert!(source.load(&stop).is_err());
        assert!(started.elapsed() >= CREDENTIAL_TIMEOUT);
        assert!(started.elapsed() < CREDENTIAL_TIMEOUT + Duration::from_secs(3));
        let pid = fs::read_to_string(&pid_file).unwrap();
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        fs::remove_file(&pid_file).unwrap();
        stop.store(true, Ordering::Relaxed);
        assert!(source.load(&stop).is_err());
        assert!(!pid_file.exists());
    }

    #[test]
    fn environment_values_are_bounded_in_isolated_processes() {
        for value in [
            Some(std::ffi::OsString::from(" x ")),
            Some("x".repeat(MAX_CREDENTIAL).into()),
            Some("x".repeat(MAX_CREDENTIAL + 1).into()),
            Some("x".repeat(1738).into()),
            Some("x".repeat(16 * 1024).into()),
            Some("x".repeat(16 * 1024 + 1).into()),
            Some(" \n".into()),
            Some(std::ffi::OsString::from_vec(vec![0xff])),
            None,
        ] {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "credentials::tests::environment_source_subprocess",
                ])
                .env("MUXSCOPE_CREDENTIAL_TEST_CHILD", "1")
                .env_remove("MUXSCOPE_CREDENTIAL_TEST_VALUE");
            if let Some(value) = value {
                child.env("MUXSCOPE_CREDENTIAL_TEST_VALUE", value);
            }
            assert!(child.output().unwrap().status.success());
        }
    }

    #[test]
    fn environment_source_subprocess() {
        if std::env::var_os("MUXSCOPE_CREDENTIAL_TEST_CHILD").is_none() {
            return;
        }
        let source = TokenSource::Env {
            env: "MUXSCOPE_CREDENTIAL_TEST_VALUE".into(),
        };
        let value = std::env::var("MUXSCOPE_CREDENTIAL_TEST_VALUE");
        let actual = source.load(&AtomicBool::new(false));
        match &value {
            Ok(value) if value.len() <= MAX_CREDENTIAL && !value.trim().is_empty() => {
                assert_eq!(actual.unwrap(), value.trim());
            }
            _ => assert!(actual.is_err()),
        }
        let actual = source.load_with_limits(
            &AtomicBool::new(false),
            Instant::now() + CREDENTIAL_TIMEOUT,
            16 * 1024,
        );
        match value {
            Ok(value) if value.len() <= 16 * 1024 && !value.trim().is_empty() => {
                assert_eq!(actual.unwrap(), value.trim());
            }
            _ => assert!(actual.is_err()),
        }
        assert!(
            source
                .load_with_limits(&AtomicBool::new(false), Instant::now(), 16 * 1024)
                .is_err()
        );
        assert!(
            source
                .load_with_limits(
                    &AtomicBool::new(true),
                    Instant::now() + CREDENTIAL_TIMEOUT,
                    16 * 1024,
                )
                .is_err()
        );
    }
}
