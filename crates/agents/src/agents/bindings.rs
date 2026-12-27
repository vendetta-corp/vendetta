//! The declared agents' bindings to their conversations
//! (`project-agents.json`): what a project file declares (`projects::file`)
//! as the worker bound it, paused, stopped while idle, or woke, and the
//! private state stores they and the owner's trust are kept in.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

pub const MAX_DECLARED: usize = 1024;
const MAX_STATE: u64 = 2 * 1024 * 1024;
const AGENTS: &str = "project-agents.json";
const AGENTS_LOCK: &str = "project-agents.lock";

pub fn directory() -> PathBuf {
    vendetta_protocol_rt::state_directory()
}

pub fn load<T: serde::de::DeserializeOwned + Default>(dir: &Path, name: &str) -> Result<T> {
    vendetta_protocol_rt::load_state(
        dir,
        name,
        MAX_STATE,
        format!("{name} exceeds its size limit"),
        format!("Invalid {name}"),
    )
}

pub fn save(dir: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    let raw = serde_json::to_vec(value)?;
    ensure!(
        raw.len() as u64 <= MAX_STATE,
        "{name} exceeds its size limit"
    );
    let temporary = format!(".{}.{name}.tmp", vendetta_protocol_rt::process::uuid()?);
    vendetta_protocol_rt::write_state(dir, name, &temporary, &raw)
}

pub fn update_in<S, T>(
    dir: &Path,
    name: &str,
    lock: &str,
    change: impl FnOnce(&mut S) -> Result<T>,
) -> Result<T>
where
    S: serde::de::DeserializeOwned + Serialize + Default + PartialEq + Clone,
{
    vendetta_protocol_rt::private_state_directory(dir)?;
    let lock = vendetta_protocol_rt::open_state_file(dir, lock, true)?;
    lock.lock()?;
    let before: S = load(dir, name)?;
    let mut store = before.clone();
    let result = change(&mut store)?;
    if store != before {
        save(dir, name, &store)?;
        bump();
    }
    Ok(result)
}

/// Where a declared agent was placed, kept with its binding.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placed {
    pub place: String,
    pub root: String,
    /// The digest of the selector it was placed by (`projects::placement`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub selector: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Store {
    #[serde(default)]
    pub agents: Vec<Declared>,
}

/// One declared agent's binding to its conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declared {
    pub folder: String,
    pub id: String,
    pub provider: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// Stopped while idle: it starts again when something needs it, not
    /// on its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idle_stopped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<Failure>,
    /// Left running unmanaged after its provider or folder changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub superseded: bool,
    /// Its folder is no longer trusted: it runs on unmanaged until trusted again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untrusted: bool,
    /// A start in flight: its outcome is unknown until it clears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting: Option<i64>,
    /// Where it runs, and the checkout `cwd` is in there; none from before
    /// agents were placed, in `folder`, or while no place matches its `on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Placed>,
    pub spec: Spec,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub reason: String,
    pub at_ms: i64,
    /// What happened, for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Failure {
    pub fn new(reason: &str, detail: Option<String>) -> Self {
        Self {
            reason: reason.into(),
            at_ms: chrono::Utc::now().timestamp_millis(),
            detail: detail.map(|detail| detail.chars().take(300).collect()),
        }
    }

    /// The reason, with what happened.
    pub fn shown(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{}: {detail}", self.reason),
            None => self.reason.clone(),
        }
    }
}

/// What the last checked file said, but its brief.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    /// The project its Agents window is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manager: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
    /// Seconds idle before it stops until needed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_stop: Option<u64>,
    /// Its workflow's named role.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

impl Declared {
    /// The checkout it runs in: its place's, else its file's root.
    pub fn root(&self) -> &str {
        self.place
            .as_ref()
            .map_or(self.folder.as_str(), |placed| placed.root.as_str())
    }

    /// Its key in teams, mutes, and names: the conversation's, else the process's.
    pub fn key(&self) -> Option<&str> {
        self.conversation_key
            .as_deref()
            .or(self.process_key.as_deref())
    }

    /// Its recorded conversation's key, once its provider named it.
    pub fn conversation_key(&self) -> Option<&str> {
        self.conversation_key.as_deref()
    }

    pub fn names(&self, key: &str) -> bool {
        self.conversation_key.as_deref() == Some(key) || self.process_key.as_deref() == Some(key)
    }

    /// Managed: neither superseded nor left by an untrusted file.
    pub fn active(&self) -> bool {
        !self.superseded && !self.untrusted
    }

    /// Its recorded conversation and process keys.
    pub fn keys(&self) -> Vec<String> {
        [&self.conversation_key, &self.process_key]
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }
}

pub fn store() -> Result<Store> {
    load(&directory(), AGENTS)
}

/// The declared agents, reread only when their file changes; for listings.
pub fn current() -> Result<std::sync::Arc<Store>, String> {
    // Each save renames a new file in: its inode tells.
    type Stamp = Option<(std::time::SystemTime, u64, u64)>;
    type Cached = Option<(Stamp, Result<std::sync::Arc<Store>, String>)>;
    vendetta_instance::instance_local! {
        static CACHE: Mutex<Cached> = Mutex::new(None);
    }
    let stamp: Stamp = fs::metadata(directory().join(AGENTS))
        .ok()
        .and_then(|meta| Some((meta.modified().ok()?, meta.len(), meta.ino())));
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached, store)) = cache.as_ref()
        && *cached == stamp
    {
        return store.clone();
    }
    let store = store()
        .map(std::sync::Arc::new)
        .map_err(|error| format!("{error:#}"));
    *cache = Some((stamp, store.clone()));
    store
}

pub fn update<T>(change: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
    update_in(&directory(), AGENTS, AGENTS_LOCK, |store: &mut Store| {
        let result = change(store)?;
        ensure!(
            store.agents.len() <= MAX_DECLARED,
            "Too many declared agents"
        );
        Ok(result)
    })
}

vendetta_instance::instance_local! {
    /// Inside a sandbox: its own keys of the agents its host's project file
    /// declares here, as the host last told it. In memory only: the host tells
    /// it again often.
    static SANDBOX_DECLARED: Mutex<Option<BTreeSet<String>>> = Mutex::new(None);
}
/// The most keys a sandbox is told: two for each agent a file may declare.
const MAX_SANDBOX_DECLARED: usize = 2 * MAX_DECLARED;

/// Inside a sandbox, its host's word of which agents are declared, so this
/// worker refuses its agents what the host refuses them; refused anywhere else.
pub fn set_sandbox_declared(keys: Vec<String>) -> Result<()> {
    ensure!(
        vendetta_base::settings::sandboxes::inside(),
        "set_declared is only answered inside a sandbox"
    );
    ensure!(
        keys.len() <= MAX_SANDBOX_DECLARED && keys.iter().all(|key| key.len() <= 1024),
        "set_declared: at most {MAX_SANDBOX_DECLARED} keys"
    );
    *SANDBOX_DECLARED.lock().unwrap() = Some(keys.into_iter().collect());
    Ok(())
}

pub(crate) fn sandbox_declares(keys: &[&str]) -> bool {
    SANDBOX_DECLARED
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|declared| {
            keys.iter()
                .any(|key| !key.is_empty() && declared.contains(*key))
        })
}

/// What this worker knows and asks of the workers beside it that run project
/// files: set once it serves ([`install`]).
#[derive(Clone, Copy)]
pub struct Elsewhere {
    /// The bindings of the files other workers run, their keys wrapped, each
    /// with the name of the worker that runs its file, when that is known.
    pub bindings: fn() -> Vec<(Option<String>, Declared)>,
    /// Has the worker named, or inside a sandbox its host, [`set_paused`] the
    /// agent of these keys. Refused when that cannot be reached.
    pub pause: fn(Option<&str>, &[&str; 2], bool) -> Result<bool>,
}

vendetta_instance::instance_local! {
    static ELSEWHERE: std::sync::OnceLock<Elsewhere> = std::sync::OnceLock::new();
}

/// The managed agents of files other workers run.
fn elsewhere() -> Vec<(Option<String>, Declared)> {
    let mut bound = ELSEWHERE
        .get()
        .map_or_else(Vec::new, |elsewhere| (elsewhere.bindings)());
    bound.retain(|(_, agent)| agent.active());
    bound
}

/// `key` as the other workers name it.
fn wrapped(key: &str) -> Option<String> {
    if vendetta_protocol::worker_identity(key).is_some() {
        return Some(key.to_owned());
    }
    vendetta_protocol::worker_key(&vendetta_base::enrollment::worker_id()?, key)
}

/// The worker that runs the file declaring an agent of `keys`, when another
/// one does: `Some(None)` while its name is not known.
fn declared_by(keys: &[&str; 2]) -> Option<Option<String>> {
    let keys: Vec<String> = keys.iter().filter_map(|key| wrapped(key)).collect();
    elsewhere()
        .into_iter()
        .find(|(_, agent)| keys.iter().any(|key| agent.names(key)))
        .map(|(worker, _)| worker)
}

/// Each sandbox's own keys of its agents that a project file declares,
/// whichever worker runs that file.
pub fn declared_in_sandboxes() -> BTreeMap<String, BTreeSet<String>> {
    let mut agents = current().map_or_else(|_| Vec::new(), |store| store.agents.clone());
    agents.retain(Declared::active);
    agents.extend(elsewhere().into_iter().map(|(_, agent)| agent));
    let me = vendetta_base::enrollment::worker_id();
    let mut declared: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for key in agents.iter().flat_map(Declared::keys) {
        let own = match vendetta_protocol::worker_identity(&key) {
            Some((worker, own)) if me.as_deref() == Some(worker) => own,
            Some(_) => continue,
            None => &key,
        };
        if let Some((sandbox, inner)) = vendetta_protocol::sandbox_identity(own) {
            let keys = declared.entry(sandbox.to_owned()).or_default();
            keys.insert(inner.to_owned());
        }
    }
    declared
}

/// Whether either key of an agent is a managed declared agent's, whichever
/// worker runs its file.
pub fn is_declared(conversation: &str, process: &str) -> bool {
    declared_here(conversation, process) || declared_by(&[conversation, process]).is_some()
}

/// Whether either key of an agent is a managed one of this worker's own files:
/// inside a sandbox, one its host declares.
pub fn declared_here(conversation: &str, process: &str) -> bool {
    sandbox_declares(&[conversation, process]) || bound(conversation, process)
}

fn bound(conversation: &str, process: &str) -> bool {
    let Ok(store) = current() else {
        return false;
    };
    store.agents.iter().any(|agent| {
        agent.active()
            && ([conversation, process]
                .iter()
                .any(|key| !key.is_empty() && agent.names(key)))
    })
}

/// Someone stopped the agents of these conversation and process keys: they are
/// not started again until someone starts them. Returns the bindings this
/// paused, which `unpause` takes back.
pub fn pause(agents: &[[&str; 2]]) -> Result<Vec<(String, String)>> {
    update(|store| Ok(pause_in(store, agents)))
}

pub(crate) fn pause_in(store: &mut Store, agents: &[[&str; 2]]) -> Vec<(String, String)> {
    let mut paused = Vec::new();
    for agent in &mut store.agents {
        let Some([_, process]) = agents.iter().find(|keys| {
            agent.active() && keys.iter().any(|key| !key.is_empty() && agent.names(key))
        }) else {
            continue;
        };
        // The run it is paused in: only a later one ends the pause.
        if run_of(process).is_some()
            && agent
                .process_key
                .as_deref()
                .is_none_or(|known| later_run(process, known))
        {
            agent.process_key = Some((*process).to_owned());
        }
        if !agent.paused {
            agent.paused = true;
            paused.push((agent.folder.clone(), agent.id.clone()));
        }
    }
    paused
}

/// The boot and start of the process a key names, a sandbox's or another
/// worker's too.
fn run_of(key: &str) -> Option<(&str, u64)> {
    let own = vendetta_protocol::on_its_worker(key);
    let own = vendetta_protocol::sandbox_identity(own).map_or(own, |(_, inner)| inner);
    let (boot, _, _, start) = vendetta_protocol::process_identity(own)?;
    Some((boot, start.parse().ok()?))
}

/// Whether process `key` started after `known`, or since another boot.
pub fn later_run(key: &str, known: &str) -> bool {
    match (run_of(key), run_of(known)) {
        (Some((boot, start)), Some((known_boot, known_start))) => {
            boot != known_boot || start > known_start
        }
        _ => false,
    }
}

/// Pauses the agent of `keys`, its conversation and process, or takes that
/// back, where its project file runs: here, or on the worker that does, which
/// must answer. Whether this changed it.
pub fn set_paused(keys: &[&str; 2], paused: bool) -> Result<bool> {
    if bound(keys[0], keys[1]) {
        return set_paused_here(keys, paused);
    }
    let worker = declared_by(keys);
    if worker.is_none() && !sandbox_declares(keys) {
        return Ok(false);
    }
    match ELSEWHERE.get() {
        Some(elsewhere) => (elsewhere.pause)(worker.flatten().as_deref(), keys, paused),
        None => Ok(false),
    }
}

/// [`set_paused`] for an agent of a file this worker runs.
pub fn set_paused_here(keys: &[&str; 2], paused: bool) -> Result<bool> {
    if paused {
        return Ok(!pause(&[*keys])?.is_empty());
    }
    update(|store| {
        let mut changed = false;
        for agent in &mut store.agents {
            if agent.active()
                && agent.paused
                && keys.iter().any(|key| !key.is_empty() && agent.names(key))
            {
                agent.paused = false;
                changed = true;
            }
        }
        Ok(changed)
    })
}

/// Its file lets it stop while idle: marked idle-stopped, so it is not
/// started again until something needs it. Returns the bindings this
/// marked, which `idle_unstop` takes back.
pub fn idle_stopping(keys: &[&str]) -> Result<Vec<(String, String)>> {
    update(|store| Ok(mark_idle_stopping(store, keys))).inspect(|marked| {
        if !marked.is_empty() {
            bump();
        }
    })
}

pub(crate) fn mark_idle_stopping(store: &mut Store, keys: &[&str]) -> Vec<(String, String)> {
    let mut marked = Vec::new();
    for agent in &mut store.agents {
        if agent.active()
            && agent.spec.idle_stop.is_some()
            && !agent.paused
            && agent.failed.is_none()
            && agent.starting.is_none()
            && keys.iter().any(|key| !key.is_empty() && agent.names(key))
        {
            agent.idle_stopped = true;
            marked.push((agent.folder.clone(), agent.id.clone()));
        }
    }
    marked
}

/// Takes back `idle_stopping`'s mark: the stop was refused, and it runs on.
pub fn idle_unstop(marked: &[(String, String)]) -> Result<()> {
    if marked.is_empty() {
        return Ok(());
    }
    update(|store| {
        for agent in &mut store.agents {
            if marked
                .iter()
                .any(|(folder, id)| agent.folder == *folder && agent.id == *id)
            {
                agent.idle_stopped = false;
            }
        }
        Ok(())
    })?;
    bump();
    Ok(())
}

/// Something needs an idle-stopped agent: a prompt resumes its
/// conversation. As [`claim_resume`], the start fence is set for it, but
/// nothing the owner decided clears: only an idle stop that is all that
/// keeps it from running. Returns the binding it claimed, or none when no
/// idle-stopped binding names `keys`.
pub fn claim_wake(keys: &[&str]) -> Result<Option<(String, String, i64)>> {
    update(|store| Ok(wake_in(store, keys, chrono::Utc::now().timestamp_millis()))).inspect(
        |claim| {
            if let Some((folder, id, _)) = claim {
                RESTARTS.lock().unwrap().push((folder.clone(), id.clone()));
                bump();
            }
        },
    )
}

pub(crate) fn wake_in(store: &mut Store, keys: &[&str], now: i64) -> Option<(String, String, i64)> {
    let agent = store.agents.iter_mut().find(|agent| {
        agent.active()
            && agent.idle_stopped
            && keys.iter().any(|key| !key.is_empty() && agent.names(key))
    })?;
    if agent.paused || agent.failed.is_some() || agent.starting.is_some() {
        return None;
    }
    agent.idle_stopped = false;
    agent.starting = Some(now);
    Some((agent.folder.clone(), agent.id.clone(), now))
}

vendetta_instance::instance_local! {
    /// Team updates held for an idle-stopped manager the relay wakes: the
    /// reconciler starts it and gives them once it takes input. In memory: a
    /// worker restart loses them.
    pub static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());
}
/// The most updates held for one agent; older ones give way.
pub const MAX_HELD: usize = 16;

pub struct Held {
    pub folder: String,
    pub id: String,
    /// When the first was held: given up on after a while.
    pub since: std::time::Instant,
    pub updates: Vec<String>,
}

/// A team update for `manager`, a declared agent that is idle-stopped or
/// starting again: held, and the agent woken, so it gets the update once it
/// takes input. False when no such binding names it.
pub fn hold_for_wake(manager: &str, text: &str) -> Result<bool> {
    let woken = update(|store| {
        let Some(agent) = store.agents.iter_mut().find(|agent| {
            agent.active()
                && agent.names(manager)
                && !agent.paused
                && agent.failed.is_none()
                && (agent.idle_stopped || agent.starting.is_some())
        }) else {
            return Ok(None);
        };
        agent.idle_stopped = false;
        Ok(Some((agent.folder.clone(), agent.id.clone())))
    })?;
    let Some((folder, id)) = woken else {
        return Ok(false);
    };
    RESTARTS.lock().unwrap().push((folder.clone(), id.clone()));
    let mut held = HELD.lock().unwrap();
    match held
        .iter_mut()
        .find(|held| held.folder == folder && held.id == id)
    {
        Some(held) => {
            if held.updates.len() >= MAX_HELD {
                held.updates.remove(0);
            }
            held.updates.push(text.to_owned());
        }
        None => held.push(Held {
            folder,
            id,
            since: std::time::Instant::now(),
            updates: vec![text.to_owned()],
        }),
    }
    drop(held);
    bump();
    Ok(true)
}

/// Takes back `pause`'s pause of those bindings among `paused` that `keys`
/// name: their stop failed, and they still run.
pub fn unpause(paused: &[(String, String)], keys: &[String]) -> Result<()> {
    if paused.is_empty() {
        return Ok(());
    }
    update(|store| {
        for agent in &mut store.agents {
            if paused
                .iter()
                .any(|(folder, id)| agent.folder == *folder && agent.id == *id)
                && keys.iter().any(|key| !key.is_empty() && agent.names(key))
            {
                agent.paused = false;
            }
        }
        Ok(())
    })
}

/// The owner deleted its conversation: paused, and its next start fresh.
pub fn forget_conversations(keys: &[String]) -> Result<()> {
    update(|store| {
        store
            .agents
            .retain(|agent| !(agent.superseded && keys.iter().any(|key| agent.names(key))));
        for agent in &mut store.agents {
            if keys.iter().any(|key| agent.names(key)) {
                agent.paused = true;
                agent.idle_stopped = false;
                agent.conversation_key = None;
                agent.process_key = None;
                agent.session_id = None;
                agent.starting = None;
            }
        }
        Ok(())
    })
}

/// A start found its conversation gone from its sandbox: it fails, and
/// forgets that conversation, so the owner's next start is a fresh one with
/// its brief. Only while the start's claim holds.
pub fn conversation_gone(folder: &str, id: &str, claimed: i64, detail: &str) -> Result<()> {
    update(|store| {
        if let Some(agent) = store.agents.iter_mut().find(|agent| {
            agent.folder == folder
                && agent.id == id
                && !agent.superseded
                && agent.starting == Some(claimed)
        }) {
            agent.starting = None;
            agent.conversation_key = None;
            agent.process_key = None;
            agent.session_id = None;
            agent.failed = Some(Failure::new(
                "conversation_gone",
                Some(format!("{detail}; starting it again starts a fresh one")),
            ));
        }
        Ok(())
    })
}

/// Someone resumes a declared agent's conversation by hand: its pause and
/// failure clear, and the start fence is set for that resume, so the
/// reconciler waits for it rather than starting its own. Returns the binding
/// it claimed, or none when no managed binding names `keys`.
pub fn claim_resume(keys: &[&str]) -> Result<Option<(String, String, i64)>> {
    update(|store| {
        let Some(agent) = store.agents.iter_mut().find(|agent| {
            agent.active() && keys.iter().any(|key| !key.is_empty() && agent.names(key))
        }) else {
            return Ok(None);
        };
        ensure!(
            agent.starting.is_none(),
            "declared: {} is starting already",
            agent.id
        );
        let now = chrono::Utc::now().timestamp_millis();
        agent.paused = false;
        agent.idle_stopped = false;
        agent.failed = None;
        agent.starting = Some(now);
        Ok(Some((agent.folder.clone(), agent.id.clone(), now)))
    })
    .inspect(|claim| {
        // As start_declared, it resets its backoff.
        if let Some((folder, id, _)) = claim {
            RESTARTS.lock().unwrap().push((folder.clone(), id.clone()));
        }
    })
}

/// Settles such a resume: a failed one may have launched, so it is not
/// repeated on its own.
pub fn settle_resume(claim: &(String, String, i64), failed: Option<String>) -> Result<()> {
    let Some(detail) = failed else {
        return Ok(());
    };
    update(|store| {
        if let Some(agent) = store.agents.iter_mut().find(|agent| {
            agent.folder == claim.0 && agent.id == claim.1 && agent.starting == Some(claim.2)
        }) {
            agent.starting = None;
            agent.failed = Some(Failure::new("start_uncertain", Some(detail.clone())));
        }
        Ok(())
    })
}

vendetta_instance::instance_local! {
    /// Starts the owner asked for since the reconciler last looked: they reset
    /// an agent's backoff.
    pub static RESTARTS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
}

vendetta_instance::instance_local! {
    /// Bumped by every change of a declared agent or a project file's status.
    static GENERATION: AtomicU64 = AtomicU64::new(0);
}

pub fn bump() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Changes whenever a project file's status or a declared agent changes, so
/// the worker's watcher can tell subscribers.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

vendetta_instance::instance_local! {
    static WORKER: std::sync::OnceLock<fn() -> Option<String>> = std::sync::OnceLock::new();
}

/// How this worker is named among a coordinator's, which each mark says, as
/// it runs the file, and what it asks of the others; set once it serves.
pub fn install(worker: fn() -> Option<String>, elsewhere: Elsewhere) {
    let _ = WORKER.set(worker);
    let _ = ELSEWHERE.set(elsewhere);
}

/// `declared` for a `list_agents` or `list_history` entry, from one store read.
pub fn mark(entries: &mut [Value]) {
    let Ok(store) = current() else {
        return;
    };
    let worker = std::cell::LazyCell::new(|| WORKER.get().and_then(|worker| worker()));
    for entry in entries {
        let conversation = entry["conversation_key"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let process = entry["process_key"].as_str().unwrap_or_default().to_owned();
        let found = store.agents.iter().find(|agent| {
            agent.active()
                && [&conversation, &process]
                    .iter()
                    .any(|key| !key.is_empty() && agent.names(key))
        });
        if let Some(agent) = found {
            entry["declared"] = json!({"folder": agent.folder, "id": agent.id, "paused": agent.paused,
                "idle_stopped": agent.idle_stopped,
                "failed": agent.failed.as_ref().map(|failed| &failed.reason)});
            if let Some(worker) = &*worker {
                entry["declared"]["worker"] = json!(worker);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sandbox_knows_only_what_its_host_declares() {
        assert!(!sandbox_declares(&["claude:abc"]));
        *SANDBOX_DECLARED.lock().unwrap() = Some(["claude:abc".to_owned()].into());
        assert!(sandbox_declares(&["", "claude:abc"]));
        assert!(!sandbox_declares(&["claude:other", ""]));
        *SANDBOX_DECLARED.lock().unwrap() = None;
    }

    #[test]
    fn a_sandbox_declaration_is_only_taken_inside_one() {
        assert!(set_sandbox_declared(vec!["claude:abc".into()]).is_err());
        assert!(!sandbox_declares(&["claude:abc"]));
    }

    #[test]
    fn an_idle_stop_marks_only_an_opted_in_agent_and_a_wake_claims_it_once() {
        let bound = |id: &str, idle_stop: Option<u64>| Declared {
            folder: "/p".into(),
            id: id.into(),
            provider: "claude".into(),
            cwd: "/p".into(),
            process_key: Some(format!("process-{id}")),
            conversation_key: Some(format!("conversation-{id}")),
            session_id: Some(id.into()),
            paused: false,
            idle_stopped: false,
            failed: None,
            superseded: false,
            untrusted: false,
            starting: None,
            place: None,
            spec: Spec {
                idle_stop,
                ..Spec::default()
            },
        };
        let mut store = Store {
            agents: vec![bound("always", None), bound("idle", Some(60))],
        };
        assert!(mark_idle_stopping(&mut store, &["conversation-always"]).is_empty());
        assert_eq!(
            mark_idle_stopping(&mut store, &["process-idle"]),
            [("/p".to_owned(), "idle".to_owned())]
        );
        assert!(store.agents[1].idle_stopped && !store.agents[1].paused);
        assert!(wake_in(&mut store, &["conversation-always"], 1).is_none());
        assert_eq!(
            wake_in(&mut store, &["conversation-idle"], 7),
            Some(("/p".into(), "idle".into(), 7))
        );
        assert!(!store.agents[1].idle_stopped);
        assert_eq!(store.agents[1].starting, Some(7));
        assert!(
            wake_in(&mut store, &["conversation-idle"], 8).is_none(),
            "a second sender finds it starting"
        );
        // The owner's pause wins over a wake.
        store.agents[1].starting = None;
        store.agents[1].idle_stopped = true;
        store.agents[1].paused = true;
        assert!(wake_in(&mut store, &["conversation-idle"], 9).is_none());
    }

    #[test]
    fn a_pause_keeps_the_run_it_was_made_in_and_only_a_later_one_is_a_start() {
        let run = |boot: &str, start: u64| {
            let own = vendetta_protocol::process_key(boot, "claude", 7, &start.to_string());
            vendetta_protocol::sandbox_key("shop", &own).unwrap()
        };
        assert!(later_run(&run("b", 20), &run("b", 10)));
        assert!(later_run(&run("c", 5), &run("b", 10)));
        for known in [run("b", 10), run("b", 30), "conversation".into()] {
            assert!(!later_run(&run("b", 10), &known), "{known}");
        }

        let mut store = Store {
            agents: vec![Declared {
                folder: "/p".into(),
                id: "writer".into(),
                provider: "claude".into(),
                cwd: "/p".into(),
                process_key: Some(run("b", 10)),
                conversation_key: Some("conversation".into()),
                session_id: None,
                paused: false,
                idle_stopped: false,
                failed: None,
                superseded: false,
                untrusted: false,
                starting: None,
                place: None,
                spec: Spec::default(),
            }],
        };
        // It was restarted since this worker last saw it.
        let now = run("b", 20);
        assert_eq!(
            pause_in(&mut store, &[["conversation", &now]]),
            [("/p".to_owned(), "writer".to_owned())]
        );
        assert_eq!(store.agents[0].process_key.as_deref(), Some(&*now));
        assert!(store.agents[0].paused);
        assert!(pause_in(&mut store, &[["", &now]]).is_empty(), "paused");
    }
}
