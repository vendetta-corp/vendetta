//! One session on a target's gateway: a Claude session's `vendetta
//! mcp-bridge`, speaking MCP. It lists the target's tools, and calls each on
//! its upstream through a session of its own, started at its first call and
//! ended with it, so an upstream that keeps state keeps it per session.
//!
//! The bridge names the agent it runs under with a caller token
//! ([`vendetta_library::mcp_bridge::CALLER`]); the worker's relay passes it on only once it confirmed the
//! token names a live agent of this very target, and then calls to a server
//! the owner marked `--caller` (on loopback or the tailnet) carry it
//! (`http::CALLER_HEADER`), so a filler such as brave-mcp types a secret for
//! that agent alone.
use super::{Gate, Gateway, http::MAX_LINE, upstream::Upstream};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_library::mcp_bridge::CALLER;

/// How often a first listing looks whether its upstreams were listed.
const FIRST_LIST_POLL: Duration = Duration::from_millis(50);
/// How long one call may run.
const CALL: Duration = Duration::from_secs(30 * 60);
/// How long a write to a session's client may block.
const WRITE: Duration = Duration::from_secs(10);
/// Calls one session runs at once; more are refused until one ends.
const CALLS: usize = 32;

/// The caller notification's token if `line` parses as one, else `None`;
/// `Some(None)` for a caller line naming no usable token. Decided on parsed
/// JSON alone, so an escaped method name is the same name.
pub fn caller_line(line: &[u8]) -> Option<Option<String>> {
    #[derive(serde::Deserialize)]
    struct Params {
        token: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Message {
        method: Option<String>,
        params: Option<Params>,
    }
    let message: Message = serde_json::from_slice(line).ok()?;
    (message.method.as_deref() == Some(CALLER)).then(|| {
        message
            .params
            .and_then(|params| params.token)
            .filter(|token| !token.is_empty() && token.len() <= 1024)
    })
}

type Slot = Arc<Mutex<Option<Arc<Upstream>>>>;

pub struct Session {
    writer: Mutex<UnixStream>,
    upstreams: Mutex<HashMap<String, Slot>>,
    calls: AtomicUsize,
    /// The agent this session is for, as a token the worker confirmed.
    caller: Mutex<Option<String>>,
}

impl Session {
    fn send(&self, message: &Value) {
        let mut line = serde_json::to_vec(message).unwrap_or_default();
        line.push(b'\n');
        let mut writer = self.writer.lock().unwrap();
        // A client that stopped reading is cut, not waited for.
        if writer.write_all(&line).is_err() {
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
    }

    pub fn list_changed(&self) {
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}));
    }

    /// The upstreams it holds a live session to.
    pub fn upstreams(&self) -> Vec<String> {
        self.upstreams
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, slot)| {
                slot.lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|upstream| !upstream.closed())
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn end(&self) {
        let _ = self
            .writer
            .lock()
            .unwrap()
            .shutdown(std::net::Shutdown::Both);
    }

    fn close_upstreams(&self) {
        for slot in self.upstreams.lock().unwrap().values() {
            if let Some(upstream) = slot.lock().unwrap().take() {
                upstream.close();
            }
        }
    }

    /// Its session to `name`, started now if it has none or the definition changed.
    fn upstream(&self, gateway: &Gateway, name: &str) -> Result<Arc<Upstream>, String> {
        let server = gateway
            .server(name)
            .ok_or_else(|| format!("{name} is no longer shared"))?;
        let slot = self
            .upstreams
            .lock()
            .unwrap()
            .entry(name.to_owned())
            .or_default()
            .clone();
        let mut slot = slot.lock().unwrap();
        if let Some(live) = slot.as_ref() {
            if !live.closed() && live.hash == server.hash {
                return Ok(live.clone());
            }
            live.close();
        }
        let notify: super::upstream::Notify = Arc::new(|_: &str| {});
        let started = Upstream::connect(
            &server,
            &gateway.vault,
            &gateway.tokens,
            gateway.called_for(&server),
            notify,
        );
        match started {
            Ok(live) => {
                *slot = Some(live.clone());
                Ok(live)
            }
            Err(error) => {
                eprintln!("vendetta-library: start {name}: {error:#}");
                Err(format!(
                    "{name} couldn't start on {}'s side",
                    gateway.admin.read().unwrap()
                ))
            }
        }
    }
}

fn answer(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn refusal(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// A call's failure as the model reads it.
fn failure(text: &str) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": true})
}

/// Serves one connection until it ends; its upstream sessions end with it.
/// `reader` holds what was read of `stream` already.
pub fn serve(
    stream: UnixStream,
    reader: BufReader<UnixStream>,
    gate: Arc<Gate>,
    gateway: Arc<Gateway>,
) -> Result<()> {
    stream.set_write_timeout(Some(WRITE))?;
    let session = Arc::new(Session {
        writer: Mutex::new(stream.try_clone()?),
        upstreams: Mutex::default(),
        calls: AtomicUsize::new(0),
        caller: Mutex::default(),
    });
    gate.register(&session);
    let mut reader = reader;
    let mut line = Vec::new();
    let mut first = true;
    loop {
        line.clear();
        match (&mut reader)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)
        {
            Ok(0) | Err(_) => break,
            Ok(_) if line.len() > MAX_LINE => break,
            Ok(_) => {}
        }
        // The worker's relay names the agent on the first line, after
        // confirming it; a later naming is dropped.
        if let Some(token) = caller_line(&line) {
            if std::mem::take(&mut first) {
                *session.caller.lock().unwrap() = token;
            }
            continue;
        }
        first = false;
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        // The worker's relay says what its target may use now: the gate's
        // view follows, and a call to what is no longer allowed is refused.
        if let Some(relay) = message.get("relay") {
            let allow = super::Allow::of(relay);
            gateway.apply_rules(&gate.id, allow, super::relay::generation_of(relay));
            continue;
        }
        let method = message["method"].as_str();
        let (Some(method), Some(id)) = (method, message.get("id")) else {
            // Notifications, and answers to nothing it asked.
            continue;
        };
        let params = &message["params"];
        let reply = match method {
            "initialize" => answer(
                id,
                json!({
                    "protocolVersion": params["protocolVersion"].as_str()
                        .unwrap_or(super::upstream::PROTOCOL),
                    "capabilities": {"tools": {"listChanged": true}},
                    "serverInfo": {"name": super::SERVER, "version": env!("CARGO_PKG_VERSION")},
                }),
            ),
            "ping" => answer(id, json!({})),
            "tools/list" => {
                // An upstream picked a moment ago may be listing still: its
                // tools come in this answer, not in a later `list_changed`
                // that a turn already under way would miss.
                let deadline = Instant::now() + super::FIRST_LIST;
                while gate.view().pending && Instant::now() < deadline {
                    thread::sleep(FIRST_LIST_POLL);
                }
                answer(id, json!({"tools": gate.view().listed()}))
            }
            "resources/list" => answer(id, json!({"resources": []})),
            "resources/templates/list" => answer(id, json!({"resourceTemplates": []})),
            "prompts/list" => answer(id, json!({"prompts": []})),
            "tools/call" => {
                if session.calls.fetch_add(1, Ordering::AcqRel) >= CALLS {
                    session.calls.fetch_sub(1, Ordering::AcqRel);
                    refusal(id, -32000, "Too many calls at once; try again")
                } else {
                    let (caller, gate, gateway) = (session.clone(), gate.clone(), gateway.clone());
                    let (call_id, call_params) = (id.clone(), params.clone());
                    let spawned =
                        thread::Builder::new()
                            .name("gateway call".into())
                            .spawn(move || {
                                let reply = call(&caller, &gate, &gateway, &call_id, &call_params);
                                caller.send(&reply);
                                caller.calls.fetch_sub(1, Ordering::AcqRel);
                            });
                    match spawned {
                        Ok(_) => continue,
                        Err(_) => {
                            session.calls.fetch_sub(1, Ordering::AcqRel);
                            refusal(id, -32000, "Could not run the call")
                        }
                    }
                }
            }
            _ => refusal(id, -32601, "Not offered through Vendetta"),
        };
        session.send(&reply);
    }
    session.close_upstreams();
    Ok(())
}

fn call(session: &Session, gate: &Gate, gateway: &Gateway, id: &Value, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or_default();
    let view = gate.view();
    let Some(tool) = view.find(name) else {
        return refusal(id, -32602, &format!("Unknown tool: {name}"));
    };
    let (upstream, called) = (session.upstream(gateway, &tool.upstream), tool.tool.clone());
    let upstream = match upstream {
        Ok(upstream) => upstream,
        Err(text) => return answer(id, failure(&text)),
    };
    let mut forwarded = json!({"name": called, "arguments": params["arguments"]});
    if params["arguments"].is_null() {
        forwarded["arguments"] = json!({});
    }
    let caller = session.caller.lock().unwrap().clone();
    match upstream.ask_for("tools/call", forwarded, CALL, caller.as_deref()) {
        Ok(Ok(result)) => {
            gateway.answered(&upstream.name, &upstream.hash);
            answer(id, result)
        }
        Ok(Err(error)) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
        Err(error) => answer(id, failure(&format!("{name}: {error:#}"))),
    }
}
