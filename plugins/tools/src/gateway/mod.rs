//! The MCP gateway, on the coordinator (or the one worker with none): each
//! relay a worker opens for a target (`relay`) reaches the owner's MCP
//! servers as one server, `vendetta`, which lists only the tools allowed for
//! it and calls each on its upstream. A server is a URL of the library;
//! header values are read through the vault when a session starts.
//!
//! An upstream's tools are listed by one session the gateway keeps while any
//! relay allows it, again when it says its list changed and every
//! [`RELIST`]; the last listing is kept (`tools/catalog/`), so a server that
//! cannot be reached now keeps its tools listed, its calls refused. Names
//! are each target's (`names`), kept in `tools/names/`. A change in what a
//! target sees is told to its sessions as `notifications/tools/list_changed`.
//! A session's listing waits, up to [`FIRST_LIST`], for each upstream its
//! target allows to be listed once, so an agent started just after a pick
//! sees its tools.
pub mod http;
pub mod names;
pub mod oauth;
pub mod reach;
pub mod relay;
pub mod session;
pub mod upstream;
pub mod vault;

use http::Outcome;
use names::{Names, Wanted};
use oauth::Tokens;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use upstream::{Server, Upstream};
use vault::Vault;
use vendetta_library::entries::McpEntry;
use vendetta_protocol::rpc::library::McpState;

/// The one server a target's Claude sees.
pub const SERVER: &str = "vendetta";
/// How often an allowed upstream's tools are listed again.
pub const RELIST: Duration = Duration::from_secs(60);
/// How long a listing that failed waits before the next.
const RETRY: Duration = Duration::from_secs(30);
/// How long a session's `tools/list` waits for an allowed upstream not
/// listed yet: Claude counts the server as connecting meanwhile.
pub const FIRST_LIST: Duration = Duration::from_secs(10);

/// [`RETRY`]; `VENDETTA_TEST_GATEWAY_RETRY_MS` in a test.
fn retry() -> Duration {
    crate::timer("GATEWAY_RETRY", RETRY)
}

/// What is wrong with each server, with the definition's hash then: a
/// changed definition clears it.
#[derive(Default)]
struct Failures {
    /// It did not start or list its tools: a start or a listing clears it.
    starts: BTreeMap<String, (String, Outcome)>,
    /// It started and then turned a call down, while its listings pass: only
    /// a call it answers clears it, for some list their tools to anyone. One
    /// that turns a listing down too does not, so its next listing counts.
    calls: BTreeMap<String, (String, Outcome)>,
    /// Raised by [`Gateway::forget`]: what began before it says nothing now.
    epochs: BTreeMap<String, u64>,
}

impl Failures {
    fn epoch(&self, name: &str) -> u64 {
        self.epochs.get(name).copied().unwrap_or_default()
    }
}

/// Takes the failure of `name` at `hash` out of `kept`.
fn clear(kept: &mut BTreeMap<String, (String, Outcome)>, name: &str, hash: &str) {
    if kept.get(name).is_some_and(|(at, _)| at == hash) {
        kept.remove(name);
    }
}

/// One upstream's tools as last listed.
#[derive(Default)]
struct Catalog {
    /// The definition's hash they were listed with.
    hash: String,
    tools: Vec<Value>,
    listed_at: Option<Instant>,
    /// A failed listing waits until then, unless the definition changed
    /// from the one that failed.
    retry_at: Option<(Instant, String)>,
    error: Option<String>,
    /// The session kept for listing, while a target allows it.
    live: Option<Arc<Upstream>>,
    busy: bool,
    /// It said its tools changed.
    dirty: Arc<AtomicBool>,
}

/// What a target's sessions list: each tool as the target names it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub tools: Vec<Exposed>,
    /// An upstream the target allows has not been listed yet.
    pub pending: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Exposed {
    pub name: String,
    pub upstream: String,
    pub tool: String,
    /// The upstream's definition of it, under the target's name.
    pub definition: Value,
}

impl View {
    pub fn find(&self, name: &str) -> Option<&Exposed> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    pub fn listed(&self) -> Vec<Value> {
        self.tools
            .iter()
            .map(|tool| tool.definition.clone())
            .collect()
    }
}

/// One target's gateway: what it sees now and its live sessions.
pub struct Gate {
    pub id: String,
    view: RwLock<Arc<View>>,
    sessions: Mutex<Vec<Weak<session::Session>>>,
    /// A gate is kept this long before its first session registers.
    born: Instant,
    /// The newest rules generation applied to it: an older frame is stale.
    generation: Mutex<u64>,
}

impl Gate {
    pub fn new(id: &str) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_owned(),
            view: RwLock::default(),
            sessions: Mutex::default(),
            born: Instant::now(),
            generation: Mutex::new(0),
        })
    }

    pub fn view(&self) -> Arc<View> {
        self.view.read().unwrap().clone()
    }

    /// Sets what it sees; a change is told to every session.
    pub fn set_view(&self, view: View) -> bool {
        {
            let mut current = self.view.write().unwrap();
            if **current == view {
                return false;
            }
            let same = current.tools == view.tools;
            *current = Arc::new(view);
            if same {
                return false;
            }
        }
        // Off the caller's thread: one session that reads slowly holds
        // up neither the worker's heartbeat nor the other sessions.
        for session in self.live_sessions() {
            thread::spawn(move || session.list_changed());
        }
        true
    }

    pub(crate) fn register(&self, session: &Arc<session::Session>) {
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|kept| kept.strong_count() > 0);
        sessions.push(Arc::downgrade(session));
    }

    fn live_sessions(&self) -> Vec<Arc<session::Session>> {
        self.sessions
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }

    /// Each upstream's sessions using it now; counts only.
    #[cfg(test)]
    pub fn in_use(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for session in self.live_sessions() {
            for upstream in session.upstreams() {
                *counts.entry(upstream).or_default() += 1;
            }
        }
        counts
    }

    /// Whether any session is open on it, or it is new.
    pub fn in_use_by_any(&self) -> bool {
        self.born.elapsed() < Duration::from_secs(10) || !self.live_sessions().is_empty()
    }

    /// The target is gone: its sessions end.
    pub fn stop(&self) {
        for session in self.live_sessions() {
            session.end();
        }
    }
}

/// What a relay allows its target: every server and tool but `skip`, or the
/// ones named. Names are `mcp:NAME` and `tool:SERVER/TOOL`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allow {
    pub all: bool,
    pub names: Vec<String>,
    pub skip: Vec<String>,
}

impl Allow {
    /// From a relay's first line: `allow` is `"all"` or a list.
    pub fn of(line: &Value) -> Self {
        let strings = |value: &Value| -> Vec<String> {
            value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|name| name.as_str().map(str::to_owned))
                .take(4096)
                .collect()
        };
        Self {
            all: line["allow"] == "all",
            names: strings(&line["allow"]),
            skip: strings(&line["skip"]),
        }
    }

    fn servers(&self) -> Vec<String> {
        self.names
            .iter()
            .filter_map(|name| name.strip_prefix("mcp:").map(str::to_owned))
            .collect()
    }

    fn tools(&self) -> Vec<String> {
        self.names
            .iter()
            .filter_map(|name| name.strip_prefix("tool:").map(str::to_owned))
            .collect()
    }

    fn skips(&self, server: &str, tool: Option<&str>) -> bool {
        self.skip.iter().any(|skip| {
            skip.strip_prefix("mcp:") == Some(server)
                || tool.is_some_and(|tool| {
                    skip.strip_prefix("tool:") == Some(&format!("{server}/{tool}"))
                })
        })
    }
}

pub struct Gateway {
    pub vault: Arc<dyn Vault>,
    pub tokens: Arc<Tokens>,
    servers: RwLock<BTreeMap<String, Server>>,
    failures: Arc<Mutex<Failures>>,
    cache: PathBuf,
    names_dir: PathBuf,
    catalogs: Mutex<BTreeMap<String, Catalog>>,
    names: Mutex<BTreeMap<String, Names>>,
    /// Raised whenever a listing changed.
    version: AtomicU64,
    /// What the relays that are open allow, by their id.
    relays: Mutex<BTreeMap<String, (Arc<Gate>, Allow)>>,
    /// The owner as people know them: what a target is told of a server
    /// that would not start.
    pub admin: RwLock<String>,
    /// Sign-ins begun and waiting for the browser, by session.
    pub logins: Mutex<BTreeMap<String, oauth::Pending>>,
}

impl Gateway {
    pub fn new(vault: Arc<dyn Vault>, tokens: Arc<Tokens>, state: &Path) -> Arc<Self> {
        let root = state.join("tools");
        let gateway = Self {
            vault,
            tokens,
            servers: RwLock::default(),
            failures: Arc::default(),
            cache: root.join("catalog"),
            names_dir: root.join("names"),
            catalogs: Mutex::default(),
            names: Mutex::default(),
            version: AtomicU64::new(0),
            relays: Mutex::default(),
            admin: RwLock::new("the owner".into()),
            logins: Mutex::default(),
        };
        gateway.load_cache();
        Arc::new(gateway)
    }

    /// The library's servers, as now.
    pub fn set_servers(&self, entries: &[McpEntry]) {
        let servers: BTreeMap<String, Server> = entries
            .iter()
            .map(|entry| (entry.name.clone(), Server::of(entry)))
            .collect();
        let current = |name: &String, (hash, _): &mut (String, Outcome)| {
            servers.get(name).is_some_and(|server| &server.hash == hash)
        };
        {
            let mut failures = self.failures.lock().unwrap();
            failures.starts.retain(current);
            failures.calls.retain(current);
        }
        *self.servers.write().unwrap() = servers;
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    fn file_name(key: &str) -> String {
        hex(&Sha256::digest(key.as_bytes()))[..16].to_owned()
    }

    fn load_cache(&self) {
        let Ok(entries) = std::fs::read_dir(&self.cache) else {
            return;
        };
        let mut catalogs = self.catalogs.lock().unwrap();
        for entry in entries.flatten() {
            let Some(kept) = std::fs::read(entry.path())
                .ok()
                .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            else {
                continue;
            };
            let Some(name) = kept["name"].as_str() else {
                continue;
            };
            catalogs.insert(
                name.to_owned(),
                Catalog {
                    hash: kept["hash"].as_str().unwrap_or_default().to_owned(),
                    tools: kept["tools"].as_array().cloned().unwrap_or_default(),
                    ..Catalog::default()
                },
            );
        }
    }

    fn keep(&self, name: &str, hash: &str, tools: &[Value]) {
        let path = self.cache.join(format!("{}.json", Self::file_name(name)));
        let body = json!({"name": name, "hash": hash, "tools": tools}).to_string();
        if let Err(error) = vendetta_protocol_rt::write_private(&path, body.as_bytes()) {
            eprintln!("vendetta-library: keep {name}'s tools: {error:#}");
        }
    }

    /// The `started` a listing's session to `server` reports through, for
    /// `mcp list`.
    pub fn started_for(&self, server: &Server) -> upstream::Started {
        self.report_for(server, false)
    }

    /// The same for a session that calls: what fails once it started is a call.
    pub fn called_for(&self, server: &Server) -> upstream::Started {
        self.report_for(server, true)
    }

    fn report_for(&self, server: &Server, calls: bool) -> upstream::Started {
        let failures = self.failures.clone();
        let (name, hash) = (server.name.clone(), server.hash.clone());
        let epoch = failures.lock().unwrap().epoch(&name);
        let began = AtomicBool::new(false);
        Arc::new(move |outcome| {
            let mut failures = failures.lock().unwrap();
            if failures.epoch(&name) != epoch {
                return;
            }
            if outcome == Outcome::Started {
                began.store(true, Ordering::Release);
                clear(&mut failures.starts, &name, &hash);
                return;
            }
            let refusal = |outcome| matches!(outcome, Outcome::SignIn | Outcome::Refused);
            let lists_to_anyone = !failures
                .starts
                .get(&name)
                .is_some_and(|(at, outcome)| *at == hash && refusal(*outcome));
            if refusal(outcome) && calls && began.load(Ordering::Acquire) && lists_to_anyone {
                failures.calls.insert(name.clone(), (hash.clone(), outcome));
            } else {
                if refusal(outcome) {
                    failures.calls.remove(&name);
                }
                failures
                    .starts
                    .insert(name.clone(), (hash.clone(), outcome));
            }
        })
    }

    /// `name`, defined as `hash`, answered a call.
    pub fn answered(&self, name: &str, hash: &str) {
        clear(&mut self.failures.lock().unwrap().calls, name, hash);
    }

    /// What is wrong with `name`, and the definition's hash then.
    fn failure(&self, name: &str) -> Option<(String, Outcome)> {
        let failures = self.failures.lock().unwrap();
        let failure = failures.starts.get(name);
        failure.or_else(|| failures.calls.get(name)).cloned()
    }

    /// What is wrong with `name`, `None` while nothing is known to be.
    pub fn trouble(&self, name: &str) -> Option<Outcome> {
        self.failure(name).map(|(_, outcome)| outcome)
    }

    /// How `entry` was when a session last reached for it, as it is defined now.
    pub fn state(&self, entry: &McpEntry) -> McpState {
        let hash = Server::of(entry).hash;
        if let Some((_, outcome)) = self.failure(&entry.name).filter(|(at, _)| *at == hash) {
            return match outcome {
                Outcome::Started => McpState::Ok,
                Outcome::SignIn => McpState::NeedsSignIn,
                Outcome::Refused => McpState::Refused,
                Outcome::Confirm => McpState::NeedsConfirm,
                Outcome::Failed => McpState::Failed,
            };
        }
        let catalogs = self.catalogs.lock().unwrap();
        match catalogs.get(&entry.name) {
            // It started, and then its tools could not be listed.
            Some(catalog) if catalog.retry_at.as_ref().is_some_and(|(_, at)| *at == hash) => {
                McpState::Failed
            }
            // A listing kept from an earlier run says nothing of now.
            Some(catalog) if catalog.hash == hash && catalog.listed_at.is_some() => McpState::Ok,
            _ => McpState::Unknown,
        }
    }

    /// The owner signed in to `name`, or removed it: what was known of it no
    /// longer stands, nor what a session begun before finds, and
    /// [`Self::upkeep`] reaches for it with no wait.
    pub fn forget(&self, name: &str) {
        {
            let mut failures = self.failures.lock().unwrap();
            failures.starts.remove(name);
            failures.calls.remove(name);
            *failures.epochs.entry(name.to_owned()).or_default() += 1;
        }
        if let Some(catalog) = self.catalogs.lock().unwrap().get_mut(name) {
            catalog.error = None;
            catalog.retry_at = None;
            catalog.listed_at = None;
        }
    }

    /// The server as it is now.
    pub fn server(&self, name: &str) -> Option<Server> {
        self.servers.read().unwrap().get(name).cloned()
    }

    pub fn server_names(&self) -> Vec<String> {
        self.servers.read().unwrap().keys().cloned().collect()
    }

    /// The gate of the relay `id`, made when none is open, with what it
    /// allows now. Every session of that target shares it.
    pub fn relay_gate(&self, id: &str, allow: Allow) -> Arc<Gate> {
        self.apply_rules(id, allow, 0).0
    }

    /// The gate of the relay `id` with the rules of `generation`, and whether
    /// they were taken: rules older than the newest one applied to that gate
    /// (a late frame from a session that read them before a revoke) are not.
    pub fn apply_rules(&self, id: &str, allow: Allow, generation: u64) -> (Arc<Gate>, bool) {
        let mut relays = self.relays.lock().unwrap();
        let (gate, kept) = relays
            .entry(id.to_owned())
            .or_insert_with(|| (Gate::new(id), allow.clone()));
        let mut newest = gate.generation.lock().unwrap();
        if generation < *newest {
            return (gate.clone(), false);
        }
        *newest = generation;
        *kept = allow.clone();
        // The view follows under the same check, so an older one never lands after a newer.
        gate.set_view(self.view(id, &allow));
        (gate.clone(), true)
    }

    /// Recomputes each open relay's view, forgets the ones nobody uses, and
    /// keeps every server any of them allows listed.
    pub fn tick(self: &Arc<Self>) {
        let open: Vec<Arc<Gate>> = {
            let mut relays = self.relays.lock().unwrap();
            relays.retain(|_, (gate, _)| gate.in_use_by_any());
            relays.values().map(|(gate, _)| gate.clone()).collect()
        };
        let mut wanted = BTreeSet::new();
        for gate in &open {
            // The rules as they are now, under the generation check `apply_rules` holds.
            let relays = self.relays.lock().unwrap();
            let Some((held, allow)) = relays.get(&gate.id) else {
                continue;
            };
            if !Arc::ptr_eq(held, gate) {
                continue;
            }
            let _newest = gate.generation.lock().unwrap();
            wanted.extend(self.allowed_servers(allow));
            gate.set_view(self.view(&gate.id, allow));
        }
        self.upkeep(&wanted);
    }

    fn allowed_servers(&self, allow: &Allow) -> BTreeSet<String> {
        let mut servers: BTreeSet<String> = if allow.all {
            self.server_names().into_iter().collect()
        } else {
            let mut picked: BTreeSet<String> = allow.servers().into_iter().collect();
            picked.extend(
                allow
                    .tools()
                    .iter()
                    .filter_map(|pick| pick.split_once('/').map(|(server, _)| server.to_owned())),
            );
            picked
        };
        servers.retain(|name| !allow.skips(name, None) || !allow.all);
        servers
    }

    /// Keeps each upstream in `wanted` listed and lets the rest go.
    pub fn upkeep(self: &Arc<Self>, wanted: &BTreeSet<String>) {
        let mut catalogs = self.catalogs.lock().unwrap();
        for (name, catalog) in catalogs.iter_mut() {
            if !wanted.contains(name)
                && let Some(live) = catalog.live.take()
            {
                live.close();
            }
        }
        let now = Instant::now();
        for name in wanted {
            let Some(server) = self.server(name) else {
                continue;
            };
            let catalog = catalogs.entry(name.clone()).or_default();
            let waiting = catalog
                .retry_at
                .as_ref()
                .is_some_and(|(at, hash)| *at > now && *hash == server.hash);
            if catalog.busy || waiting {
                continue;
            }
            let due = catalog.hash != server.hash
                || catalog.listed_at.is_none_or(|at| at.elapsed() >= RELIST)
                || catalog.dirty.swap(false, Ordering::AcqRel)
                || catalog.live.as_ref().is_none_or(|live| live.closed());
            if !due {
                continue;
            }
            catalog.busy = true;
            let live = catalog
                .live
                .take()
                .filter(|live| !live.closed() && live.hash == server.hash);
            let dirty = catalog.dirty.clone();
            let gateway = self.clone();
            let spawned = thread::Builder::new()
                .name("gateway list".into())
                .spawn(move || gateway.list(server, live, dirty, true));
            if spawned.is_err() {
                catalog.busy = false;
            }
        }
    }

    /// Whether upstream `key` was listed once at its definition, or its
    /// listing failed: a cached listing counts.
    fn listed_once(&self, catalogs: &BTreeMap<String, Catalog>, key: &str) -> bool {
        let Some(server) = self.server(key) else {
            return true;
        };
        catalogs.get(key).is_some_and(|catalog| {
            catalog
                .retry_at
                .as_ref()
                .is_some_and(|(_, hash)| *hash == server.hash)
                || (catalog.hash == server.hash
                    && (catalog.listed_at.is_some() || !catalog.tools.is_empty()))
        })
    }

    /// Lists `server`'s tools; `keep` holds the session open for its
    /// `list_changed`, else it ends once listed.
    fn list(
        &self,
        server: Server,
        live: Option<Arc<Upstream>>,
        dirty: Arc<AtomicBool>,
        keep: bool,
    ) {
        let epoch = self.failures.lock().unwrap().epoch(&server.name);
        let started = self.started_for(&server);
        let connected = match live {
            Some(live) => Ok(live),
            None => {
                let notify: upstream::Notify = {
                    let dirty = dirty.clone();
                    Arc::new(move |method: &str| {
                        if method == "notifications/tools/list_changed" {
                            dirty.store(true, Ordering::Release);
                        }
                    })
                };
                Upstream::connect(&server, &self.vault, &self.tokens, started.clone(), notify)
            }
        };
        // Closed by hand: its reader's thread holds it, so a drop ends nothing.
        let listed = connected.and_then(|live| match live.tools() {
            Ok(tools) => Ok((live, tools)),
            Err(error) => {
                live.close();
                Err(error)
            }
        });
        let mut catalogs = self.catalogs.lock().unwrap();
        let catalog = catalogs.entry(server.name.clone()).or_default();
        catalog.busy = false;
        // Forgotten meanwhile: listed again, with what the owner gives it now.
        if self.failures.lock().unwrap().epoch(&server.name) != epoch {
            if let Ok((live, _)) = listed {
                live.close();
            }
            return;
        }
        match listed {
            Ok((live, tools)) => {
                // An answer now outdates a start that failed before it.
                started(Outcome::Started);
                let changed = catalog.tools != tools || catalog.hash != server.hash;
                catalog.tools = tools;
                catalog.hash = server.hash.clone();
                catalog.listed_at = Some(Instant::now());
                catalog.retry_at = None;
                catalog.error = None;
                if keep {
                    catalog.live = Some(live);
                } else {
                    live.close();
                }
                if changed {
                    self.keep(&server.name, &server.hash, &catalog.tools);
                    self.version.fetch_add(1, Ordering::AcqRel);
                }
            }
            Err(error) => {
                eprintln!("vendetta-library: list {}'s tools: {error:#}", server.name);
                catalog.error = Some(format!("{error:#}"));
                catalog.retry_at = Some((Instant::now() + retry(), server.hash.clone()));
                self.version.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    /// Each listed upstream's tools: `(name, description)`.
    pub fn listed(&self) -> BTreeMap<String, Vec<(String, String)>> {
        self.catalogs
            .lock()
            .unwrap()
            .iter()
            .map(|(name, catalog)| {
                (
                    name.clone(),
                    catalog
                        .tools
                        .iter()
                        .filter_map(|tool| {
                            Some((
                                tool["name"].as_str()?.to_owned(),
                                tool["description"].as_str().unwrap_or_default().to_owned(),
                            ))
                        })
                        .collect(),
                )
            })
            .collect()
    }

    /// What target `id` sees for what its relay allows: every tool of each
    /// server allowed whole, and each tool allowed on its own, as listed.
    pub fn view(&self, id: &str, allow: &Allow) -> View {
        let catalogs = self.catalogs.lock().unwrap();
        let servers: Vec<String> = if allow.all {
            self.server_names()
                .into_iter()
                .filter(|name| !allow.skips(name, None))
                .collect()
        } else {
            allow.servers()
        };
        let tools = if allow.all { Vec::new() } else { allow.tools() };
        let pending = servers
            .iter()
            .map(String::as_str)
            .chain(
                tools
                    .iter()
                    .filter_map(|pick| Some(pick.split_once('/')?.0)),
            )
            .any(|key| !self.listed_once(&catalogs, key));
        let mut wanted = Vec::new();
        let mut definitions = BTreeMap::new();
        let mut add = |upstream: &str, tool: &Value| {
            let Some(name) = tool["name"].as_str() else {
                return;
            };
            if allow.skips(upstream, Some(name)) {
                return;
            }
            // On a clash: `SERVER__TOOL`.
            wanted.push(Wanted {
                upstream: upstream.to_owned(),
                tool: name.to_owned(),
                prefix: upstream.to_owned(),
            });
            definitions.insert((upstream.to_owned(), name.to_owned()), tool.clone());
        };
        for server in &servers {
            if self.server(server).is_none() {
                continue;
            }
            for tool in catalogs
                .get(server)
                .map(|catalog| catalog.tools.as_slice())
                .unwrap_or_default()
            {
                add(server, tool);
            }
        }
        for pick in &tools {
            let Some((server, name)) = pick.split_once('/') else {
                continue;
            };
            if self.server(server).is_none() {
                continue;
            }
            if let Some(tool) = catalogs
                .get(server)
                .and_then(|catalog| catalog.tools.iter().find(|tool| tool["name"] == name))
            {
                add(server, tool);
            }
        }
        drop(catalogs);
        let names = self.names_for(id, &wanted);
        View {
            tools: names
                .into_iter()
                .filter_map(|(name, key)| {
                    let mut definition = definitions.get(&key)?.clone();
                    definition["name"] = json!(name);
                    Some(Exposed {
                        name,
                        upstream: key.0,
                        tool: key.1,
                        definition,
                    })
                })
                .collect(),
            pending,
        }
    }

    fn names_for(&self, id: &str, wanted: &[Wanted]) -> Names {
        let mut all = self.names.lock().unwrap();
        let path = self.names_dir.join(format!("{}.json", Self::file_name(id)));
        let before = all.entry(id.to_owned()).or_insert_with(|| {
            std::fs::read(&path)
                .ok()
                .and_then(|raw| serde_json::from_slice(&raw).ok())
                .unwrap_or_default()
        });
        let names = names::assign(before, wanted);
        if names != *before {
            *before = names.clone();
            let body = serde_json::to_vec(&names).unwrap_or_default();
            if let Err(error) = vendetta_protocol_rt::write_private(&path, &body) {
                eprintln!("vendetta-library: keep {id}'s tool names: {error:#}");
            }
        }
        names
    }

    /// The state an upstream's listing is in: `None` while fine.
    pub fn error(&self, name: &str) -> Option<String> {
        self.catalogs
            .lock()
            .unwrap()
            .get(name)
            .and_then(|catalog| catalog.error.clone())
    }

    /// The plugin ends: the listing sessions go.
    pub fn stop(&self) {
        for catalog in self.catalogs.lock().unwrap().values_mut() {
            if let Some(live) = catalog.live.take() {
                live.close();
            }
        }
        for (gate, _) in self.relays.lock().unwrap().values() {
            gate.stop();
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests;
