//! A plugin's side of plugin secrets (docs/protocol.md, "Plugin secrets"):
//! `resolve`, `save`, `update` and `declare` against the control socket of
//! the worker or coordinator that supervises it (`VENDETTA_CONTROL_SOCKET`).
//! One connection per call. A value lives only in the answer; no error names one.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
use vendetta_protocol::{
    Frame,
    secrets::{
        ErrorCode, PLUGIN_SECRET_READ, PLUGIN_SECRET_REFERENCES, PLUGIN_SECRET_SAVE,
        PLUGIN_SECRET_UPDATE, PluginReference, SecretRef,
    },
};

/// The socket a supervisor gives each plugin it runs.
const SOCKET_ENV: &str = "VENDETTA_CONTROL_SOCKET";
/// How long a call waits for the answer, past the wait it asked the host for.
const MARGIN: Duration = Duration::from_secs(5);
/// How long a call waits for the host unless it names a wait.
pub const WAIT: Duration = Duration::from_secs(30);

/// Why a call did not answer. Texts name no value and no provider output.
#[derive(Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// The reference was declared but the owner has not confirmed it:
    /// `vendetta secret confirm`.
    NeedsConfirm,
    /// No provider serves the scheme here, or it cannot do what was asked
    /// (its words say which).
    Unavailable(String),
    /// No such item or field, or it is not this plugin's to read.
    NotFound(String),
    /// A save named a title the vault already holds: update it instead.
    Exists,
    /// Anything else (a locked provider, a host that is down, a refusal).
    Failed(String),
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NeedsConfirm => out.write_str(
                "secrets_pending: confirm the secret references with `vendetta secret confirm`",
            ),
            Self::Unavailable(words) => write!(out, "secrets_unavailable: {words}"),
            Self::NotFound(words) => write!(out, "secrets_not_found: {words}"),
            Self::Exists => out.write_str("secrets_exists: the vault holds that title already"),
            Self::Failed(words) => out.write_str(words),
        }
    }
}

impl std::error::Error for ResolveError {}

impl ResolveError {
    /// Maps an error text a call answered with, which starts with a code.
    fn of(text: &str) -> Self {
        let words = || {
            text.split_once(": ")
                .map_or(String::new(), |(_, rest)| rest.to_owned())
        };
        match ErrorCode::of(text) {
            Some(ErrorCode::Pending) => Self::NeedsConfirm,
            Some(ErrorCode::Unavailable) => Self::Unavailable(words()),
            Some(ErrorCode::NotFound | ErrorCode::NoField) => Self::NotFound(words()),
            Some(ErrorCode::Exists) => Self::Exists,
            _ => Self::Failed(text.chars().take(300).collect()),
        }
    }
}

/// The host a plugin calls.
pub struct Client {
    socket: PathBuf,
    /// The name this plugin gives in its `hello`; the host knows it by its pid.
    plugin: String,
}

impl Client {
    pub fn new(socket: impl Into<PathBuf>, plugin: &str) -> Self {
        Self {
            socket: socket.into(),
            plugin: plugin.to_owned(),
        }
    }

    /// The client of the host that supervises this process's plugin.
    pub fn from_env(plugin: &str) -> Result<Self> {
        let socket = vendetta_instance::var_os(SOCKET_ENV)
            .context("This plugin's host gives it no control socket")?;
        Ok(Self::new(socket, plugin))
    }

    fn call(&self, method: &str, params: Value, wait: Duration) -> Result<Value, ResolveError> {
        self.exchange(method, params, wait)
            .map_err(|error| ResolveError::of(&format!("{error:#}")))
    }

    fn exchange(&self, method: &str, params: Value, wait: Duration) -> Result<Value> {
        self.exchange_by(method, params, std::time::Instant::now() + wait + MARGIN)
    }

    /// The whole exchange by `deadline`, however slowly the host answers or
    /// lets it connect.
    fn exchange_by(
        &self,
        method: &str,
        params: Value,
        deadline: std::time::Instant,
    ) -> Result<Value> {
        let stream = vendetta_protocol_rt::bounded::connect(&self.socket, deadline)
            .map_err(|_| anyhow!("secrets_failed: the Vendetta host is unavailable"))?;
        let left = vendetta_protocol_rt::bounded::remaining(deadline)
            .map_err(|_| anyhow!("secrets_failed: the Vendetta host did not answer in time"))?;
        stream.set_read_timeout(Some(left))?;
        stream.set_write_timeout(Some(left.min(MARGIN)))?;
        let end = stream.try_clone()?;
        // What the connection took counts: the rest waits only what is left.
        let cut = vendetta_protocol_rt::bounded::CutOff::after(left, move || {
            let _ = end.shutdown(std::net::Shutdown::Both);
        })?;
        let mut writer = stream.try_clone()?;
        let mut reader = std::io::BufReader::new(stream);
        let mut ask = |id: u64, method: &str, params: Value| -> Result<Value> {
            vendetta_protocol::write_frame(
                &mut writer,
                &Frame::Request {
                    id,
                    method: method.into(),
                    params,
                },
            )?;
            loop {
                match vendetta_protocol::read_frame(&mut reader) {
                    Ok(Some(Frame::Response { id: answered, .. })) if answered != id => {}
                    Ok(Some(Frame::Response {
                        result,
                        error,
                        uncertain,
                        ..
                    })) => {
                        let error = error.map(|error| error.chars().take(300).collect());
                        return Frame::outcome(result, error, uncertain)
                            .map_err(|failed| failed.into_error(anyhow::Error::msg));
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => bail!("secrets_failed: the Vendetta host closed the connection"),
                    Err(_) => bail!("secrets_failed: the Vendetta host did not answer"),
                }
            }
        };
        ask(
            1,
            "hello",
            json!({"plugin": self.plugin, "protocol": vendetta_protocol::PROTOCOL}),
        )?;
        let answer = ask(2, method, params);
        if cut.done() {
            bail!("secrets_failed: the Vendetta host did not answer in time");
        }
        answer
    }

    /// The value `reference` names: an item this plugin saved, or one it
    /// declared that the owner confirmed.
    pub fn resolve(&self, reference: &SecretRef) -> Result<String, ResolveError> {
        self.resolve_within(reference, WAIT)
    }

    pub fn resolve_within(
        &self,
        reference: &SecretRef,
        wait: Duration,
    ) -> Result<String, ResolveError> {
        let answer = self.call(
            PLUGIN_SECRET_READ,
            json!({"reference": reference, "wait_ms": wait.as_millis() as u64}),
            wait,
        )?;
        match answer.get("value") {
            Some(Value::String(value)) => Ok(value.clone()),
            _ => Err(ResolveError::Failed(
                "secrets_failed: an invalid answer".into(),
            )),
        }
    }

    /// A new item `title` in `vault` (`SCHEME://VAULT`), kept for this plugin.
    pub fn save(
        &self,
        vault: &str,
        title: &str,
        fields: &BTreeMap<String, String>,
        reason: &str,
    ) -> Result<SecretRef, ResolveError> {
        let answer = self.call(
            PLUGIN_SECRET_SAVE,
            json!({"vault": vault, "title": title, "fields": fields, "reason": reason}),
            WAIT,
        )?;
        answer
            .get("reference")
            .and_then(Value::as_str)
            .and_then(|text| SecretRef::parse(text).ok())
            .ok_or_else(|| ResolveError::Failed("secrets_failed: an invalid answer".into()))
    }

    /// Replaces (or adds) `fields` of an item this plugin saved.
    pub fn update(
        &self,
        reference: &SecretRef,
        fields: &BTreeMap<String, String>,
        reason: &str,
    ) -> Result<(), ResolveError> {
        self.call(
            PLUGIN_SECRET_UPDATE,
            json!({"reference": reference, "fields": fields, "reason": reason}),
            WAIT,
        )
        .map(|_| ())
    }

    /// Every reference this plugin reads that it did not save, replacing
    /// what it declared before; the owner confirms them.
    pub fn declare(&self, references: &[PluginReference]) -> Result<(), ResolveError> {
        self.call(
            PLUGIN_SECRET_REFERENCES,
            json!({"references": references}),
            WAIT,
        )
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// A host answering hello, then `answer` to one call; returns the call.
    fn stand_in(
        answer: Result<Value, &'static str>,
    ) -> (tempfile::TempDir, Client, std::thread::JoinHandle<Value>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let mut asked = Value::Null;
            for _ in 0..2 {
                let Some(Frame::Request { id, method, params }) =
                    vendetta_protocol::read_frame(&mut reader).unwrap()
                else {
                    panic!("a request")
                };
                let frame = if method == "hello" {
                    Frame::Response {
                        id,
                        result: Some(json!({})),
                        error: None,
                        uncertain: false,
                    }
                } else {
                    asked = json!({"method": method, "params": params});
                    match &answer {
                        Ok(value) => Frame::Response {
                            id,
                            result: Some(value.clone()),
                            error: None,
                            uncertain: false,
                        },
                        Err(text) => Frame::Response {
                            id,
                            result: None,
                            error: Some((*text).into()),
                            uncertain: false,
                        },
                    }
                };
                vendetta_protocol::write_frame(&mut writer, &frame).unwrap();
            }
            asked
        });
        let client = Client::new(path, "tools");
        (dir, client, handle)
    }

    fn reference() -> SecretRef {
        SecretRef::parse("local://MCP/brave").unwrap()
    }

    #[test]
    fn resolve_asks_the_read_method_and_returns_the_value() {
        let (_dir, client, host) = stand_in(Ok(json!({"value": "s3cret"})));
        assert_eq!(client.resolve(&reference()).unwrap(), "s3cret");
        let asked = host.join().unwrap();
        assert_eq!(asked["method"], "plugin_secret_read");
        assert_eq!(asked["params"]["reference"], "local://MCP/brave");
    }

    #[test]
    fn errors_map_by_their_code() {
        for (text, want) in [
            ("secrets_pending: confirm", ResolveError::NeedsConfirm),
            (
                "secrets_unavailable: no provider",
                ResolveError::Unavailable("no provider".into()),
            ),
            (
                "secrets_not_found: no item",
                ResolveError::NotFound("no item".into()),
            ),
            (
                "secrets_no_field: nope",
                ResolveError::NotFound("nope".into()),
            ),
            ("secrets_exists: x", ResolveError::Exists),
            (
                "secrets_locked",
                ResolveError::Failed("secrets_locked".into()),
            ),
        ] {
            let (_dir, client, host) = stand_in(Err(text));
            assert_eq!(client.resolve(&reference()).unwrap_err(), want, "{text}");
            host.join().unwrap();
        }
    }

    #[test]
    fn save_and_update_send_their_fields() {
        let (_dir, client, host) = stand_in(Ok(json!({"reference": "local://MCP/brave"})));
        let fields = BTreeMap::from([("access_token".to_owned(), "t".to_owned())]);
        assert_eq!(
            client
                .save("local://MCP", "brave", &fields, "mcp login")
                .unwrap(),
            reference()
        );
        let asked = host.join().unwrap();
        assert_eq!(asked["method"], "plugin_secret_save");
        assert_eq!(asked["params"]["vault"], "local://MCP");
        assert_eq!(asked["params"]["fields"]["access_token"], "t");

        let (_dir, client, second) = stand_in(Ok(json!({})));
        client.update(&reference(), &fields, "renew").unwrap();
        assert_eq!(second.join().unwrap()["method"], "plugin_secret_update");
    }

    #[test]
    fn a_host_that_is_down_is_a_failure() {
        let client = Client::new("/nonexistent/control.sock", "tools");
        assert!(matches!(
            client.resolve(&reference()),
            Err(ResolveError::Failed(_))
        ));
    }

    /// A host that lets the call connect and never answers is let go at the
    /// one deadline.
    #[test]
    fn a_silent_host_is_let_go_at_the_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let (done, finished) = std::sync::mpsc::channel::<()>();
        let held = std::thread::spawn(move || {
            let kept: Vec<_> = listener.incoming().take(1).flatten().collect();
            let _ = finished.recv();
            drop(kept);
        });
        let client = Client::new(&path, "tools");
        let began = std::time::Instant::now();
        let deadline = began + Duration::from_millis(300);
        let refused = client.exchange_by("plugin_secret_read", json!({}), deadline);
        assert!(refused.is_err());
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
        let passed = client.exchange_by("plugin_secret_read", json!({}), std::time::Instant::now());
        assert!(passed.is_err());
        done.send(()).unwrap();
        held.join().unwrap();
    }
}
