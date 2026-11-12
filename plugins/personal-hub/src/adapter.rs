//! The Personal Hub's adapter: one `personal-hub` executable run per
//! operation on the configured vault, JSON in and out, bounded in time and
//! size. No shell, credentials, or daemon of its own.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    io::{Read, Write},
    os::fd::AsRawFd,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub const MAX_BYTES: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

/// The executable and the vault it reads.
#[derive(Clone)]
pub struct Adapter {
    pub executable: PathBuf,
    pub vault: PathBuf,
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn nonblocking(pipe: &impl AsRawFd) -> Result<()> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
        "Could not bound personal hub pipe"
    );
    Ok(())
}
fn drain(pipe: &mut impl Read, output: &mut Vec<u8>) -> Result<bool> {
    let mut bytes = [0; 8192];
    // A bounded batch prevents a continuously writing child starving the deadline.
    for _ in 0..32 {
        match pipe.read(&mut bytes) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                ensure!(
                    output.len() + count <= MAX_BYTES,
                    "Personal hub response exceeds 8 MiB"
                );
                output.extend_from_slice(&bytes[..count]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}
impl Adapter {
    pub fn call(&self, operation: &str, request: &Value) -> Result<Value> {
        ensure!(
            request.is_object(),
            "Personal hub request must be an object"
        );
        ensure!(
            matches!(
                operation,
                "snapshot"
                    | "scan"
                    | "mutate"
                    | "resolve"
                    | "context"
                    | "record-change"
                    | "reminders"
                    | "validate-reminder"
                    | "acknowledge-reminder"
            ),
            "Unknown personal hub operation"
        );
        let input = serde_json::to_vec(request)?;
        ensure!(
            input.len() <= MAX_BYTES,
            "Personal hub request exceeds 8 MiB"
        );
        let mut child = Process(
            Command::new(&self.executable)
                .arg("--vault")
                .arg(&self.vault)
                .arg(operation)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .context("Start personal hub adapter")?,
        );
        let stdin = child.0.stdin.take().context("Missing hub stdin")?;
        let mut stdout = child.0.stdout.take().context("Missing hub stdout")?;
        let mut stderr = child.0.stderr.take().context("Missing hub stderr")?;
        nonblocking(&stdin)?;
        nonblocking(&stdout)?;
        nonblocking(&stderr)?;
        let mut stdin = Some(stdin);
        let mut written = 0;
        let mut output = Vec::new();
        let mut errors = Vec::new();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            ensure!(
                Instant::now() < deadline,
                "Personal hub operation timed out; mutation outcome may be uncertain"
            );
            if let Some(pipe) = stdin.as_mut() {
                match pipe.write(&input[written..]) {
                    Ok(count) => written += count,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(error) => return Err(error).context("Write personal hub request"),
                }
                if written == input.len() {
                    stdin = None;
                }
            }
            let out_done = drain(&mut stdout, &mut output)?;
            let err_done = drain(&mut stderr, &mut errors)?;
            if out_done
                && err_done
                && let Some(status) = child.0.try_wait()?
            {
                if !status.success() {
                    bail!(
                        "Personal hub {operation} failed: {}",
                        String::from_utf8_lossy(if output.is_empty() { &errors } else { &output })
                    );
                }
                let value: Value = serde_json::from_slice(&output)
                    .context("Invalid personal hub JSON response")?;
                ensure!(value.is_object(), "Personal hub response must be an object");
                ensure!(value.get("error").is_none(), "Personal hub error: {value}");
                return Ok(value);
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    fn fixture(body: &str) -> (tempfile::TempDir, Adapter) {
        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("hub adapter");
        std::fs::write(
            &executable,
            format!("#!/usr/bin/python3\nimport json, sys\n{body}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let vault = directory.path().join("vault with spaces;literal");
        (directory, Adapter { executable, vault })
    }

    #[test]
    fn adapter_uses_literal_arguments_and_reports_mutation_failure_without_retry() {
        let (directory, adapter) = fixture(
            "request = json.load(sys.stdin)\nassert sys.argv[1] == '--vault'\nassert sys.argv[3] == 'mutate'\nassert request['patch']['title'] == 'literal; $(not executed)'\nwith open(sys.argv[2] + '.calls', 'a') as log: log.write('once\\n')\nprint(json.dumps({'error': {'code':'conflict','message':'source changed'}}))\nsys.exit(2)",
        );
        let error = adapter
            .call(
                "mutate",
                &json!({"mutation_id":"owned","patch":{"title":"literal; $(not executed)"}}),
            )
            .unwrap_err();
        assert!(error.to_string().contains("conflict"));
        let calls = directory.path().join("vault with spaces;literal.calls");
        assert_eq!(std::fs::read_to_string(calls).unwrap(), "once\n");
    }

    #[test]
    fn malformed_or_non_object_adapter_response_is_not_empty_success() {
        for body in [
            "json.load(sys.stdin)\nprint('not-json')",
            "json.load(sys.stdin)\nprint('[]')",
        ] {
            let (_directory, adapter) = fixture(body);
            assert!(adapter.call("snapshot", &json!({})).is_err());
        }
    }

    #[test]
    fn oversized_response_fails_instead_of_truncating() {
        let mut output = vec![0; MAX_BYTES];
        assert!(drain(&mut &b"x"[..], &mut output).is_err());
        assert_eq!(output.len(), MAX_BYTES);
    }
}
