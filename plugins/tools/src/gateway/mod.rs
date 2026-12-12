//! The MCP gateway: each target reaches the admin's MCP servers (its
//! upstreams) as one server, `vendetta`, which lists only the tools allowed
//! for it and calls each on its upstream, run as the admin on this side.
//!
//! An upstream's tools are listed by one session the gateway keeps while any
//! target allows it, again when it says its list changed and every
//! [`RELIST`]; the last listing is kept (`tools/catalog/`), so a server that
//! cannot be reached now keeps its tools listed, its calls refused. Names
//! are each target's (`names`), kept in `tools/names/`. A change in what a
//! target sees is told to its sessions as `notifications/tools/list_changed`.
//! A session's listing waits, up to [`FIRST_LIST`], for each upstream its
//! target allows to be listed once, so an agent started just after a pick
//! sees its tools.
pub mod fleet;
pub mod names;
pub mod session;
pub mod upstream;

use crate::share::{
    bridge::Outcome,
    inventory::{Inventory, Server, Skill, State, hex},
    oauth::Store,
};
use names::{Names, Wanted};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use upstream::Upstream;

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

/// Servers that would not start, each with the definition's hash then and
/// why: a changed definition, or a start, clears it.
pub type Failed = Arc<Mutex<BTreeMap<String, (String, Outcome)>>>;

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
    /// Another gateway's: the servers and skills last asked of it, and
    /// whether a picker asked to see everything it offers.
    asked: (BTreeSet<String>, BTreeSet<String>, bool),
    /// Another gateway's skills, as it offers them: `{name, description}`.
    skills: Vec<Value>,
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
}

impl Gate {
    pub fn new(id: &str) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_owned(),
            view: RwLock::default(),
            sessions: Mutex::default(),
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
        for session in self.live_sessions() {
            session.list_changed();
        }
        true
    }

    fn register(&self, session: &Arc<session::Session>) {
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
    pub fn in_use(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for session in self.live_sessions() {
            for upstream in session.upstreams() {
                *counts.entry(upstream).or_default() += 1;
            }
        }
        counts
    }

    /// The target is gone: its sessions end.
    pub fn stop(&self) {
        for session in self.live_sessions() {
            session.end();
        }
    }
}

/// Whether a caller token names a live agent of a target (the worker's
/// `tools_caller`): target, then token.
pub type Callers = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

pub struct Gateway {
    pub inventory: Arc<RwLock<Inventory>>,
    pub store: Arc<Store>,
    pub failed: Failed,
    /// Where stdio upstreams run.
    pub cwd: PathBuf,
    cache: PathBuf,
    names_dir: PathBuf,
    catalogs: Mutex<BTreeMap<String, Catalog>>,
    names: Mutex<BTreeMap<String, Names>>,
    /// Raised whenever a listing changed.
    version: AtomicU64,
    /// The admin as people know them: what a target is told of a server
    /// that would not start.
    pub admin: RwLock<String>,
    /// This plugin's state folder: the fleet socket beside it, its skills' copies.
    state: PathBuf,
    /// The servers each fleet connection wants kept listed, and whether it
    /// browses (a picker there shows everything this gateway offers).
    peer_wanted: Mutex<BTreeMap<u64, (BTreeSet<String>, bool)>>,
    next_peer: AtomicU64,
    /// Skills from other gateways, by `NAME@PROVIDER`: the last copy kept.
    remote_skills: Mutex<BTreeMap<String, Skill>>,
    /// Checks a session's caller token; none set, every token is refused.
    pub callers: RwLock<Option<Callers>>,
}

impl Gateway {
    pub fn new(
        inventory: Arc<RwLock<Inventory>>,
        store: Arc<Store>,
        failed: Failed,
        state: &Path,
    ) -> Arc<Self> {
        let root = state.join("tools");
        let gateway = Self {
            inventory,
            store,
            failed,
            cwd: root.join("mcp"),
            cache: root.join("catalog"),
            names_dir: root.join("names"),
            catalogs: Mutex::default(),
            names: Mutex::default(),
            version: AtomicU64::new(0),
            admin: RwLock::new("the admin".into()),
            state: state.to_path_buf(),
            peer_wanted: Mutex::default(),
            next_peer: AtomicU64::new(1),
            remote_skills: Mutex::default(),
            callers: RwLock::default(),
        };
        gateway.load_cache();
        gateway.load_remote_skills();
        Arc::new(gateway)
    }

    /// Whether `token` names a live agent of target `target`.
    pub fn caller_of(&self, target: &str, token: &str) -> bool {
        let check = self.callers.read().unwrap().clone();
        check.is_some_and(|check| check(target, token))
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
        if let Err(error) = vendetta_protocol::write_private(&path, body.as_bytes()) {
            eprintln!("vendetta-tools: keep {name}'s tools: {error:#}");
        }
    }

    /// The `started` a session to `server` reports through, for the picker.
    pub fn started_for(&self, server: &Server) -> upstream::Started {
        let failed = self.failed.clone();
        let (name, hash) = (server.name.clone(), server.hash.clone());
        Arc::new(move |outcome| {
            let mut failed = failed.lock().unwrap();
            if outcome == Outcome::Started {
                failed.remove(&name);
            } else {
                failed.insert(name.clone(), (hash.clone(), outcome));
            }
        })
    }

    /// The server as it is now, if it can be shared.
    pub fn server(&self, name: &str) -> Option<Server> {
        self.inventory
            .read()
            .unwrap()
            .servers
            .get(name)
            .filter(|server| server.state == State::Ok)
            .cloned()
    }

    /// Keeps each upstream in `wanted` listed (this gateway's servers, and
    /// `SERVER@PROVIDER` of another's), with the skills of others in
    /// `skills` (`NAME@PROVIDER`), and lets the rest go. What the fleet's
    /// connections want of this gateway's servers is kept listed too.
    ///
    /// `browse`, while a picker is open here: every server of this gateway
    /// listed once, and each of these other gateways asked for all it offers.
    pub fn upkeep(
        self: &Arc<Self>,
        wanted: &BTreeSet<String>,
        skills: &BTreeSet<String>,
        browse: Option<&[String]>,
    ) {
        let mut local: BTreeSet<String> = wanted
            .iter()
            .filter(|key| fleet::remote(key).is_none())
            .cloned()
            .collect();
        let mut browsing = browse.is_some();
        for (servers, browses) in self.peer_wanted.lock().unwrap().values() {
            local.extend(servers.iter().cloned());
            browsing |= *browses;
        }
        let mut remote: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>, bool)> =
            fleet::by_provider(wanted, skills)
                .into_iter()
                .map(|(provider, (servers, skills))| (provider, (servers, skills, false)))
                .collect();
        for provider in browse.unwrap_or_default() {
            remote.entry(provider.clone()).or_default().2 = true;
        }
        if browsing {
            self.list_all_once(&local);
        }
        let mut catalogs = self.catalogs.lock().unwrap();
        for (name, catalog) in catalogs.iter_mut() {
            let kept = match name.strip_prefix('@') {
                Some(provider) => remote.contains_key(provider),
                None => local.contains(name),
            };
            if !kept && let Some(live) = catalog.live.take() {
                live.close();
            }
        }
        let now = Instant::now();
        for name in &local {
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
        for (provider, asked) in remote {
            let catalog = catalogs.entry(format!("@{provider}")).or_default();
            if catalog.busy || catalog.retry_at.as_ref().is_some_and(|(at, _)| *at > now) {
                continue;
            }
            let due = catalog.asked != asked
                || catalog.listed_at.is_none_or(|at| at.elapsed() >= RELIST)
                || catalog.dirty.swap(false, Ordering::AcqRel)
                || catalog.live.as_ref().is_none_or(|live| live.closed());
            if !due {
                continue;
            }
            catalog.busy = true;
            let live = catalog.live.take().filter(|live| !live.closed());
            let dirty = catalog.dirty.clone();
            let gateway = self.clone();
            let spawned = thread::Builder::new()
                .name("gateway fleet".into())
                .spawn(move || gateway.list_remote(&provider, asked, live, dirty));
            if spawned.is_err() {
                catalog.busy = false;
            }
        }
    }

    /// Lists another gateway's tools, tells it what to keep listed, and
    /// copies the skills wanted of it that changed.
    fn list_remote(
        &self,
        provider: &str,
        asked: (BTreeSet<String>, BTreeSet<String>, bool),
        live: Option<Arc<Upstream>>,
        dirty: Arc<AtomicBool>,
    ) {
        let key = format!("@{provider}");
        let listed = (|| -> anyhow::Result<(Arc<Upstream>, Vec<Value>, Vec<Value>)> {
            let live = match live {
                Some(live) => live,
                None => {
                    let dirty = dirty.clone();
                    let notify: upstream::Notify = Arc::new(move |method: &str| {
                        if method == "notifications/tools/list_changed" {
                            dirty.store(true, Ordering::Release);
                        }
                    });
                    fleet::connect(&self.state, provider, notify)?
                }
            };
            live.notification(
                "notifications/vendetta/wanted",
                json!({"servers": asked.0, "browse": asked.2}),
            )?;
            let tools = live.tools()?;
            if !asked.1.is_empty() {
                self.copy_skills(provider, &live, &asked.1)?;
            }
            let skills = if asked.2 {
                live.request("vendetta/skills", json!({}), fleet::CONNECT)?["skills"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Ok((live, tools, skills))
        })();
        let mut catalogs = self.catalogs.lock().unwrap();
        let catalog = catalogs.entry(key.clone()).or_default();
        catalog.busy = false;
        match listed {
            Ok((live, tools, skills)) => {
                let changed = catalog.tools != tools;
                catalog.tools = tools;
                if asked.2 {
                    catalog.skills = skills;
                }
                catalog.listed_at = Some(Instant::now());
                catalog.retry_at = None;
                catalog.error = None;
                catalog.live = Some(live);
                catalog.asked = asked;
                if changed {
                    self.keep(&key, "", &catalog.tools);
                }
                self.version.fetch_add(1, Ordering::AcqRel);
            }
            Err(error) => {
                eprintln!("vendetta-tools: {provider}'s gateway: {error:#}");
                catalog.error = Some(format!("{provider} is offline"));
                catalog.retry_at = Some((Instant::now() + retry(), String::new()));
                self.version.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    fn fleet_skills_dir(&self, provider: &str) -> PathBuf {
        self.state.join("tools/fleet").join(provider)
    }

    /// Copies each skill in `names` whose hash at `provider` changed.
    fn copy_skills(
        &self,
        provider: &str,
        live: &Upstream,
        names: &BTreeSet<String>,
    ) -> anyhow::Result<()> {
        let offered = live.request("vendetta/skills", json!({}), fleet::CONNECT)?;
        let root = self.fleet_skills_dir(provider);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)?;
        let mut index: BTreeMap<String, String> = std::fs::read(root.join("index.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        for entry in offered["skills"].as_array().into_iter().flatten() {
            let (Some(name), Some(hash)) = (entry["name"].as_str(), entry["hash"].as_str()) else {
                continue;
            };
            if !names.contains(name)
                || !crate::share::inventory::valid_name(name)
                || index.get(name).map(String::as_str) == Some(hash)
            {
                continue;
            }
            match fleet::fetch_skill(live, name, &root) {
                Ok((hash, folder)) => {
                    let skill = crate::share::inventory::read_skill(name, provider, &folder, &[]);
                    index.insert(name.to_owned(), hash);
                    self.remote_skills
                        .lock()
                        .unwrap()
                        .insert(format!("{name}@{provider}"), skill);
                }
                Err(error) => eprintln!("vendetta-tools: {provider}'s skill {name}: {error:#}"),
            }
        }
        vendetta_protocol::write_private(
            &root.join("index.json"),
            &serde_json::to_vec(&index).unwrap_or_default(),
        )?;
        Ok(())
    }

    /// The skills copied from other gateways before, kept across restarts.
    fn load_remote_skills(&self) {
        let root = self.state.join("tools/fleet");
        let mut kept = self.remote_skills.lock().unwrap();
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let provider = entry.file_name().to_string_lossy().into_owned();
            let index: BTreeMap<String, String> = std::fs::read(entry.path().join("index.json"))
                .ok()
                .and_then(|raw| serde_json::from_slice(&raw).ok())
                .unwrap_or_default();
            for (name, hash) in index {
                let folder = entry.path().join(format!("{name}-{hash}"));
                if folder.is_dir() {
                    let skill = crate::share::inventory::read_skill(&name, &provider, &folder, &[]);
                    kept.insert(format!("{name}@{provider}"), skill);
                }
            }
        }
    }

    /// Another gateway's skill as last copied, `NAME@PROVIDER`.
    pub fn remote_skill(&self, key: &str) -> Option<Skill> {
        self.remote_skills
            .lock()
            .unwrap()
            .get(key)
            .filter(|skill| skill.state == State::Ok)
            .cloned()
    }

    /// Each other gateway this one reached: whether it answers, its
    /// servers' tools, and the skills it offers, for the pickers.
    pub fn fleet_report(&self) -> Value {
        let catalogs = self.catalogs.lock().unwrap();
        let mut report = Vec::new();
        for (key, catalog) in catalogs.iter() {
            let Some(provider) = key.strip_prefix('@') else {
                continue;
            };
            let mut servers: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for tool in &catalog.tools {
                if let Some((server, name)) = tool["name"].as_str().and_then(|n| n.split_once('/'))
                {
                    servers.entry(server).or_default().push(name);
                }
            }
            let skills: Vec<Value> = catalog
                .skills
                .iter()
                .filter_map(|skill| {
                    Some(json!({"name": skill["name"].as_str()?,
                        "description": skill["description"].as_str().unwrap_or_default()}))
                })
                .collect();
            report.push(json!({
                "provider": provider,
                "online": catalog.error.is_none() && catalog.listed_at.is_some(),
                "servers": servers.into_iter()
                    .map(|(name, tools)| json!({"name": name, "tools": tools}))
                    .collect::<Vec<_>>(),
                "skills": skills,
            }));
        }
        json!(report)
    }

    /// A fleet connection's servers to keep listed, and whether it browses;
    /// `None` when it ends.
    pub fn peer_wants(&self, peer: u64, servers: Option<(BTreeSet<String>, bool)>) {
        let mut wanted = self.peer_wanted.lock().unwrap();
        match servers {
            Some(servers) => {
                wanted.insert(peer, servers);
            }
            None => {
                wanted.remove(&peer);
            }
        }
    }

    pub fn next_peer(&self) -> u64 {
        self.next_peer.fetch_add(1, Ordering::Relaxed)
    }

    /// What the fleet sees of this gateway: every tool of its own servers
    /// as listed, named `SERVER/TOOL`; never another gateway's.
    pub fn peer_view(&self) -> View {
        let catalogs = self.catalogs.lock().unwrap();
        let mut tools = Vec::new();
        for (server, catalog) in catalogs.iter() {
            if server.starts_with('@') || self.server(server).is_none() {
                continue;
            }
            for tool in &catalog.tools {
                let Some(name) = tool["name"].as_str() else {
                    continue;
                };
                let exposed = format!("{server}/{name}");
                let mut definition = tool.clone();
                definition["name"] = json!(exposed);
                tools.push(Exposed {
                    name: exposed,
                    upstream: server.clone(),
                    tool: name.to_owned(),
                    definition,
                });
            }
        }
        View {
            tools,
            pending: false,
        }
    }

    /// Whether each of this gateway's servers a fleet connection wants was
    /// listed once, or failed to be: what its `tools/list` waits for.
    pub fn peer_listed(&self, peer: u64) -> bool {
        let wanted = self
            .peer_wanted
            .lock()
            .unwrap()
            .get(&peer)
            .map(|(servers, _)| servers.clone())
            .unwrap_or_default();
        let catalogs = self.catalogs.lock().unwrap();
        wanted
            .iter()
            .all(|name| fleet::remote(name).is_some() || self.listed_once(&catalogs, name))
    }

    /// Whether upstream `key` (a server here, or `SERVER@PROVIDER`) was
    /// listed once at its definition, or its listing failed: a cached
    /// listing counts.
    fn listed_once(&self, catalogs: &BTreeMap<String, Catalog>, key: &str) -> bool {
        if let Some((server, provider)) = fleet::remote(key) {
            let prefix = format!("{server}/");
            return catalogs
                .get(&format!("@{provider}"))
                .is_some_and(|catalog| {
                    catalog.error.is_some()
                        || (catalog.listed_at.is_some() && catalog.asked.0.contains(server))
                        || catalog.tools.iter().any(|tool| {
                            tool["name"]
                                .as_str()
                                .is_some_and(|name| name.starts_with(&prefix))
                        })
                });
        }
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

    pub fn state(&self) -> &Path {
        &self.state
    }

    /// Every server of this gateway's not listed at its definition yet,
    /// listed once for a picker, its session closed after: those `kept`
    /// are listed by `upkeep` already.
    fn list_all_once(self: &Arc<Self>, kept: &BTreeSet<String>) {
        let servers: Vec<Server> = self
            .inventory
            .read()
            .unwrap()
            .servers
            .values()
            .filter(|server| server.state == State::Ok && !kept.contains(&server.name))
            .cloned()
            .collect();
        let now = Instant::now();
        let mut catalogs = self.catalogs.lock().unwrap();
        for server in servers {
            let catalog = catalogs.entry(server.name.clone()).or_default();
            let waiting = catalog
                .retry_at
                .as_ref()
                .is_some_and(|(at, hash)| *at > now && *hash == server.hash);
            let listed = catalog.hash == server.hash && !catalog.tools.is_empty();
            if catalog.busy || waiting || listed {
                continue;
            }
            catalog.busy = true;
            let (gateway, dirty) = (self.clone(), catalog.dirty.clone());
            let spawned = thread::Builder::new()
                .name("gateway browse".into())
                .spawn(move || gateway.list(server, None, dirty, false));
            if spawned.is_err() {
                catalog.busy = false;
            }
        }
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
                Upstream::connect(
                    &server,
                    &self.cwd,
                    &self.store,
                    self.started_for(&server),
                    notify,
                )
            }
        };
        let listed = connected.and_then(|live| live.tools().map(|tools| (live, tools)));
        let mut catalogs = self.catalogs.lock().unwrap();
        let catalog = catalogs.entry(server.name.clone()).or_default();
        catalog.busy = false;
        match listed {
            Ok((live, tools)) => {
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
                eprintln!("vendetta-tools: list {}'s tools: {error:#}", server.name);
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

    /// What target `id` sees for its picks: every tool of each server picked
    /// whole, and each tool picked on its own, as listed.
    pub fn view(&self, id: &str, servers: &[String], tools: &[String]) -> View {
        let catalogs = self.catalogs.lock().unwrap();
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
            // On a clash: `SERVER__TOOL`, another gateway's `PROVIDER__SERVER__TOOL`.
            let prefix = match fleet::remote(upstream) {
                Some((server, provider)) => format!("{provider}__{server}"),
                None => upstream.to_owned(),
            };
            wanted.push(Wanted {
                upstream: upstream.to_owned(),
                tool: name.to_owned(),
                prefix,
            });
            definitions.insert((upstream.to_owned(), name.to_owned()), tool.clone());
        };
        // Another gateway's tools: `SERVER/TOOL` there, `TOOL` here.
        let theirs = |key: &str| -> Vec<Value> {
            let Some((server, provider)) = fleet::remote(key) else {
                return Vec::new();
            };
            let prefix = format!("{server}/");
            catalogs
                .get(&format!("@{provider}"))
                .map(|catalog| catalog.tools.as_slice())
                .unwrap_or_default()
                .iter()
                .filter_map(|tool| {
                    let name = tool["name"].as_str()?.strip_prefix(&prefix)?;
                    let mut tool = tool.clone();
                    tool["name"] = json!(name);
                    Some(tool)
                })
                .collect()
        };
        for server in servers {
            if fleet::remote(server).is_some() {
                for tool in theirs(server) {
                    add(server, &tool);
                }
                continue;
            }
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
        for pick in tools {
            let Some((server, name)) = pick.split_once('/') else {
                continue;
            };
            if fleet::remote(server).is_some() {
                if let Some(tool) = theirs(server).into_iter().find(|tool| tool["name"] == name) {
                    add(server, &tool);
                }
                continue;
            }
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
            if let Err(error) = vendetta_protocol::write_private(&path, &body) {
                eprintln!("vendetta-tools: keep {id}'s tool names: {error:#}");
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
    }
}

#[cfg(test)]
mod tests;
