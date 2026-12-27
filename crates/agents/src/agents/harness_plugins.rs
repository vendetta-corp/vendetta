//! Harnesses served by plugins: the declaration each plugin set with
//! `set_harness`, checked against every other harness, kept in
//! `$STATE/harnesses/ID.json` so its agents stay identified while the plugin
//! restarts, and whether the plugin is running now.

use crate::agents::declared::{Variants, logo_of};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::time::Instant;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use vendetta_harness::rpc::Remote;
use vendetta_protocol::{Declaration, Detect, Event, ProviderId};

/// The most a declaration may take as JSON.
const MAX_DECLARATION: usize = 256 * 1024;
const FILE_VERSION: u8 = 1;

/// Whether the plugin serving a harness is up.
pub enum State {
    /// Not running, or its connection ended: its agents stay identified.
    Down,
    /// Spawned, not yet declared.
    Starting,
    /// Declared on control connection `connection`.
    Running { connection: u64 },
}

pub struct Entry {
    /// The `[plugins.NAME]` that serves it.
    pub plugin: String,
    pub declaration: Declaration,
    /// Its logo, drawn once; none when it declared none or it was refused.
    logo: Option<Variants>,
    pub state: State,
    /// The plugin's socket, reached as its process, while it runs.
    remote: Option<Arc<Remote>>,
}

impl Entry {
    pub fn running(&self) -> bool {
        matches!(self.state, State::Running { .. })
    }
}

#[derive(Default)]
struct Registry {
    entries: BTreeMap<ProviderId, Entry>,
    /// Where entries are kept; none until the supervisor configures it.
    directory: Option<PathBuf>,
    /// The enabled harness plugins, in the order their harnesses list.
    plugins: Vec<String>,
    /// Those of them that run only while asked for.
    on_demand: BTreeSet<String>,
    /// Those of them running now, declared or not.
    spawned: BTreeSet<String>,
    /// The worker is stopping its plugins: none starts again, and no call
    /// waits for one.
    stopping: bool,
    /// Until when a harness enabled just now may be [`undeclared`].
    declared_by: Option<Instant>,
}

vendetta_instance::instance_local! {
    static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
        entries: BTreeMap::new(),
        directory: None,
        plugins: Vec::new(),
        on_demand: BTreeSet::new(),
        spawned: BTreeSet::new(),
        stopping: false,
        declared_by: None,
    });
}

impl Registry {
    /// Whether `plugin` declared its harness, in this run or a kept one.
    fn declares(&self, plugin: &str) -> bool {
        self.entries.values().any(|entry| entry.plugin == plugin)
    }

    /// The entries in their plugins' order.
    fn ordered(&self) -> Vec<&Entry> {
        let mut entries: Vec<&Entry> = self.entries.values().collect();
        entries.sort_by_key(|entry| self.plugins.iter().position(|p| *p == entry.plugin));
        entries
    }
}
vendetta_instance::instance_local! {
    /// One `set_harness` at a time, so two plugins never both pass the checks.
    static SETTING: Mutex<()> = Mutex::new(());
}
vendetta_instance::instance_local! {
    static WORKER: OnceLock<Worker> = OnceLock::new();
}

struct Worker {
    control: PathBuf,
    publish: Box<dyn Fn(&Event) + Send + Sync>,
}

/// Where harness sockets are found, beside `control`, and how a change is told.
pub fn install(control: &Path, publish: Box<dyn Fn(&Event) + Send + Sync>) {
    let _ = WORKER.set(Worker {
        control: control.to_owned(),
        publish,
    });
}

/// Tells clients the harnesses changed: what they declare, or what launches.
pub fn changed() {
    if let Some(worker) = WORKER.get() {
        (worker.publish)(&Event::Harnesses);
    }
}

/// Discovery identifies the agents of what `registry` holds now.
fn identify(registry: &Registry) {
    vendetta_base::harnesses::declared(
        registry
            .ordered()
            .into_iter()
            .map(|entry| entry.declaration.clone())
            .collect(),
    );
}

/// The file kept for each declared harness.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    v: u8,
    plugin: String,
    declaration: Declaration,
}

/// Keeps the harnesses of `plugins`, the enabled harness plugins, first
/// listed winning a conflict, and forgets every other: their files go.
/// Reads the kept files the first time. Those of `on_demand` run while asked
/// for; one with no declaration runs, and starts again, until it declares, so its
/// agents are known and it can be launched.
pub fn configure(directory: &Path, plugins: &[String], on_demand: &[String]) {
    let mut registry = REGISTRY.lock().unwrap();
    registry.stopping = false;
    if registry.directory.is_some() && plugins.iter().any(|name| !registry.plugins.contains(name)) {
        registry.declared_by = Some(Instant::now() + vendetta_protocol::starting_limit());
    }
    registry.plugins = plugins.to_vec();
    registry.on_demand = on_demand.iter().cloned().collect();
    if registry.directory.is_none() {
        registry.directory = Some(directory.to_owned());
        let (entries, dropped) = load(directory, plugins);
        for id in dropped {
            forget_file(directory, &id);
        }
        registry.entries = entries;
    }
    let before = registry.entries.len();
    let gone: Vec<ProviderId> = registry
        .entries
        .iter()
        .filter(|(_, entry)| !plugins.contains(&entry.plugin))
        .map(|(id, _)| id.clone())
        .collect();
    for id in gone {
        registry.entries.remove(&id);
        forget_file(directory, &id);
    }
    let undeclared = |plugin: &&String| !registry.declares(plugin);
    vendetta_plugins::hold(
        registry
            .plugins
            .iter()
            .filter(undeclared)
            .cloned()
            .collect(),
    );
    identify(&registry);
    if registry.entries.len() != before {
        drop(registry);
        changed();
    }
}

/// The worker starts: until `by`, a harness may be [`undeclared`].
pub fn await_declared(by: Instant) {
    REGISTRY.lock().unwrap().declared_by = Some(by);
}

/// Whether an enabled harness plugin has no declaration yet, kept or new, and may still
/// send one: its agents are not known. One that never does counts no longer than the limit.
pub fn undeclared() -> bool {
    let registry = REGISTRY.lock().unwrap();
    registry.declared_by.is_some_and(|by| Instant::now() < by)
        && (registry.directory.is_none()
            || !registry
                .plugins
                .iter()
                .all(|plugin| registry.declares(plugin)))
}

/// The enabled harness plugins with no declaration, kept or new.
pub fn never_declared() -> Vec<String> {
    let registry = REGISTRY.lock().unwrap();
    registry
        .plugins
        .iter()
        .filter(|plugin| !registry.declares(plugin))
        .cloned()
        .collect()
}

/// Outside the worker, as `vendetta snapshot`: identifies the agents of the
/// harnesses kept for `plugins`, changing no file.
pub(crate) fn identify_kept(directory: &Path, plugins: &[String]) {
    let (entries, _) = load(directory, plugins);
    identify(&Registry {
        entries,
        directory: None,
        plugins: plugins.to_vec(),
        ..Registry::default()
    });
}

/// The kept harnesses whose plugin is in `plugins`, and the ids whose file
/// goes: one of any other plugin, or that conflicts with a harness kept
/// before it.
fn load(directory: &Path, plugins: &[String]) -> (BTreeMap<ProviderId, Entry>, Vec<ProviderId>) {
    let mut dropped = Vec::new();
    let mut found: Vec<(usize, ProviderId, Kept)> = Vec::new();
    for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(id) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".json"))
            .and_then(|id| ProviderId::new(id).ok())
        else {
            continue;
        };
        let kept = std::fs::read(&path)
            .ok()
            .filter(|bytes| bytes.len() <= MAX_DECLARATION + 1024)
            .and_then(|bytes| serde_json::from_slice::<Kept>(&bytes).ok())
            .filter(|kept| kept.v == FILE_VERSION && kept.declaration.id == id);
        match kept.and_then(|kept| Some((plugins.iter().position(|p| *p == kept.plugin)?, kept))) {
            Some((rank, kept)) => found.push((rank, id, kept)),
            None => dropped.push(id),
        }
    }
    found.sort_by(|left, right| (left.0, &left.1).cmp(&(right.0, &right.1)));
    let mut entries: BTreeMap<ProviderId, Entry> = BTreeMap::new();
    for (_, id, kept) in found {
        let conflict = entries.values().find_map(|other| {
            (other.plugin == kept.plugin)
                .then(|| format!("{} already declares {}", kept.plugin, other.declaration.id))
                .or_else(|| claims(&kept.declaration.detect, &other.declaration.detect))
        });
        if let Some(conflict) = conflict {
            eprintln!("Kept harness {id} dropped: {conflict}");
            dropped.push(id);
            continue;
        }
        entries.insert(
            id,
            Entry {
                plugin: kept.plugin,
                logo: logo_of(&kept.declaration),
                declaration: kept.declaration,
                state: State::Down,
                remote: None,
            },
        );
    }
    (entries, dropped)
}

fn file(directory: &Path, id: &ProviderId) -> PathBuf {
    directory.join(format!("{id}.json"))
}

fn forget_file(directory: &Path, id: &ProviderId) {
    let _ = std::fs::remove_file(file(directory, id));
}

/// Writes `kept` in place of the old file, whole or not at all.
fn keep(directory: &Path, kept: &Kept) -> Result<()> {
    vendetta_protocol_rt::private_state_directory(directory)?;
    let temporary = format!("{}.harness.tmp", vendetta_protocol_rt::process::uuid()?);
    vendetta_protocol_rt::write_state(
        directory,
        &format!("{}.json", kept.declaration.id),
        &temporary,
        &serde_json::to_vec(kept)?,
    )
}

/// What of `detect` another harness's `other` already claims, worded.
fn claims(detect: &Detect, other: &Detect) -> Option<String> {
    if let Some(name) = detect.names.iter().find(|name| other.names.contains(name)) {
        return Some(format!("the executable name {name} is claimed"));
    }
    if let Some(module) = detect
        .python_modules
        .iter()
        .find(|module| other.python_modules.contains(module))
    {
        return Some(format!("the Python module {module} is claimed"));
    }
    detect.scripts.iter().find_map(|script| {
        other
            .scripts
            .iter()
            .find(|theirs| {
                let (ours, theirs_suffix) = (
                    script.suffix.as_deref().unwrap_or(""),
                    theirs.suffix.as_deref().unwrap_or(""),
                );
                theirs.runtime == script.runtime
                    && theirs.basename == script.basename
                    && (ours.ends_with(theirs_suffix) || theirs_suffix.ends_with(ours))
            })
            .map(|_| format!("the script {} is claimed", script.basename))
    })
}

/// The supervisor started `plugin`: its harnesses are starting.
pub fn spawned(plugin: &str) {
    let mut registry = REGISTRY.lock().unwrap();
    registry.spawned.insert(plugin.to_owned());
    if move_to(
        &mut registry,
        |entry| entry.plugin == plugin,
        || State::Starting,
    ) {
        drop(registry);
        changed();
    }
}

/// The worker is stopping its plugins: a call to a harness whose plugin is
/// not running fails at once, `harness_unavailable`, rather than waiting
/// for a start that will not come.
pub fn stopping() {
    let mut registry = REGISTRY.lock().unwrap();
    registry.stopping = true;
    if move_to(
        &mut registry,
        |entry| matches!(entry.state, State::Starting),
        || State::Down,
    ) {
        drop(registry);
        changed();
    }
}

/// Whether the worker is stopping ([`stopping`]): a read that would wait on
/// something outside the worker answers without it.
pub fn is_stopping() -> bool {
    REGISTRY.lock().unwrap().stopping
}

/// `plugin` exited: its harnesses are down.
pub fn exited(plugin: &str) {
    let mut registry = REGISTRY.lock().unwrap();
    registry.spawned.remove(plugin);
    if move_to(
        &mut registry,
        |entry| entry.plugin == plugin,
        || State::Down,
    ) {
        drop(registry);
        changed();
    }
}

/// Control connection `connection` ended: what it declared is down. Whether
/// that changed what clients list, for the caller to publish.
pub fn disconnected(connection: u64) -> bool {
    move_to(
        &mut REGISTRY.lock().unwrap(),
        |entry| matches!(entry.state, State::Running { connection: held } if held == connection),
        || State::Down,
    )
}

/// Moves the entries `which` picks to `state`; whether one stopped running.
fn move_to(
    registry: &mut Registry,
    which: impl Fn(&Entry) -> bool,
    state: impl Fn() -> State,
) -> bool {
    let mut moved = false;
    for entry in registry.entries.values_mut().filter(|entry| which(entry)) {
        moved |= entry.running();
        entry.state = state();
        entry.remote = None;
    }
    moved
}

/// A declaration as sent is within [`MAX_DECLARATION`].
pub fn bounded(declaration: &serde_json::Value) -> Result<()> {
    ensure!(
        serde_json::to_vec(declaration)?.len() <= MAX_DECLARATION,
        "A declaration takes at most {} KiB",
        MAX_DECLARATION / 1024
    );
    Ok(())
}

/// A supervised harness plugin's `set_harness`: `plugin`, live as `pid`
/// started at `start`, declares `declaration` on control connection
/// `connection` and already serves it (docs/protocol.md, "Harnesses").
pub fn set(
    plugin: &str,
    pid: u32,
    start: &str,
    connection: u64,
    declaration: Declaration,
) -> Result<()> {
    let id = declaration.id.clone();
    let _setting = SETTING.lock().unwrap();
    {
        let registry = REGISTRY.lock().unwrap();
        check(&registry, plugin, &declaration)?;
    }
    let worker = WORKER
        .get()
        .context("set_harness: the worker is not serving harnesses")?;
    let path = vendetta_harness::rpc::socket_path_in(&worker.control, &id)?;
    let remote = Remote::connect(&path, id.clone(), pid, start.to_owned())
        .with_context(|| format!("set_harness: {id} must serve {} first", path.display()))?;
    let mut registry = REGISTRY.lock().unwrap();
    let directory = registry
        .directory
        .clone()
        .context("set_harness: the worker is not serving harnesses")?;
    let kept = registry
        .entries
        .remove(&id)
        .filter(|entry| entry.declaration == declaration);
    if kept.is_none() {
        keep(
            &directory,
            &Kept {
                v: FILE_VERSION,
                plugin: plugin.to_owned(),
                declaration: declaration.clone(),
            },
        )?;
    }
    // A declaration of another id this plugin kept from an earlier run gives way.
    let replaced: Vec<ProviderId> = registry
        .entries
        .iter()
        .filter(|(other, entry)| entry.plugin == plugin && **other != id)
        .map(|(other, _)| other.clone())
        .collect();
    for other in replaced {
        registry.entries.remove(&other);
        forget_file(&directory, &other);
    }
    registry.entries.insert(
        id.clone(),
        Entry {
            plugin: plugin.to_owned(),
            logo: kept.map_or_else(|| logo_of(&declaration), |kept| kept.logo),
            declaration,
            state: State::Running { connection },
            remote: Some(Arc::new(remote)),
        },
    );
    vendetta_plugins::release(plugin);
    identify(&registry);
    drop(registry);
    // Its agents' watch set, which a restart lost, goes to it on the next pass.
    crate::agents::discovery::rewatch(id.as_str());
    // So are the targets' folders, which it registers again.
    crate::agents::harness_tools::started(id.as_str());
    changed();
    Ok(())
}

/// The rules of docs/protocol.md "set_harness", but for reaching it.
fn check(registry: &Registry, plugin: &str, declaration: &Declaration) -> Result<()> {
    let id = &declaration.id;
    vendetta_harness::check(declaration)?;
    let built_in = vendetta_base::harnesses::all();
    if built_in.iter().any(|harness| harness.declaration.id == *id) {
        bail!("{id} is built in");
    }
    if let Some(entry) = registry.entries.get(id)
        && entry.plugin != plugin
    {
        bail!("{id} is declared by the plugin {}", entry.plugin);
    }
    if let Some((other, _)) = registry
        .entries
        .iter()
        .find(|(other, entry)| entry.plugin == plugin && *other != id && entry.running())
    {
        bail!("The plugin {plugin} already declares {other}");
    }
    let others = built_in.iter().map(|harness| &harness.declaration).chain(
        registry
            .entries
            .values()
            .filter(|entry| entry.plugin != plugin)
            .map(|entry| &entry.declaration),
    );
    for other in others {
        if let Some(claimed) = claims(&declaration.detect, &other.detect) {
            bail!("{id}: {claimed} by {}", other.id);
        }
    }
    Ok(())
}

/// `view` of each plugin-served harness: its declaration, logo, and whether
/// it is running, by id.
pub fn each<T>(view: impl Fn(&Declaration, Option<&Variants>, bool) -> T) -> Vec<T> {
    REGISTRY
        .lock()
        .unwrap()
        .ordered()
        .into_iter()
        .map(|entry| view(&entry.declaration, entry.logo.as_ref(), entry.running()))
        .collect()
}

/// The logo of plugin-served harness `id`; none for an unknown id.
pub fn logo(id: &str) -> Option<Option<Variants>> {
    REGISTRY
        .lock()
        .unwrap()
        .entries
        .get(id)
        .map(|entry| entry.logo.clone())
}

/// Plugin-served harness `id` as the worker calls it: none for an id no
/// plugin declared, `harness_unavailable` while its plugin is not serving it.
/// The plugin serving harness `id` was started and has not declared it yet,
/// or is enabled and no run has declared it.
/// Outside the worker: harness `id`'s plugin is among `plugins`, the enabled
/// harness plugins, and has kept no declaration in `directory` yet, as while
/// the worker starts it.
pub(crate) fn kept_pending(directory: &Path, plugins: &[String], id: &str) -> bool {
    plugins
        .iter()
        .any(|plugin| plugin.strip_prefix("harness-") == Some(id))
        && ProviderId::new(id).is_ok_and(|id| !file(directory, &id).exists())
}

/// Whether an enabled harness plugin has yet to declare its harness: it is
/// starting, or no run has declared it.
pub(crate) fn any_starting() -> bool {
    vendetta_base::config::load_current().is_ok_and(|config| {
        vendetta_plugins::harness_plugin_names(&config.plugins)
            .iter()
            .filter_map(|plugin| plugin.strip_prefix("harness-"))
            .any(starting)
    })
}

pub fn starting(id: &str) -> bool {
    let plugin = format!("harness-{id}");
    let (known, spawned) = {
        let registry = REGISTRY.lock().unwrap();
        if registry.stopping {
            return false;
        }
        let known = registry
            .entries
            .get(id)
            .map(|entry| matches!(entry.state, State::Starting));
        (known, registry.spawned.contains(&plugin))
    };
    // One no run has declared yet starts with its enabled plugin; one that
    // runs only while asked for, while it runs.
    known.unwrap_or_else(|| {
        vendetta_base::config::load_current().is_ok_and(|config| {
            vendetta_plugins::configured(&config.plugins, &plugin).is_some_and(|configured| {
                configured.enabled
                    && configured.manifest(&plugin).harness
                    && (spawned || !configured.manifest(&plugin).on_demand)
            })
        })
    })
}

/// Harness `id` is wanted now: the plugin serving it, if it runs only while
/// asked for, is asked for, and one that is down is starting from now. Whether
/// that plugin runs only while asked for.
pub fn wake(id: &str) -> bool {
    let mut registry = REGISTRY.lock().unwrap();
    if registry.stopping {
        return false;
    }
    let plugin = registry
        .entries
        .get(id)
        .map_or_else(|| format!("harness-{id}"), |entry| entry.plugin.clone());
    if !registry.on_demand.contains(&plugin) {
        return false;
    }
    vendetta_plugins::demand(&plugin);
    let woke = move_to(
        &mut registry,
        |entry| entry.plugin == plugin && matches!(entry.state, State::Down),
        || State::Starting,
    );
    if woke {
        drop(registry);
        changed();
    }
    true
}

/// Whether plugin-served harness `id` is declared and serving now.
pub fn running(id: &str) -> bool {
    REGISTRY
        .lock()
        .unwrap()
        .entries
        .get(id)
        .is_some_and(Entry::running)
}

pub fn remote(id: &str) -> Option<Result<Arc<Remote>>> {
    let registry = REGISTRY.lock().unwrap();
    let entry = registry.entries.get(id)?;
    Some(entry.remote.clone().ok_or_else(|| {
        let why = match entry.state {
            State::Starting => "is starting",
            _ => "is not running",
        };
        vendetta_harness::rpc::Unavailable(format!("{} {why}", entry.declaration.name)).into()
    }))
}

/// Outside the worker: identifies the agents of the enabled harness plugins'
/// kept declarations.
pub fn identify_kept_harnesses(config: &vendetta_base::config::Config) {
    identify_kept(
        &vendetta_protocol_rt::state_directory().join("harnesses"),
        &vendetta_plugins::harness_plugins(&config.plugins),
    );
}

#[cfg(test)]
mod tests;
