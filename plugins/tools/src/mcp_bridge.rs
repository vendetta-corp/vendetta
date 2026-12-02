//! `vendetta mcp-bridge SOCKET` (its code here, run by the `vendetta` binary
//! every machine carries): the MCP server Claude starts for a server
//! the admin shares. It relays JSON-RPC lines between Claude (stdio) and the
//! admin's proxy (`SOCKET`), which runs the server as the admin.
//!
//! The admin's change to the server ends its connection: the bridge connects
//! again, replays Claude's `initialize`, and tells Claude its tools changed
//! (`notifications/tools/list_changed`), so the session lists them again
//! without a restart. Calls in flight then get an error and are never sent
//! again. While the server is gone (no longer shared), lists are empty and
//! calls are refused, until it comes back. A server that could not start on
//! the admin's side says so (the cause stays in the admin's log), and the
//! bridge tries again now and then.
//!
//! It names the agent it runs under to the gateway on each connection with
//! that agent's caller token (`secret_caller` from its own worker; in a
//! machine the host signs it), which the gateway has the worker check before
//! a call carries it (`gateway::session::CALLER`).
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

const MAX_LINE: usize = 4 * 1024 * 1024;
/// How long the bridge waits for the server before answering for it, and its
/// socket may be missing before it is gone (`VENDETTA_TEST_BRIDGE_GONE_MS` in a test).
const FIRST: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_millis(250);
const REPLAY: &str = "vendetta-bridge-initialize";
use vendetta_protocol::MCP_START_FAILED as START_FAILED;
/// How long a server that would not start waits before the next try.
const START_AGAIN: Duration = Duration::from_secs(30);
/// How long the worker has to give the caller token: in a machine, its host signs it.
const CALLER_WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct State {
    /// The live connection's writer.
    server: Option<UnixStream>,
    /// Claude's `initialize` and `initialized`, replayed on each new connection.
    initialize: Option<Value>,
    initialized: Option<Value>,
    /// Requests sent to the server and not yet answered: each by id, with
    /// the request.
    in_flight: BTreeMap<String, Value>,
    /// The server could not start on the admin's side: what calls are told.
    start_failed: Option<String>,
    /// What the server said it can do, from its first `initialize` answer.
    capabilities: Value,
    /// The bridge answered `initialize` itself: the server was not there.
    answered_initialize: bool,
    /// Ever connected, and gone now.
    gone: bool,
    /// The calling agent's caller token, once its worker gave it.
    caller: Option<String>,
    /// The worker answered for the caller token, or would not: calls wait
    /// for it, so the first one goes for its agent too.
    caller_asked: bool,
}

/// The line that names the agent to the gateway.
fn caller_line(token: &str) -> Vec<u8> {
    let mut line = json!({"jsonrpc": "2.0", "method": crate::gateway::session::CALLER,
        "params": {"token": token}})
    .to_string()
    .into_bytes();
    line.push(b'\n');
    line
}

/// Asks this process's worker for its agent's caller token and tells the
/// gateway; none for a process no agent runs.
fn name_caller(shared: &Shared) {
    let token = (|| -> Result<String> {
        let client =
            vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "mcp-bridge")?;
        let answer = client.call_timeout(
            vendetta_protocol::secrets::SECRET_CALLER,
            json!({}),
            CALLER_WAIT,
        )?;
        let token = answer["token"].as_str().unwrap_or_default();
        anyhow::ensure!(token.starts_with("vc1."), "No caller token");
        Ok(token.to_owned())
    })();
    let mut state = shared.state.lock().unwrap();
    if let Ok(token) = token {
        if let Some(server) = state.server.as_mut() {
            let _ = server.write_all(&caller_line(&token));
        }
        state.caller = Some(token);
    }
    state.caller_asked = true;
    drop(state);
    shared.changed.notify_all();
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    out: Mutex<std::io::Stdout>,
    /// The admin as this person's directory names them.
    admin: String,
}

impl Shared {
    fn emit(&self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        let mut out = self.out.lock().unwrap();
        let _ = out.write_all(line.as_bytes());
        let _ = out.flush();
    }

    fn error(&self, id: &Value, message: &str) {
        self.emit(
            &json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": message}}),
        );
    }

    /// Tells Claude to list again what the server offers.
    fn list_changed(&self, capabilities: &Value) {
        self.emit(&json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}));
        for kind in ["prompts", "resources"] {
            if capabilities.get(kind).is_some() {
                self.emit(&json!({"jsonrpc": "2.0", "method": format!("notifications/{kind}/list_changed")}));
            }
        }
    }
}

fn key(id: &Value) -> String {
    id.to_string()
}

/// Answers a request while the server is not there.
fn answer_alone(shared: &Shared, message: &Value) {
    let id = &message["id"];
    if id.is_null() {
        return;
    }
    let result = match message["method"].as_str().unwrap_or("") {
        "initialize" => {
            shared.state.lock().unwrap().answered_initialize = true;
            json!({
                "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": {"tools": {"listChanged": true}},
                "serverInfo": {"name": "vendetta-bridge", "version": env!("CARGO_PKG_VERSION")},
            })
        }
        "tools/list" => json!({"tools": []}),
        "prompts/list" => json!({"prompts": []}),
        "resources/list" => json!({"resources": []}),
        "resources/templates/list" => json!({"resourceTemplates": []}),
        "ping" => json!({}),
        _ => {
            let failed = shared.state.lock().unwrap().start_failed.clone();
            shared.error(
                id,
                failed.as_deref().unwrap_or(
                    "This server is not shared with you now; it may be back once the admin shares it again",
                ),
            );
            return;
        }
    };
    shared.emit(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn read_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> std::io::Result<bool> {
    line.clear();
    let read = reader
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', line)?;
    if line.len() > MAX_LINE {
        return Err(std::io::Error::other("A message over 4 MiB"));
    }
    Ok(read > 0)
}

/// Keeps a connection to the server: on each, replays the handshake, then
/// relays what the server says until it ends.
fn connector(shared: Arc<Shared>, socket: PathBuf) {
    // Since when the server has not been there: at the start, or after a
    // connection ended (a changed definition restarts it at once).
    let mut missing_since = Instant::now();
    let mut ever = false;
    let gone_after = crate::timer("BRIDGE_GONE", FIRST);
    // The wait before connecting again after a connection the server said
    // nothing on: one refused on the way (a link of another version, a
    // proxy down) ends at once, and is never retried in a spin.
    let mut quiet = Duration::ZERO;
    loop {
        thread::sleep(quiet);
        let stream = match UnixStream::connect(&socket) {
            Ok(stream) => stream,
            Err(_) => {
                // Not there for a while: gone, and requests are answered here.
                if missing_since.elapsed() >= gone_after {
                    let mut state = shared.state.lock().unwrap();
                    if !state.gone {
                        state.gone = true;
                        let capabilities = state.capabilities.clone();
                        drop(state);
                        shared.changed.notify_all();
                        if ever {
                            shared.list_changed(&capabilities);
                        }
                    }
                }
                thread::sleep(if shared.state.lock().unwrap().gone {
                    RETRY * 8
                } else {
                    RETRY
                });
                continue;
            }
        };
        let Ok(mut writer) = stream.try_clone() else {
            thread::sleep(RETRY);
            continue;
        };
        let replayed = {
            let state = shared.state.lock().unwrap();
            (state.initialize.clone(), state.initialized.clone())
        };
        let again = ever || shared.state.lock().unwrap().answered_initialize;
        let mut reader = BufReader::new(stream);
        let mut heard = false;
        // A later connection replays Claude's handshake, its answer kept here.
        if again && let (Some(mut initialize), initialized) = replayed {
            initialize["id"] = json!(REPLAY);
            let mut line = initialize.to_string();
            line.push('\n');
            if writer.write_all(line.as_bytes()).is_err() {
                quiet = unheard(quiet);
                continue;
            }
            let mut answer = Vec::new();
            match read_line(&mut reader, &mut answer) {
                Ok(true) => {
                    let value = serde_json::from_slice::<Value>(&answer).unwrap_or_default();
                    if value["method"] == START_FAILED {
                        start_failed(&shared, &value);
                        missing_since = Instant::now();
                        thread::sleep(START_AGAIN);
                        continue;
                    }
                    shared.state.lock().unwrap().capabilities =
                        value["result"]["capabilities"].clone();
                    (heard, quiet) = (true, Duration::ZERO);
                }
                _ => {
                    quiet = unheard(quiet);
                    continue;
                }
            }
            if let Some(initialized) = initialized {
                let mut line = initialized.to_string();
                line.push('\n');
                let _ = writer.write_all(line.as_bytes());
            }
        }
        {
            let mut state = shared.state.lock().unwrap();
            if let Some(token) = &state.caller {
                let _ = writer.write_all(&caller_line(token));
            }
            state.server = Some(writer);
            state.gone = false;
        }
        shared.changed.notify_all();
        if again {
            let capabilities = shared.state.lock().unwrap().capabilities.clone();
            shared.list_changed(&capabilities);
        }
        ever = true;
        let mut line = Vec::new();
        while let Ok(true) = read_line(&mut reader, &mut line) {
            heard = true;
            quiet = Duration::ZERO;
            let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if message["method"] == START_FAILED {
                start_failed(&shared, &message);
                break;
            }
            shared.state.lock().unwrap().start_failed = None;
            if !message["id"].is_null() && message.get("method").is_none() {
                let mut state = shared.state.lock().unwrap();
                state.in_flight.remove(&key(&message["id"]));
                if state.capabilities.is_null()
                    && let Some(capabilities) = message["result"].get("capabilities")
                {
                    state.capabilities = capabilities.clone();
                }
            }
            shared.emit(&message);
        }
        if !heard {
            quiet = unheard(quiet);
        }
        // The server's connection ended: what was in flight fails, once.
        missing_since = Instant::now();
        let (lost, failed) = {
            let mut state = shared.state.lock().unwrap();
            state.server = None;
            (
                std::mem::take(&mut state.in_flight),
                state.start_failed.clone(),
            )
        };
        for request in lost.into_values() {
            match &failed {
                // Claude's handshake is answered here, so the server's tools
                // can come once it starts.
                Some(_) if request["method"] == "initialize" => answer_alone(&shared, &request),
                Some(text) => shared.error(&request["id"], text),
                None => shared.error(
                    &request["id"],
                    "The server changed while this ran; it was not sent again",
                ),
            }
        }
        if failed.is_some() {
            thread::sleep(START_AGAIN);
        }
    }
}

/// The next wait after a connection that ended unheard: [`RETRY`], doubling
/// to eight times it.
fn unheard(quiet: Duration) -> Duration {
    (quiet * 2).clamp(RETRY, RETRY * 8)
}

/// The admin's proxy could not start the server: calls are told so until it
/// starts, and lists are empty meanwhile.
fn start_failed(shared: &Shared, message: &Value) {
    let name = message["params"]["server"]
        .as_str()
        .filter(|name| crate::share::inventory::valid_name(name))
        .unwrap_or("This server");
    let text = format!("{name} couldn't start on {}'s side", shared.admin);
    let mut state = shared.state.lock().unwrap();
    state.start_failed = Some(text);
    state.gone = true;
    drop(state);
    shared.changed.notify_all();
}

/// Relays Claude's stdio to the shared server at `socket`; `admin` names
/// the admin in what Claude is told when the server could not start.
pub fn run(socket: &Path, admin: String) -> Result<()> {
    let shared = Arc::new(Shared {
        state: Mutex::new(State::default()),
        changed: Condvar::new(),
        out: Mutex::new(std::io::stdout()),
        admin,
    });
    {
        let (shared, socket) = (shared.clone(), socket.to_path_buf());
        thread::Builder::new()
            .name("mcp-bridge".into())
            .spawn(move || connector(shared, socket))?;
    }
    {
        let shared = shared.clone();
        thread::Builder::new()
            .name("mcp-bridge caller".into())
            .spawn(move || name_caller(&shared))?;
    }
    let mut stdin = BufReader::new(std::io::stdin());
    let mut line = Vec::new();
    while read_line(&mut stdin, &mut line)? {
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let method = message["method"].as_str().unwrap_or("").to_owned();
        let mut state = shared.state.lock().unwrap();
        if method == "initialize" {
            state.initialize = Some(message.clone());
        } else if method == "notifications/initialized" {
            state.initialized = Some(message.clone());
        }
        // A call waits until the gateway knows whom it is for.
        if method == "tools/call" {
            let deadline = Instant::now() + CALLER_WAIT;
            while !state.caller_asked && Instant::now() < deadline {
                state = shared.changed.wait_timeout(state, RETRY).unwrap().0;
            }
        }
        // The first requests wait for the server while it may still come.
        let deadline = Instant::now() + FIRST;
        while state.server.is_none() && !state.gone && Instant::now() < deadline {
            state = shared.changed.wait_timeout(state, RETRY).unwrap().0;
        }
        if state.server.is_some() {
            if !message["id"].is_null() {
                state.in_flight.insert(key(&message["id"]), message.clone());
            }
            let mut out = line.clone();
            if !out.ends_with(b"\n") {
                out.push(b'\n');
            }
            let sent = state
                .server
                .as_mut()
                .is_some_and(|server| server.write_all(&out).is_ok());
            if !sent {
                state.in_flight.remove(&key(&message["id"]));
                drop(state);
                answer_alone(&shared, &message);
            }
        } else {
            drop(state);
            answer_alone(&shared, &message);
        }
    }
    // Claude closed its end: answers still on their way go out first, briefly.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !shared.state.lock().unwrap().in_flight.is_empty() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_while_gone_get_empty_lists_and_refusals() {
        // Answers go to stdout; this checks what is answered, by shape.
        let shared = Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            out: Mutex::new(std::io::stdout()),
            admin: "the admin".into(),
        };
        answer_alone(
            &shared,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        );
        assert!(shared.state.lock().unwrap().answered_initialize);
    }

    #[test]
    fn a_server_that_ends_every_connection_at_once_is_never_spun_on() {
        // As a link of another version refuses each connection: accepted,
        // then ended before a word.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        {
            let accepted = accepted.clone();
            thread::spawn(move || {
                for stream in listener.incoming() {
                    drop(stream);
                    accepted.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                }
            });
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            out: Mutex::new(std::io::stdout()),
            admin: "the admin".into(),
        });
        let started = Instant::now();
        thread::spawn(move || connector(shared, path));
        // It tries again, after 250 ms, then 500: a spin makes thousands meanwhile.
        let count = || accepted.load(std::sync::atomic::Ordering::Acquire);
        while count() < 3 {
            assert!(started.elapsed() < Duration::from_secs(20), "it gave up");
            thread::sleep(Duration::from_millis(5));
        }
        let elapsed = started.elapsed();
        assert!(
            elapsed >= RETRY * 3 && count() <= 4,
            "{} connections in {elapsed:?}",
            count()
        );
    }
}
