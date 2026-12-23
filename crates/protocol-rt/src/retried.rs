//! Retried commands (docs/protocol.md, "Retried commands"): the worker's
//! state-changing methods take a `request_id` and run each at most once, so
//! a caller whose connection was lost may ask again under the same ID.
use crate::client::{Client, Uncertain, uncertain};
use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    thread,
    time::{Duration, Instant},
};

/// The methods that take a `request_id`.
pub const RETRIED: &[&str] = &[
    "send_message",
    "send_image",
    "create_agent",
    "interrupt_agent",
    "close_agent",
    "kill_agent",
    "restart_agent",
    "answer_agent_question",
    "answer_agent_approval",
    "answer_agent_dialog",
];

/// The longest request ID, in bytes.
const MAX_REQUEST_ID: usize = 64;
/// How long the one re-ask tries to reach the worker again.
const RECONNECT: Duration = Duration::from_secs(5);
/// How long the re-ask waits for its answer: past the worker's wait for a
/// first ask still running, and within the chat routers' 90 s watch.
const REASK: Duration = Duration::from_secs(40);

/// A request ID: 1 to 64 bytes with no control characters.
pub fn valid_request_id(id: &str) -> bool {
    (1..=MAX_REQUEST_ID).contains(&id.len()) && !id.chars().any(char::is_control)
}

/// The ID a request of `from`'s under `id` is passed on under, to a worker
/// that runs others' too: the same for the same two, and no one else's.
pub fn scoped_request_id(from: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("{from}\0{id}").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `params` with a new `request_id`, unless it has one.
pub fn with_request_id(mut params: Value) -> Result<Value> {
    let object = params
        .as_object_mut()
        .context("A retried command's arguments are an object")?;
    if !object.contains_key("request_id") {
        object.insert("request_id".into(), crate::process::uuid()?.into());
    }
    Ok(params)
}

/// Asks under one request ID: `ask(params, false)`, and once more,
/// `ask(params, true)`, when that is uncertain, whether its connection was
/// lost or the worker answered so: by then the worker it runs on may be back
/// with its result. Never a third time. Only an answer to the re-ask settles
/// it, a `rejected` one included: the worker keeps that under the ID, so a
/// first ask still queued runs nothing. A re-ask's error stays uncertain, as it
/// may come from the way there while the first ask still runs.
pub fn ask_once(params: Value, mut ask: impl FnMut(Value, bool) -> Result<Value>) -> Result<Value> {
    let params = with_request_id(params)?;
    match ask(params.clone(), false) {
        Err(error) if uncertain(&error) => ask(params, true).map_err(|again| {
            if uncertain(&again) {
                return again;
            }
            Uncertain(format!(
                "{error:#}; asked again under its request ID: {again:#}"
            ))
            .into()
        }),
        answer => answer,
    }
}

impl Client {
    /// Calls `method`, one of [`RETRIED`], under a new request ID. When the
    /// connection is lost or times out after the request was written, asks
    /// once more on a fresh connection under the same ID: the worker runs it
    /// at most once and answers with its first result. Still uncertain when
    /// the worker cannot be reached again or the re-ask is lost too.
    pub fn call_once(&self, method: &str, params: Value) -> Result<Value> {
        self.once(method, params, None)
    }

    /// [`Self::call_once`], its first ask waiting at most `timeout`.
    pub fn call_once_within(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.once(method, params, Some(timeout))
    }

    fn once(&self, method: &str, params: Value, timeout: Option<Duration>) -> Result<Value> {
        ask_once(params, |params, again| {
            if !again {
                return match timeout {
                    Some(timeout) => self.call_timeout(method, params, timeout),
                    None => self.call(method, params),
                };
            }
            let Some(client) = self.reconnect() else {
                return Err(Uncertain(format!(
                    "Control request {method} lost its connection, and the worker could not be reached to ask again"
                ))
                .into());
            };
            client.call_timeout(method, params, REASK)
        })
    }

    /// Connects a fresh client to the same control socket and plugin name, if
    /// known (from [`Client::connect`]).
    pub fn open_sibling(&self) -> Result<Option<Self>> {
        let Some((path, plugin)) = &self.origin else {
            return Ok(None);
        };
        Ok(Some(Self::connect(path, plugin)?))
    }

    fn reconnect(&self) -> Option<Client> {
        let (path, plugin) = self.origin.as_ref()?;
        let deadline = Instant::now() + RECONNECT;
        loop {
            match Client::connect(path, plugin) {
                Ok(client) => return Some(client),
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(200)),
                Err(_) => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::BufReader,
        os::unix::net::{UnixListener, UnixStream},
    };
    use vendetta_protocol::{Frame, PROTOCOL, read_frame, write_frame};

    /// Answers `hello`, then the next request's params.
    fn accept(listener: &UnixListener) -> (BufReader<UnixStream>, UnixStream, u64, Value) {
        let (stream, _) = listener.accept().unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let Some(Frame::Request { id, .. }) = read_frame(&mut reader).unwrap() else {
            panic!("expected hello");
        };
        write_frame(
            &mut writer,
            &Frame::Response {
                id,
                result: Some(json!({"protocol":PROTOCOL,"tmux_socket":"/tmp/tmux"})),
                error: None,
                uncertain: false,
            },
        )
        .unwrap();
        let Some(Frame::Request { id, params, .. }) = read_frame(&mut reader).unwrap() else {
            panic!("expected a request");
        };
        (reader, writer, id, params)
    }

    #[test]
    fn a_lost_link_asks_once_more_under_the_same_id() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = vendetta_instance::spawn(move || {
            // The first ask is read, and its connection ends unanswered.
            let (_, _, _, first) = accept(&listener);
            let (_reader, mut writer, id, again) = accept(&listener);
            assert_eq!(first["request_id"], again["request_id"]);
            assert_eq!(again["text"], "hi");
            write_frame(
                &mut writer,
                &Frame::Response {
                    id,
                    result: Some(json!({"id":"a","submitted":true})),
                    error: None,
                    uncertain: false,
                },
            )
            .unwrap();
            first["request_id"].as_str().unwrap().to_owned()
        });
        let client = Client::connect(&path, "test").unwrap();
        let answer = client
            .call_once("send_message", json!({"id":"a","text":"hi"}))
            .unwrap();
        assert_eq!(answer, json!({"id":"a","submitted":true}));
        assert!(valid_request_id(&server.join().unwrap()));
    }

    #[test]
    fn an_answer_or_a_refusal_is_never_asked_again() {
        let mut asks = Vec::new();
        let error = ask_once(json!({"id":"a"}), |params, again| {
            asks.push((params, again));
            anyhow::bail!("Unknown agent")
        })
        .unwrap_err();
        assert!(!uncertain(&error));
        assert_eq!(asks.len(), 1);
        // A re-ask's error, uncertain or not, is the caller's to settle.
        let mut asks = Vec::new();
        let error = ask_once(json!({"id":"a","request_id":"mine"}), |params, again| {
            asks.push((params["request_id"].clone(), again));
            if again {
                anyhow::bail!("Unknown agent handle");
            }
            Err(Uncertain("lost".into()).into())
        })
        .unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        assert_eq!(asks, [(json!("mine"), false), (json!("mine"), true)]);
    }

    #[test]
    fn a_scoped_request_id_is_its_callers_alone() {
        let id = scoped_request_id("worker:a", "turn-1");
        assert!(valid_request_id(&id));
        assert_eq!(id, scoped_request_id("worker:a", "turn-1"));
        assert_ne!(id, scoped_request_id("worker:b", "turn-1"));
        assert_ne!(id, scoped_request_id("worker:a", "turn-2"));
        assert_ne!(
            scoped_request_id("worker:a", "b"),
            scoped_request_id("worker:", "ab")
        );
    }

    #[test]
    fn request_ids_are_short_single_lines() {
        assert!(valid_request_id("a"));
        assert!(valid_request_id(&"x".repeat(64)));
        assert!(!valid_request_id(""));
        assert!(!valid_request_id(&"x".repeat(65)));
        assert!(!valid_request_id("a\nb"));
    }
}
