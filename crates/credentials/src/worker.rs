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

pub(crate) fn secret_config(
    reference: &SecretRef,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<String> {
    let path = std::env::var_os(SOCKET_ENV).ok_or_else(|| {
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
    let wait_ms = deadline
        .saturating_duration_since(Instant::now())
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
            self.reader
                .get_ref()
                .set_read_timeout(Some(left.min(SLICE)))?;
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
        let thread = std::thread::spawn(move || {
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
