//! `TokenSource::Secret`: one `secret_config` call on a connection of the
//! plugin's own to its worker (`VENDETTA_CONTROL_SOCKET`), which knows the
//! plugin by its pid. The value lives only in the answer; no error names it.

use crate::SecretRef;
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// The worker's socket, as it gives each plugin it supervises.
const SOCKET_ENV: &str = "VENDETTA_CONTROL_SOCKET";
/// The control protocol's version (`vendetta-protocol`'s `PROTOCOL`).
const PROTOCOL: u32 = 1;
/// Above the largest value (16 KiB) as JSON escapes it.
const MAX_ANSWER: usize = 128 * 1024;
/// How often a wait checks `stop`.
const SLICE: Duration = Duration::from_millis(100);
/// After the worker answers `secrets_unavailable`, how long later loads in
/// this process fail at once instead of waiting again: a plugin resolving
/// several references while its provider is down stays within its heartbeat.
const UNAVAILABLE_FOR: Duration = Duration::from_secs(30);
/// How much sooner than the call's deadline the worker is asked to give up waiting for
/// the provider.
const ANSWER_MARGIN: Duration = Duration::from_secs(1);

/// Each worker socket's `secrets_unavailable`, until when it holds.
fn unavailable() -> &'static std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Instant>>
{
    vendetta_instance::instance_local! {
        static UNAVAILABLE: std::sync::OnceLock<
            std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Instant>>,
        > = std::sync::OnceLock::new();
    }
    UNAVAILABLE.get_or_init(Default::default)
}

pub(crate) fn secret_config(
    reference: &SecretRef,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<String> {
    let path = vendetta_instance::var_os(SOCKET_ENV).ok_or_else(|| {
        anyhow!(
            "A {{ secret }} credential is read through the Vendetta worker, which runs this plugin"
        )
    })?;
    secret_config_at(std::path::Path::new(&path), reference, stop, deadline)
}

fn secret_config_at(
    path: &std::path::Path,
    reference: &SecretRef,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<String> {
    if unavailable()
        .lock()
        .unwrap()
        .get(path)
        .is_some_and(|until| Instant::now() < *until)
    {
        bail!("secrets_unavailable: the password manager plugin is not running");
    }
    let result = ask_worker(path, reference, stop, deadline);
    if let Err(error) = &result
        && error.to_string().starts_with("secrets_unavailable")
    {
        unavailable()
            .lock()
            .unwrap()
            .insert(path.to_owned(), Instant::now() + UNAVAILABLE_FOR);
    }
    result
}

fn ask_worker(
    path: &std::path::Path,
    reference: &SecretRef,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<String> {
    let stream =
        UnixStream::connect(path).map_err(|_| anyhow!("The Vendetta worker is unavailable"))?;
    let mut connection = Connection {
        reader: BufReader::new(stream.try_clone()?),
        writer: stream,
    };
    connection.call(
        1,
        "hello",
        json!({"plugin": "credentials", "protocol": PROTOCOL}),
        stop,
        deadline,
    )?;
    // The worker answers within the wait asked for: asked for less than what is left,
    // its `secrets_unavailable` arrives before this call's own deadline.
    let wait_ms = deadline
        .saturating_duration_since(Instant::now())
        .saturating_sub(ANSWER_MARGIN)
        .as_millis()
        .min(60_000) as u64;
    let answer = connection.call(
        2,
        "secret_config",
        json!({"reference": reference, "wait_ms": wait_ms}),
        stop,
        deadline,
    )?;
    match answer.get("value") {
        Some(Value::String(value)) => Ok(value.clone()),
        _ => bail!("Invalid secret_config answer"),
    }
}

struct Connection {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Connection {
    fn call(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        stop: &AtomicBool,
        deadline: Instant,
    ) -> Result<Value> {
        let mut line = serde_json::to_vec(
            &json!({"type": "request", "id": id, "method": method, "params": params}),
        )?;
        line.push(b'\n');
        self.writer.write_all(&line)?;
        loop {
            let frame = self.frame(stop, deadline)?;
            if frame["type"] != "response" || frame["id"] != id {
                continue;
            }
            if let Some(error) = frame["error"].as_str() {
                // The worker's errors start with a code and never hold a value.
                bail!("{}", error.chars().take(300).collect::<String>());
            }
            return Ok(frame["result"].clone());
        }
    }

    fn frame(&mut self, stop: &AtomicBool, deadline: Instant) -> Result<Value> {
        let mut line = Vec::new();
        loop {
            ensure!(!stop.load(Ordering::Relaxed), "Credential lookup cancelled");
            let left = deadline.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "Credential lookup timed out");
            match self
                .reader
                .get_ref()
                .set_read_timeout(Some(left.min(SLICE)))
            {
                // macOS refuses socket options once the worker has closed its end:
                // reads then return what it sent, then the end, bounded by the
                // timeout set before.
                Err(error) if error.kind() != ErrorKind::InvalidInput => return Err(error.into()),
                _ => {}
            }
            let limit = (MAX_ANSWER + 1 - line.len()) as u64;
            match (&mut self.reader).take(limit).read_until(b'\n', &mut line) {
                Ok(0) => bail!("The Vendetta worker closed the connection"),
                Ok(_) if line.ends_with(b"\n") => {
                    return serde_json::from_slice(&line)
                        .map_err(|_| anyhow!("Invalid answer from the Vendetta worker"));
                }
                Ok(_) => ensure!(
                    line.len() <= MAX_ANSWER,
                    "Answer from the worker is too large"
                ),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(_) => bail!("Could not read from the Vendetta worker"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// A stand-in worker answering hello, an event, then `answer` for
    /// `secret_config`; it returns what the request asked.
    fn worker(answer: Value) -> (tempfile::TempDir, std::thread::JoinHandle<Value>) {
        let dir = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(dir.path().join("control.sock")).unwrap();
        let thread = vendetta_instance::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut asked = Value::Null;
            for _ in 0..2 {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let reply = if request["method"] == "hello" {
                    json!({"type": "response", "id": request["id"], "result": {"protocol": 1, "tmux_socket": "/x"}})
                } else {
                    asked = request.clone();
                    let mut reply = answer.clone();
                    reply["id"] = request["id"].clone();
                    writeln!(
                        writer,
                        "{}",
                        json!({"type": "event", "seq": 1, "event": {"kind": "agents"}})
                    )
                    .unwrap();
                    reply
                };
                writeln!(writer, "{reply}").unwrap();
            }
            asked
        });
        (dir, thread)
    }

    #[test]
    fn asks_the_worker_by_reference_and_returns_the_value() {
        let (dir, thread) =
            worker(json!({"type": "response", "result": {"value": "fixture-value"}}));
        let reference = SecretRef::parse("test://Vault/Item").unwrap();
        let value = secret_config_at(
            &dir.path().join("control.sock"),
            &reference,
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(value, "fixture-value");
        let asked = thread.join().unwrap();
        assert_eq!(asked["method"], "secret_config");
        assert_eq!(asked["params"]["reference"], "test://Vault/Item");
    }

    #[test]
    fn passes_the_workers_error_on() {
        let (dir, thread) = worker(
            json!({"type": "response", "error": "secrets_pending: confirm with vendetta secret confirm"}),
        );
        let reference = SecretRef::parse("test://Vault/Item").unwrap();
        let error = secret_config_at(
            &dir.path().join("control.sock"),
            &reference,
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(error.to_string().starts_with("secrets_pending"), "{error}");
        thread.join().unwrap();
    }

    #[test]
    fn after_unavailable_later_loads_fail_at_once() {
        let (dir, thread) = worker(
            json!({"type": "response", "error": "secrets_unavailable: no plugin serves secrets-test"}),
        );
        let socket = dir.path().join("control.sock");
        let reference = SecretRef::parse("test://Vault/Item").unwrap();
        let load = || {
            secret_config_at(
                &socket,
                &reference,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(5),
            )
        };
        assert!(
            load()
                .unwrap_err()
                .to_string()
                .starts_with("secrets_unavailable")
        );
        thread.join().unwrap();
        // The stand-in worker is gone; four more references (a webhooks
        // table's) fail without waiting on it.
        let started = Instant::now();
        for _ in 0..4 {
            assert!(
                load()
                    .unwrap_err()
                    .to_string()
                    .starts_with("secrets_unavailable")
            );
        }
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn a_secret_source_parses_as_a_token_source() {
        let source: crate::TokenSource =
            toml::from_str::<toml::Table>(r#"token = { secret = "pass://Vendetta/Bot" }"#).unwrap()
                ["token"]
                .clone()
                .try_into()
                .unwrap();
        assert!(matches!(source, crate::TokenSource::Secret { .. }));
        source.validate().unwrap();
    }
}
