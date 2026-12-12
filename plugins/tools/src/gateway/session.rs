//! One session on a target's gateway: a Claude session's `vendetta
//! mcp-bridge`, speaking MCP. It lists the target's tools, and calls each on
//! its upstream through a session of its own, started at its first call and
//! ended with it, so an upstream that keeps state keeps it per session.
//!
//! The bridge names the agent it runs under with a caller token
//! ([`CALLER`]); once the worker confirms it names a live agent of this very
//! target, calls to a server on this host carry it (`bridge::CALLER_HEADER`),
//! so a filler such as brave-mcp types a secret for that agent alone.
use super::{Gate, Gateway, fleet, upstream::Upstream};
use crate::share::bridge::MAX_LINE;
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

/// How often a first listing looks whether its upstreams were listed.
const FIRST_LIST_POLL: Duration = Duration::from_millis(50);
/// How long one call may run.
const CALL: Duration = Duration::from_secs(30 * 60);
/// Calls one session runs at once; more are refused until one ends.
const CALLS: usize = 32;
/// The notification a target's bridge names its agent with: `{token}`, the
/// agent's `secret_caller` token.
pub const CALLER: &str = "notifications/vendetta/caller";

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
        let _ = self.writer.lock().unwrap().write_all(&line);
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

    /// Its session to another gateway, one for all that gateway's servers.
    fn remote(&self, gateway: &Gateway, provider: &str) -> Result<Arc<Upstream>, String> {
        let slot = self
            .upstreams
            .lock()
            .unwrap()
            .entry(format!("@{provider}"))
            .or_default()
            .clone();
        let mut slot = slot.lock().unwrap();
        if let Some(live) = slot.as_ref().filter(|live| !live.closed()) {
            return Ok(live.clone());
        }
        match fleet::connect(gateway.state(), provider, Arc::new(|_: &str| {})) {
            Ok(live) => {
                *slot = Some(live.clone());
                Ok(live)
            }
            Err(error) => {
                eprintln!("vendetta-tools: {error:#}");
                Err(format!("{provider} is offline"))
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
            &gateway.cwd,
            &gateway.store,
            gateway.started_for(&server),
            notify,
        );
        match started {
            Ok(live) => {
                *slot = Some(live.clone());
                Ok(live)
            }
            Err(error) => {
                eprintln!("vendetta-tools: start {name}: {error:#}");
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
/// `peer` is a fleet connection's number: another gateway, which may say
/// what it wants listed and ask for skills.
pub fn serve(
    stream: UnixStream,
    gate: Arc<Gate>,
    gateway: Arc<Gateway>,
    peer: Option<u64>,
) -> Result<()> {
    let session = Arc::new(Session {
        writer: Mutex::new(stream.try_clone()?),
        upstreams: Mutex::default(),
        calls: AtomicUsize::new(0),
        caller: Mutex::default(),
    });
    gate.register(&session);
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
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
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let method = message["method"].as_str();
        if let (Some(peer), Some("notifications/vendetta/wanted")) = (peer, method) {
            let servers = message["params"]["servers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .take(4096)
                .collect();
            let browse = message["params"]["browse"] == true;
            gateway.peer_wants(peer, Some((servers, browse)));
            continue;
        }
        // A target's bridge names its agent; another gateway never does.
        if peer.is_none() && method == Some(CALLER) {
            let token = message["params"]["token"].as_str().unwrap_or_default();
            let named = token.len() <= 1024 && gateway.caller_of(&gate.id, token);
            if !named {
                eprintln!(
                    "vendetta-tools: {}: a session's caller token names no running agent of it; \
                     its calls go without one",
                    gate.id
                );
            }
            *session.caller.lock().unwrap() = named.then(|| token.to_owned());
            continue;
        }
        let (Some(method), Some(id)) = (method, message.get("id")) else {
            // Notifications, and answers to nothing it asked.
            continue;
        };
        let params = &message["params"];
        let asked = |answer: anyhow::Result<Value>| match answer {
            Ok(value) => answer_of(id, value),
            Err(error) => refusal(id, -32000, &format!("{error:#}")),
        };
        let inventory = || gateway.inventory.read().unwrap();
        let reply = match method {
            "vendetta/skills" if peer.is_some() => answer(id, super::fleet::skills(&inventory())),
            "vendetta/skill" if peer.is_some() => asked(super::fleet::skill(
                &inventory(),
                params["name"].as_str().unwrap_or_default(),
            )),
            "vendetta/skill_file" if peer.is_some() => asked(super::fleet::skill_file(
                &inventory(),
                params["name"].as_str().unwrap_or_default(),
                params["hash"].as_str().unwrap_or_default(),
                params["path"].as_str().unwrap_or_default(),
            )),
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
                let listed = || match peer {
                    Some(peer) => gateway.peer_listed(peer),
                    None => !gate.view().pending,
                };
                while !listed() && Instant::now() < deadline {
                    thread::sleep(FIRST_LIST_POLL);
                }
                let tools = match peer {
                    Some(_) => gateway.peer_view().listed(),
                    None => gate.view().listed(),
                };
                answer(id, json!({"tools": tools}))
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
    if let Some(peer) = peer {
        gateway.peer_wants(peer, None);
    }
    Ok(())
}

fn answer_of(id: &Value, result: Value) -> Value {
    answer(id, result)
}

fn call(session: &Session, gate: &Gate, gateway: &Gateway, id: &Value, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or_default();
    let view = gate.view();
    let Some(tool) = view.find(name) else {
        return refusal(id, -32602, &format!("Unknown tool: {name}"));
    };
    // Another gateway's tool is `SERVER/TOOL` there.
    let (upstream, called) = match fleet::remote(&tool.upstream) {
        Some((server, provider)) => (
            session
                .remote(gateway, provider)
                .map_err(|text| format!("{name}: {text}")),
            format!("{server}/{}", tool.tool),
        ),
        None => (session.upstream(gateway, &tool.upstream), tool.tool.clone()),
    };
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
        Ok(Ok(result)) => answer(id, result),
        Ok(Err(error)) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
        Err(error) => answer(id, failure(&format!("{name}: {error:#}"))),
    }
}
